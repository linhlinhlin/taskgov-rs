//! High-level Zero-TOCTOU verified process actuation operations (`apply`, `restore`, `trim`).

use windows_sys::Win32::System::Threading::{
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
};

use crate::actuator::{
    read_creation_time_raw, read_priority_raw, set_affinity_raw, set_cpu_sets_raw, set_eco_qos_raw,
    set_priority_raw, with_process_handle, EcoQosState, PriorityClass, ProcessControlPatch,
    SavedProcessState, VerifiedProcessHandle,
};
use crate::process_qos::{
    set_io_priority_raw, set_memory_priority_raw, write_power_throttling_raw,
};
use crate::{ResourceRestoreMask, SysResult};

/// Queries the exact `creation_time_100ns` for `pid` via `GetProcessTimes`.
pub fn query_process_creation_time(pid: u32) -> SysResult<i64> {
    with_process_handle(
        pid,
        PROCESS_QUERY_LIMITED_INFORMATION,
        read_creation_time_raw,
    )
}

/// Opens `(pid, expected_creation_time_100ns)` with Zero-TOCTOU verification, snapshots its
/// pre-intervention attributes, and applies `patch` transactionally with automatic rollback.
pub fn apply_verified_controls(
    pid: u32,
    expected_creation_time_100ns: i64,
    patch: &ProcessControlPatch<'_>,
) -> SysResult<SavedProcessState> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    handle.apply_transactional(patch)
}

/// Faithfully restores ONLY the exact OS resources indicated by `mask` (plus `saved.affinity_mask`
/// when present) on a verified process identity (`B01`, `B02`).
pub fn restore_verified_controls(
    pid: u32,
    expected_creation_time_100ns: i64,
    saved: &SavedProcessState,
    mask: ResourceRestoreMask,
) -> SysResult<()> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    restore_fields_on_handle(&handle, saved, mask)
}

/// Opens `(pid, expected_creation_time_100ns)` with Zero-TOCTOU verification, refuses live
/// `PriorityClass::Realtime` processes directly on the verified kernel handle (closing stale-snapshot
/// TOCTOU), and otherwise applies `patch` transactionally with automatic rollback.
/// Returns `Ok(None)` iff the process's live kernel priority is `Realtime`.
pub fn apply_verified_controls_non_realtime(
    pid: u32,
    expected_creation_time_100ns: i64,
    patch: &ProcessControlPatch<'_>,
) -> SysResult<Option<SavedProcessState>> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    if read_priority_raw(handle.raw)? == PriorityClass::Realtime {
        return Ok(None);
    }
    handle.apply_transactional(patch).map(Some)
}

/// Faithfully restores ONLY the exact OS resources indicated by `mask` on a verified process
/// identity, preserving any external administrator promotion to `Realtime` (`B02`).
pub fn restore_verified_controls_preserving_realtime(
    pid: u32,
    expected_creation_time_100ns: i64,
    saved: &SavedProcessState,
    mut mask: ResourceRestoreMask,
) -> SysResult<()> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    if mask.priority
        && saved.priority != PriorityClass::Realtime
        && read_priority_raw(handle.raw).ok() == Some(PriorityClass::Realtime)
    {
        mask.priority = false;
    }
    restore_fields_on_handle(&handle, saved, mask)
}

fn restore_fields_on_handle(
    handle: &VerifiedProcessHandle,
    saved: &SavedProcessState,
    mask: ResourceRestoreMask,
) -> SysResult<()> {
    if mask.priority {
        set_priority_raw(handle.raw, saved.priority)?;
    }
    if mask.cores {
        set_cpu_sets_raw(handle.raw, &saved.default_cpu_sets)?;
    }
    if let Some(aff) = saved.affinity_mask {
        set_affinity_raw(handle.raw, aff)?;
    }
    if mask.power_throttling {
        if let Some(orig_pt) = saved.power_throttling {
            write_power_throttling_raw(handle.raw, orig_pt)?;
        } else {
            set_eco_qos_raw(handle.raw, EcoQosState::Default)?;
        }
    }
    if mask.memory_priority {
        if let Some(orig_mp) = saved.memory_priority {
            set_memory_priority_raw(handle.raw, orig_mp)?;
        }
    }
    if mask.io_priority {
        if let Some(orig_io) = saved.io_priority {
            set_io_priority_raw(handle.raw, orig_io)?;
        }
    }
    let _ = &handle.owned;
    Ok(())
}

/// Trims working-set RAM only after proving `(pid, expected_creation_time_100ns)` identity.
pub fn trim_verified_working_set(pid: u32, expected_creation_time_100ns: i64) -> SysResult<()> {
    let handle =
        VerifiedProcessHandle::open_verified(pid, expected_creation_time_100ns, PROCESS_SET_QUOTA)?;
    handle.trim_working_set()
}

/// Trims working-set RAM on a single Zero-TOCTOU verified handle and returns
/// `(rss_before_bytes, rss_after_bytes)` measured directly on that same handle.
pub fn trim_verified_working_set_measured(
    pid: u32,
    expected_creation_time_100ns: i64,
) -> SysResult<(u64, u64)> {
    let handle =
        VerifiedProcessHandle::open_verified(pid, expected_creation_time_100ns, PROCESS_SET_QUOTA)?;
    let before = handle.working_set_bytes()?;
    handle.trim_working_set()?;
    let after = handle.working_set_bytes().unwrap_or(before);
    Ok((before, after))
}

#[cfg(test)]
mod tests {
    use super::{apply_verified_controls, query_process_creation_time, restore_verified_controls};
    use crate::actuator::{EcoQosState, PriorityClass, ProcessControlPatch, VerifiedProcessHandle};
    use crate::process_qos::{IoPriorityHint, MemoryPriorityLevel};
    use crate::SysError;

    #[test]
    fn verified_process_handle_rejects_mismatched_creation_time_and_round_trips() {
        let _lock = crate::SELF_QOS_TEST_LOCK
            .lock()
            .expect("self qos test lock");
        let my_pid = std::process::id();
        let real_ct = query_process_creation_time(my_pid).expect("creation time");
        let self_handle = VerifiedProcessHandle::open_verified(my_pid, real_ct, 0)
            .expect("open verified self handle");
        assert!(
            self_handle.working_set_bytes().expect("self working set") > 0,
            "verified handle must report non-zero working set"
        );
        let bogus_patch = ProcessControlPatch {
            priority: Some(PriorityClass::BelowNormal),
            ..Default::default()
        };
        let err = apply_verified_controls(my_pid, real_ct.wrapping_add(1), &bogus_patch)
            .expect_err("must reject recycled PID with wrong creation_time");
        assert!(matches!(err, SysError::IdentityMismatch { .. }));

        let saved = apply_verified_controls(
            my_pid,
            real_ct,
            &ProcessControlPatch {
                priority: Some(PriorityClass::BelowNormal),
                cpu_sets: None,
                affinity_mask: None,
                eco_qos: Some(EcoQosState::Enabled),
                memory_priority: Some(MemoryPriorityLevel::Low),
                io_priority: Some(IoPriorityHint::Low),
            },
        )
        .expect("apply transactional multi-resource patch");
        assert!(saved.power_throttling.is_some());
        assert!(saved.memory_priority.is_some());
        assert!(saved.io_priority.is_some());
        restore_verified_controls(
            my_pid,
            real_ct,
            &saved,
            crate::ResourceRestoreMask {
                priority: true,
                cores: false,
                power_throttling: true,
                memory_priority: true,
                io_priority: true,
            },
        )
        .expect("restore verified multi-resource controls");
    }
}
