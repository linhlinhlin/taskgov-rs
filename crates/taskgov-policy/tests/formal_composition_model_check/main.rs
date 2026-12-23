//! Layer 4b Formal Methods: Bounded-Depth Multi-Subsystem Composition BFS directly over `GovernorEngine`.
//!
//! Drives the REAL production `GovernorEngine::evaluate` and `build_shutdown_restore_decisions`
//! across three composed subsystem profiles (depth-bounded to 8 ticks):
//!   1. `StaticThrottle + ProBalance + MemoryGuard`
//!   2. `ProBalance + WinLAVD + ExternalRealtime + MemoryGuard`
//!   3. `StaticEcoDefaultOnly` (`EcoQosTarget::Default` on HighQoS `(1,0)` — closes `B01`)
//!
//! Models ALL FIVE OS resources independently (`priority`, `cores`, `power_throttling`,
//! `memory_priority`, `io_priority`) and applies `RestoreProcess` STRICTLY per `restore_mask`
//! (never blindly resetting the virtual OS!), proving invariants `C1`–`C6` within the modeled
//! state space and depth bound with ZERO counterexamples.

#![forbid(unsafe_code)]

mod model;

use std::collections::{HashSet, VecDeque};

use model::{
    assert_restore_carries_original_snapshot, build_engine, build_snapshot, state_key,
    uniform_topology, BfsNode, CompEvent, CompProfile, FaultMode, StateKey, VirtualOsState,
    TARGET_ID,
};
use taskgov_policy::{EcoQosTarget, GovernorAction, ResourceOwnership, RuleSource};

#[test]
fn exhaustive_composition_bfs_proves_cross_subsystem_engine_invariants() {
    let topo = uniform_topology();
    let faults = [
        FaultMode::Success,
        FaultMode::AccessDenied,
        FaultMode::PartialRollbackFailed,
        FaultMode::TransientFailure,
    ];

    let mut total_states = 0usize;
    let mut total_transitions = 0usize;
    let mut partial_rollback_paths = 0usize;
    let mut composed_static_probalance_paths = 0usize;
    let mut lavd_protected_checks = 0usize;
    let mut realtime_release_checks = 0usize;
    let mut eco_default_restore_checks = 0usize;

    let profiles = [
        CompProfile::StaticThrottleAndProBalance,
        CompProfile::ProBalanceWinLavdAndRealtime,
        CompProfile::StaticEcoDefaultOnly,
    ];

    for profile in profiles {
        let events: &[CompEvent] = match profile {
            CompProfile::StaticThrottleAndProBalance => &[
                CompEvent::HighCpuCalm,
                CompEvent::HighCpuSpike,
                CompEvent::LowCpuHighRam,
                CompEvent::ForegroundWindow,
                CompEvent::WctBlocker,
                CompEvent::ToggleDryRun,
                CompEvent::ShutdownRestore,
            ],
            CompProfile::ProBalanceWinLavdAndRealtime => &[
                CompEvent::HighCpuCalm,
                CompEvent::HighCpuSpike,
                CompEvent::LowCpuHighRam,
                CompEvent::LavdLatencyCritical,
                CompEvent::ExternalRealtime,
                CompEvent::ForegroundWindow,
                CompEvent::WctBlocker,
                CompEvent::ToggleDryRun,
                CompEvent::ShutdownRestore,
            ],
            CompProfile::StaticEcoDefaultOnly => &[
                CompEvent::HighCpuCalm,
                CompEvent::ToggleDryRun,
                CompEvent::ShutdownRestore,
            ],
        };

        let mut visited: HashSet<StateKey> = HashSet::new();
        let mut queue: VecDeque<BfsNode> = VecDeque::new();

        for init_dry in [true, false] {
            let root = BfsNode {
                engine: build_engine(init_dry, profile),
                os: VirtualOsState::ORIGINAL,
                now_ms: 10_000,
                backoff_until_ms: 0,
                backoff_urgency: 0,
                lease_until_ms: 0,
                depth: 0,
            };
            visited.insert(state_key(&root));
            queue.push_back(root);
        }

        while let Some(node) = queue.pop_front() {
            let mut shut_probe = node.engine.clone();
            let shut_decisions = shut_probe.build_shutdown_restore_decisions(node.now_ms + 500);
            let real_shut_restores: Vec<_> = shut_decisions
                .iter()
                .filter(|d| !d.dry_run && matches!(d.action, GovernorAction::RestoreProcess { .. }))
                .collect();

            if node.os.is_taskgov_dirty() {
                assert!(
                    node.engine.has_any_enforced_os_state(),
                    "C3 ({profile:?}): dirty OS untracked: {:?}",
                    node.os
                );
                assert_eq!(
                    real_shut_restores.len(),
                    1,
                    "C3 ({profile:?}): expected 1 shutdown restore"
                );
                assert_restore_carries_original_snapshot(
                    &real_shut_restores[0].action,
                    node.os,
                    "shutdown",
                );
                let mut test_os = node.os;
                test_os.apply_restore(&real_shut_restores[0].action, "shutdown-verify");
                assert!(
                    !test_os.is_taskgov_dirty(),
                    "C3/B01 ({profile:?}): left dirty OS {test_os:?}"
                );
                if profile == CompProfile::StaticEcoDefaultOnly {
                    if let GovernorAction::RestoreProcess { restore_mask, .. } =
                        real_shut_restores[0].action
                    {
                        assert!(
                            restore_mask.power_throttling
                                && !restore_mask.memory_priority
                                && !restore_mask.io_priority
                        );
                        eco_default_restore_checks += 1;
                    }
                }
            } else {
                assert!(
                    real_shut_restores.is_empty(),
                    "C4 ({profile:?}): spurious shutdown restore"
                );
            }

            if node.depth >= 8 {
                continue;
            }

            for &event in events {
                match event {
                    CompEvent::ToggleDryRun => {
                        let mut next = node.clone();
                        next.engine.set_dry_run(!node.engine.config().dry_run);
                        next.depth += 1;
                        total_transitions += 1;
                        if visited.insert(state_key(&next)) {
                            queue.push_back(next);
                        }
                        continue;
                    }
                    CompEvent::ShutdownRestore => {
                        for fault in [FaultMode::Success, FaultMode::TransientFailure] {
                            let mut next = node.clone();
                            next.now_ms += 1_000;
                            next.depth += 1;
                            let shut = next.engine.build_shutdown_restore_decisions(next.now_ms);
                            for d in &shut {
                                if !d.dry_run
                                    && matches!(d.action, GovernorAction::RestoreProcess { .. })
                                {
                                    assert_restore_carries_original_snapshot(
                                        &d.action,
                                        next.os,
                                        "shutdown-step",
                                    );
                                    if matches!(fault, FaultMode::Success) {
                                        next.os.apply_restore(&d.action, "shutdown-step");
                                        next.engine.confirm_restore_completed(TARGET_ID);
                                        next.backoff_until_ms = 0;
                                        next.backoff_urgency = 0;
                                    }
                                }
                            }
                            total_transitions += 1;
                            if visited.insert(state_key(&next)) {
                                queue.push_back(next);
                            }
                        }
                        continue;
                    }
                    _ => {}
                }

                let next_now = node.now_ms + 1_000;
                let mut pre_os = node.os;
                if matches!(event, CompEvent::ExternalRealtime) {
                    pre_os.prio = 2;
                }
                let snap = build_snapshot(next_now, event, pre_os.prio == 2);
                let mut eval_engine = node.engine.clone();
                let was_pending = eval_engine.has_pending_restore(TARGET_ID);
                let decisions = eval_engine.evaluate(&snap, &topo);

                let real_restore_count = decisions
                    .iter()
                    .filter(|d| {
                        !d.dry_run && matches!(d.action, GovernorAction::RestoreProcess { .. })
                    })
                    .count();
                if real_restore_count > 0 {
                    assert_eq!(
                        decisions.len(),
                        1,
                        "C1: RestoreProcess shared tick: {decisions:?}"
                    );
                    assert!(pre_os.is_taskgov_dirty(), "C4: clean restore");
                    assert_restore_carries_original_snapshot(
                        &decisions[0].action,
                        pre_os,
                        "live-tick",
                    );
                    if pre_os.prio == 2 {
                        realtime_release_checks += 1;
                    }
                }
                if was_pending {
                    assert!(
                        decisions
                            .iter()
                            .all(|d| matches!(d.action, GovernorAction::RestoreProcess { .. })),
                        "C5: PendingRestore allowed non-restore"
                    );
                }
                if profile == CompProfile::ProBalanceWinLavdAndRealtime
                    && matches!(event, CompEvent::LavdLatencyCritical)
                {
                    lavd_protected_checks += 1;
                    assert!(
                        decisions
                            .iter()
                            .all(|d| !matches!(d.action, GovernorAction::RestrainProcess { .. })),
                        "WinLAVD violated"
                    );
                }
                if pre_os.prio == 2 {
                    assert!(
                        decisions
                            .iter()
                            .all(|d| !matches!(d.action, GovernorAction::RestrainProcess { .. })),
                        "B02: Realtime restrained"
                    );
                }

                let event_urgency = if pre_os.prio == 2
                    || matches!(event, CompEvent::ForegroundWindow | CompEvent::WctBlocker)
                {
                    4
                } else if profile == CompProfile::ProBalanceWinLavdAndRealtime
                    && matches!(event, CompEvent::LavdLatencyCritical)
                {
                    1
                } else {
                    0
                };

                let has_real_actions = decisions.iter().any(|d| !d.dry_run);
                let fault_set: &[FaultMode] = if has_real_actions {
                    &faults
                } else {
                    &[FaultMode::Success]
                };

                for &fault in fault_set {
                    let mut next_eng = eval_engine.clone();
                    let mut next_os = pre_os;
                    let mut next_backoff = node.backoff_until_ms;
                    let mut next_bu = node.backoff_urgency;
                    if next_now >= next_backoff || event_urgency > next_bu {
                        next_backoff = 0;
                        next_bu = 0;
                    }
                    let next_lease = if matches!(event, CompEvent::WctBlocker) {
                        next_now + 1_000
                    } else {
                        node.lease_until_ms
                    };
                    let mut halted_same_tick = false;

                    for d in &decisions {
                        if d.dry_run {
                            continue;
                        }
                        let is_restore = matches!(d.action, GovernorAction::RestoreProcess { .. });
                        if !is_restore
                            && (halted_same_tick || next_eng.has_pending_restore(TARGET_ID))
                        {
                            if matches!(d.action, GovernorAction::RestrainProcess { .. }) {
                                next_eng.rollback_failed_restraint(TARGET_ID);
                            }
                            continue;
                        }

                        match &d.action {
                            GovernorAction::RestrainProcess {
                                level,
                                core_tier,
                                eco_qos,
                                memory_priority,
                                io_priority,
                                ..
                            } => {
                                let pre_snap = next_os.snapshot_current();
                                let applied_mask = ResourceOwnership {
                                    priority: true,
                                    cores: core_tier.is_some(),
                                    power_throttling: eco_qos.is_some(),
                                    memory_priority: memory_priority.is_some(),
                                    io_priority: io_priority.is_some(),
                                };
                                match fault {
                                    FaultMode::Success => {
                                        next_os.prio = 1;
                                        next_os.cores |= applied_mask.cores;
                                        if applied_mask.power_throttling {
                                            next_os.power_throttling = 1;
                                        }
                                        next_os.memory_priority |= applied_mask.memory_priority;
                                        next_os.io_priority |= applied_mask.io_priority;
                                        next_eng.confirm_restraint_enforced(
                                            TARGET_ID,
                                            *level,
                                            pre_snap,
                                            applied_mask,
                                        );
                                        if next_eng.static_enforced_count() > 0 {
                                            composed_static_probalance_paths += 1;
                                        }
                                    }
                                    FaultMode::PartialRollbackFailed => {
                                        next_os.prio = 1;
                                        next_eng.record_partial_rollback_pending_restore(
                                            TARGET_ID,
                                            pre_snap,
                                            ResourceOwnership {
                                                priority: true,
                                                ..ResourceOwnership::default()
                                            },
                                        );
                                        partial_rollback_paths += 1;
                                        halted_same_tick = true;
                                    }
                                    FaultMode::AccessDenied => {
                                        next_eng.rollback_failed_restraint(TARGET_ID);
                                        next_eng.record_access_denied(TARGET_ID, next_now);
                                        next_backoff = next_now + 2_000;
                                        next_bu = event_urgency;
                                        halted_same_tick = true;
                                    }
                                    FaultMode::TransientFailure => {
                                        next_eng.rollback_failed_restraint(TARGET_ID);
                                        halted_same_tick = true;
                                    }
                                }
                            }
                            GovernorAction::ApplyStaticRule {
                                priority,
                                core_tier,
                                eco_qos,
                                ..
                            } => {
                                let pre_snap = next_os.snapshot_current();
                                let applied_mask = ResourceOwnership {
                                    priority: priority.is_some(),
                                    cores: core_tier.is_some(),
                                    power_throttling: eco_qos.is_some(),
                                    memory_priority: false,
                                    io_priority: false,
                                };
                                let is_throttling = priority.is_some()
                                    || core_tier.is_some()
                                    || matches!(eco_qos, Some(EcoQosTarget::Enabled));
                                match fault {
                                    FaultMode::Success => {
                                        if applied_mask.priority {
                                            next_os.prio = 1;
                                        }
                                        next_os.cores |= applied_mask.cores;
                                        match eco_qos {
                                            Some(EcoQosTarget::Enabled) => {
                                                next_os.power_throttling = 1;
                                            }
                                            Some(EcoQosTarget::Default) => {
                                                next_os.power_throttling = 2;
                                            }
                                            Some(EcoQosTarget::Disabled) => {
                                                next_os.power_throttling = 0;
                                            }
                                            None => {}
                                        }
                                        let rule_name = match &d.source {
                                            RuleSource::StaticRule(n) => n.clone(),
                                            _ => "comp-static".into(),
                                        };
                                        next_eng.confirm_static_rule_enforced(
                                            TARGET_ID,
                                            rule_name,
                                            pre_snap,
                                            applied_mask,
                                            is_throttling,
                                        );
                                        if next_eng.enforced_restraint_count() > 0 {
                                            composed_static_probalance_paths += 1;
                                        }
                                    }
                                    FaultMode::PartialRollbackFailed => {
                                        if applied_mask.priority {
                                            next_os.prio = 1;
                                        } else if applied_mask.power_throttling {
                                            next_os.power_throttling = 2;
                                        }
                                        next_eng.record_partial_rollback_pending_restore(
                                            TARGET_ID,
                                            pre_snap,
                                            ResourceOwnership {
                                                priority: applied_mask.priority,
                                                power_throttling: !applied_mask.priority
                                                    && applied_mask.power_throttling,
                                                ..ResourceOwnership::default()
                                            },
                                        );
                                        partial_rollback_paths += 1;
                                        halted_same_tick = true;
                                    }
                                    FaultMode::AccessDenied => {
                                        next_eng.record_access_denied(TARGET_ID, next_now);
                                        next_backoff = next_now + 2_000;
                                        next_bu = event_urgency;
                                        halted_same_tick = true;
                                    }
                                    FaultMode::TransientFailure => {
                                        halted_same_tick = true;
                                    }
                                }
                            }
                            GovernorAction::RestoreProcess { .. } => match fault {
                                FaultMode::Success => {
                                    next_os.apply_restore(&d.action, "live-tick-apply");
                                    next_eng.confirm_restore_completed(TARGET_ID);
                                    next_backoff = 0;
                                    next_bu = 0;
                                }
                                FaultMode::AccessDenied => {
                                    next_eng.record_access_denied(TARGET_ID, next_now);
                                    next_backoff = next_now + 2_000;
                                    next_bu = event_urgency;
                                    halted_same_tick = true;
                                }
                                FaultMode::TransientFailure | FaultMode::PartialRollbackFailed => {
                                    halted_same_tick = true;
                                }
                            },
                            GovernorAction::TrimWorkingSet { .. } => {
                                if matches!(fault, FaultMode::Success) {
                                    next_eng.confirm_trim_enforced(TARGET_ID, next_now);
                                } else if matches!(fault, FaultMode::AccessDenied) {
                                    next_eng.record_access_denied(TARGET_ID, next_now);
                                    next_backoff = next_now + 2_000;
                                    next_bu = event_urgency;
                                    halted_same_tick = true;
                                }
                            }
                            _ => {}
                        }
                    }

                    let next_node = BfsNode {
                        engine: next_eng,
                        os: next_os,
                        now_ms: next_now,
                        backoff_until_ms: next_backoff,
                        backoff_urgency: next_bu,
                        lease_until_ms: next_lease,
                        depth: node.depth + 1,
                    };
                    total_transitions += 1;
                    if visited.insert(state_key(&next_node)) {
                        queue.push_back(next_node);
                    }
                }
            }
        }

        total_states += visited.len();
    }

    assert!(
        total_states >= 100,
        "Expected >= 100 distinct states, got {total_states}"
    );
    assert!(partial_rollback_paths > 0 && composed_static_probalance_paths > 0);
    assert!(
        lavd_protected_checks > 0 && realtime_release_checks > 0 && eco_default_restore_checks > 0
    );
    eprintln!(
        "[COMPOSITION BFS PASS] Explored {} states and {} transitions (depth<=8) across C1-C6 (partial_rollback={}, composed={}, lavd={}, rt_release={}, eco_default={})",
        total_states,
        total_transitions,
        partial_rollback_paths,
        composed_static_probalance_paths,
        lavd_protected_checks,
        realtime_release_checks,
        eco_default_restore_checks
    );
}
