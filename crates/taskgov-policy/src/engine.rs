//! Pure, deterministic Resource Governor decision engine (zero Win32 I/O).
//!
//! Evaluates system snapshots against [`GovernorConfig`] and emits auditable
//! [`GovernorDecision`] entries for both Dry-Run preview and active enforcement.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use taskgov_core::{CpuTopologySnapshot, ProcessIdentity, ProcessSnapshot, SystemSnapshot};

use crate::config::{
    wildcard_match_ci, CoreTierTarget, EcoQosTarget, GovernorConfig, PowerPlanPreset,
    PriorityTarget,
};

/// Which policy subsystem generated a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSource {
    ProBalance,
    StaticRule(String),
    MemoryGuard,
    PowerProfile(String),
    ShutdownRestore,
}

/// Concrete intervention planned or executed by the governor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GovernorAction {
    RestrainProcess {
        priority: PriorityTarget,
        core_tier: Option<CoreTierTarget>,
        eco_qos: Option<EcoQosTarget>,
    },
    RestoreProcess {
        priority: PriorityTarget,
        restore_cores_to_all: bool,
        restore_eco_qos: bool,
    },
    ApplyStaticRule {
        priority: Option<PriorityTarget>,
        core_tier: Option<CoreTierTarget>,
        affinity_mask: Option<usize>,
        eco_qos: Option<EcoQosTarget>,
    },
    TrimWorkingSet {
        rss_bytes: u64,
        system_memory_load_percent: u32,
    },
    SwitchPowerPlan {
        preset: PowerPlanPreset,
        plan_name: String,
    },
    RestorePowerPlan {
        target_guid: String,
    },
}

/// Execution outcome recorded after Dry-Run or Win32 Actuator dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOutcome {
    Planned,
    DryRunLogged,
    Applied,
    AccessDeniedBackoff,
    Failed(String),
}

/// Auditable decision emitted by [`GovernorEngine`] for CLI/TUI/MCP visibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernorDecision {
    pub timestamp_unix_ms: u64,
    pub pid: Option<u32>,
    pub process_name: String,
    pub source: RuleSource,
    pub reason: String,
    pub action: GovernorAction,
    pub dry_run: bool,
    pub outcome: DecisionOutcome,
}

#[derive(Debug, Clone, Default)]
struct TrackedProcessState {
    high_cpu_streak: u32,
    low_cpu_streak: u32,
    probalance_active: bool,
    probalance_assigned_cores: bool,
    probalance_enabled_eco: bool,
    saved_priority: Option<PriorityTarget>,
    static_rule_applied: Option<String>,
    last_trim_ms: Option<u64>,
    access_denied_until_ms: Option<u64>,
}

/// Stateful, pure policy engine tracking hysteresis streaks, cooldowns, and restoration state.
pub struct GovernorEngine {
    config: GovernorConfig,
    tracked: HashMap<ProcessIdentity, TrackedProcessState>,
    active_power_profile: Option<String>,
    saved_power_scheme_guid: Option<String>,
    self_pid: u32,
}

impl GovernorEngine {
    pub fn new(config: GovernorConfig) -> Self {
        Self {
            config,
            tracked: HashMap::with_capacity(256),
            active_power_profile: None,
            saved_power_scheme_guid: None,
            self_pid: std::process::id(),
        }
    }

    pub fn config(&self) -> &GovernorConfig {
        &self.config
    }

    pub fn set_dry_run(&mut self, dry_run: bool) {
        self.config.dry_run = dry_run;
    }

    /// Saves the original Win32 priority class captured by the executor right before mutation.
    pub fn record_saved_priority(&mut self, id: ProcessIdentity, priority: PriorityTarget) {
        let entry = self.tracked.entry(id).or_default();
        if entry.saved_priority.is_none() {
            entry.saved_priority = Some(priority);
        }
    }

    /// Records the original active Windows Power Plan GUID before a PowerProfile switches it.
    pub fn record_saved_power_scheme(&mut self, guid: String) {
        if self.saved_power_scheme_guid.is_none() {
            self.saved_power_scheme_guid = Some(guid);
        }
    }

    /// Suppresses further actuator attempts on `id` for `access_denied_backoff_secs`
    /// after encountering `ERROR_ACCESS_DENIED` (e.g., PPL / anti-cheat / elevated system process).
    pub fn record_access_denied(&mut self, id: ProcessIdentity, now_ms: u64) {
        let until = now_ms.saturating_add(self.config.access_denied_backoff_secs * 1000);
        let entry = self.tracked.entry(id).or_default();
        entry.access_denied_until_ms = Some(until);
        entry.probalance_active = false;
        entry.high_cpu_streak = 0;
    }

    /// Returns number of processes currently restrained by ProBalance.
    pub fn active_restraint_count(&self) -> usize {
        self.tracked.values().filter(|s| s.probalance_active).count()
    }

    /// Produces shutdown restoration decisions for every currently restrained process
    /// and any temporarily switched Windows Power Plan.
    pub fn build_shutdown_restore_decisions(&mut self, now_ms: u64) -> Vec<GovernorDecision> {
        let mut decisions = Vec::new();
        for (&id, state) in &mut self.tracked {
            if state.probalance_active {
                decisions.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(id.pid),
                    process_name: format!("PID {}", id.pid),
                    source: RuleSource::ShutdownRestore,
                    reason: "Governor shutting down; restoring process defaults".into(),
                    action: GovernorAction::RestoreProcess {
                        priority: state.saved_priority.unwrap_or(PriorityTarget::Normal),
                        restore_cores_to_all: state.probalance_assigned_cores,
                        restore_eco_qos: state.probalance_enabled_eco,
                    },
                    dry_run: self.config.dry_run,
                    outcome: DecisionOutcome::Planned,
                });
                state.probalance_active = false;
            }
        }

        if let Some(prev_guid) = self.saved_power_scheme_guid.take() {
            self.active_power_profile = None;
            decisions.push(GovernorDecision {
                timestamp_unix_ms: now_ms,
                pid: None,
                process_name: "<system>".into(),
                source: RuleSource::ShutdownRestore,
                reason: "Governor shutting down; restoring original Windows Power Plan".into(),
                action: GovernorAction::RestorePowerPlan {
                    target_guid: prev_guid,
                },
                dry_run: self.config.dry_run,
                outcome: DecisionOutcome::Planned,
            });
        }

        decisions
    }

    /// Evaluates one telemetry snapshot and emits all planned interventions for this tick.
    pub fn evaluate(
        &mut self,
        snapshot: &SystemSnapshot,
        topology: &CpuTopologySnapshot,
    ) -> Vec<GovernorDecision> {
        let now_ms = snapshot.sample.timestamp_unix_ms;
        let mut decisions = Vec::new();

        // 1. Prune exited processes to keep memory strictly bounded O(active_processes).
        let live_ids: HashSet<ProcessIdentity> =
            snapshot.processes.iter().map(|p| p.identity).collect();
        self.tracked.retain(|id, _| live_ids.contains(id));

        // 2. Compute protected foreground PID set (foreground PID + same-exe foreground app group).
        let fg_protected_pids = self.compute_foreground_protected_pids(snapshot);

        let sys_cpu = snapshot.sample.total_cpu_percent;
        let mem_load = snapshot.sample.memory_load_percent;

        // 3. Evaluate per-process policies: Static Rules, ProBalance, and SmartTrim Memory Guard.
        for proc in &snapshot.processes {
            let pid = proc.identity.pid;
            if pid == 0 || pid == 4 || pid == self.self_pid {
                continue;
            }
            if self.is_denylisted(&proc.name) {
                continue;
            }

            let is_fg_protected = fg_protected_pids.contains(&pid);

            // Check ACCESS_DENIED backoff window.
            if let Some(until) = self
                .tracked
                .get(&proc.identity)
                .and_then(|s| s.access_denied_until_ms)
            {
                if now_ms < until {
                    continue;
                }
            }

            // Look up first matching declarative rule (if any).
            let matched_rule = self
                .config
                .rules
                .iter()
                .find(|r| {
                    r.match_names
                        .iter()
                        .any(|pat| wildcard_match_ci(pat, &proc.name))
                })
                .cloned();

            let exempt_probalance = matched_rule
                .as_ref()
                .map(|r| r.exempt_from_probalance)
                .unwrap_or(false);
            let exempt_trim = matched_rule
                .as_ref()
                .map(|r| r.exempt_from_trim)
                .unwrap_or(false);

            // 3a. Static declarative rule application (applied once per ProcessIdentity).
            if let Some(rule) = matched_rule {
                let has_action = rule.priority.is_some()
                    || rule.core_tier.is_some()
                    || rule.affinity_mask.is_some()
                    || rule.eco_qos.is_some();
                if has_action {
                    let already_applied = self
                        .tracked
                        .get(&proc.identity)
                        .and_then(|s| s.static_rule_applied.as_deref())
                        == Some(rule.name.as_str());

                    if !already_applied {
                        let effective_tier = rule.core_tier.filter(|tier| {
                            matches!(tier, CoreTierTarget::All) || topology.is_hybrid
                        });
                        if rule.priority.is_some()
                            || effective_tier.is_some()
                            || rule.affinity_mask.is_some()
                            || rule.eco_qos.is_some()
                        {
                            self.tracked
                                .entry(proc.identity)
                                .or_default()
                                .static_rule_applied = Some(rule.name.clone());

                            decisions.push(GovernorDecision {
                                timestamp_unix_ms: now_ms,
                                pid: Some(pid),
                                process_name: proc.name.clone(),
                                source: RuleSource::StaticRule(rule.name.clone()),
                                reason: format!("Matched declarative rule `{}`", rule.name),
                                action: GovernorAction::ApplyStaticRule {
                                    priority: rule.priority,
                                    core_tier: effective_tier,
                                    affinity_mask: rule.affinity_mask,
                                    eco_qos: rule.eco_qos,
                                },
                                dry_run: self.config.dry_run,
                                outcome: DecisionOutcome::Planned,
                            });
                        }
                    }
                }
            }

            // 3b. ProBalance adaptive restraint with hysteresis and instant foreground restore.
            if self.config.probalance.enabled && !exempt_probalance {
                let state = self.tracked.entry(proc.identity).or_default();

                if is_fg_protected {
                    state.high_cpu_streak = 0;
                    state.low_cpu_streak = 0;
                    if state.probalance_active {
                        let restore_priority = state.saved_priority.unwrap_or(PriorityTarget::Normal);
                        let restore_cores = state.probalance_assigned_cores;
                        let restore_eco = state.probalance_enabled_eco;
                        state.probalance_active = false;
                        state.probalance_assigned_cores = false;
                        state.probalance_enabled_eco = false;

                        decisions.push(GovernorDecision {
                            timestamp_unix_ms: now_ms,
                            pid: Some(pid),
                            process_name: proc.name.clone(),
                            source: RuleSource::ProBalance,
                            reason: "Process moved to foreground; immediately restoring priority/cores".into(),
                            action: GovernorAction::RestoreProcess {
                                priority: restore_priority,
                                restore_cores_to_all: restore_cores,
                                restore_eco_qos: restore_eco,
                            },
                            dry_run: self.config.dry_run,
                            outcome: DecisionOutcome::Planned,
                        });
                    }
                } else {
                    let exceeds_proc_cpu =
                        proc.cpu_percent >= self.config.probalance.cpu_threshold_percent;
                    let system_busy =
                        sys_cpu >= self.config.probalance.system_cpu_trigger_percent;

                    if !state.probalance_active {
                        if exceeds_proc_cpu && system_busy {
                            state.high_cpu_streak += 1;
                            state.low_cpu_streak = 0;

                            if state.high_cpu_streak >= self.config.probalance.sustain_ticks {
                                let assign_ecores = self.config.probalance.assign_efficiency_cores
                                    && topology.is_hybrid
                                    && topology.efficiency_core_count > 0;
                                let enable_eco = self.config.probalance.enable_eco_qos;

                                state.probalance_active = true;
                                state.probalance_assigned_cores = assign_ecores;
                                state.probalance_enabled_eco = enable_eco;
                                state.high_cpu_streak = 0;

                                decisions.push(GovernorDecision {
                                    timestamp_unix_ms: now_ms,
                                    pid: Some(pid),
                                    process_name: proc.name.clone(),
                                    source: RuleSource::ProBalance,
                                    reason: format!(
                                        "Background CPU {:.1}% >= {:.1}% while System CPU {:.1}% >= {:.1}% for {} ticks",
                                        proc.cpu_percent,
                                        self.config.probalance.cpu_threshold_percent,
                                        sys_cpu,
                                        self.config.probalance.system_cpu_trigger_percent,
                                        self.config.probalance.sustain_ticks
                                    ),
                                    action: GovernorAction::RestrainProcess {
                                        priority: self.config.probalance.target_priority,
                                        core_tier: assign_ecores.then_some(CoreTierTarget::Efficiency),
                                        eco_qos: enable_eco.then_some(EcoQosTarget::Enabled),
                                    },
                                    dry_run: self.config.dry_run,
                                    outcome: DecisionOutcome::Planned,
                                });
                            }
                        } else {
                            state.high_cpu_streak = 0;
                        }
                    } else if proc.cpu_percent <= self.config.probalance.release_cpu_percent {
                        state.low_cpu_streak += 1;
                        if state.low_cpu_streak >= self.config.probalance.release_ticks {
                            let restore_priority =
                                state.saved_priority.unwrap_or(PriorityTarget::Normal);
                            let restore_cores = state.probalance_assigned_cores;
                            let restore_eco = state.probalance_enabled_eco;
                            state.probalance_active = false;
                            state.probalance_assigned_cores = false;
                            state.probalance_enabled_eco = false;
                            state.low_cpu_streak = 0;

                            decisions.push(GovernorDecision {
                                timestamp_unix_ms: now_ms,
                                pid: Some(pid),
                                process_name: proc.name.clone(),
                                source: RuleSource::ProBalance,
                                reason: format!(
                                    "CPU subsided to {:.1}% <= {:.1}% for {} ticks; restoring original settings",
                                    proc.cpu_percent,
                                    self.config.probalance.release_cpu_percent,
                                    self.config.probalance.release_ticks
                                ),
                                action: GovernorAction::RestoreProcess {
                                    priority: restore_priority,
                                    restore_cores_to_all: restore_cores,
                                    restore_eco_qos: restore_eco,
                                },
                                dry_run: self.config.dry_run,
                                outcome: DecisionOutcome::Planned,
                            });
                        }
                    } else {
                        state.low_cpu_streak = 0;
                    }
                }
            }

            // 3c. SmartTrim conditional working-set guard.
            if self.config.memory_guard.enabled
                && !exempt_trim
                && !is_fg_protected
                && mem_load >= self.config.memory_guard.system_memory_threshold_percent
            {
                let min_bytes = self
                    .config
                    .memory_guard
                    .min_process_rss_mib
                    .saturating_mul(1024 * 1024);
                let is_idle_enough =
                    proc.cpu_percent <= self.config.memory_guard.max_process_cpu_percent;

                if proc.working_set_bytes >= min_bytes && is_idle_enough {
                    let cooldown_ms = self.config.memory_guard.cooldown_secs.saturating_mul(1000);
                    let state = self.tracked.entry(proc.identity).or_default();
                    let cooldown_ok = state
                        .last_trim_ms
                        .map(|last| now_ms.saturating_sub(last) >= cooldown_ms)
                        .unwrap_or(true);

                    if cooldown_ok {
                        state.last_trim_ms = Some(now_ms);
                        decisions.push(GovernorDecision {
                            timestamp_unix_ms: now_ms,
                            pid: Some(pid),
                            process_name: proc.name.clone(),
                            source: RuleSource::MemoryGuard,
                            reason: format!(
                                "RAM load {}% >= {}%, idle background RSS {:.1} MiB >= {} MiB",
                                mem_load,
                                self.config.memory_guard.system_memory_threshold_percent,
                                proc.working_set_bytes as f64 / (1024.0 * 1024.0),
                                self.config.memory_guard.min_process_rss_mib
                            ),
                            action: GovernorAction::TrimWorkingSet {
                                rss_bytes: proc.working_set_bytes,
                                system_memory_load_percent: mem_load,
                            },
                            dry_run: self.config.dry_run,
                            outcome: DecisionOutcome::Planned,
                        });
                    }
                }
            }
        }

        // 4. Evaluate App Power Profiles (system-wide Power Plan switch + auto-restore).
        self.evaluate_power_profiles(snapshot, now_ms, &mut decisions);

        decisions
    }

    fn evaluate_power_profiles(
        &mut self,
        snapshot: &SystemSnapshot,
        now_ms: u64,
        decisions: &mut Vec<GovernorDecision>,
    ) {
        let matched = self.config.power_profiles.iter().find_map(|profile| {
            let trigger_proc = snapshot.processes.iter().find(|p| {
                p.cpu_percent >= profile.min_cpu_percent
                    && profile
                        .process_names
                        .iter()
                        .any(|pat| wildcard_match_ci(pat, &p.name))
            });
            trigger_proc.map(|p| (profile, p))
        });

        match matched {
            Some((profile, proc)) => {
                if self.active_power_profile.as_deref() != Some(profile.name.as_str()) {
                    self.active_power_profile = Some(profile.name.clone());
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: Some(proc.identity.pid),
                        process_name: proc.name.clone(),
                        source: RuleSource::PowerProfile(profile.name.clone()),
                        reason: format!(
                            "Workload `{}` active (CPU {:.1}% >= {:.1}%); switching Power Plan to {}",
                            proc.name,
                            proc.cpu_percent,
                            profile.min_cpu_percent,
                            profile.power_plan.display_name()
                        ),
                        action: GovernorAction::SwitchPowerPlan {
                            preset: profile.power_plan.clone(),
                            plan_name: profile.power_plan.display_name(),
                        },
                        dry_run: self.config.dry_run,
                        outcome: DecisionOutcome::Planned,
                    });
                }
            }
            None => {
                if let Some(prev_profile) = self.active_power_profile.take() {
                    let target_guid = self
                        .saved_power_scheme_guid
                        .take()
                        .unwrap_or_else(|| taskgov_sys::PowerSchemeGuid::BALANCED.to_string());
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: None,
                        process_name: "<system>".into(),
                        source: RuleSource::PowerProfile(prev_profile.clone()),
                        reason: format!(
                            "Power profile `{prev_profile}` workload finished; restoring previous Power Plan"
                        ),
                        action: GovernorAction::RestorePowerPlan { target_guid },
                        dry_run: self.config.dry_run,
                        outcome: DecisionOutcome::Planned,
                    });
                }
            }
        }
    }

    fn is_denylisted(&self, name: &str) -> bool {
        self.config
            .denylist
            .iter()
            .any(|pat| wildcard_match_ci(pat, name))
    }

    fn compute_foreground_protected_pids(&self, snapshot: &SystemSnapshot) -> HashSet<u32> {
        let mut protected = HashSet::new();
        let Some(fg_pid) = snapshot.sample.foreground_pid else {
            return protected;
        };
        protected.insert(fg_pid);

        if self.config.probalance.protect_foreground_app_group {
            if let Some(fg_proc) = snapshot
                .processes
                .iter()
                .find(|p| p.identity.pid == fg_pid)
            {
                let fg_name = fg_proc.name.to_ascii_lowercase();
                for p in &snapshot.processes {
                    if p.name.to_ascii_lowercase() == fg_name {
                        protected.insert(p.identity.pid);
                    }
                }
            }
        }

        protected
    }
}

/// Helper to look up `ProcessSnapshot` by PID if needed by callers.
pub fn find_process_identity(
    processes: &[ProcessSnapshot],
    pid: u32,
) -> Option<ProcessIdentity> {
    processes
        .iter()
        .find(|p| p.identity.pid == pid)
        .map(|p| p.identity)
}

#[cfg(test)]
mod tests {
    use taskgov_core::{
        CoreTierDto, CpuTopologySnapshot, LogicalCoreDto, ProcessIdentity, ProcessSnapshot,
        SelfKpiSnapshot, SystemSnapshot, SystemTelemetrySample,
    };

    use super::{GovernorAction, GovernorEngine, RuleSource};
    use crate::config::{CoreTierTarget, EcoQosTarget, GovernorConfig, PriorityTarget};

    fn hybrid_topology() -> CpuTopologySnapshot {
        CpuTopologySnapshot {
            logical_count: 12,
            is_hybrid: true,
            performance_core_count: 4,
            efficiency_core_count: 8,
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

    fn make_proc(
        pid: u32,
        name: &str,
        cpu: f32,
        rss_mib: u64,
        is_fg: bool,
    ) -> ProcessSnapshot {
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
            working_set_bytes: rss_mib * 1024 * 1024,
            peak_working_set_bytes: rss_mib * 1024 * 1024,
            private_bytes: rss_mib * 1024 * 1024,
            page_fault_count: 0,
            handle_count: 50,
            thread_count: 8,
            io_read_bytes_per_sec: 0,
            io_write_bytes_per_sec: 0,
            is_foreground: is_fg,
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
                self_kpi: SelfKpiSnapshot {
                    cpu_percent: 0.1,
                    rss_bytes: 8 * 1024 * 1024,
                    peak_rss_bytes: 8 * 1024 * 1024,
                    private_bytes: 2 * 1024 * 1024,
                    handle_count: 84,
                },
            },
            logical_cpu_count: 12,
            processes: procs,
        }
    }

    #[test]
    fn probalance_restrains_background_hog_and_restores_on_foreground_or_idle() {
        let mut cfg = GovernorConfig::default_recommended();
        cfg.rules.clear();
        cfg.power_profiles.clear();
        cfg.memory_guard.enabled = false;
        cfg.probalance.sustain_ticks = 2;
        cfg.probalance.release_ticks = 2;

        let topo = hybrid_topology();
        let mut engine = GovernorEngine::new(cfg);

        // Tick 1: hog exceeds threshold -> streak 1 (no restraint yet)
        let s1 = make_snapshot(
            1000,
            80.0,
            50,
            Some(500),
            vec![
                make_proc(500, "notepad.exe", 2.0, 40, true),
                make_proc(900, "worker.exe", 65.0, 200, false),
            ],
        );
        assert!(engine.evaluate(&s1, &topo).is_empty());

        // Tick 2: streak 2 -> Restrain onto E-cores + BelowNormal + EcoQoS
        let s2 = make_snapshot(
            2000,
            85.0,
            50,
            Some(500),
            vec![
                make_proc(500, "notepad.exe", 2.0, 40, true),
                make_proc(900, "worker.exe", 68.0, 200, false),
            ],
        );
        let d2 = engine.evaluate(&s2, &topo);
        assert_eq!(d2.len(), 1);
        assert_eq!(d2[0].source, RuleSource::ProBalance);
        assert_eq!(
            d2[0].action,
            GovernorAction::RestrainProcess {
                priority: PriorityTarget::BelowNormal,
                core_tier: Some(CoreTierTarget::Efficiency),
                eco_qos: Some(EcoQosTarget::Enabled),
            }
        );
        assert_eq!(engine.active_restraint_count(), 1);

        // Tick 3: worker.exe becomes foreground -> IMMEDIATELY restore!
        let s3 = make_snapshot(
            3000,
            80.0,
            50,
            Some(900),
            vec![
                make_proc(500, "notepad.exe", 0.5, 40, false),
                make_proc(900, "worker.exe", 68.0, 200, true),
            ],
        );
        let d3 = engine.evaluate(&s3, &topo);
        assert_eq!(d3.len(), 1);
        assert!(matches!(d3[0].action, GovernorAction::RestoreProcess { .. }));
        assert_eq!(engine.active_restraint_count(), 0);
    }

    #[test]
    fn denylist_and_foreground_app_group_are_never_restrained() {
        let mut cfg = GovernorConfig::default_recommended();
        cfg.rules.clear();
        cfg.power_profiles.clear();
        cfg.memory_guard.enabled = false;
        cfg.probalance.sustain_ticks = 1;

        let topo = hybrid_topology();
        let mut engine = GovernorEngine::new(cfg);

        // dwm.exe is denylisted; chrome.exe PID 601 shares exe name with foreground chrome.exe PID 600.
        let snap = make_snapshot(
            1000,
            90.0,
            60,
            Some(600),
            vec![
                make_proc(100, "dwm.exe", 40.0, 120, false),
                make_proc(600, "chrome.exe", 5.0, 300, true),
                make_proc(601, "chrome.exe", 45.0, 500, false),
            ],
        );
        let decisions = engine.evaluate(&snap, &topo);
        assert!(decisions.is_empty(), "protected processes must not be restrained: {decisions:?}");
    }

    #[test]
    fn smart_trim_respects_memory_threshold_idle_cpu_and_cooldown() {
        let mut cfg = GovernorConfig::default_recommended();
        cfg.rules.clear();
        cfg.power_profiles.clear();
        cfg.probalance.enabled = false;
        cfg.memory_guard.enabled = true;
        cfg.memory_guard.system_memory_threshold_percent = 85;
        cfg.memory_guard.min_process_rss_mib = 256;
        cfg.memory_guard.max_process_cpu_percent = 2.0;
        cfg.memory_guard.cooldown_secs = 120;

        let topo = hybrid_topology();
        let mut engine = GovernorEngine::new(cfg);

        // RAM 80% (< 85%): should not trim.
        let low_ram = make_snapshot(
            10_000,
            10.0,
            80,
            Some(10),
            vec![
                make_proc(10, "Code.exe", 1.0, 500, true),
                make_proc(20, "slack.exe", 0.2, 400, false),
            ],
        );
        assert!(engine.evaluate(&low_ram, &topo).is_empty());

        // RAM 90%: idle background slack.exe (400 MiB) trimmed; busy app (15% CPU) skipped.
        let high_ram = make_snapshot(
            20_000,
            25.0,
            90,
            Some(10),
            vec![
                make_proc(10, "Code.exe", 1.0, 500, true),
                make_proc(20, "slack.exe", 0.2, 400, false),
                make_proc(30, "active.exe", 15.0, 600, false),
            ],
        );
        let d1 = engine.evaluate(&high_ram, &topo);
        assert_eq!(d1.len(), 1);
        assert_eq!(d1[0].pid, Some(20));
        assert!(matches!(d1[0].action, GovernorAction::TrimWorkingSet { .. }));

        // 30s later (still inside 120s cooldown): must NOT re-trim slack.exe.
        let within_cooldown = make_snapshot(
            50_000,
            25.0,
            91,
            Some(10),
            vec![
                make_proc(10, "Code.exe", 1.0, 500, true),
                make_proc(20, "slack.exe", 0.2, 400, false),
            ],
        );
        assert!(engine.evaluate(&within_cooldown, &topo).is_empty());

        // 130s after first trim: cooldown expired -> allowed again.
        let after_cooldown = make_snapshot(
            150_000,
            25.0,
            91,
            Some(10),
            vec![
                make_proc(10, "Code.exe", 1.0, 500, true),
                make_proc(20, "slack.exe", 0.2, 400, false),
            ],
        );
        assert_eq!(engine.evaluate(&after_cooldown, &topo).len(), 1);
    }

    #[test]
    fn access_denied_backoff_suppresses_retries_until_expiry() {
        let mut cfg = GovernorConfig::default_recommended();
        cfg.rules.clear();
        cfg.power_profiles.clear();
        cfg.memory_guard.enabled = false;
        cfg.probalance.sustain_ticks = 1;
        cfg.access_denied_backoff_secs = 60;

        let topo = hybrid_topology();
        let mut engine = GovernorEngine::new(cfg);

        let proc_id = ProcessIdentity {
            pid: 777,
            creation_time_100ns: 1777,
        };
        engine.record_access_denied(proc_id, 10_000);

        let snap_during = make_snapshot(
            40_000,
            90.0,
            50,
            Some(10),
            vec![
                make_proc(10, "fg.exe", 1.0, 50, true),
                make_proc(777, "protected_game.exe", 75.0, 800, false),
            ],
        );
        assert!(engine.evaluate(&snap_during, &topo).is_empty());

        let snap_after = make_snapshot(
            75_000,
            90.0,
            50,
            Some(10),
            vec![
                make_proc(10, "fg.exe", 1.0, 50, true),
                make_proc(777, "protected_game.exe", 75.0, 800, false),
            ],
        );
        assert_eq!(engine.evaluate(&snap_after, &topo).len(), 1);
    }
}
