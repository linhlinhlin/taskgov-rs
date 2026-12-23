//! Safe Zero-TOCTOU operator-initiated manual process actions (`Restrain`, `Restore`, `Trim`).
//!
//! Strictly refuses kernel/system PIDs (`<= 4`), self PID, Realtime processes (`base_priority >= 24`),
//! and critical Windows system daemons, while preserving original pre-intervention Win32/NT state so
//! `restore_all()` and process exit `Drop` never leave orphaned OS mutations.

use serde::{Deserialize, Serialize};
use taskgov_core::{ProcessIdentity, SystemSnapshot};
use taskgov_sys::{
    apply_verified_controls_non_realtime, restore_verified_controls_preserving_realtime,
    trim_verified_working_set_measured, EcoQosState, PriorityClass, ProcessControlPatch,
    ResourceRestoreMask, SavedProcessState, SysError,
};

use crate::config::{EcoQosTarget, PriorityTarget};
use crate::engine::{DecisionOutcome, GovernorAction, GovernorDecision, RuleSource};
use crate::executor::{ownership_from_sys_mask, snapshot_from_sys, GovernorRuntime};
use crate::fsm::RestraintLevel;

/// Explicit direct-manipulation action requested by the operator from `wtm gui` or `wtm web`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualActionKind {
    /// Lower priority to `BelowNormal` and enable Windows Efficiency Mode (`EcoQoS`).
    Restrain,
    /// Faithfully restore the process's saved pre-intervention priority & EcoQoS state.
    Restore,
    /// Trim idle working-set RAM on a Zero-TOCTOU verified handle and measure real reclaimed bytes.
    Trim,
}

impl ManualActionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Restrain => "restrain",
            Self::Restore => "restore",
            Self::Trim => "trim",
        }
    }
}

/// Real OS execution result returned synchronously to `wtm gui` / `wtm web` after a manual action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualActionResult {
    pub ok: bool,
    pub pid: u32,
    pub process_name: String,
    pub action: ManualActionKind,
    pub code: String,
    pub detail: String,
    pub rss_before_bytes: Option<u64>,
    pub rss_after_bytes: Option<u64>,
    pub manually_restrained: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ManualRestraintRecord {
    pub(crate) identity: ProcessIdentity,
    pub(crate) process_name: String,
    pub(crate) saved: SavedProcessState,
    pub(crate) mask: ResourceRestoreMask,
}

const CRITICAL_MANUAL_PROTECTED_NAMES: &[&str] = &[
    "system",
    "system idle process",
    "idle",
    "registry",
    "memory compression",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "msmpeng.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "ntoskrnl.exe",
    "audiodg.exe",
    "taskgov.exe",
    "taskgov-rs.exe",
    "wtm.exe",
];

/// Validates that `(pid, process_name, base_priority)` is safe for direct operator restraint/trim.
pub fn check_manual_target_safety(
    pid: u32,
    self_pid: u32,
    process_name: &str,
    base_priority: i32,
) -> Result<(), (&'static str, String)> {
    if pid <= 4 {
        return Err((
            "protected_system",
            format!("PID {pid} is a protected Windows kernel process"),
        ));
    }
    if pid == self_pid {
        return Err((
            "protected_self",
            format!("PID {pid} is the active TaskGov control-plane process"),
        ));
    }
    if base_priority >= 24 {
        return Err((
            "protected_realtime",
            format!(
                "{process_name} (PID {pid}) runs at Realtime priority ({base_priority}) and is protected"
            ),
        ));
    }
    let lower = process_name.trim().to_ascii_lowercase();
    if CRITICAL_MANUAL_PROTECTED_NAMES.contains(&lower.as_str()) {
        return Err((
            "protected_system",
            format!("{process_name} (PID {pid}) is a critical Windows OS process"),
        ));
    }
    Ok(())
}

pub(crate) fn is_process_gone_or_recycled(err: &SysError) -> bool {
    err.is_identity_mismatch() || matches!(err, SysError::Win32 { code: 87, .. })
}

pub(crate) fn classify_manual_sys_error(err: &SysError) -> (&'static str, DecisionOutcome) {
    if err.is_identity_mismatch() {
        (
            "identity_mismatch",
            DecisionOutcome::IdentityMismatchSkipped,
        )
    } else if err.is_access_denied() {
        ("access_denied", DecisionOutcome::AccessDeniedBackoff)
    } else {
        ("os_error", DecisionOutcome::Failed(err.to_string()))
    }
}

pub(crate) fn restore_action_from_record(rec: &ManualRestraintRecord) -> GovernorAction {
    let snap = snapshot_from_sys(rec.saved.clone());
    GovernorAction::RestoreProcess {
        priority: snap.priority,
        restore_cpu_sets: Some(snap.default_cpu_sets),
        restore_affinity_mask: snap.affinity_mask,
        restore_power_throttling: snap.power_throttling,
        restore_memory_priority: snap.memory_priority,
        restore_io_priority: snap.io_priority,
        restore_mask: ownership_from_sys_mask(rec.mask),
    }
}

impl GovernorRuntime {
    /// Executes an explicit operator-requested live OS action (`Restrain`, `Restore`, or `Trim`)
    /// with Zero-TOCTOU identity verification, critical-process guards, and guaranteed rollback tracking.
    pub fn execute_manual_action(
        &mut self,
        pid: u32,
        action: ManualActionKind,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        match action {
            ManualActionKind::Restore => self.execute_manual_restore(pid, snapshot, now_ms),
            ManualActionKind::Restrain => self.execute_manual_restrain(pid, snapshot, now_ms),
            ManualActionKind::Trim => self.execute_manual_trim(pid, snapshot, now_ms),
        }
    }

    fn execute_manual_restrain(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Restrain,
                code: "not_found".into(),
                detail: format!("PID {pid} is not present in the current live process snapshot"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.is_manually_restrained_pid(pid),
            };
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: code.into(),
                detail,
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            };
        }
        let id = proc.identity;
        if self.manual_restraints.contains_key(&id) {
            return ManualActionResult {
                ok: true,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: "already_restrained".into(),
                detail: format!("{} (PID {pid}) is already restrained", proc.name),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: true,
            };
        }
        if self.engine.has_enforced_state_for(id) {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: "governed_by_engine".into(),
                detail: format!(
                    "{} (PID {pid}) is already governed by the automatic engine",
                    proc.name
                ),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            };
        }
        let patch = ProcessControlPatch {
            priority: Some(PriorityClass::BelowNormal),
            cpu_sets: None,
            affinity_mask: None,
            eco_qos: Some(EcoQosState::Enabled),
            memory_priority: None,
            io_priority: None,
        };
        let applied_mask = ResourceRestoreMask {
            priority: true,
            cores: false,
            power_throttling: true,
            memory_priority: false,
            io_priority: false,
        };
        let decision_action = GovernorAction::RestrainProcess {
            level: RestraintLevel::L1PriorityOnly,
            priority: PriorityTarget::BelowNormal,
            core_tier: None,
            eco_qos: Some(EcoQosTarget::Enabled),
            memory_priority: None,
            io_priority: None,
        };
        match apply_verified_controls_non_realtime(id.pid, id.creation_time_100ns, &patch) {
            Ok(None) => ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: "protected_realtime".into(),
                detail: format!(
                    "{} (PID {pid}) was promoted to Realtime priority and is protected",
                    proc.name
                ),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            },
            Ok(Some(saved)) => {
                self.manual_restraints.insert(
                    id,
                    ManualRestraintRecord {
                        identity: id,
                        process_name: proc.name.clone(),
                        saved,
                        mask: applied_mask,
                    },
                );
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Operator lowered priority to BelowNormal + Efficiency Mode (EcoQoS)"
                        .into(),
                    action: decision_action,
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: "applied".into(),
                    detail: format!("{} (PID {pid}) lowered to BelowNormal + EcoQoS", proc.name),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: true,
                }
            }
            Err(SysError::PartialRollbackFailed {
                primary,
                rollback,
                saved,
                mutated,
            }) => {
                self.manual_restraints.insert(
                    id,
                    ManualRestraintRecord {
                        identity: id,
                        process_name: proc.name.clone(),
                        saved: *saved,
                        mask: mutated,
                    },
                );
                let detail = format!("partial rollback failed ({primary}; {rollback})");
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: detail.clone(),
                    action: decision_action,
                    dry_run: false,
                    outcome: DecisionOutcome::Failed(detail.clone()),
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: "partial_rollback".into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: true,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual restrain rejected: {detail}"),
                    action: decision_action,
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: false,
                }
            }
        }
    }

    fn execute_manual_restore(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let live_id = snapshot
            .and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
            .map(|p| p.identity);
        let id_opt = live_id
            .filter(|id| self.manual_restraints.contains_key(id))
            .or_else(|| {
                self.manual_restraints
                    .keys()
                    .copied()
                    .find(|k| k.pid == pid)
            });
        let Some(id) = id_opt else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Restore,
                code: "not_restrained".into(),
                detail: format!("PID {pid} has no active manual restraint to restore"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            };
        };
        let Some(rec) = self.manual_restraints.get(&id).cloned() else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Restore,
                code: "not_restrained".into(),
                detail: format!("PID {pid} has no active manual restraint to restore"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            };
        };
        let restore_action = restore_action_from_record(&rec);
        match restore_verified_controls_preserving_realtime(
            rec.identity.pid,
            rec.identity.creation_time_100ns,
            &rec.saved,
            rec.mask,
        ) {
            Ok(()) => {
                self.manual_restraints.remove(&id);
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: rec.process_name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Operator restored original priority and EcoQoS state".into(),
                    action: restore_action,
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: rec.process_name.clone(),
                    action: ManualActionKind::Restore,
                    code: "restored".into(),
                    detail: format!(
                        "{} (PID {pid}) restored to {:?}",
                        rec.process_name, rec.saved.priority
                    ),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: false,
                }
            }
            Err(err) if is_process_gone_or_recycled(&err) => {
                self.manual_restraints.remove(&id);
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: rec.process_name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Process exited before manual restore; cleared tracking".into(),
                    action: restore_action,
                    dry_run: false,
                    outcome: DecisionOutcome::IdentityMismatchSkipped,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: rec.process_name,
                    action: ManualActionKind::Restore,
                    code: "already_exited".into(),
                    detail: format!("PID {pid} already exited; cleared tracking"),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: false,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: rec.process_name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual restore failed: {detail}"),
                    action: restore_action,
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: rec.process_name,
                    action: ManualActionKind::Restore,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: true,
                }
            }
        }
    }

    fn execute_manual_trim(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Trim,
                code: "not_found".into(),
                detail: format!("PID {pid} is not present in the current live process snapshot"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.is_manually_restrained_pid(pid),
            };
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Trim,
                code: code.into(),
                detail,
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&proc.identity),
            };
        }
        let id = proc.identity;
        let mem_load = snapshot.map(|s| s.sample.memory_load_percent).unwrap_or(0);
        let manually_restrained = self.manual_restraints.contains_key(&id);
        match trim_verified_working_set_measured(id.pid, id.creation_time_100ns) {
            Ok((before, after)) => {
                let saved_mib = before.saturating_sub(after) as f64 / (1024.0 * 1024.0);
                let after_mib = after as f64 / (1024.0 * 1024.0);
                let detail = format!(
                    "Trimmed {} (PID {pid}): reclaimed {:.1} MiB -> {:.1} MiB RSS",
                    proc.name, saved_mib, after_mib
                );
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: detail.clone(),
                    action: GovernorAction::TrimWorkingSet {
                        rss_bytes: before,
                        system_memory_load_percent: mem_load,
                    },
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Trim,
                    code: "trimmed".into(),
                    detail,
                    rss_before_bytes: Some(before),
                    rss_after_bytes: Some(after),
                    manually_restrained,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual working-set trim failed: {detail}"),
                    action: GovernorAction::TrimWorkingSet {
                        rss_bytes: proc.working_set_bytes,
                        system_memory_load_percent: mem_load,
                    },
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Trim,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use taskgov_core::{SampleOptions, SystemCollector};
    use taskgov_sys::{get_process_priority, PriorityClass};

    use super::{check_manual_target_safety, ManualActionKind, ManualActionResult};
    use crate::{GovernorConfig, GovernorRuntime};

    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn safety_guard_rejects_kernel_self_realtime_and_critical_daemons() {
        assert_eq!(
            check_manual_target_safety(0, 9999, "System Idle Process", 0)
                .expect_err("PID 0 rejected")
                .0,
            "protected_system"
        );
        assert_eq!(
            check_manual_target_safety(4, 9999, "System", 8)
                .expect_err("PID 4 rejected")
                .0,
            "protected_system"
        );
        assert_eq!(
            check_manual_target_safety(9999, 9999, "wtm.exe", 8)
                .expect_err("self PID rejected")
                .0,
            "protected_self"
        );
        assert_eq!(
            check_manual_target_safety(4120, 9999, "synth.exe", 24)
                .expect_err("Realtime process rejected")
                .0,
            "protected_realtime"
        );
        for critical in [
            "csrss.exe",
            "DWM.exe",
            "LSASS.EXE",
            "MsMpEng.exe",
            "audiodg.exe",
        ] {
            assert_eq!(
                check_manual_target_safety(1200, 9999, critical, 8)
                    .expect_err("critical daemon rejected")
                    .0,
                "protected_system",
                "critical process `{critical}` must be blocked"
            );
        }
        assert!(check_manual_target_safety(4242, 9999, "notepad.exe", 8).is_ok());
    }

    #[test]
    fn manual_action_types_round_trip_serde() {
        let res = ManualActionResult {
            ok: true,
            pid: 4242,
            process_name: "notepad.exe".into(),
            action: ManualActionKind::Trim,
            code: "trimmed".into(),
            detail: "Reclaimed 12.5 MiB".into(),
            rss_before_bytes: Some(40_000_000),
            rss_after_bytes: Some(26_892_800),
            manually_restrained: false,
        };
        let encoded = toml::to_string(&res).expect("serialize");
        let parsed: ManualActionResult = toml::from_str(&encoded).expect("deserialize");
        assert_eq!(parsed, res);
    }

    #[test]
    fn live_manual_restrain_trim_and_restore_roundtrip_on_ephemeral_child() {
        let child = KillOnDrop(
            Command::new("ping.exe")
                .args(["-n", "20", "127.0.0.1"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn ephemeral ping.exe child"),
        );
        let child_pid = child.0.id();

        let mut collector = SystemCollector::new(4).expect("collector");
        let topo = collector.cpu_topology().clone();
        let snap = collector
            .sample_with_options(SampleOptions::lightweight(false))
            .expect("snapshot");
        let mut runtime = GovernorRuntime::new(GovernorConfig::default_recommended(), &topo, 32);

        // PID 4 must always be refused safely with zero OS mutation.
        let denied = runtime.execute_manual_action(4, ManualActionKind::Restrain, Some(&snap), 100);
        assert!(!denied.ok);
        assert_eq!(denied.code, "protected_system");
        assert!(!runtime.has_any_enforced_os_state());

        // Real OS restraint on child process -> verifies live Win32 priority actually changed!
        let r1 =
            runtime.execute_manual_action(child_pid, ManualActionKind::Restrain, Some(&snap), 200);
        assert!(r1.ok, "restrain failed: {r1:?}");
        assert!(r1.manually_restrained);
        assert!(runtime.is_manually_restrained_pid(child_pid));
        assert!(runtime.has_any_enforced_os_state());
        assert_eq!(
            get_process_priority(child_pid).expect("read lowered priority"),
            PriorityClass::BelowNormal
        );

        // Real OS working-set trim with before/after measurement.
        let r_trim =
            runtime.execute_manual_action(child_pid, ManualActionKind::Trim, Some(&snap), 300);
        assert!(r_trim.ok, "trim failed: {r_trim:?}");
        assert!(r_trim.rss_before_bytes.unwrap_or(0) > 0);
        assert!(r_trim.rss_after_bytes.is_some());

        // Explicit manual restore -> restores original Normal priority cleanly!
        let r2 =
            runtime.execute_manual_action(child_pid, ManualActionKind::Restore, Some(&snap), 400);
        assert!(r2.ok, "restore failed: {r2:?}");
        assert!(!r2.manually_restrained);
        assert!(!runtime.is_manually_restrained_pid(child_pid));
        assert!(!runtime.has_any_enforced_os_state());
        assert_eq!(
            get_process_priority(child_pid).expect("read restored priority"),
            PriorityClass::Normal
        );

        // Re-restrain under Enforce mode, verify repeated ticks on an isolated hot snapshot of
        // ONLY `child_pid` do NOT flood decision_log (and never touch unrelated host processes),
        // then verify `restore_all()` cleans up automatically with zero orphans.
        runtime.set_dry_run(false);
        let r3 =
            runtime.execute_manual_action(child_pid, ManualActionKind::Restrain, Some(&snap), 500);
        assert!(r3.ok);
        let log_before_ticks = runtime.decision_log().len();
        let mut hot_snap = snap.clone();
        hot_snap.processes.retain(|p| p.identity.pid == child_pid);
        if let Some(p) = hot_snap.processes.first_mut() {
            p.cpu_percent = 92.0;
        }
        hot_snap.sample.total_cpu_percent = 92.0;
        for _ in 0..8 {
            let _ = runtime.process_tick(&hot_snap, &topo);
        }
        assert_eq!(
            runtime.decision_log().len(),
            log_before_ticks,
            "manually restrained process must not flood decision_log under Enforce mode"
        );
        let restored = runtime.restore_all(600);
        assert!(!restored.is_empty());
        assert!(!runtime.has_any_enforced_os_state());
        assert_eq!(
            get_process_priority(child_pid).expect("read priority after restore_all"),
            PriorityClass::Normal
        );
    }
}
