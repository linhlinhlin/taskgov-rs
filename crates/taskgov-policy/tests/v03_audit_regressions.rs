//! Targeted regression tests for v0.3 audit Blockers B01, B02, and B03.

#![forbid(unsafe_code)]

use taskgov_core::{
    CoreTierDto, CpuTopologySnapshot, LatencyClass, LavdTelemetry, LogicalCoreDto,
    PartitionModeDto, ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot, SystemSnapshot,
    SystemTelemetrySample, TopologyPartitionDto, WctDependencyGraph,
};
use taskgov_policy::{
    CoreTierTarget, EcoQosTarget, GovernorAction, GovernorConfig, GovernorEngine, PriorityTarget,
    ProcessRule, ResourceOwnership, RestraintLevel, RuleSource, SavedProcessSnapshot,
};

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

fn all_l3_mask() -> ResourceOwnership {
    ResourceOwnership {
        priority: true,
        cores: true,
        power_throttling: true,
        memory_priority: true,
        io_priority: true,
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
fn b01_static_eco_qos_default_restores_only_power_throttling_without_clobbering_mem_or_io() {
    let topo = uniform_4c8t_topology();
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.probalance.enabled = false;
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.rules = vec![ProcessRule {
        name: "clear-qos".into(),
        match_names: vec!["highqos.exe".into()],
        priority: None,
        core_tier: None,
        affinity_mask: None,
        eco_qos: Some(EcoQosTarget::Default),
        exempt_from_probalance: true,
        exempt_from_trim: true,
    }];

    let mut engine = GovernorEngine::new(cfg);
    let p = make_proc(970, "highqos.exe", 15.0, 120, false);
    let pid = p.identity;
    let s1 = make_snapshot(
        1_000,
        30.0,
        40,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), p],
    );
    let d1 = engine.evaluate(&s1, &topo);
    assert_eq!(d1.len(), 1);
    assert_eq!(
        d1[0].action,
        GovernorAction::ApplyStaticRule {
            priority: None,
            core_tier: None,
            affinity_mask: None,
            eco_qos: Some(EcoQosTarget::Default),
        }
    );

    engine.confirm_static_rule_enforced(
        pid,
        "clear-qos".into(),
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: Some((1, 0)), // Original explicit HighQoS!
            memory_priority: Some(5),
            io_priority: Some(2),
        },
        ResourceOwnership {
            priority: false,
            cores: false,
            power_throttling: true,
            memory_priority: false,
            io_priority: false,
        },
        false,
    );

    let shut = engine.build_shutdown_restore_decisions(2_000);
    assert_eq!(shut.len(), 1);
    assert_eq!(
        shut[0].action,
        GovernorAction::RestoreProcess {
            priority: PriorityTarget::Normal,
            restore_cpu_sets: Some(Vec::new()),
            restore_affinity_mask: None,
            restore_power_throttling: Some((1, 0)),
            restore_memory_priority: Some(5),
            restore_io_priority: Some(2),
            restore_mask: ResourceOwnership {
                priority: false,
                cores: false,
                power_throttling: true,
                memory_priority: false,
                io_priority: false,
            },
        }
    );
}

#[test]
fn b02_realtime_config_rejected_and_external_promotion_restores_cores_and_qos_preserving_priority()
{
    let mut bad_pb = GovernorConfig::default_recommended();
    bad_pb.probalance.target_priority = PriorityTarget::Realtime;
    assert!(
        bad_pb.validate().is_err(),
        "B02: Realtime probalance target must fail validate()"
    );

    let mut bad_rule = GovernorConfig::default_recommended();
    bad_rule.rules = vec![ProcessRule {
        name: "bad-rt".into(),
        match_names: vec!["dsp.exe".into()],
        priority: Some(PriorityTarget::Realtime),
        core_tier: None,
        affinity_mask: None,
        eco_qos: None,
        exempt_from_probalance: false,
        exempt_from_trim: false,
    }];
    assert!(
        bad_rule.validate().is_err(),
        "B02: Realtime static rule priority must fail validate()"
    );

    let topo = uniform_4c8t_topology();
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = false;
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.enable_conformal_gating = false;
    cfg.rules = vec![ProcessRule {
        name: "throttle-worker".into(),
        match_names: vec!["worker.exe".into()],
        priority: Some(PriorityTarget::BelowNormal),
        core_tier: Some(CoreTierTarget::BackgroundPool),
        affinity_mask: None,
        eco_qos: Some(EcoQosTarget::Enabled),
        exempt_from_probalance: false,
        exempt_from_trim: true,
    }];
    let mut engine = GovernorEngine::new(cfg);

    let mut fresh_rt = make_proc(980, "worker.exe", 80.0, 200, false);
    fresh_rt.base_priority = 24;
    let s0 = make_snapshot(
        1_000,
        95.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), fresh_rt],
    );
    assert!(
        engine.evaluate(&s0, &topo).is_empty(),
        "B02: fresh Realtime process must never receive ProBalance or throttling static rule"
    );

    let mut norm = make_proc(981, "hog.exe", 80.0, 200, false);
    let nid = norm.identity;
    let s1 = make_snapshot(
        2_000,
        95.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), norm.clone()],
    );
    assert_eq!(engine.evaluate(&s1, &topo).len(), 1);
    engine.confirm_restraint_enforced(
        nid,
        RestraintLevel::L3FullEcoIsolated,
        SavedProcessSnapshot {
            priority: PriorityTarget::Normal,
            default_cpu_sets: Vec::new(),
            affinity_mask: None,
            power_throttling: Some((0, 0)),
            memory_priority: Some(5),
            io_priority: Some(2),
        },
        all_l3_mask(),
    );

    norm.base_priority = 24;
    norm.is_foreground = true;
    let s2 = make_snapshot(
        3_000,
        95.0,
        50,
        Some(981),
        vec![make_proc(500, "fg.exe", 1.0, 40, false), norm.clone()],
    );
    let d2 = engine.evaluate(&s2, &topo);
    assert_eq!(
        d2.len(),
        1,
        "B02: externally promoted Realtime process must NOT be stranded"
    );
    assert_eq!(
        d2[0].action,
        GovernorAction::RestoreProcess {
            priority: PriorityTarget::Normal,
            restore_cpu_sets: Some(Vec::new()),
            restore_affinity_mask: None,
            restore_power_throttling: Some((0, 0)),
            restore_memory_priority: Some(5),
            restore_io_priority: Some(2),
            restore_mask: ResourceOwnership {
                priority: false,
                cores: true,
                power_throttling: true,
                memory_priority: true,
                io_priority: true,
            },
        }
    );

    let s3 = make_snapshot(
        4_000,
        95.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), norm],
    );
    let d3 = engine.evaluate(&s3, &topo);
    assert_eq!(d3.len(), 1);
    if let GovernorAction::RestoreProcess { restore_mask, .. } = d3[0].action {
        assert!(
            !restore_mask.priority,
            "B02: PendingRestore retry must keep priority=false"
        );
        assert!(
            restore_mask.cores
                && restore_mask.power_throttling
                && restore_mask.memory_priority
                && restore_mask.io_priority
        );
    } else {
        panic!("expected RestoreProcess");
    }

    // B02-R1: Non-throttling static rule with `priority = High` and `eco_qos = Default` MUST NOT
    // demote a fresh Realtime process (priority 24 -> 13) or clear its HighQoS override!
    let mut cfg_boost = GovernorConfig::default_recommended();
    cfg_boost.dry_run = false;
    cfg_boost.power_profiles.clear();
    cfg_boost.memory_guard.enabled = false;
    cfg_boost.rules = vec![ProcessRule {
        name: "boost-daw".into(),
        match_names: vec!["daw.exe".into()],
        priority: Some(PriorityTarget::High),
        core_tier: Some(CoreTierTarget::Performance),
        affinity_mask: None,
        eco_qos: Some(EcoQosTarget::Default),
        exempt_from_probalance: false,
        exempt_from_trim: true,
    }];
    let mut eng_boost = GovernorEngine::new(cfg_boost);
    let mut rt_daw = make_proc(982, "daw.exe", 50.0, 200, false);
    rt_daw.base_priority = 24;
    let s_daw = make_snapshot(
        5_000,
        90.0,
        50,
        Some(500),
        vec![make_proc(500, "fg.exe", 1.0, 40, true), rt_daw],
    );
    let d_daw = eng_boost.evaluate(&s_daw, &topo);
    assert_eq!(d_daw.len(), 1);
    assert_eq!(
        d_daw[0].action,
        GovernorAction::ApplyStaticRule {
            priority: None,
            core_tier: Some(CoreTierTarget::Performance),
            affinity_mask: None,
            eco_qos: None,
        },
        "B02-R1: static boost rule must strip priority & EcoDefault on Realtime process"
    );
}

#[test]
fn b03_lavd_denied_restore_breaks_backoff_immediately_on_foreground_and_wct() {
    let topo = uniform_4c8t_topology();
    for urgent_is_wct in [false, true] {
        let mut cfg = GovernorConfig::default_recommended();
        cfg.dry_run = false;
        cfg.rules.clear();
        cfg.power_profiles.clear();
        cfg.memory_guard.enabled = false;
        cfg.probalance.sustain_ticks = 1;
        cfg.probalance.enable_conformal_gating = false;
        cfg.probalance.enable_lavd_protection = true;
        cfg.access_denied_backoff_secs = 60;

        let mut engine = GovernorEngine::new(cfg);
        let mut svc = make_proc(990, "rpc_svc.exe", 70.0, 200, false);
        let sid = svc.identity;

        let s1 = make_snapshot(
            1_000,
            95.0,
            50,
            Some(500),
            vec![make_proc(500, "fg.exe", 1.0, 40, true), svc.clone()],
        );
        assert_eq!(engine.evaluate(&s1, &topo).len(), 1);
        engine.confirm_restraint_enforced(
            sid,
            RestraintLevel::L3FullEcoIsolated,
            SavedProcessSnapshot {
                priority: PriorityTarget::Normal,
                default_cpu_sets: Vec::new(),
                affinity_mask: None,
                power_throttling: Some((0, 0)),
                memory_priority: Some(5),
                io_priority: Some(2),
            },
            all_l3_mask(),
        );

        svc.lavd = LavdTelemetry {
            context_switch_rate_hz: 3200.0,
            avg_slice_us: 400.0,
            waiting_ratio: 0.75,
            sync_wait_ratio: 0.50,
            latency_criticality_score: 78.0,
            class: LatencyClass::LatencyCritical,
        };
        let s2 = make_snapshot(
            2_000,
            95.0,
            50,
            Some(500),
            vec![make_proc(500, "fg.exe", 1.0, 40, true), svc.clone()],
        );
        let d2 = engine.evaluate(&s2, &topo);
        assert_eq!(d2.len(), 1);
        assert!(matches!(
            d2[0].action,
            GovernorAction::RestoreProcess { .. }
        ));
        engine.record_access_denied(sid, 2_000);

        let s3 = make_snapshot(
            3_000,
            95.0,
            50,
            Some(500),
            vec![make_proc(500, "fg.exe", 1.0, 40, true), svc.clone()],
        );
        assert!(
            engine.evaluate(&s3, &topo).is_empty(),
            "same urgency level must remain backed off"
        );

        let mut s4 = if urgent_is_wct {
            make_snapshot(
                4_000,
                95.0,
                50,
                Some(500),
                vec![make_proc(500, "fg.exe", 1.0, 40, true), svc],
            )
        } else {
            svc.is_foreground = true;
            make_snapshot(
                4_000,
                95.0,
                50,
                Some(990),
                vec![make_proc(500, "fg.exe", 1.0, 40, false), svc],
            )
        };
        if urgent_is_wct {
            s4.wct_dependency = WctDependencyGraph {
                foreground_pid: Some(500),
                acyclic_blocker_pids: vec![990],
                deadlock_cycle_pids: Vec::new(),
                edges: Vec::new(),
            };
        }
        let d4 = engine.evaluate(&s4, &topo);
        assert_eq!(
            d4.len(),
            1,
            "B03: urgent protection (wct={urgent_is_wct}) MUST immediately break out of LAVD backoff"
        );
        assert!(matches!(
            d4[0].action,
            GovernorAction::RestoreProcess { .. }
        ));
        if urgent_is_wct {
            assert_eq!(d4[0].source, RuleSource::WctPriorityInheritance);
        }
    }
}
