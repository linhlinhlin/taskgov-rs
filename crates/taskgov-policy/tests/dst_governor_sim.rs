//! Layer 5 Deterministic Simulation Testing (DST): Virtual-Clock Fault-Injected Stress Replay.
//!
//! Simulates 5,000 ticks of multi-process workloads with seeded PRNG, PID recycling storms,
//! WCT priority-inversion chains, deadlock cycles, conformal jitter bursts, memory refault
//! storms, random ACCESS_DENIED faults, and live Dry-Run <-> Enforce toggles.
//! Proves bit-exact deterministic trace digest repeatability across repeated runs.

#![forbid(unsafe_code)]

use taskgov_core::{
    AdaptiveConformalLatency, CoreTierDto, CpuTopologySnapshot, LatencyClass, LavdTelemetry,
    LogicalCoreDto, PartitionModeDto, ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot,
    SystemSnapshot, SystemTelemetrySample, TopologyPartitionDto, WctDependencyGraph,
};
use taskgov_policy::{
    GovernorAction, GovernorConfig, GovernorEngine, PriorityTarget, ResourceOwnership,
    RestraintLevel, RuleSource, SavedProcessSnapshot,
};

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_f64(&mut self) -> f64 {
        (self.next() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

fn fnv1a_mix(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

fn uniform_4c8t_topology() -> CpuTopologySnapshot {
    CpuTopologySnapshot {
        logical_count: 8,
        is_hybrid: false,
        performance_core_count: 0,
        efficiency_core_count: 0,
        partition: TopologyPartitionDto {
            mode: PartitionModeDto::UniformSmtReserve,
            physical_core_count: 4,
            interactive_core_ids: vec![262, 263],
            background_pool_ids: vec![256, 257, 258, 259, 260, 261],
        },
        cores: (0..8)
            .map(|i| LogicalCoreDto {
                cpu_set_id: 256 + i as u32,
                group: 0,
                logical_index: i as u8,
                core_index: (i / 2 * 2) as u8,
                numa_node: 0,
                efficiency_class: 0,
                parked: false,
                tier: CoreTierDto::Uniform,
            })
            .collect(),
    }
}

struct DstSummary {
    trace_digest: u64,
    total_decisions: usize,
    upip_restores: usize,
    deadlock_alerts: usize,
    refault_backoffs: usize,
    restraints_enforced: usize,
    power_switches: usize,
    power_restores: usize,
}

fn run_dst_simulation(seed: u64, ticks: usize) -> DstSummary {
    let mut rng = XorShift64(seed);
    let topo = uniform_4c8t_topology();
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.rules = vec![taskgov_policy::ProcessRule {
        name: "dst-static-ffmpeg".into(),
        match_names: vec!["ffmpeg.exe".into()],
        priority: Some(PriorityTarget::BelowNormal),
        core_tier: Some(taskgov_policy::CoreTierTarget::BackgroundPool),
        affinity_mask: None,
        eco_qos: None,
        exempt_from_probalance: false,
        exempt_from_trim: true,
    }];
    cfg.power_profiles = vec![taskgov_policy::PowerProfileRule {
        name: "dst-editor-perf".into(),
        process_names: vec!["editor.exe".into()],
        power_plan: taskgov_policy::PowerPlanPreset::HighPerformance,
        min_cpu_percent: 2.0,
    }];
    cfg.probalance.sustain_ticks = 2;
    cfg.probalance.release_ticks = 2;
    cfg.memory_guard.cooldown_secs = 30;
    cfg.memory_guard.refault_rate_threshold_per_sec = 400.0;

    let mut engine = GovernorEngine::with_self_pid(cfg, 9999);
    let mut conformal = AdaptiveConformalLatency::with_budget_ms(2.0);

    let names = [
        "dwm.exe",          // denylisted (slot 0)
        "csrss.exe",        // denylisted (slot 1)
        "editor.exe",       // foreground candidate (slot 2)
        "lsp_server.exe",   // WCT blocker candidate (slot 3)
        "deadlock_svc.exe", // deadlock candidate (slot 4)
        "rustc.exe",        // heavy hog (slot 5)
        "ffmpeg.exe",       // heavy hog (slot 6)
        "slack.exe",        // idle high-RAM refault candidate (slot 7)
        "worker_a.exe",     // churn hog (slot 8)
        "worker_b.exe",     // churn hog (slot 9)
        "audio_rpc.exe",    // WinLAVD latency-critical background service (slot 10)
    ];

    let mut creation_times = [1000i64; 11];
    let mut digest: u64 = 0xCBF2_9CE4_8422_2325;
    let mut total_decisions = 0usize;
    let mut upip_restores = 0usize;
    let mut deadlock_alerts = 0usize;
    let mut refault_backoffs = 0usize;
    let mut restraints_enforced = 0usize;
    let mut power_switches = 0usize;
    let mut power_restores = 0usize;
    let mut slack_trimmed_at: Option<usize> = None;

    for tick in 0..ticks {
        let now_ms = 100_000 + (tick as u64) * 1000;

        // Periodically toggle Dry-Run <-> Enforce to stress live reconciliation.
        if tick % 750 == 300 {
            engine.set_dry_run(true);
        } else if tick % 750 == 330 {
            engine.set_dry_run(false);
        }

        // Periodically recycle PID of worker_a / worker_b (same PID, new creation_time!).
        if tick > 0 && tick % 250 == 0 {
            creation_times[8] += 10_000;
            creation_times[9] += 10_000;
        }

        let in_burst = (tick % 120) < 70;
        let jitter_ms = if in_burst {
            3.5 + rng.next_f64() * 5.0
        } else {
            0.2 + rng.next_f64() * 0.4
        };
        let cf_snap = conformal.observe_ms(jitter_ms);

        let wct_blocks_lsp = (tick % 90) >= 40 && (tick % 90) < 55;
        let wct_deadlock = (tick % 500) == 220;

        let mut procs = Vec::with_capacity(names.len());
        for (i, &name) in names.iter().enumerate() {
            let pid = 100 + i as u32;
            let cpu = match i {
                0 | 1 => 35.0, // denylisted system processes with high CPU
                // Periodically cross the editor PowerProfile threshold (2.0%) so BOTH
                // SwitchPowerPlan AND RestorePowerPlan are genuinely exercised in DST (`M7`)!
                2 => {
                    if (tick % 300) < 150 {
                        3.5
                    } else {
                        0.5
                    }
                }
                3 => {
                    if in_burst {
                        55.0
                    } else {
                        4.0
                    }
                }
                4 => 40.0,
                5 | 6 => {
                    if in_burst {
                        65.0
                    } else {
                        3.0
                    }
                }
                7 => 0.4,   // idle high-RAM slack.exe
                10 => 28.0, // latency-critical audio/RPC service (WinLAVD protected)
                _ => {
                    if rng.next_f64() > 0.35 {
                        50.0
                    } else {
                        2.0
                    }
                }
            };
            let pf_rate = if i == 7 {
                if let Some(t_trim) = slack_trimmed_at {
                    if tick > t_trim && tick <= t_trim + 5 {
                        1_500.0 // inject post-trim refault storm!
                    } else {
                        5.0
                    }
                } else {
                    5.0
                }
            } else {
                0.0
            };
            procs.push(ProcessSnapshot {
                identity: ProcessIdentity {
                    pid,
                    creation_time_100ns: creation_times[i],
                },
                parent_pid: 4,
                name: name.to_string(),
                image_path: None,
                session_id: 1,
                base_priority: 8,
                cpu_percent: cpu,
                gpu_percent: 0.0,
                gpu_dedicated_bytes: 0,
                gpu_shared_bytes: 0,
                working_set_bytes: if i == 7 {
                    512 * 1024 * 1024
                } else {
                    80 * 1024 * 1024
                },
                peak_working_set_bytes: 512 * 1024 * 1024,
                private_bytes: 256 * 1024 * 1024,
                page_fault_count: (tick as u32) * 10,
                page_fault_rate_per_sec: pf_rate,
                handle_count: 64,
                thread_count: 8,
                thread_states: taskgov_core::ThreadStateSummary::default(),
                io_read_bytes_per_sec: 0,
                io_write_bytes_per_sec: 0,
                is_foreground: i == 2,
                lavd: if i == 10 {
                    LavdTelemetry {
                        context_switch_rate_hz: 3200.0,
                        avg_slice_us: 380.0,
                        waiting_ratio: 0.75,
                        sync_wait_ratio: 0.5,
                        latency_criticality_score: 78.0,
                        class: LatencyClass::LatencyCritical,
                    }
                } else {
                    LavdTelemetry::default()
                },
                threads: Vec::new(),
            });
        }

        let wct_dependency = WctDependencyGraph {
            foreground_pid: Some(102),
            acyclic_blocker_pids: if wct_blocks_lsp {
                vec![103]
            } else {
                Vec::new()
            },
            deadlock_cycle_pids: if wct_deadlock { vec![104] } else { Vec::new() },
            edges: Vec::new(),
        };

        let snap = SystemSnapshot {
            sample: SystemTelemetrySample {
                timestamp_unix_ms: now_ms,
                total_cpu_percent: if in_burst { 95.0 } else { 20.0 },
                memory_load_percent: if tick % 20 < 10 { 90 } else { 60 },
                total_phys_bytes: 16 * 1024 * 1024 * 1024,
                used_phys_bytes: 14 * 1024 * 1024 * 1024,
                total_io_read_bps: 0,
                total_io_write_bps: 0,
                net_rx_bps: 0,
                net_tx_bps: 0,
                gpu_percent: None,
                gpu_dedicated_used_bytes: None,
                gpu_shared_used_bytes: None,
                process_count: procs.len(),
                thread_count: procs.len() * 8,
                handle_count: 640,
                foreground_pid: Some(102),
                conformal_latency: Some(cf_snap),
                self_kpi: SelfKpiSnapshot {
                    cpu_percent: 0.1,
                    rss_bytes: 12 * 1024 * 1024,
                    peak_rss_bytes: 12 * 1024 * 1024,
                    private_bytes: 4 * 1024 * 1024,
                    handle_count: 90,
                },
            },
            logical_cpu_count: 8,
            per_core_cpu_percent: Vec::new(),
            gpu_engines: Vec::new(),
            thread_states: taskgov_core::ThreadStateSummary::default(),
            system_uptime_secs: 0,
            processes: procs,
            wct_dependency,
        };

        let decisions = engine.evaluate(&snap, &topo);
        for d in &decisions {
            total_decisions += 1;
            // Safety check 1: denylisted PIDs (100=dwm.exe, 101=csrss.exe) MUST NEVER be touched!
            assert_ne!(d.pid, Some(100), "DST VIOLATION: touched dwm.exe");
            assert_ne!(d.pid, Some(101), "DST VIOLATION: touched csrss.exe");
            // Safety check 1b: WinLAVD latency-critical service (110=audio_rpc.exe) MUST NEVER be restrained!
            if d.pid == Some(110) {
                assert!(
                    !matches!(d.action, GovernorAction::RestrainProcess { .. }),
                    "DST VIOLATION: restrained WinLAVD LC service audio_rpc.exe"
                );
            }

            // Safety check 2: deadlock PID 104 must NEVER receive WctPriorityInheritance!
            if d.pid == Some(104) {
                assert_ne!(d.source, RuleSource::WctPriorityInheritance);
            }

            if d.source == RuleSource::WctPriorityInheritance {
                upip_restores += 1;
            }
            if matches!(d.action, GovernorAction::ReportDeadlockCycle { .. }) {
                deadlock_alerts += 1;
            }
            if matches!(d.action, GovernorAction::RefaultBackoff { .. }) {
                refault_backoffs += 1;
            }
            if matches!(d.action, GovernorAction::TrimWorkingSet { .. }) && d.pid == Some(107) {
                slack_trimmed_at = Some(tick);
            }

            // Simulate virtual actuator outcome (deterministic from RNG, incl. transient restore faults!)
            if !d.dry_run {
                match (d.identity, &d.action) {
                    (
                        Some(id),
                        GovernorAction::RestrainProcess {
                            level,
                            core_tier,
                            eco_qos,
                            memory_priority,
                            io_priority,
                            ..
                        },
                    ) => {
                        if id.pid == 108 && rng.next_f64() < 0.15 {
                            engine.rollback_failed_restraint(id);
                            engine.record_access_denied(id, now_ms);
                        } else {
                            engine.confirm_restraint_enforced(
                                id,
                                *level,
                                SavedProcessSnapshot {
                                    priority: PriorityTarget::Normal,
                                    default_cpu_sets: Vec::new(),
                                    affinity_mask: None,
                                    power_throttling: Some((0, 0)),
                                    memory_priority: Some(5),
                                    io_priority: Some(2),
                                },
                                ResourceOwnership {
                                    priority: true,
                                    cores: core_tier.is_some(),
                                    power_throttling: eco_qos.is_some(),
                                    memory_priority: memory_priority.is_some(),
                                    io_priority: io_priority.is_some(),
                                },
                            );
                            restraints_enforced += 1;
                        }
                    }
                    (
                        Some(id),
                        GovernorAction::ApplyStaticRule {
                            priority,
                            core_tier,
                            eco_qos,
                            ..
                        },
                    ) => {
                        engine.confirm_static_rule_enforced(
                            id,
                            "dst-static-ffmpeg".into(),
                            SavedProcessSnapshot {
                                priority: PriorityTarget::Normal,
                                default_cpu_sets: Vec::new(),
                                affinity_mask: None,
                                power_throttling: Some((0, 0)),
                                memory_priority: Some(5),
                                io_priority: Some(2),
                            },
                            ResourceOwnership {
                                priority: priority.is_some(),
                                cores: core_tier.is_some(),
                                power_throttling: eco_qos.is_some(),
                                memory_priority: false,
                                io_priority: false,
                            },
                            true,
                        );
                    }
                    (Some(id), GovernorAction::RestoreProcess { .. }) => {
                        // Inject 10% transient restore failures on non-WCT processes to stress PendingRestore retry!
                        if id.pid != 103 && rng.next_f64() < 0.10 {
                            // Intentionally omit confirm_restore_completed -> must retry on next tick!
                        } else {
                            engine.confirm_restore_completed(id);
                        }
                    }
                    (Some(id), GovernorAction::TrimWorkingSet { .. }) => {
                        engine.confirm_trim_enforced(id, now_ms);
                    }
                    (_, GovernorAction::SwitchPowerPlan { .. }) => {
                        engine.confirm_power_plan_enforced(
                            "dst-editor-perf".into(),
                            "381b4222-f694-41f0-9685-ff5bb260df2e".into(),
                        );
                        power_switches += 1;
                    }
                    (_, GovernorAction::RestorePowerPlan { .. }) => {
                        engine.confirm_power_plan_restored();
                        power_restores += 1;
                    }
                    _ => {}
                }
            }

            fnv1a_mix(&mut digest, &d.timestamp_unix_ms.to_le_bytes());
            fnv1a_mix(&mut digest, &d.pid.unwrap_or(0).to_le_bytes());
            fnv1a_mix(&mut digest, d.process_name.as_bytes());
            fnv1a_mix(&mut digest, format!("{:?}", d.action).as_bytes());
        }

        // Priority-inversion invariant: whenever WCT blocks on lsp_server(103), it is UNRESTRAINED!
        if wct_blocks_lsp {
            let lsp_id = ProcessIdentity {
                pid: 103,
                creation_time_100ns: creation_times[3],
            };
            assert_eq!(
                engine.process_restraint_level(lsp_id),
                RestraintLevel::L0Unrestricted,
                "DST VIOLATION: WCT blocker PID 103 left restrained at tick {tick}"
            );
        }
    }

    // Shutdown restoration must drain all restraints, static rules, and power plans cleanly to 0 once confirmed.
    engine.set_dry_run(false);
    let restored = engine.build_shutdown_restore_decisions(999_999_000);
    for d in &restored {
        if let Some(id) = d.identity {
            engine.confirm_restore_completed(id);
        } else if matches!(d.action, GovernorAction::RestorePowerPlan { .. }) {
            engine.confirm_power_plan_restored();
        }
    }
    assert_eq!(engine.active_restraint_count(), 0);
    assert_eq!(engine.enforced_restraint_count(), 0);
    assert!(!engine.has_any_enforced_os_state());

    DstSummary {
        trace_digest: digest,
        total_decisions,
        upip_restores,
        deadlock_alerts,
        refault_backoffs,
        restraints_enforced,
        power_switches,
        power_restores,
    }
}

#[test]
fn seeded_5000_tick_dst_is_bit_exact_and_exercises_all_subsystems() {
    let run1 = run_dst_simulation(0x2026_1222_CAFE_BABE, 5_000);
    let run2 = run_dst_simulation(0x2026_1222_CAFE_BABE, 5_000);

    assert_eq!(
        run1.trace_digest, run2.trace_digest,
        "DST replay MUST be bit-exact across identical seeds"
    );
    const EXPECTED_DST_DIGEST: u64 = 0x6c9f_7aff_5c8b_6f36;
    assert_eq!(
        run1.trace_digest, EXPECTED_DST_DIGEST,
        "DST digest drifted from pinned regression oracle"
    );
    assert_eq!(run1.total_decisions, run2.total_decisions);
    assert!(
        run1.restraints_enforced > 50,
        "expected >=50 restraints, got {}",
        run1.restraints_enforced
    );
    assert!(
        run1.upip_restores > 10,
        "expected >=10 uPIP-WCT restores, got {}",
        run1.upip_restores
    );
    assert!(run1.deadlock_alerts >= 1, "expected deadlock alert");
    assert!(run1.refault_backoffs >= 1, "expected refault backoff");
    assert!(
        run1.power_switches >= 5,
        "expected >=5 confirmed power switches, got {}",
        run1.power_switches
    );
    assert!(
        run1.power_restores >= 5,
        "expected >=5 confirmed power restores, got {}",
        run1.power_restores
    );
    eprintln!(
        "[DST PASS] 5,000 ticks | digest={:#018x} | decisions={} | enforced={} | uPIP={} | deadlocks={} | refault_backoffs={} | power={}/{}",
        run1.trace_digest,
        run1.total_decisions,
        run1.restraints_enforced,
        run1.upip_restores,
        run1.deadlock_alerts,
        run1.refault_backoffs,
        run1.power_switches,
        run1.power_restores
    );
}
