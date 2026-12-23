//! Virtual 5-resource OS model, profile builders, and C2/B01/B02 snapshot assertions
//! for bounded-depth multi-subsystem Composition BFS.

use taskgov_core::{
    ConformalLatencySnapshot, CoreTierDto, CpuTopologySnapshot, LatencyClass, LavdTelemetry,
    LogicalCoreDto, PartitionModeDto, ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot,
    SystemSnapshot, SystemTelemetrySample, TopologyPartitionDto, WctDependencyGraph,
};
use taskgov_policy::{
    CoreTierTarget, EcoQosTarget, GovernorAction, GovernorConfig, GovernorEngine, PriorityTarget,
    ProcessRule, RestraintLevel, SavedProcessSnapshot,
};

pub const TARGET_PID: u32 = 900;
pub const TARGET_ID: ProcessIdentity = ProcessIdentity {
    pid: TARGET_PID,
    creation_time_100ns: 1900,
};

/// Ground-truth pre-TaskGov OS state of the target process (intentionally non-default HighQoS
/// and AboveNormal so any silent clobbering to Normal/Default is caught immediately!).
pub fn initial_os_snapshot() -> SavedProcessSnapshot {
    SavedProcessSnapshot {
        priority: PriorityTarget::AboveNormal,
        default_cpu_sets: vec![256, 257],
        affinity_mask: None,
        power_throttling: Some((1, 0)), // HighQoS prior to TaskGov
        memory_priority: Some(5),       // Normal
        io_priority: Some(2),           // Normal
    }
}

/// Independent 5-resource virtual OS model (closes the `B01` collapsed-QoS blind spot).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VirtualOsState {
    pub prio: u8, // 0 = AboveNormal (orig), 1 = BelowNormal (TaskGov), 2 = Realtime (external!)
    pub cores: bool, // false = orig [256,257], true = BackgroundPool
    pub power_throttling: u8, // 0 = HighQoS (1,0), 1 = EcoQoS (1,1), 2 = Default (0,0)
    pub memory_priority: bool, // false = orig 5, true = Low 2
    pub io_priority: bool, // false = orig 2, true = Low 1
}

impl VirtualOsState {
    pub const ORIGINAL: Self = Self {
        prio: 0,
        cores: false,
        power_throttling: 0,
        memory_priority: false,
        io_priority: false,
    };

    /// `true` iff ANY TaskGov-applied mutation remains on the virtual OS.
    /// Externally promoted `Realtime` (`prio == 2`) is NOT a TaskGov mutation and must be preserved!
    pub const fn is_taskgov_dirty(self) -> bool {
        self.prio == 1
            || self.cores
            || self.power_throttling != 0
            || self.memory_priority
            || self.io_priority
    }

    pub fn snapshot_current(self) -> SavedProcessSnapshot {
        SavedProcessSnapshot {
            priority: match self.prio {
                0 => PriorityTarget::AboveNormal,
                1 => PriorityTarget::BelowNormal,
                _ => PriorityTarget::Realtime,
            },
            default_cpu_sets: if self.cores {
                vec![256, 257, 258, 259, 260, 261]
            } else {
                vec![256, 257]
            },
            affinity_mask: None,
            power_throttling: Some(match self.power_throttling {
                0 => (1, 0),
                1 => (1, 1),
                _ => (0, 0),
            }),
            memory_priority: Some(if self.memory_priority { 2 } else { 5 }),
            io_priority: Some(if self.io_priority { 1 } else { 2 }),
        }
    }

    pub fn apply_restore(&mut self, action: &GovernorAction, ctx: &str) {
        let GovernorAction::RestoreProcess {
            priority,
            restore_cpu_sets,
            restore_power_throttling,
            restore_memory_priority,
            restore_io_priority,
            restore_mask,
            ..
        } = action
        else {
            unreachable!("expected RestoreProcess in {ctx}");
        };
        assert!(
            self.prio != 2 || !restore_mask.priority,
            "B02 ({ctx}): demoted external Realtime"
        );
        if restore_mask.priority {
            self.prio = match priority {
                PriorityTarget::AboveNormal => 0,
                PriorityTarget::BelowNormal => 1,
                PriorityTarget::Realtime => 2,
                other => unreachable!("unexpected priority {other:?} in {ctx}"),
            };
        }
        if restore_mask.cores {
            assert_eq!(
                restore_cpu_sets.as_deref(),
                Some(&[256, 257][..]),
                "C2 ({ctx}): CPU sets"
            );
            self.cores = false;
        }
        if restore_mask.power_throttling {
            self.power_throttling = match restore_power_throttling {
                Some((1, 0)) => 0,
                Some((1, 1)) => 1,
                _ => 2,
            };
        }
        if restore_mask.memory_priority {
            assert_eq!(
                *restore_memory_priority,
                Some(5),
                "C2 ({ctx}): MemoryPriority(5)"
            );
            self.memory_priority = false;
        }
        if restore_mask.io_priority {
            assert_eq!(*restore_io_priority, Some(2), "C2 ({ctx}): IoPriority(2)");
            self.io_priority = false;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StateKey {
    pub os: VirtualOsState,
    pub dry_run: bool,
    pub planned_level: RestraintLevel,
    pub enforced_level: RestraintLevel,
    pub active_restraints: u8,
    pub enforced_restraints: u8,
    pub static_enforced: u8,
    pub pending_restore: bool,
    pub backoff_rem: u8,
    pub backoff_urgency: u8,
    pub lease_rem: u8,
}

#[derive(Clone)]
pub struct BfsNode {
    pub engine: GovernorEngine,
    pub os: VirtualOsState,
    pub now_ms: u64,
    pub backoff_until_ms: u64,
    pub backoff_urgency: u8,
    pub lease_until_ms: u64,
    pub depth: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompProfile {
    StaticThrottleAndProBalance,
    ProBalanceWinLavdAndRealtime,
    StaticEcoDefaultOnly,
}

#[derive(Debug, Clone, Copy)]
pub enum CompEvent {
    HighCpuCalm,
    HighCpuSpike,
    LowCpuHighRam,
    LavdLatencyCritical,
    ExternalRealtime,
    ForegroundWindow,
    WctBlocker,
    ToggleDryRun,
    ShutdownRestore,
}

#[derive(Debug, Clone, Copy)]
pub enum FaultMode {
    Success,
    AccessDenied,
    PartialRollbackFailed,
    TransientFailure,
}

pub fn uniform_topology() -> CpuTopologySnapshot {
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

pub fn build_engine(dry_run: bool, profile: CompProfile) -> GovernorEngine {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.dry_run = dry_run;
    cfg.access_denied_backoff_secs = 2;
    cfg.power_profiles.clear();
    cfg.probalance.enabled = profile != CompProfile::StaticEcoDefaultOnly;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.release_ticks = 1;
    cfg.probalance.upip_lease_secs = 1;
    cfg.probalance.enable_conformal_gating = true;
    cfg.probalance.enable_lavd_protection = true;
    cfg.probalance.enable_multi_resource_qos = true;
    cfg.memory_guard.enabled = profile != CompProfile::StaticEcoDefaultOnly;
    cfg.memory_guard.system_memory_threshold_percent = 80;
    cfg.memory_guard.min_process_rss_mib = 200;
    cfg.memory_guard.max_process_cpu_percent = 5.0;
    cfg.memory_guard.cooldown_secs = 2;
    cfg.rules = match profile {
        CompProfile::StaticThrottleAndProBalance => vec![ProcessRule {
            name: "comp-static-throttle".into(),
            match_names: vec!["target.exe".into()],
            priority: Some(PriorityTarget::BelowNormal),
            core_tier: Some(CoreTierTarget::BackgroundPool),
            affinity_mask: None,
            eco_qos: Some(EcoQosTarget::Enabled),
            exempt_from_probalance: false,
            exempt_from_trim: false,
        }],
        CompProfile::ProBalanceWinLavdAndRealtime => Vec::new(),
        CompProfile::StaticEcoDefaultOnly => vec![ProcessRule {
            name: "comp-static-eco-default".into(),
            match_names: vec!["target.exe".into()],
            priority: None,
            core_tier: None,
            affinity_mask: None,
            eco_qos: Some(EcoQosTarget::Default),
            exempt_from_probalance: true,
            exempt_from_trim: true,
        }],
    };
    GovernorEngine::with_self_pid(cfg, 9999)
}

pub fn build_snapshot(now_ms: u64, event: CompEvent, is_realtime_os: bool) -> SystemSnapshot {
    let rt_prio = if is_realtime_os { 24 } else { 8 };
    let lavd_lc = LavdTelemetry {
        context_switch_rate_hz: 3200.0,
        avg_slice_us: 400.0,
        waiting_ratio: 0.75,
        sync_wait_ratio: 0.5,
        latency_criticality_score: 78.0,
        class: LatencyClass::LatencyCritical,
    };
    let (cpu, sys_cpu, mem_load, fg_pid, wct_blocker, lavd, jitter_ms, alarm, target_prio) =
        match event {
            CompEvent::HighCpuCalm => (
                70.0,
                90.0,
                50,
                Some(500),
                false,
                LavdTelemetry::default(),
                0.3,
                false,
                rt_prio,
            ),
            CompEvent::HighCpuSpike => (
                70.0,
                95.0,
                50,
                Some(500),
                false,
                LavdTelemetry::default(),
                8.0,
                true,
                rt_prio,
            ),
            CompEvent::LowCpuHighRam => (
                1.0,
                20.0,
                92,
                Some(500),
                false,
                LavdTelemetry::default(),
                0.2,
                false,
                rt_prio,
            ),
            CompEvent::LavdLatencyCritical => (
                35.0,
                90.0,
                50,
                Some(500),
                false,
                lavd_lc,
                6.0,
                true,
                rt_prio,
            ),
            CompEvent::ExternalRealtime => (
                70.0,
                95.0,
                50,
                Some(500),
                false,
                LavdTelemetry::default(),
                8.0,
                true,
                24,
            ),
            CompEvent::ForegroundWindow => (
                70.0,
                90.0,
                50,
                Some(TARGET_PID),
                false,
                LavdTelemetry::default(),
                6.0,
                true,
                rt_prio,
            ),
            CompEvent::WctBlocker => (
                70.0,
                90.0,
                50,
                Some(500),
                true,
                LavdTelemetry::default(),
                6.0,
                true,
                rt_prio,
            ),
            CompEvent::ToggleDryRun | CompEvent::ShutdownRestore => unreachable!(),
        };

    let fg_proc = ProcessSnapshot {
        identity: ProcessIdentity {
            pid: 500,
            creation_time_100ns: 1500,
        },
        parent_pid: 4,
        name: "editor.exe".into(),
        image_path: None,
        session_id: 1,
        base_priority: 8,
        cpu_percent: 2.0,
        gpu_percent: 0.0,
        gpu_dedicated_bytes: 0,
        gpu_shared_bytes: 0,
        working_set_bytes: 50 * 1024 * 1024,
        peak_working_set_bytes: 50 * 1024 * 1024,
        private_bytes: 50 * 1024 * 1024,
        page_fault_count: 0,
        page_fault_rate_per_sec: 0.0,
        handle_count: 40,
        thread_count: 4,
        thread_states: taskgov_core::ThreadStateSummary::default(),
        io_read_bytes_per_sec: 0,
        io_write_bytes_per_sec: 0,
        is_foreground: fg_pid == Some(500),
        lavd: LavdTelemetry::default(),
        threads: Vec::new(),
    };

    let target_proc = ProcessSnapshot {
        identity: TARGET_ID,
        parent_pid: 4,
        name: "target.exe".into(),
        image_path: None,
        session_id: 1,
        base_priority: target_prio,
        cpu_percent: cpu,
        gpu_percent: 0.0,
        gpu_dedicated_bytes: 0,
        gpu_shared_bytes: 0,
        working_set_bytes: 400 * 1024 * 1024,
        peak_working_set_bytes: 400 * 1024 * 1024,
        private_bytes: 400 * 1024 * 1024,
        page_fault_count: 0,
        page_fault_rate_per_sec: 0.0,
        handle_count: 60,
        thread_count: 8,
        thread_states: taskgov_core::ThreadStateSummary::default(),
        io_read_bytes_per_sec: 0,
        io_write_bytes_per_sec: 0,
        is_foreground: fg_pid == Some(TARGET_PID),
        lavd,
        threads: Vec::new(),
    };

    SystemSnapshot {
        sample: SystemTelemetrySample {
            timestamp_unix_ms: now_ms,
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
            process_count: 2,
            thread_count: 12,
            handle_count: 100,
            foreground_pid: fg_pid,
            conformal_latency: Some(ConformalLatencySnapshot {
                samples: 20,
                window_capacity: 32,
                latest_jitter_ms: jitter_ms,
                conformal_upper_ms: jitter_ms,
                target_alpha: 0.05,
                effective_alpha: 0.05,
                empirical_coverage: 0.95,
                budget_ms: 2.0,
                pressure_exceeded: alarm,
                scorecast_ms: jitter_ms,
                pid_integral_ms: 0.0,
                e_cusum_value: if alarm { 200.0 } else { 1.0 },
                e_cusum_threshold: 100.0,
                e_cusum_alarm: alarm,
            }),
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
        processes: vec![fg_proc, target_proc],
        wct_dependency: WctDependencyGraph {
            foreground_pid: fg_pid,
            acyclic_blocker_pids: if wct_blocker {
                vec![TARGET_PID]
            } else {
                Vec::new()
            },
            deadlock_cycle_pids: Vec::new(),
            edges: Vec::new(),
        },
    }
}

pub fn state_key(node: &BfsNode) -> StateKey {
    StateKey {
        os: node.os,
        dry_run: node.engine.config().dry_run,
        planned_level: node.engine.process_restraint_level(TARGET_ID),
        enforced_level: node.engine.process_enforced_level(TARGET_ID),
        active_restraints: node.engine.active_restraint_count().min(3) as u8,
        enforced_restraints: node.engine.enforced_restraint_count().min(3) as u8,
        static_enforced: node.engine.static_enforced_count().min(3) as u8,
        pending_restore: node.engine.has_pending_restore(TARGET_ID),
        backoff_rem: ((node.backoff_until_ms.saturating_sub(node.now_ms)) / 1000).min(2) as u8,
        backoff_urgency: node.backoff_urgency,
        lease_rem: ((node.lease_until_ms.saturating_sub(node.now_ms)) / 1000).min(2) as u8,
    }
}

pub fn assert_restore_carries_original_snapshot(
    action: &GovernorAction,
    os: VirtualOsState,
    ctx: &str,
) {
    let orig = initial_os_snapshot();
    let GovernorAction::RestoreProcess {
        priority,
        restore_cpu_sets,
        restore_power_throttling,
        restore_memory_priority,
        restore_io_priority,
        restore_mask,
        ..
    } = action
    else {
        unreachable!("expected RestoreProcess, got {action:?}");
    };
    assert_eq!(*priority, orig.priority, "C2 ({ctx}): priority");
    assert_eq!(
        *restore_cpu_sets,
        Some(orig.default_cpu_sets),
        "C2 ({ctx}): cpu_sets"
    );
    assert_eq!(
        *restore_power_throttling, orig.power_throttling,
        "C2 ({ctx}): HighQoS (1,0)"
    );
    assert_eq!(
        *restore_memory_priority, orig.memory_priority,
        "C2 ({ctx}): MemoryPriority(5)"
    );
    assert_eq!(
        *restore_io_priority, orig.io_priority,
        "C2 ({ctx}): IoPriority(2)"
    );
    assert!(
        os.prio != 1 || restore_mask.priority,
        "C2/B01 ({ctx}): missing priority mask"
    );
    assert!(
        !os.cores || restore_mask.cores,
        "C2/B01 ({ctx}): missing cores mask"
    );
    assert!(
        os.power_throttling == 0 || restore_mask.power_throttling,
        "C2/B01 ({ctx}): missing power mask"
    );
    assert!(
        !os.memory_priority || restore_mask.memory_priority,
        "C2/B01 ({ctx}): missing mem mask"
    );
    assert!(
        !os.io_priority || restore_mask.io_priority,
        "C2/B01 ({ctx}): missing io mask"
    );
    assert!(
        os.prio != 2 || !restore_mask.priority,
        "B02 ({ctx}): demoted external Realtime"
    );
}
