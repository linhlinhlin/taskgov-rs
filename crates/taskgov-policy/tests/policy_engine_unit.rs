//! Unit tests for `GovernorEngine` (ProBalance, uPIP-WCT, Conformal ACI gating,
//! Dry-Run -> Enforce reconciliation, and Refault-Aware SmartTrim v2).

#![forbid(unsafe_code)]

use taskgov_core::{
    ConformalLatencySnapshot, CoreTierDto, CpuTopologySnapshot, LatencyClass, LavdTelemetry,
    LogicalCoreDto, PartitionModeDto, ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot,
    SystemSnapshot, SystemTelemetrySample, TopologyPartitionDto, WctDependencyGraph,
};
use taskgov_policy::{
    CoreTierTarget, EcoQosTarget, GovernorAction, GovernorConfig, GovernorEngine, PriorityTarget,
    ResourceOwnership, RestraintLevel, RuleSource,
};

fn hybrid_topology() -> CpuTopologySnapshot {
    CpuTopologySnapshot {
        logical_count: 12,
        is_hybrid: true,
        performance_core_count: 4,
        efficiency_core_count: 8,
        partition: TopologyPartitionDto {
            mode: PartitionModeDto::HybridPE,
            physical_core_count: 10,
            interactive_core_ids: vec![256, 257, 258, 259],
            background_pool_ids: (260..268).collect(),
        },
        cores: (0..12)
            .map(|i| LogicalCoreDto {
                cpu_set_id: 256 + i as u32,
                group: 0,
                logical_index: i as u8,
                core_index: i as u8,
                numa_node: 0,
                efficiency_class: if i < 4 { 1 } else { 0 },
                parked: false,
                tier: if i < 4 {
                    CoreTierDto::Performance
                } else {
                    CoreTierDto::Efficiency
                },
            })
            .collect(),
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

fn make_proc(pid: u32, name: &str, cpu: f32, rss_mib: u64, is_fg: bool) -> ProcessSnapshot {
    ProcessSnapshot {
        identity: ProcessIdentity {
            pid,
            creation_time_100ns: 1000 + pid as i64,
        },
        parent_pid: 4,
        name: name.into(),
        image_path: None,
        session_id: 1,
        base_priority: 8,
        cpu_percent: cpu,
        gpu_percent: 0.0,
        gpu_dedicated_bytes: 0,
        gpu_shared_bytes: 0,
        working_set_bytes: rss_mib * 1024 * 1024,
        peak_working_set_bytes: rss_mib * 1024 * 1024,
        private_bytes: rss_mib * 1024 * 1024,
        page_fault_count: 0,
        page_fault_rate_per_sec: 0.0,
        handle_count: 50,
        thread_count: 8,
        thread_states: taskgov_core::ThreadStateSummary::default(),
        io_read_bytes_per_sec: 0,
        io_write_bytes_per_sec: 0,
        is_foreground: is_fg,
        lavd: LavdTelemetry::default(),
        threads: Vec::new(),
    }
}

fn make_snapshot(
    ts_ms: u64,
    sys_cpu: f32,
    mem_load: u32,
    fg_pid: Option<u32>,
    procs: Vec<ProcessSnapshot>,
) -> SystemSnapshot {
    SystemSnapshot {
        sample: SystemTelemetrySample {
            timestamp_unix_ms: ts_ms,
            total_cpu_percent: sys_cpu,
            memory_load_percent: mem_load,
            total_phys_bytes: 16 * 1024 * 1024 * 1024,
            used_phys_bytes: (mem_load as u64) * 160 * 1024 * 1024,
            total_io_read_bps: 0,
            total_io_write_bps: 0,
            net_rx_bps: 0,
            net_tx_bps: 0,
            gpu_percent: None,
            gpu_dedicated_used_bytes: None,
            gpu_shared_used_bytes: None,
            process_count: procs.len(),
            thread_count: procs.len() * 8,
            handle_count: 1000,
            foreground_pid: fg_pid,
            conformal_latency: None,
            self_kpi: SelfKpiSnapshot {
                cpu_percent: 0.1,
                rss_bytes: 8 * 1024 * 1024,
                peak_rss_bytes: 8 * 1024 * 1024,
                private_bytes: 2 * 1024 * 1024,
                handle_count: 84,
            },
        },
        logical_cpu_count: 12,
        per_core_cpu_percent: Vec::new(),
        gpu_engines: Vec::new(),
        thread_states: taskgov_core::ThreadStateSummary::default(),
        system_uptime_secs: 0,
        processes: procs,
        wct_dependency: WctDependencyGraph::default(),
    }
}

#[test]
fn probalance_restrains_on_hybrid_and_uniform_smt_and_restores_on_wct_upip() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.enable_conformal_gating = false;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    let s1 = make_snapshot(
        1000,
        90.0,
        50,
        Some(500),
        vec![
            make_proc(500, "editor.exe", 2.0, 40, true),
            make_proc(900, "lsp_helper.exe", 65.0, 200, false),
        ],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert_eq!(
        d1[0].action,
        GovernorAction::RestrainProcess {
            level: RestraintLevel::L3FullEcoIsolated,
            priority: PriorityTarget::BelowNormal,
            core_tier: Some(CoreTierTarget::BackgroundPool),
            eco_qos: Some(EcoQosTarget::Enabled),
            memory_priority: Some(2),
            io_priority: Some(1),
        }
    );

    let mut s2 = s1.clone();
    s2.sample.timestamp_unix_ms = 2000;
    s2.wct_dependency = WctDependencyGraph {
        foreground_pid: Some(500),
        acyclic_blocker_pids: vec![900],
        deadlock_cycle_pids: Vec::new(),
        edges: Vec::new(),
    };
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert_eq!(d2[0].source, RuleSource::WctPriorityInheritance);
    assert!(matches!(
        d2[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
    assert_eq!(engine.active_restraint_count(), 0);
}

#[test]
fn conformal_gating_caps_at_l1_when_calm_and_escalates_on_jitter_pressure() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.enable_conformal_gating = true;
    cfg.probalance.latency_budget_ms = 2.0;

    let topo = hybrid_topology();
    let mut engine = GovernorEngine::new(cfg);

    let mut s1 = make_snapshot(
        1000,
        85.0,
        50,
        Some(500),
        vec![
            make_proc(500, "ide.exe", 2.0, 40, true),
            make_proc(900, "rustc.exe", 70.0, 200, false),
        ],
    );
    s1.sample.conformal_latency = Some(ConformalLatencySnapshot {
        samples: 16,
        window_capacity: 128,
        latest_jitter_ms: 0.3,
        conformal_upper_ms: 0.4,
        target_alpha: 0.05,
        effective_alpha: 0.05,
        empirical_coverage: 0.95,
        budget_ms: 2.0,
        pressure_exceeded: false,
        scorecast_ms: 0.3,
        pid_integral_ms: 0.0,
        e_cusum_value: 1.0,
        e_cusum_threshold: 100.0,
        e_cusum_alarm: false,
    });
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert_eq!(
        d1[0].action,
        GovernorAction::RestrainProcess {
            level: RestraintLevel::L1PriorityOnly,
            priority: PriorityTarget::BelowNormal,
            core_tier: None,
            eco_qos: None,
            memory_priority: None,
            io_priority: None,
        }
    );

    let mut s2 = s1.clone();
    s2.sample.timestamp_unix_ms = 2000;
    s2.sample
        .conformal_latency
        .as_mut()
        .unwrap()
        .latest_jitter_ms = 6.5;
    s2.sample
        .conformal_latency
        .as_mut()
        .unwrap()
        .conformal_upper_ms = 6.5;
    s2.sample
        .conformal_latency
        .as_mut()
        .unwrap()
        .pressure_exceeded = true;
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert_eq!(
        d2[0].action,
        GovernorAction::RestrainProcess {
            level: RestraintLevel::L3FullEcoIsolated,
            priority: PriorityTarget::BelowNormal,
            core_tier: Some(CoreTierTarget::Efficiency),
            eco_qos: Some(EcoQosTarget::Enabled),
            memory_priority: Some(2),
            io_priority: Some(1),
        }
    );
}

#[test]
fn dry_run_to_enforce_reconciles_immediately_without_dropping_hog() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = true;
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    let s1 = make_snapshot(
        1000,
        90.0,
        50,
        Some(500),
        vec![
            make_proc(500, "fg.exe", 2.0, 40, true),
            make_proc(900, "hog.exe", 70.0, 200, false),
        ],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert!(d1[0].dry_run);
    assert_eq!(engine.enforced_restraint_count(), 0);

    engine.set_dry_run(false);
    let mut s2 = s1.clone();
    s2.sample.timestamp_unix_ms = 2000;
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert!(!d2[0].dry_run);
    assert!(matches!(
        d2[0].action,
        GovernorAction::RestrainProcess { .. }
    ));
}

#[test]
fn refault_aware_smart_trim_backs_off_exponentially_after_page_fault_spike() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.probalance.enabled = false;
    cfg.memory_guard.enabled = true;
    cfg.memory_guard.system_memory_threshold_percent = 85;
    cfg.memory_guard.min_process_rss_mib = 256;
    cfg.memory_guard.max_process_cpu_percent = 2.0;
    cfg.memory_guard.cooldown_secs = 60;
    cfg.memory_guard.refault_rate_threshold_per_sec = 400.0;
    cfg.memory_guard.refault_watch_window_secs = 15;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    let s1 = make_snapshot(
        10_000,
        20.0,
        90,
        Some(10),
        vec![
            make_proc(10, "Code.exe", 1.0, 500, true),
            make_proc(20, "slack.exe", 0.2, 400, false),
        ],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert!(matches!(
        d1[0].action,
        GovernorAction::TrimWorkingSet { .. }
    ));
    // Confirm OS trim succeeded (`M5`: Dry-Run or failed trims must NOT trigger refault backoff).
    engine.confirm_trim_enforced(d1[0].identity.unwrap(), 10_000);

    let mut p_thrash = make_proc(20, "slack.exe", 0.5, 400, false);
    p_thrash.page_fault_rate_per_sec = 1200.0;
    let s2 = make_snapshot(
        15_000,
        20.0,
        90,
        Some(10),
        vec![make_proc(10, "Code.exe", 1.0, 500, true), p_thrash],
    );
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert!(matches!(
        d2[0].action,
        GovernorAction::RefaultBackoff {
            next_cooldown_secs: 120,
            ..
        }
    ));

    let s3 = make_snapshot(
        85_000,
        20.0,
        90,
        Some(10),
        vec![
            make_proc(10, "Code.exe", 1.0, 500, true),
            make_proc(20, "slack.exe", 0.2, 400, false),
        ],
    );
    assert!(engine.evaluate(&s3, &topo).is_empty());

    let s4 = make_snapshot(
        145_000,
        20.0,
        90,
        Some(10),
        vec![
            make_proc(10, "Code.exe", 1.0, 500, true),
            make_proc(20, "slack.exe", 0.2, 400, false),
        ],
    );
    assert_eq!(engine.evaluate(&s4, &topo).len(), 1);
}

#[test]
fn b2_preview_only_restraint_never_emits_os_restore_under_enforce() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = true;
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    let s1 = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![
            make_proc(500, "editor.exe", 2.0, 40, true),
            make_proc(900, "hog.exe", 65.0, 200, false),
        ],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert!(d1[0].dry_run);

    // Switch to Enforce AND immediately promote hog to foreground without ever having applied OS restraint.
    engine.set_dry_run(false);
    let s2 = make_snapshot(
        2_000,
        90.0,
        50,
        Some(900),
        vec![
            make_proc(500, "editor.exe", 2.0, 40, false),
            make_proc(900, "hog.exe", 65.0, 200, true),
        ],
    );
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert!(
        d2[0].dry_run,
        "B2 regression: preview-only restraint must NEVER execute a real OS restore"
    );
}

#[test]
fn b3_b4_b5_access_denied_and_failed_restore_preserve_original_os_snapshot() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.enable_conformal_gating = false;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);
    let hog = make_proc(900, "rustc.exe", 70.0, 200, false);
    let hog_id = hog.identity;

    // Simulate static rule applied first with original priority AboveNormal + affinity 0xFF.
    engine.confirm_static_rule_enforced(
        hog_id,
        "compilers".into(),
        taskgov_policy::SavedProcessSnapshot {
            priority: PriorityTarget::AboveNormal,
            default_cpu_sets: vec![256, 257],
            affinity_mask: Some(0xFF),
            power_throttling: Some((1, 0)),
            memory_priority: Some(5),
            io_priority: Some(2),
        },
        ResourceOwnership {
            priority: true,
            cores: true,
            power_throttling: true,
            memory_priority: false,
            io_priority: false,
        },
        true,
    );

    // Now ProBalance also restrains it (OS snapshot now reads BelowNormal, but original_os_snapshot keeps AboveNormal!).
    let s1 = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), hog.clone()],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    engine.confirm_restraint_enforced(
        hog_id,
        RestraintLevel::L3FullEcoIsolated,
        taskgov_policy::SavedProcessSnapshot {
            priority: PriorityTarget::BelowNormal,
            default_cpu_sets: vec![],
            affinity_mask: None,
            power_throttling: Some((1, 1)),
            memory_priority: Some(2),
            io_priority: Some(1),
        },
        ResourceOwnership {
            priority: true,
            cores: true,
            power_throttling: true,
            memory_priority: true,
            io_priority: true,
        },
    );

    // B3: A later ACCESS_DENIED MUST NOT destroy enforced_restraint_count or original_os_snapshot!
    engine.record_access_denied(hog_id, 2_000);
    assert_eq!(engine.enforced_restraint_count(), 1);

    // B4 + B5: Shutdown emits ONE unified restore carrying true original AboveNormal + affinity 0xFF
    // AND exact pre-intervention HighQoS (1,0), MemoryPriority(5), IoPriority(2)!
    let shut = engine.build_shutdown_restore_decisions(3_000);
    assert_eq!(shut.len(), 1);
    assert!(!shut[0].dry_run);
    assert_eq!(
        shut[0].action,
        GovernorAction::RestoreProcess {
            priority: PriorityTarget::AboveNormal,
            restore_cpu_sets: Some(vec![256, 257]),
            restore_affinity_mask: Some(0xFF),
            restore_power_throttling: Some((1, 0)),
            restore_memory_priority: Some(5),
            restore_io_priority: Some(2),
            restore_mask: ResourceOwnership {
                priority: true,
                cores: true,
                power_throttling: true,
                memory_priority: true,
                io_priority: true,
            },
        }
    );
    // Before confirmation, state is STILL retained for retry!
    assert_eq!(engine.enforced_restraint_count(), 1);
    engine.confirm_restore_completed(hog_id);
    assert_eq!(engine.enforced_restraint_count(), 0);
}

#[test]
fn upip_lease_prevents_chattering_across_polling_gaps_and_expires_cleanly() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.upip_lease_secs = 5;
    cfg.probalance.enable_conformal_gating = false;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    // Tick 1 (t=1000ms): hog restrained
    let s1 = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![
            make_proc(500, "app.exe", 2.0, 40, true),
            make_proc(900, "mutex_srv.exe", 55.0, 120, false),
        ],
    );
    assert_eq!(engine.evaluate(&s1, &topo).len(), 1);
    assert_eq!(engine.active_restraint_count(), 1);

    // Tick 2 (t=2000ms): WCT detects mutex_srv blocking app -> restores + grants 5s lease (until 7000ms)
    let mut s2 = s1.clone();
    s2.sample.timestamp_unix_ms = 2_000;
    s2.wct_dependency = WctDependencyGraph {
        foreground_pid: Some(500),
        acyclic_blocker_pids: vec![900],
        deadlock_cycle_pids: Vec::new(),
        edges: Vec::new(),
    };
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert_eq!(d2[0].source, RuleSource::WctPriorityInheritance);
    assert_eq!(engine.active_restraint_count(), 0);

    // Tick 3 (t=4000ms, within lease, WCT silent during inter-request gap): MUST NOT re-restrain!
    let mut s3 = s1.clone();
    s3.sample.timestamp_unix_ms = 4_000;
    assert!(
        engine.evaluate(&s3, &topo).is_empty(),
        "uPIP lease must hold across discrete WCT polling gaps"
    );
    assert_eq!(engine.active_restraint_count(), 0);

    // Tick 4 (t=7500ms, lease expired & no longer blocking foreground): cleanly re-restrains!
    let mut s4 = s1.clone();
    s4.sample.timestamp_unix_ms = 7_500;
    let d4 = engine.evaluate(&s4, &topo);
    assert_eq!(d4.len(), 1);
    assert!(matches!(
        d4[0].action,
        GovernorAction::RestrainProcess { .. }
    ));
    assert_eq!(engine.active_restraint_count(), 1);
}

#[test]
fn winlavd_protects_lc_background_service_while_restraining_batch_hog_and_realtime_is_exempt() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.enable_conformal_gating = false;
    cfg.probalance.enable_lavd_protection = true;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    let mut lc_rpc = make_proc(901, "custom_rpc_audio.exe", 32.0, 120, false);
    lc_rpc.lavd = LavdTelemetry {
        context_switch_rate_hz: 3200.0,
        avg_slice_us: 420.0,
        waiting_ratio: 0.75,
        sync_wait_ratio: 0.5,
        latency_criticality_score: 76.0,
        class: LatencyClass::LatencyCritical,
    };

    let mut batch_hog = make_proc(902, "batch_render.exe", 65.0, 200, false);
    batch_hog.lavd = LavdTelemetry {
        context_switch_rate_hz: 350.0,
        avg_slice_us: 14_000.0,
        waiting_ratio: 0.05,
        sync_wait_ratio: 0.0,
        latency_criticality_score: 5.5,
        class: LatencyClass::BatchHog,
    };

    let mut realtime_proc = make_proc(903, "rt_dsp_engine.exe", 35.0, 100, false);
    realtime_proc.base_priority = 24; // REALTIME_PRIORITY_CLASS

    let snap = make_snapshot(
        1_000,
        95.0,
        50,
        Some(500),
        vec![
            make_proc(500, "fg.exe", 2.0, 40, true),
            lc_rpc,
            batch_hog,
            realtime_proc,
        ],
    );

    let decisions = engine.evaluate(&snap, &topo);
    assert_eq!(
        decisions.len(),
        1,
        "ONLY batch_hog (902) should be restrained; LC service (901) and Realtime (903) MUST be protected: {decisions:?}"
    );
    assert_eq!(decisions[0].pid, Some(902));
    assert_eq!(
        decisions[0].action,
        GovernorAction::RestrainProcess {
            level: RestraintLevel::L3FullEcoIsolated,
            priority: PriorityTarget::BelowNormal,
            core_tier: Some(CoreTierTarget::BackgroundPool),
            eco_qos: Some(EcoQosTarget::Enabled),
            memory_priority: Some(2),
            io_priority: Some(1),
        }
    );
}

#[test]
fn betting_e_cusum_alarm_escalates_to_l3_even_between_spike_samples() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.enable_conformal_gating = true;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);

    let mut snap = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![
            make_proc(500, "fg.exe", 2.0, 40, true),
            make_proc(910, "hog.exe", 70.0, 200, false),
        ],
    );
    snap.sample.conformal_latency = Some(ConformalLatencySnapshot {
        samples: 20,
        window_capacity: 32,
        latest_jitter_ms: 1.5, // momentary dip below budget, while e-CUSUM alarm is active
        conformal_upper_ms: 4.5,
        target_alpha: 0.05,
        effective_alpha: 0.04,
        empirical_coverage: 0.92,
        budget_ms: 2.0,
        pressure_exceeded: true,
        scorecast_ms: 3.2,
        pid_integral_ms: 0.8,
        e_cusum_value: 240.0,
        e_cusum_threshold: 100.0,
        e_cusum_alarm: true,
    });
    let d = engine.evaluate(&snap, &topo);
    assert_eq!(d.len(), 1);
    assert!(matches!(
        d[0].action,
        GovernorAction::RestrainProcess {
            level: RestraintLevel::L3FullEcoIsolated,
            memory_priority: Some(2),
            io_priority: Some(1),
            ..
        }
    ));
}
