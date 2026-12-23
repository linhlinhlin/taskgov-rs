//! Extended on-demand OS diagnostics (`#![forbid(unsafe_code)]`):
//! - Lightweight standalone CPU topology query (eliminating duplicate `SystemCollector` RSS overhead)
//! - Full per-process Thread-State, Wait-Chain (`GetThreadWaitChain`), and CPU Affinity analyzer
//! - Windows Startup Apps & Services Control Manager snapshots/actions

use std::borrow::Cow;

use taskgov_sys::{
    control_windows_service, enumerate_startup_apps, enumerate_windows_services,
    is_protected_windows_service, query_cpu_topology, query_process_creation_time,
    query_process_threads_only, query_thread_wait_chain, query_thread_wait_chain_fast,
    query_verified_affinity_masks, set_startup_item_enabled, CoreTier, LogicalCoreInfo,
    OwnedWctSession, ServiceControlAction, StartupScope, SysError, TopologyPartition,
};

use crate::model::{
    thread_state_name, wait_reason_name, CoreTierDto, CpuTopologySnapshot, LogicalCoreDto,
    PartitionModeDto, ProcessWaitDetail, StartupAppEntry, ThreadSnapshot, ThreadStateSummary,
    TopologyPartitionDto, WaitChainNode, WaitChainReport, WindowsServiceEntry,
};

/// Builds a serializable [`CpuTopologySnapshot`] from raw logical core metadata.
pub(crate) fn build_topology_snapshot(cores: &[LogicalCoreInfo]) -> CpuTopologySnapshot {
    let perf_count = cores
        .iter()
        .filter(|c| c.tier == CoreTier::Performance)
        .count();
    let eff_count = cores
        .iter()
        .filter(|c| c.tier == CoreTier::Efficiency)
        .count();
    let raw_part = TopologyPartition::from_cores(cores);

    CpuTopologySnapshot {
        logical_count: cores.len(),
        is_hybrid: perf_count > 0 && eff_count > 0,
        performance_core_count: perf_count,
        efficiency_core_count: eff_count,
        partition: TopologyPartitionDto {
            mode: PartitionModeDto::from(raw_part.mode),
            physical_core_count: raw_part.physical_core_count,
            interactive_core_ids: raw_part.interactive_core_ids,
            background_pool_ids: raw_part.background_pool_ids,
        },
        cores: cores
            .iter()
            .map(|c| LogicalCoreDto {
                cpu_set_id: c.cpu_set_id,
                group: c.group,
                logical_index: c.logical_processor_index,
                core_index: c.core_index,
                numa_node: c.numa_node_index,
                efficiency_class: c.efficiency_class,
                parked: c.parked,
                tier: CoreTierDto::from(c.tier),
            })
            .collect(),
    }
}

/// Queries CPU topology directly without allocating a full `SystemCollector` (`nt_scratch`,
/// WCT session, or history ring buffer) — saves ~1 MiB Peak RSS at `wtm service` startup.
pub fn query_cpu_topology_snapshot() -> Result<CpuTopologySnapshot, SysError> {
    let raw_cores = query_cpu_topology()?;
    Ok(build_topology_snapshot(&raw_cores))
}

/// Computes an exact [`ThreadStateSummary`] from raw kernel thread counters.
pub(crate) fn summarize_raw_thread_states(
    total: u32,
    running: u32,
    ready: u32,
    sync_wait: u32,
    delay_wait: u32,
    io_wait: u32,
    suspended: u32,
) -> ThreadStateSummary {
    let accounted = running
        .saturating_add(ready)
        .saturating_add(sync_wait)
        .saturating_add(delay_wait)
        .saturating_add(io_wait)
        .saturating_add(suspended);
    ThreadStateSummary {
        total,
        running,
        ready,
        waiting_sync: sync_wait,
        waiting_delay: delay_wait,
        waiting_io: io_wait,
        suspended,
        other: total.saturating_sub(accounted),
    }
}

/// Runs an on-demand comprehensive Thread-State + Wait-Chain + Affinity analysis for `pid`.
///
/// When `expected_ct` is provided, verifies the live process creation timestamp before
/// returning threads or wait chains to prevent cross-PID contamination.
pub fn inspect_process_wait_detail(
    pid: u32,
    expected_ct: Option<i64>,
    process_name: &str,
    include_com: bool,
) -> Result<ProcessWaitDetail, SysError> {
    if let Some(exp) = expected_ct {
        if exp <= 0 {
            return Err(SysError::IdentityMismatch {
                pid,
                expected_creation_time: exp,
                actual_creation_time: 0,
            });
        }
        if let Ok(live_ct) = query_process_creation_time(pid) {
            if live_ct > 0 && live_ct != exp {
                return Err(SysError::IdentityMismatch {
                    pid,
                    expected_creation_time: exp,
                    actual_creation_time: live_ct,
                });
            }
        }
    }

    let raw_threads = query_process_threads_only(pid)?;
    let mut running = 0u32;
    let mut ready = 0u32;
    let mut sync_wait = 0u32;
    let mut delay_wait = 0u32;
    let mut io_wait = 0u32;
    let mut suspended = 0u32;

    let mut threads = Vec::with_capacity(raw_threads.len());
    let mut candidate_tids: Vec<(u8, u32)> = Vec::with_capacity(raw_threads.len().min(32));

    for t in &raw_threads {
        match t.thread_state {
            2 => running = running.saturating_add(1),
            1 | 3 | 7 => ready = ready.saturating_add(1),
            5 => {
                if matches!(t.wait_reason, 0 | 6 | 14 | 16 | 17 | 27 | 28 | 29) {
                    sync_wait = sync_wait.saturating_add(1);
                    candidate_tids.push((0, t.tid));
                } else if matches!(t.wait_reason, 4 | 11) {
                    delay_wait = delay_wait.saturating_add(1);
                    candidate_tids.push((2, t.tid));
                } else if matches!(t.wait_reason, 5 | 12) {
                    suspended = suspended.saturating_add(1);
                    candidate_tids.push((3, t.tid));
                } else if matches!(t.wait_reason, 1 | 2 | 8 | 9 | 15 | 18 | 19) {
                    io_wait = io_wait.saturating_add(1);
                    candidate_tids.push((1, t.tid));
                } else {
                    candidate_tids.push((1, t.tid));
                }
            }
            _ => {}
        }
        threads.push(ThreadSnapshot {
            tid: t.tid,
            priority: t.priority,
            base_priority: t.base_priority,
            context_switches: t.context_switches,
            state: Cow::Borrowed(thread_state_name(t.thread_state)),
            wait_reason: Cow::Borrowed(wait_reason_name(t.wait_reason)),
            cpu_time_ms: t.kernel_time_100ns.saturating_add(t.user_time_100ns) / 10_000,
        });
    }

    threads.sort_by(|a, b| {
        b.cpu_time_ms
            .cmp(&a.cpu_time_ms)
            .then_with(|| b.context_switches.cmp(&a.context_switches))
            .then_with(|| a.tid.cmp(&b.tid))
    });
    threads.truncate(96);

    candidate_tids.sort_by_key(|&(prio, tid)| (prio, tid));
    candidate_tids.truncate(24);

    let mut wait_chains = Vec::new();
    if let Ok(session) = OwnedWctSession::open() {
        for (_, tid) in candidate_tids {
            let res = if include_com {
                query_thread_wait_chain(&session, tid)
            } else {
                query_thread_wait_chain_fast(&session, tid)
            };
            if let Ok(raw) = res {
                wait_chains.push(WaitChainReport {
                    thread_id: raw.thread_id,
                    is_deadlock_cycle: raw.is_deadlock_cycle,
                    nodes: raw
                        .nodes
                        .into_iter()
                        .map(|n| WaitChainNode {
                            object_type: n.object_type.to_string(),
                            object_status: n.object_status.to_string(),
                            process_id: n.process_id,
                            thread_id: n.thread_id,
                            wait_time: n.wait_time,
                            context_switches: n.context_switches,
                            lock_name: n.lock_name,
                        })
                        .collect(),
                });
            }
        }
    }

    wait_chains.sort_by(|a, b| {
        let a_blk = a
            .nodes
            .first()
            .map(|n| n.object_status == "Blocked")
            .unwrap_or(false);
        let b_blk = b
            .nodes
            .first()
            .map(|n| n.object_status == "Blocked")
            .unwrap_or(false);
        b.is_deadlock_cycle
            .cmp(&a.is_deadlock_cycle)
            .then_with(|| b.nodes.len().cmp(&a.nodes.len()))
            .then_with(|| b_blk.cmp(&a_blk))
            .then_with(|| a.thread_id.cmp(&b.thread_id))
    });

    let deadlock_count = wait_chains.iter().filter(|c| c.is_deadlock_cycle).count();
    let blocked_count = wait_chains
        .iter()
        .filter(|c| {
            c.nodes.len() > 1
                || c.nodes
                    .first()
                    .map(|n| n.object_status == "Blocked")
                    .unwrap_or(false)
        })
        .count();

    let live_ct = expected_ct
        .filter(|&c| c > 0)
        .or_else(|| query_process_creation_time(pid).ok().filter(|&c| c > 0));
    let (affinity_mask, system_affinity_mask) =
        match live_ct.and_then(|ct| query_verified_affinity_masks(pid, ct).ok()) {
            Some((pm, sm)) => (Some(pm as u64), Some(sm as u64)),
            None => (None, None),
        };

    Ok(ProcessWaitDetail {
        pid,
        process_name: process_name.to_string(),
        state_summary: summarize_raw_thread_states(
            raw_threads.len() as u32,
            running,
            ready,
            sync_wait,
            delay_wait,
            io_wait,
            suspended,
        ),
        threads,
        wait_chains,
        deadlock_count,
        blocked_count,
        affinity_mask,
        system_affinity_mask,
        affinity_mask_hex: affinity_mask.map(|m| format!("0x{m:X}")),
        system_affinity_mask_hex: system_affinity_mask.map(|m| format!("0x{m:X}")),
    })
}

/// Enumerates all Windows Startup Apps in serializable DTO form.
pub fn snapshot_startup_apps() -> Vec<StartupAppEntry> {
    enumerate_startup_apps()
        .into_iter()
        .map(|s| StartupAppEntry {
            name: s.name,
            command: s.command,
            scope: s.scope.as_str().to_string(),
            location: s.scope.display_location().to_string(),
            enabled: s.enabled,
            impact_hint: s.impact_hint.to_string(),
        })
        .collect()
}

/// Enables or disables a Windows Startup entry via `StartupApproved`.
pub fn toggle_startup_app(scope: &str, name: &str, enabled: bool) -> Result<(), SysError> {
    let parsed = StartupScope::parse(scope).ok_or(SysError::Win32 {
        api: "toggle_startup_app(invalid_scope)",
        code: 87,
    })?;
    set_startup_item_enabled(parsed, name, enabled)
}

/// Enumerates all Win32 Windows Services in serializable DTO form.
pub fn snapshot_windows_services() -> Result<Vec<WindowsServiceEntry>, SysError> {
    let raw = enumerate_windows_services()?;
    Ok(raw
        .into_iter()
        .map(|s| {
            let protected = is_protected_windows_service(&s.service_name);
            WindowsServiceEntry {
                service_name: s.service_name,
                display_name: s.display_name,
                state: s.state.as_str().to_string(),
                pid: s.pid,
                can_stop: s.can_stop,
                protected,
            }
        })
        .collect())
}

/// Executes a safe Start / Stop / Restart action against a Windows Service.
pub fn control_service(service_name: &str, action: &str) -> Result<String, SysError> {
    let parsed = ServiceControlAction::parse(action).ok_or(SysError::Win32 {
        api: "control_service(invalid_action)",
        code: 87,
    })?;
    let next_state = control_windows_service(service_name, parsed)?;
    Ok(next_state.as_str().to_string())
}
