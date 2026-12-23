//! Targeted regression tests for independent audit Blockers B1, B3, B4, B5 and M2.

#![forbid(unsafe_code)]

use taskgov_core::{
    CoreTierDto, CpuTopologySnapshot, LavdTelemetry, LogicalCoreDto, PartitionModeDto,
    ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot, SystemSnapshot, SystemTelemetrySample,
    TopologyPartitionDto, WctDependencyGraph,
};
use taskgov_policy::{
    CoreTierTarget, EcoQosTarget, GovernorAction, GovernorConfig, GovernorEngine, PriorityTarget,
    ProcessRule, ResourceOwnership, RestraintLevel, SavedProcessSnapshot,
};

fn all_l3_mask() -> ResourceOwnership {
    ResourceOwnership {
        priority: true,
        cores: true,
        power_throttling: true,
        memory_priority: true,
        io_priority: true,
    }
}

fn prio_only_mask() -> ResourceOwnership {
    ResourceOwnership {
        priority: true,
        ..ResourceOwnership::default()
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
        logical_cpu_count: 8,
        per_core_cpu_percent: Vec::new(),
        gpu_engines: Vec::new(),
        thread_states: taskgov_core::ThreadStateSummary::default(),
        system_uptime_secs: 0,
        processes: procs,
        wct_dependency: WctDependencyGraph::default(),
    }
}

#[test]
fn b3_pending_restore_denied_unprotected_retries_immediately_on_foreground() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.release_ticks = 1;
    cfg.probalance.enable_conformal_gating = false;

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);
    let hog = make_proc(900, "hog.exe", 75.0, 200, false);
    let hog_id = hog.identity;

    let s1 = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), hog],
    );
    assert_eq!(engine.evaluate(&s1, &topo).len(), 1);
    engine.confirm_restraint_enforced(
        hog_id,
        RestraintLevel::L3FullEcoIsolated,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        all_l3_mask(),
    );

    let s2 = make_snapshot(
        2_000,
        15.0,
        50,
        Some(500),
        vec![
            make_proc(500, "fg.exe", 1.0, 40, true),
            make_proc(900, "hog.exe", 1.0, 200, false),
        ],
    );
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert!(matches!(
        d2[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
    engine.record_access_denied(hog_id, 2_000);

    let s3 = make_snapshot(
        3_000,
        40.0,
        50,
        Some(900),
        vec![
            make_proc(500, "fg.exe", 1.0, 40, false),
            make_proc(900, "hog.exe", 20.0, 200, true),
        ],
    );
    let d3 = engine.evaluate(&s3, &topo);
    assert_eq!(
        d3.len(),
        1,
        "B3 counterexample: foreground promotion MUST break out of unprotected PendingRestore backoff immediately"
    );
    assert!(!d3[0].dry_run);
    assert!(matches!(
        d3[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
}

#[test]
fn b4_m2_static_rule_restore_retries_after_transient_failure_and_lease_expiry() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.probalance.enabled = false;
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.rules = vec![ProcessRule {
        name: "bg-pool-only".into(),
        match_names: vec!["worker.exe".into()],
        priority: None,
        core_tier: Some(CoreTierTarget::BackgroundPool),
        affinity_mask: None,
        eco_qos: None,
        exempt_from_probalance: true,
        exempt_from_trim: true,
    }];

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);
    let w = make_proc(910, "worker.exe", 30.0, 100, false);
    let wid = w.identity;

    let s1 = make_snapshot(
        1_000,
        60.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), w.clone()],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert!(matches!(
        d1[0].action,
        GovernorAction::ApplyStaticRule { .. }
    ));
    engine.confirm_static_rule_enforced(
        wid,
        "bg-pool-only".into(),
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        ResourceOwnership {
            cores: true,
            ..ResourceOwnership::default()
        },
        true,
    );
    assert!(engine.has_any_active_governance());
    assert!(engine.has_any_enforced_os_state());

    let mut s2 = make_snapshot(
        2_000,
        60.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), w.clone()],
    );
    s2.wct_dependency = WctDependencyGraph {
        foreground_pid: Some(500),
        acyclic_blocker_pids: vec![910],
        deadlock_cycle_pids: Vec::new(),
        edges: Vec::new(),
    };
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(d2.len(), 1);
    assert!(matches!(
        d2[0].action,
        GovernorAction::RestoreProcess { .. }
    ));

    let s3 = make_snapshot(
        10_000,
        60.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), w],
    );
    let d3 = engine.evaluate(&s3, &topo);
    assert_eq!(
        d3.len(),
        1,
        "B4 counterexample: failed static-rule restore must persist across WCT lease expiry until confirmed"
    );
    assert!(matches!(
        d3[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
    engine.confirm_restore_completed(wid);
    assert!(!engine.has_any_enforced_os_state());
}

#[test]
fn b5_same_tick_static_denied_then_probalance_enforced_still_restores_on_shutdown() {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.rules = vec![ProcessRule {
        name: "compilers".into(),
        match_names: vec!["rustc.exe".into()],
        priority: Some(PriorityTarget::BelowNormal),
        core_tier: None,
        affinity_mask: None,
        eco_qos: None,
        exempt_from_probalance: false,
        exempt_from_trim: true,
    }];

    let topo = uniform_4c8t_topology();
    let mut engine = GovernorEngine::new(cfg);
    let hog = make_proc(920, "rustc.exe", 75.0, 200, false);
    let hog_id = hog.identity;

    let s1 = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), hog],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(
        d1.len(),
        2,
        "expected both ProBalance and StaticRule in same tick"
    );

    engine.record_access_denied(hog_id, 1_000);
    engine.confirm_restraint_enforced(
        hog_id,
        RestraintLevel::L1PriorityOnly,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        prio_only_mask(),
    );

    assert_eq!(
        engine.enforced_restraint_count(),
        1,
        "B5: confirmed OS restraint MUST NEVER be dropped when FSM transitioned earlier in tick"
    );
    let shut = engine.build_shutdown_restore_decisions(2_000);
    assert_eq!(shut.len(), 1);
    assert!(!shut[0].dry_run);
    assert!(matches!(
        shut[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
}

#[test]
fn b1_b3_b4_b5_strict_restore_precedence_and_subtree_to_fg_breakout() {
    let topo = uniform_4c8t_topology();

    // 1. B1: Static-only PartialRollbackFailed -> PendingRestore recovers on live ticks even
    //    when ProBalance is completely disabled!
    let mut cfg1 = GovernorConfig::default_recommended();
    cfg1.dry_run = false;
    cfg1.probalance.enabled = false;
    cfg1.rules.clear();
    cfg1.power_profiles.clear();
    cfg1.memory_guard.enabled = false;
    let mut eng1 = GovernorEngine::new(cfg1);
    let p = make_proc(930, "static_only.exe", 50.0, 100, false);
    eng1.record_partial_rollback_pending_restore(
        p.identity,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: vec![256],
            affinity_mask: Some(0xFF),
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        all_l3_mask(),
    );
    let s1 = make_snapshot(
        1_000,
        50.0,
        40,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), p],
    );
    let d1 = eng1.evaluate(&s1, &topo);
    assert_eq!(
        d1.len(),
        1,
        "B1: static-only PendingRestore MUST retry on live ticks when ProBalance is disabled"
    );
    assert!(matches!(
        d1[0].action,
        GovernorAction::RestoreProcess { .. }
    ));

    // 2. B3: Foreground descendant subject to throttling compiler rule -> PendingRestore ACCESS_DENIED ->
    //    becomes actual ForegroundWindow -> MUST break backoff immediately!
    let mut cfg3 = GovernorConfig::default_recommended();
    cfg3.dry_run = false;
    cfg3.power_profiles.clear();
    cfg3.memory_guard.enabled = false;
    cfg3.probalance.sustain_ticks = 1;
    cfg3.probalance.release_ticks = 1;
    cfg3.probalance.protect_foreground_subtree = true;
    cfg3.rules = vec![ProcessRule {
        name: "compilers".into(),
        match_names: vec!["rustc.exe".into()],
        priority: Some(PriorityTarget::BelowNormal),
        core_tier: None,
        affinity_mask: None,
        eco_qos: None,
        exempt_from_probalance: false,
        exempt_from_trim: true,
    }];
    let mut eng3 = GovernorEngine::new(cfg3);
    let mut child_rustc = make_proc(940, "rustc.exe", 75.0, 200, false);
    child_rustc.parent_pid = 500;
    let rustc_id = child_rustc.identity;

    let t1 = make_snapshot(
        1_000,
        90.0,
        50,
        Some(500),
        vec![
            make_proc(500, "ide.exe", 1.0, 40, true),
            child_rustc.clone(),
        ],
    );
    let _ = eng3.evaluate(&t1, &topo);
    eng3.confirm_restraint_enforced(
        rustc_id,
        RestraintLevel::L1PriorityOnly,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        prio_only_mask(),
    );

    child_rustc.cpu_percent = 1.0;
    let t2 = make_snapshot(
        2_000,
        10.0,
        50,
        Some(500),
        vec![
            make_proc(500, "ide.exe", 1.0, 40, true),
            child_rustc.clone(),
        ],
    );
    let d2 = eng3.evaluate(&t2, &topo);
    assert!(d2
        .iter()
        .any(|d| matches!(d.action, GovernorAction::RestoreProcess { .. })));
    eng3.record_access_denied(rustc_id, 2_000);

    child_rustc.is_foreground = true;
    let t3 = make_snapshot(
        3_000,
        40.0,
        50,
        Some(940),
        vec![make_proc(500, "ide.exe", 1.0, 40, false), child_rustc],
    );
    let d3 = eng3.evaluate(&t3, &topo);
    assert_eq!(
        d3.len(),
        1,
        "B3: subtree-throttled PendingRestore MUST break backoff on actual ForegroundWindow"
    );
    assert!(matches!(
        d3[0].action,
        GovernorAction::RestoreProcess { .. }
    ));

    // 3. B4 + B5: While PendingRestore is active under high CPU with StaticRule + ProBalance enabled,
    //    ONLY RestoreProcess may be emitted!
    let mut cfg45 = GovernorConfig::default_recommended();
    cfg45.dry_run = false;
    cfg45.power_profiles.clear();
    cfg45.memory_guard.enabled = false;
    cfg45.probalance.enabled = true;
    cfg45.probalance.sustain_ticks = 1;
    cfg45.rules = vec![ProcessRule {
        name: "bg-worker".into(),
        match_names: vec!["worker.exe".into()],
        priority: Some(PriorityTarget::BelowNormal),
        core_tier: Some(CoreTierTarget::BackgroundPool),
        affinity_mask: None,
        eco_qos: Some(EcoQosTarget::Enabled),
        exempt_from_probalance: false,
        exempt_from_trim: true,
    }];
    let mut eng45 = GovernorEngine::new(cfg45);
    let w = make_proc(950, "worker.exe", 80.0, 200, false);
    eng45.record_partial_rollback_pending_restore(
        w.identity,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        prio_only_mask(),
    );
    let t4 = make_snapshot(
        4_000,
        95.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), w],
    );
    let d4 = eng45.evaluate(&t4, &topo);
    assert_eq!(
        d4.len(),
        1,
        "B4/B5: pending restore MUST suppress same-tick ApplyStaticRule and RestrainProcess"
    );
    assert!(matches!(
        d4[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
}

#[test]
fn b4_b5_fresh_probalance_restore_blocks_same_tick_static_and_memory_guard() {
    let topo = uniform_4c8t_topology();
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.power_profiles.clear();
    cfg.probalance.enabled = true;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.release_ticks = 1;
    cfg.memory_guard.enabled = true;
    cfg.memory_guard.system_memory_threshold_percent = 80;
    cfg.memory_guard.min_process_rss_mib = 200;
    cfg.memory_guard.max_process_cpu_percent = 5.0;
    cfg.rules = vec![ProcessRule {
        name: "pin-worker".into(),
        match_names: vec!["worker.exe".into()],
        priority: None,
        core_tier: None,
        affinity_mask: Some(0x0F),
        eco_qos: None,
        exempt_from_probalance: false,
        exempt_from_trim: false,
    }];

    let mut engine = GovernorEngine::new(cfg);
    let mut w = make_proc(960, "worker.exe", 75.0, 400, false);
    let wid = w.identity;

    let s1 = make_snapshot(
        1_000,
        95.0,
        90,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), w.clone()],
    );
    let _ = engine.evaluate(&s1, &topo);
    engine.confirm_restraint_enforced(
        wid,
        RestraintLevel::L1PriorityOnly,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: None,
            memory_priority: None,
            io_priority: None,
        },
        prio_only_mask(),
    );

    w.cpu_percent = 0.5;
    let s2 = make_snapshot(
        2_000,
        20.0,
        90,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), w],
    );
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(
        d2.len(),
        1,
        "B4/B5: fresh ProBalance OS restore must block same-tick ApplyStaticRule and TrimWorkingSet, got: {d2:?}"
    );
    assert!(!d2[0].dry_run);
    assert!(matches!(
        d2[0].action,
        GovernorAction::RestoreProcess { .. }
    ));
}
