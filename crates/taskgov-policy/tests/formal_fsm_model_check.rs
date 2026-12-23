//! Layer 4 Formal Methods: Exhaustive BFS Finite-State Model Checker for TaskGov-RS Policy FSM.
//!
//! Explores EVERY reachable state of the faithful product automaton:
//!   `(ProcessGovState [incl. enforced_level + PendingRestore] x dry_run x os_level
//!     x has_saved_snapshot x lease_rem x retry_backoff x backoff_while_protected)`
//! under all nondeterministic environment & actuator-fault events (including failed OS restores,
//! escalation AccessDenied, uPIP-Lease grant/expiry/deadlock-revoke, Dry-Run <-> Enforce toggles,
//! and freshly protected FG/WCT transitions during unprotected PendingRestore backoff) and proves
//! 7 explicitly asserted invariants (`I1`–`I7`) with ZERO counterexamples.

#![forbid(unsafe_code)]

use std::collections::{HashSet, VecDeque};

use taskgov_policy::{
    step_probalance_fsm, FsmCommand, FsmTickInput, PriorityTarget, ProcessGovState,
    ProtectionReason, ResourceOwnership, RestraintLevel, SavedProcessSnapshot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AbstractFsm {
    Unrestrained {
        high_streak: u8,
    },
    Restrained {
        level: RestraintLevel,
        enforced_level: RestraintLevel,
        low_streak: u8,
    },
    PendingRestore {
        enforced_level: RestraintLevel,
    },
    AccessDeniedBackoff {
        remaining_ticks: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ModelState {
    fsm: AbstractFsm,
    dry_run: bool,
    os_level: RestraintLevel,
    /// Explicitly tracked snapshot presence (NEVER fabricated from `enforced_level`).
    has_saved_snapshot: bool,
    /// Remaining bounded uPIP-Lease ticks (`0..=2`).
    lease_rem: u8,
    /// Separate retry backoff ticks for already-enforced processes (`B3`).
    retry_backoff: u8,
    /// Whether the process was already protected when `retry_backoff` was set (`B3`).
    backoff_while_protected: bool,
}

#[derive(Debug, Clone, Copy)]
enum EnvAction {
    HighCpuCalmJitter,
    HighCpuCorePool,
    HighCpuJitterSpike,
    LowCpu,
    ForegroundPromoted,
    WctAcyclicBlocker,
    WctDeadlockRevoke,
    ToggleDryRun,
    ShutdownRestore,
}

#[derive(Debug, Clone, Copy)]
enum ActuatorOutcome {
    Success,
    AccessDenied,
    TransientFailure,
}

const SUSTAIN_TICKS: u32 = 2;
const RELEASE_TICKS: u32 = 2;
const BACKOFF_TICKS: u8 = 2;
const LEASE_TICKS: u8 = 2;

fn dummy_snapshot() -> SavedProcessSnapshot {
    SavedProcessSnapshot {
        priority: PriorityTarget::Normal,
        default_cpu_sets: Vec::new(),
        affinity_mask: None,
        power_throttling: Some((0, 0)),
        memory_priority: Some(5),
        io_priority: Some(2),
    }
}

fn ownership_for(level: RestraintLevel) -> ResourceOwnership {
    if level == RestraintLevel::L0Unrestricted {
        ResourceOwnership::default()
    } else {
        ResourceOwnership {
            priority: true,
            cores: level.uses_core_pool(),
            power_throttling: level.uses_eco_qos(),
            memory_priority: level.uses_eco_qos(),
            io_priority: level.uses_eco_qos(),
        }
    }
}

fn to_concrete(st: &ModelState, now_ms: u64) -> ProcessGovState {
    let snap = st.has_saved_snapshot.then(dummy_snapshot);
    match st.fsm {
        AbstractFsm::Unrestrained { high_streak } => ProcessGovState::Unrestrained {
            high_cpu_streak: high_streak as u32,
        },
        AbstractFsm::Restrained {
            level,
            enforced_level,
            low_streak,
        } => {
            let enforced = enforced_level != RestraintLevel::L0Unrestricted;
            ProcessGovState::Restrained {
                level,
                enforced_level,
                enforced_on_os: enforced,
                mutated: ownership_for(enforced_level),
                low_cpu_streak: low_streak as u32,
                saved: snap,
            }
        }
        AbstractFsm::PendingRestore { enforced_level } => ProcessGovState::PendingRestore {
            enforced_level,
            mutated: ownership_for(enforced_level),
            preserve_external_realtime: false,
            saved: snap,
        },
        AbstractFsm::AccessDeniedBackoff { remaining_ticks } => {
            ProcessGovState::AccessDeniedBackoff {
                until_ms: now_ms + (remaining_ticks as u64) * 1000,
                attempts: 1,
            }
        }
    }
}

fn from_concrete(c: &ProcessGovState, now_ms: u64) -> (AbstractFsm, bool) {
    match c {
        ProcessGovState::Unrestrained { high_cpu_streak } => (
            AbstractFsm::Unrestrained {
                high_streak: (*high_cpu_streak).min(3) as u8,
            },
            false,
        ),
        ProcessGovState::Restrained {
            level,
            enforced_level,
            low_cpu_streak,
            saved,
            ..
        } => (
            AbstractFsm::Restrained {
                level: *level,
                enforced_level: *enforced_level,
                low_streak: (*low_cpu_streak).min(3) as u8,
            },
            saved.is_some(),
        ),
        ProcessGovState::PendingRestore {
            enforced_level,
            saved,
            ..
        } => (
            AbstractFsm::PendingRestore {
                enforced_level: *enforced_level,
            },
            saved.is_some(),
        ),
        ProcessGovState::AccessDeniedBackoff { until_ms, .. } => {
            let rem = until_ms.saturating_sub(now_ms) / 1000;
            (
                AbstractFsm::AccessDeniedBackoff {
                    remaining_ticks: rem.min(BACKOFF_TICKS as u64) as u8,
                },
                false,
            )
        }
    }
}

#[test]
fn exhaustive_bfs_proves_seven_formal_governor_invariants() {
    let mut visited: HashSet<ModelState> = HashSet::new();
    let mut queue: VecDeque<ModelState> = VecDeque::new();

    for init_dry in [true, false] {
        let init = ModelState {
            fsm: AbstractFsm::Unrestrained { high_streak: 0 },
            dry_run: init_dry,
            os_level: RestraintLevel::L0Unrestricted,
            has_saved_snapshot: false,
            lease_rem: 0,
            retry_backoff: 0,
            backoff_while_protected: false,
        };
        visited.insert(init);
        queue.push_back(init);
    }

    let actions = [
        EnvAction::HighCpuCalmJitter,
        EnvAction::HighCpuCorePool,
        EnvAction::HighCpuJitterSpike,
        EnvAction::LowCpu,
        EnvAction::ForegroundPromoted,
        EnvAction::WctAcyclicBlocker,
        EnvAction::WctDeadlockRevoke,
        EnvAction::ToggleDryRun,
        EnvAction::ShutdownRestore,
    ];
    let outcomes = [
        ActuatorOutcome::Success,
        ActuatorOutcome::AccessDenied,
        ActuatorOutcome::TransientFailure,
    ];

    let mut transitions_checked: usize = 0;
    let mut preview_os_restores: usize = 0;
    let mut level_mismatches: usize = 0;
    let mut fresh_protection_breaks: usize = 0;

    while let Some(st) = queue.pop_front() {
        let concrete_check = to_concrete(&st, 10_000);

        // INVARIANT I2: Strict lattice equality between confirmed FSM enforced_level and OS level.
        if concrete_check.enforced_level() != st.os_level {
            level_mismatches += 1;
        }
        assert_eq!(
            concrete_check.enforced_level(),
            st.os_level,
            "I2 VIOLATION (FSM enforced_level != OS level): {st:?}"
        );

        // INVARIANT I5: Every state with os_level > L0 MUST genuinely retain its saved snapshot.
        if st.os_level != RestraintLevel::L0Unrestricted {
            assert!(
                st.has_saved_snapshot && concrete_check.is_enforced_on_os(),
                "I5 VIOLATION (OS restrained without genuine saved snapshot): {st:?}"
            );
        }

        for action in actions {
            let now_ms = 10_000u64;
            let next_now_ms = 11_000u64;

            match action {
                EnvAction::ToggleDryRun => {
                    let next = ModelState {
                        dry_run: !st.dry_run,
                        ..st
                    };
                    transitions_checked += 1;
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                    continue;
                }
                EnvAction::ShutdownRestore => {
                    // INVARIANT I7: Shutdown restores cleanly to L0 on success, and retains
                    // enforced state + saved snapshot intact on failure!
                    if st.os_level == RestraintLevel::L0Unrestricted {
                        let next = ModelState {
                            fsm: AbstractFsm::Unrestrained { high_streak: 0 },
                            has_saved_snapshot: false,
                            retry_backoff: 0,
                            backoff_while_protected: false,
                            ..st
                        };
                        transitions_checked += 1;
                        if visited.insert(next) {
                            queue.push_back(next);
                        }
                    } else {
                        for outcome in [ActuatorOutcome::Success, ActuatorOutcome::TransientFailure]
                        {
                            let next = match outcome {
                                ActuatorOutcome::Success => ModelState {
                                    fsm: AbstractFsm::Unrestrained { high_streak: 0 },
                                    os_level: RestraintLevel::L0Unrestricted,
                                    has_saved_snapshot: false,
                                    retry_backoff: 0,
                                    backoff_while_protected: false,
                                    ..st
                                },
                                _ => {
                                    assert!(
                                        st.has_saved_snapshot,
                                        "I7 VIOLATION: shutdown failure lost saved snapshot"
                                    );
                                    st
                                }
                            };
                            transitions_checked += 1;
                            if visited.insert(next) {
                                queue.push_back(next);
                            }
                        }
                    }
                    continue;
                }
                _ => {}
            }

            let mut next_lease = st.lease_rem.saturating_sub(1);
            let next_retry = st.retry_backoff.saturating_sub(1);

            if matches!(action, EnvAction::WctAcyclicBlocker) {
                next_lease = LEASE_TICKS;
            } else if matches!(action, EnvAction::WctDeadlockRevoke) {
                next_lease = 0;
            }

            let protection = match action {
                EnvAction::ForegroundPromoted => Some(ProtectionReason::ForegroundWindow),
                EnvAction::WctAcyclicBlocker => Some(ProtectionReason::WctBlocker),
                _ if next_lease > 0 => Some(ProtectionReason::WctBlocker),
                _ => None,
            };

            // Mirror `engine.rs` (`B3`): suppress retry hammering ONLY if unprotected OR
            // already denied while protected. NEVER suppress a newly protected FG/WCT process
            // (whether Restrained OR PendingRestore)!
            let (effective_retry, effective_bwp) = if st.retry_backoff > 0 {
                if protection.is_some() && !st.backoff_while_protected {
                    fresh_protection_breaks += 1;
                    (0, false)
                } else {
                    let next = ModelState {
                        lease_rem: next_lease,
                        retry_backoff: next_retry,
                        backoff_while_protected: if next_retry == 0 {
                            false
                        } else {
                            st.backoff_while_protected
                        },
                        ..st
                    };
                    transitions_checked += 1;
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                    continue;
                }
            } else {
                (0, false)
            };

            let (exceeds_cpu, system_busy, below_release, target_level) = match action {
                EnvAction::HighCpuCalmJitter | EnvAction::WctDeadlockRevoke => {
                    (true, true, false, RestraintLevel::L1PriorityOnly)
                }
                EnvAction::HighCpuCorePool => {
                    (true, true, false, RestraintLevel::L2CorePoolIsolated)
                }
                EnvAction::HighCpuJitterSpike => {
                    (true, true, false, RestraintLevel::L3FullEcoIsolated)
                }
                EnvAction::LowCpu => (false, false, true, RestraintLevel::L1PriorityOnly),
                EnvAction::ForegroundPromoted | EnvAction::WctAcyclicBlocker => {
                    (true, true, false, RestraintLevel::L1PriorityOnly)
                }
                EnvAction::ToggleDryRun | EnvAction::ShutdownRestore => unreachable!(),
            };

            let mut concrete = to_concrete(&st, now_ms);
            let cmd = step_probalance_fsm(
                &mut concrete,
                FsmTickInput {
                    now_ms: next_now_ms,
                    dry_run: st.dry_run,
                    protection,
                    exceeds_proc_cpu: exceeds_cpu,
                    system_busy,
                    below_release_cpu: below_release,
                    target_level,
                    assign_cores: target_level.uses_core_pool(),
                    enable_eco: target_level.uses_eco_qos(),
                    sustain_ticks: SUSTAIN_TICKS,
                    release_ticks: RELEASE_TICKS,
                },
            );

            match cmd {
                FsmCommand::None => {
                    // INVARIANT I4: Protected enforced or pending-restore process MUST NEVER emit None.
                    if protection.is_some() {
                        assert!(
                            !concrete.is_enforced_on_os(),
                            "I4 VIOLATION: protected enforced/pending process emitted FsmCommand::None"
                        );
                    }
                    let (next_fsm, has_snap) = from_concrete(&concrete, next_now_ms);
                    let next = ModelState {
                        fsm: next_fsm,
                        dry_run: st.dry_run,
                        os_level: st.os_level,
                        has_saved_snapshot: has_snap,
                        lease_rem: next_lease,
                        retry_backoff: effective_retry,
                        backoff_while_protected: effective_bwp,
                    };
                    transitions_checked += 1;
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                }
                FsmCommand::Restrain { level, .. } => {
                    if st.dry_run {
                        // INVARIANT I1: Under dry_run, concrete FSM enforced_level NEVER changes!
                        assert_eq!(
                            concrete.enforced_level(),
                            st.os_level,
                            "I1 VIOLATION: Dry-Run mutated concrete enforced_level"
                        );
                        let (next_fsm, has_snap) = from_concrete(&concrete, next_now_ms);
                        let next = ModelState {
                            fsm: next_fsm,
                            dry_run: true,
                            os_level: st.os_level,
                            has_saved_snapshot: has_snap,
                            lease_rem: next_lease,
                            retry_backoff: effective_retry,
                            backoff_while_protected: effective_bwp,
                        };
                        transitions_checked += 1;
                        if visited.insert(next) {
                            queue.push_back(next);
                        }
                    } else {
                        for outcome in outcomes {
                            let mut c_out = concrete.clone();
                            let mut next_os = st.os_level;
                            let mut rb = effective_retry;
                            let mut bwp = effective_bwp;
                            match outcome {
                                ActuatorOutcome::Success => {
                                    if let ProcessGovState::Restrained {
                                        level: l,
                                        enforced_level,
                                        enforced_on_os,
                                        mutated,
                                        saved,
                                        ..
                                    } = &mut c_out
                                    {
                                        *l = level;
                                        *enforced_level = level;
                                        *enforced_on_os = true;
                                        *mutated = mutated.union(ownership_for(level));
                                        if saved.is_none() {
                                            *saved = Some(dummy_snapshot());
                                        }
                                    }
                                    next_os = level;
                                }
                                ActuatorOutcome::AccessDenied => {
                                    if c_out.is_enforced_on_os() {
                                        if let ProcessGovState::Restrained {
                                            level: l,
                                            enforced_level,
                                            ..
                                        } = &mut c_out
                                        {
                                            *l = *enforced_level;
                                        }
                                        rb = BACKOFF_TICKS;
                                        bwp = protection.is_some();
                                    } else {
                                        c_out = ProcessGovState::AccessDeniedBackoff {
                                            until_ms: next_now_ms + (BACKOFF_TICKS as u64) * 1000,
                                            attempts: 1,
                                        };
                                    }
                                }
                                ActuatorOutcome::TransientFailure => match &mut c_out {
                                    ProcessGovState::Restrained {
                                        enforced_on_os: false,
                                        ..
                                    } => {
                                        c_out =
                                            ProcessGovState::Unrestrained { high_cpu_streak: 0 };
                                    }
                                    ProcessGovState::Restrained {
                                        level: l,
                                        enforced_level,
                                        enforced_on_os: true,
                                        ..
                                    } => {
                                        *l = *enforced_level;
                                    }
                                    _ => {}
                                },
                            }
                            let (next_fsm, has_snap) = from_concrete(&c_out, next_now_ms);
                            let next = ModelState {
                                fsm: next_fsm,
                                dry_run: false,
                                os_level: next_os,
                                has_saved_snapshot: has_snap,
                                lease_rem: next_lease,
                                retry_backoff: rb,
                                backoff_while_protected: bwp,
                            };
                            transitions_checked += 1;
                            if visited.insert(next) {
                                queue.push_back(next);
                            }
                        }
                    }
                }
                FsmCommand::Restore {
                    must_restore_os, ..
                } => {
                    // INVARIANT I3: Preview-only / unrestrained process MUST NEVER trigger OS restore!
                    if st.os_level == RestraintLevel::L0Unrestricted && must_restore_os {
                        preview_os_restores += 1;
                    }
                    assert_eq!(
                        must_restore_os,
                        st.os_level != RestraintLevel::L0Unrestricted,
                        "I3 VIOLATION: must_restore_os={must_restore_os} when os_level={:?}",
                        st.os_level
                    );

                    if !must_restore_os {
                        let (next_fsm, has_snap) = from_concrete(&concrete, next_now_ms);
                        let next = ModelState {
                            fsm: next_fsm,
                            dry_run: st.dry_run,
                            os_level: RestraintLevel::L0Unrestricted,
                            has_saved_snapshot: has_snap,
                            lease_rem: next_lease,
                            retry_backoff: effective_retry,
                            backoff_while_protected: effective_bwp,
                        };
                        transitions_checked += 1;
                        if visited.insert(next) {
                            queue.push_back(next);
                        }
                    } else {
                        // INVARIANT I6: Failed OS restore MUST remain in PendingRestore retaining
                        // its saved snapshot until OS restoration succeeds!
                        for outcome in outcomes {
                            let (c_out, next_os, rb, bwp) = match outcome {
                                ActuatorOutcome::Success => (
                                    ProcessGovState::Unrestrained { high_cpu_streak: 0 },
                                    RestraintLevel::L0Unrestricted,
                                    0,
                                    false,
                                ),
                                ActuatorOutcome::AccessDenied => {
                                    assert!(
                                        concrete.is_pending_restore(),
                                        "I6 VIOLATION: denied restore not in PendingRestore"
                                    );
                                    (
                                        concrete.clone(),
                                        st.os_level,
                                        BACKOFF_TICKS,
                                        protection.is_some(),
                                    )
                                }
                                ActuatorOutcome::TransientFailure => {
                                    assert!(
                                        concrete.is_pending_restore(),
                                        "I6 VIOLATION: failed restore not in PendingRestore"
                                    );
                                    (
                                        concrete.clone(),
                                        st.os_level,
                                        effective_retry,
                                        effective_bwp,
                                    )
                                }
                            };
                            let (next_fsm, has_snap) = from_concrete(&c_out, next_now_ms);
                            let next = ModelState {
                                fsm: next_fsm,
                                dry_run: st.dry_run,
                                os_level: next_os,
                                has_saved_snapshot: has_snap,
                                lease_rem: next_lease,
                                retry_backoff: rb,
                                backoff_while_protected: bwp,
                            };
                            transitions_checked += 1;
                            if visited.insert(next) {
                                queue.push_back(next);
                            }
                        }
                    }
                }
            }
        }
    }

    assert_eq!(level_mismatches, 0, "Zero FSM/OS level mismatches allowed");
    assert_eq!(
        preview_os_restores, 0,
        "Zero preview-only OS restores allowed"
    );
    assert!(
        fresh_protection_breaks > 0,
        "BFS must verify unprotected-backoff -> fresh-protection immediate breakout (B3)"
    );
    assert!(
        visited.len() >= 100,
        "Expected rich explored state space, got {}",
        visited.len()
    );
    assert!(
        transitions_checked >= 1500,
        "Expected >=1500 transitions, got {transitions_checked}"
    );

    eprintln!(
        "[FORMAL BFS PASS] Explored {} reachable states and {} transitions across 7 explicit invariants I1-I7 (level_mismatches=0, preview_os_restores=0, fresh_protection_breaks={})",
        visited.len(),
        transitions_checked,
        fresh_protection_breaks
    );
}
