//! Pure, deterministic Resource Governor decision engine (zero Win32 I/O).
//!
//! Combines:
//! - Typestate FSM (`ProcessGovState` with `PendingRestore` & `enforced_level`) closing B2-B5 & M1,
//! - Wait-Chain-Aware Userspace Priority Inheritance (`uPIP-WCT`) + bounded sticky lease,
//! - Conformal empirical latency gating across `L0 < L1 < L2 < L3`,
//! - Refault-Aware SmartTrim (`MemoryGuard v2`) with post-execution confirmation (`M5`),
//! - Separated Preview vs Enforced Power Plan tracking (`B6`).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use taskgov_core::{CpuTopologySnapshot, ProcessIdentity, ProcessSnapshot, SystemSnapshot};

use crate::config::{
    wildcard_match_ci, CoreTierTarget, EcoQosTarget, GovernorConfig, PowerPlanPreset,
    PriorityTarget,
};
use crate::fsm::{
    step_probalance_fsm, FsmCommand, FsmTickInput, ProcessGovState, ProtectionReason,
    RestraintLevel, SavedProcessSnapshot,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSource {
    ProBalance,
    WctPriorityInheritance,
    WctDeadlockDetector,
    StaticRule(String),
    MemoryGuard,
    PowerProfile(String),
    ShutdownRestore,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GovernorAction {
    RestrainProcess {
        level: RestraintLevel,
        priority: PriorityTarget,
        core_tier: Option<CoreTierTarget>,
        eco_qos: Option<EcoQosTarget>,
    },
    RestoreProcess {
        priority: PriorityTarget,
        restore_cpu_sets: Option<Vec<u32>>,
        #[serde(default)]
        restore_affinity_mask: Option<usize>,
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
    RefaultBackoff {
        page_fault_rate_per_sec: f64,
        next_cooldown_secs: u64,
    },
    ReportDeadlockCycle {
        foreground_pid: u32,
        involved_pid: u32,
    },
    SwitchPowerPlan {
        preset: PowerPlanPreset,
        plan_name: String,
    },
    RestorePowerPlan {
        target_guid: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOutcome {
    Planned,
    DryRunLogged,
    Applied,
    DiagnosticOnly,
    AccessDeniedBackoff,
    IdentityMismatchSkipped,
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernorDecision {
    pub timestamp_unix_ms: u64,
    pub pid: Option<u32>,
    #[serde(default)]
    pub identity: Option<ProcessIdentity>,
    pub process_name: String,
    pub source: RuleSource,
    pub reason: String,
    pub action: GovernorAction,
    pub dry_run: bool,
    pub outcome: DecisionOutcome,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TrackedProcessEntry {
    pub(crate) fsm: ProcessGovState,
    /// True pre-TaskGov OS state captured on the VERY FIRST enforced mutation (whether from
    /// StaticRule or ProBalance) and preserved across composed mutations until full restore (`B5`).
    pub(crate) original_os_snapshot: Option<SavedProcessSnapshot>,
    /// Separate backoff window for retry suppression on ALREADY-ENFORCED processes so
    /// `ERROR_ACCESS_DENIED` on an escalation/trim never wipes `fsm` or `original_os_snapshot` (`B3`).
    pub(crate) retry_backoff_until_ms: Option<u64>,
    /// Whether the process was already protected (FG/WCT) when `retry_backoff_until_ms` was set (`B3`).
    pub(crate) retry_backoff_was_protected: bool,
    pub(crate) last_tick_protected: bool,
    pub(crate) static_rule_applied: Option<String>,
    pub(crate) static_rule_enforced_on_os: bool,
    pub(crate) static_rule_is_throttling: bool,
    pub(crate) static_pending_restore: bool,
    pub(crate) static_assigned_cores: bool,
    pub(crate) static_enabled_eco: bool,
    pub(crate) last_trim_ms: Option<u64>,
    pub(crate) last_trim_preview_ms: Option<u64>,
    pub(crate) refault_backoff_exp: u32,
    pub(crate) refault_recorded_for_last_trim: bool,
    pub(crate) deadlock_reported: bool,
    pub(crate) upip_lease_until_ms: Option<u64>,
}

pub struct GovernorEngine {
    pub(crate) config: GovernorConfig,
    pub(crate) tracked: HashMap<ProcessIdentity, TrackedProcessEntry>,
    pub(crate) preview_power_profile: Option<String>,
    pub(crate) enforced_power_profile: Option<String>,
    pub(crate) saved_power_scheme_guid: Option<String>,
    self_pid: u32,
}

impl GovernorEngine {
    pub fn new(config: GovernorConfig) -> Self {
        Self {
            config,
            tracked: HashMap::with_capacity(256),
            preview_power_profile: None,
            enforced_power_profile: None,
            saved_power_scheme_guid: None,
            self_pid: std::process::id(),
        }
    }

    pub fn with_self_pid(config: GovernorConfig, self_pid: u32) -> Self {
        Self {
            self_pid,
            ..Self::new(config)
        }
    }

    pub fn config(&self) -> &GovernorConfig {
        &self.config
    }

    pub fn set_dry_run(&mut self, dry_run: bool) {
        self.config.dry_run = dry_run;
    }

    /// Commits a successful OS restraint execution onto the FSM (`M1`, `B5`).
    /// Always records confirmed OS enforcement even if another action in the same tick
    /// mutated `entry.fsm`, so confirmed OS mutations can NEVER become untracked!
    pub fn confirm_restraint_enforced(
        &mut self,
        id: ProcessIdentity,
        applied_level: RestraintLevel,
        saved: SavedProcessSnapshot,
        applied_cores: bool,
        applied_eco: bool,
    ) {
        let entry = self.tracked.entry(id).or_default();
        if entry.original_os_snapshot.is_none() {
            entry.original_os_snapshot = Some(saved.clone());
        }
        let canonical = entry.original_os_snapshot.clone().unwrap_or(saved);
        let (prev_cores, prev_eco, prev_low) = match &entry.fsm {
            ProcessGovState::Restrained {
                assigned_cores,
                enabled_eco,
                low_cpu_streak,
                ..
            } => (*assigned_cores, *enabled_eco, *low_cpu_streak),
            ProcessGovState::PendingRestore {
                assigned_cores,
                enabled_eco,
                ..
            } => (*assigned_cores, *enabled_eco, 0),
            _ => (false, false, 0),
        };
        entry.fsm = ProcessGovState::Restrained {
            level: applied_level,
            enforced_level: applied_level,
            enforced_on_os: true,
            assigned_cores: prev_cores || applied_cores,
            enabled_eco: prev_eco || applied_eco,
            low_cpu_streak: prev_low,
            saved: Some(canonical),
        };
    }

    /// Transitions a process whose transactional rollback partially failed into `PendingRestore`
    /// carrying its exact pre-mutation snapshot so subsequent ticks and shutdown recover it (`B1`).
    pub fn record_partial_rollback_pending_restore(
        &mut self,
        id: ProcessIdentity,
        saved: SavedProcessSnapshot,
        applied_cores: bool,
        applied_eco: bool,
    ) {
        let entry = self.tracked.entry(id).or_default();
        if entry.original_os_snapshot.is_none() {
            entry.original_os_snapshot = Some(saved.clone());
        } else if let (Some(orig), Some(aff)) = (&mut entry.original_os_snapshot, saved.affinity_mask)
        {
            orig.affinity_mask.get_or_insert(aff);
        }
        let canonical = entry.original_os_snapshot.clone().unwrap_or(saved);
        let prev_level = entry.fsm.enforced_level();
        let (prev_cores, prev_eco) = match &entry.fsm {
            ProcessGovState::Restrained {
                assigned_cores,
                enabled_eco,
                ..
            }
            | ProcessGovState::PendingRestore {
                assigned_cores,
                enabled_eco,
                ..
            } => (*assigned_cores, *enabled_eco),
            _ => (false, false),
        };
        entry.fsm = ProcessGovState::PendingRestore {
            enforced_level: if prev_level == RestraintLevel::L0Unrestricted {
                RestraintLevel::L1PriorityOnly
            } else {
                prev_level
            },
            assigned_cores: prev_cores || applied_cores,
            enabled_eco: prev_eco || applied_eco,
            saved: Some(canonical),
        };
    }

    /// Commits a successful OS static rule execution (`B5`, `M2`).
    pub fn confirm_static_rule_enforced(
        &mut self,
        id: ProcessIdentity,
        rule_name: String,
        saved: SavedProcessSnapshot,
        assigned_cores: bool,
        enabled_eco: bool,
        is_throttling: bool,
    ) {
        let entry = self.tracked.entry(id).or_default();
        if entry.original_os_snapshot.is_none() {
            entry.original_os_snapshot = Some(saved);
        } else if let (Some(orig), Some(aff)) = (&mut entry.original_os_snapshot, saved.affinity_mask)
        {
            orig.affinity_mask.get_or_insert(aff);
        }
        entry.static_rule_applied = Some(rule_name);
        entry.static_rule_enforced_on_os = true;
        entry.static_rule_is_throttling |= is_throttling;
        entry.static_pending_restore = false;
        entry.static_assigned_cores |= assigned_cores;
        entry.static_enabled_eco |= enabled_eco;
    }

    /// Commits a confirmed OS restoration (or process exit / PID recycle) and clears
    /// `PendingRestore` and static-rule enforcement flags (`B4`, `B5`).
    pub fn confirm_restore_completed(&mut self, id: ProcessIdentity) {
        if let Some(entry) = self.tracked.get_mut(&id) {
            entry.fsm = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
            entry.static_rule_enforced_on_os = false;
            entry.static_rule_is_throttling = false;
            entry.static_pending_restore = false;
            entry.static_rule_applied = None;
            entry.static_assigned_cores = false;
            entry.static_enabled_eco = false;
            entry.original_os_snapshot = None;
            entry.retry_backoff_until_ms = None;
            entry.retry_backoff_was_protected = false;
        }
    }

    /// Commits a successful OS working-set trim timestamp so Dry-Run and failed trims never
    /// consume real cooldowns or fabricate refault spikes (`M5`).
    pub fn confirm_trim_enforced(&mut self, id: ProcessIdentity, now_ms: u64) {
        let entry = self.tracked.entry(id).or_default();
        entry.last_trim_ms = Some(now_ms);
        entry.refault_recorded_for_last_trim = false;
    }

    /// Reverts an attempted restraint if OS actuation failed: if never enforced, returns to
    /// `Unrestrained`; if already enforced at a lower level, restores planned `level` back to
    /// confirmed `enforced_level` (`M1`).
    pub fn rollback_failed_restraint(&mut self, id: ProcessIdentity) {
        if let Some(entry) = self.tracked.get_mut(&id) {
            match &mut entry.fsm {
                ProcessGovState::Restrained {
                    enforced_on_os: false,
                    ..
                } => {
                    entry.fsm = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
                }
                ProcessGovState::Restrained {
                    level,
                    enforced_level,
                    enforced_on_os: true,
                    ..
                } => {
                    *level = *enforced_level;
                }
                _ => {}
            }
        }
    }

    pub fn saved_power_scheme_guid(&self) -> Option<&str> {
        self.saved_power_scheme_guid.as_deref()
    }

    /// Commits an enforced Power Plan switch ONLY after `PowerSetActiveScheme` succeeded
    /// AND a verified rollback GUID was captured beforehand (`B6`).
    pub fn confirm_power_plan_enforced(&mut self, profile_name: String, prev_guid: String) {
        if self.saved_power_scheme_guid.is_none() {
            self.saved_power_scheme_guid = Some(prev_guid);
        }
        self.enforced_power_profile = Some(profile_name.clone());
        self.preview_power_profile = Some(profile_name);
    }

    /// Clears saved Power Plan state ONLY after `PowerSetActiveScheme` restore succeeded (`B6`).
    pub fn confirm_power_plan_restored(&mut self) {
        self.saved_power_scheme_guid = None;
        self.enforced_power_profile = None;
        self.preview_power_profile = None;
    }

    /// Suppresses further mutating attempts after `ERROR_ACCESS_DENIED`.
    /// NEVER destroys existing enforced FSM state or `original_os_snapshot` (`B3`).
    pub fn record_access_denied(&mut self, id: ProcessIdentity, now_ms: u64) {
        let backoff_ms = self.config.access_denied_backoff_secs.saturating_mul(1000);
        let until_ms = now_ms.saturating_add(backoff_ms);
        let entry = self.tracked.entry(id).or_default();

        if entry.fsm.is_enforced_on_os()
            || entry.static_rule_enforced_on_os
            || entry.static_pending_restore
        {
            entry.retry_backoff_until_ms = Some(until_ms);
            entry.retry_backoff_was_protected = entry.last_tick_protected;
            return;
        }

        let prev_attempts = match entry.fsm {
            ProcessGovState::AccessDeniedBackoff { attempts, .. } => attempts,
            _ => 0,
        };
        entry.fsm = ProcessGovState::AccessDeniedBackoff {
            until_ms,
            attempts: prev_attempts.saturating_add(1),
        };
    }

    pub fn active_restraint_count(&self) -> usize {
        self.tracked
            .values()
            .filter(|e| e.fsm.is_restrained() || e.fsm.is_pending_restore())
            .count()
    }

    pub fn enforced_restraint_count(&self) -> usize {
        self.tracked
            .values()
            .filter(|e| e.fsm.is_enforced_on_os())
            .count()
    }

    pub fn static_enforced_count(&self) -> usize {
        self.tracked
            .values()
            .filter(|e| e.static_rule_enforced_on_os || e.static_pending_restore)
            .count()
    }

    /// Returns `true` if ANY OS state is currently enforced (ProBalance, StaticRule, or PowerPlan).
    pub fn has_any_enforced_os_state(&self) -> bool {
        self.enforced_restraint_count() > 0
            || self.static_enforced_count() > 0
            || self.enforced_power_profile.is_some()
            || self.saved_power_scheme_guid.is_some()
    }

    /// Returns `true` if ProBalance or StaticRule governance is active so WCT sampling stays armed.
    pub fn has_any_active_governance(&self) -> bool {
        self.active_restraint_count() > 0 || self.static_enforced_count() > 0
    }

    pub fn has_pending_restore(&self, id: ProcessIdentity) -> bool {
        self.tracked
            .get(&id)
            .map(|e| e.fsm.is_pending_restore() || e.static_pending_restore)
            .unwrap_or(false)
    }

    pub fn process_restraint_level(&self, id: ProcessIdentity) -> RestraintLevel {
        self.tracked
            .get(&id)
            .map(|e| e.fsm.restraint_level())
            .unwrap_or(RestraintLevel::L0Unrestricted)
    }

    pub fn process_enforced_level(&self, id: ProcessIdentity) -> RestraintLevel {
        self.tracked
            .get(&id)
            .map(|e| e.fsm.enforced_level())
            .unwrap_or(RestraintLevel::L0Unrestricted)
    }

    pub fn process_refault_backoff_exp(&self, id: ProcessIdentity) -> u32 {
        self.tracked
            .get(&id)
            .map(|e| e.refault_backoff_exp)
            .unwrap_or(0)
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

        // 2. Refresh/revoke bounded uPIP-WCT sticky leases and reset cleared deadlock alerts (`m5`).
        let dead_set: HashSet<u32> = snapshot
            .wct_dependency
            .deadlock_cycle_pids
            .iter()
            .copied()
            .collect();
        for (id, entry) in &mut self.tracked {
            if entry.deadlock_reported && !dead_set.contains(&id.pid) {
                entry.deadlock_reported = false;
            }
        }

        if self.config.probalance.enable_wct_priority_inheritance {
            let lease_ms = self.config.probalance.upip_lease_secs.saturating_mul(1000);
            for &blocker_pid in &snapshot.wct_dependency.acyclic_blocker_pids {
                if let Some(proc) = snapshot.processes.iter().find(|p| p.identity.pid == blocker_pid)
                {
                    let entry = self.tracked.entry(proc.identity).or_default();
                    entry.upip_lease_until_ms = Some(now_ms.saturating_add(lease_ms));
                }
            }
            for &dead_pid in &snapshot.wct_dependency.deadlock_cycle_pids {
                if let Some(proc) = snapshot.processes.iter().find(|p| p.identity.pid == dead_pid) {
                    if let Some(entry) = self.tracked.get_mut(&proc.identity) {
                        entry.upip_lease_until_ms = None;
                    }
                }
            }
        }

        let protected_map = self.compute_protected_pids(snapshot, now_ms);

        // 2b. Surface confirmed Windows WCT deadlock cycles as diagnostic alerts (never boost!).
        if self.config.probalance.enable_wct_priority_inheritance {
            if let Some(fg_pid) = snapshot.wct_dependency.foreground_pid {
                for &dead_pid in &snapshot.wct_dependency.deadlock_cycle_pids {
                    if let Some(proc) = snapshot.processes.iter().find(|p| p.identity.pid == dead_pid)
                    {
                        let entry = self.tracked.entry(proc.identity).or_default();
                        if !entry.deadlock_reported {
                            entry.deadlock_reported = true;
                            decisions.push(GovernorDecision {
                                timestamp_unix_ms: now_ms,
                                pid: Some(dead_pid),
                                identity: Some(proc.identity),
                                process_name: proc.name.clone(),
                                source: RuleSource::WctDeadlockDetector,
                                reason: format!(
                                    "WCT detected deadlock cycle involving foreground PID {fg_pid} and PID {dead_pid}; withheld uPIP boost"
                                ),
                                action: GovernorAction::ReportDeadlockCycle {
                                    foreground_pid: fg_pid,
                                    involved_pid: dead_pid,
                                },
                                dry_run: self.config.dry_run,
                                outcome: DecisionOutcome::DiagnosticOnly,
                            });
                        }
                    }
                }
            }
        }

        let sys_cpu = snapshot.sample.total_cpu_percent;
        let mem_load = snapshot.sample.memory_load_percent;
        let budget_ms = self.config.probalance.latency_budget_ms;
        let latency_pressure = snapshot
            .sample
            .conformal_latency
            .map(|cf| {
                (cf.pressure_exceeded || cf.conformal_upper_ms > budget_ms)
                    && cf.latest_jitter_ms > budget_ms
            })
            .unwrap_or(sys_cpu >= self.config.probalance.system_cpu_trigger_percent);

        let target_level =
            RestraintLevel::target_for(&self.config.probalance, topology, latency_pressure);
        let (target_core_tier, target_eco_qos) =
            target_level.actuator_targets(&self.config.probalance, topology);

        // 3. Evaluate per-process policies: Static Rules, ProBalance FSM, and Refault-Aware SmartTrim.
        for proc in &snapshot.processes {
            let pid = proc.identity.pid;
            if pid == 0 || pid == 4 || pid == self.self_pid || self.is_denylisted(&proc.name) {
                continue;
            }

            let matched_rule = self
                .config
                .rules
                .iter()
                .find(|r| r.match_names.iter().any(|pat| wildcard_match_ci(pat, &proc.name)))
                .cloned();

            let exempt_probalance = matched_rule
                .as_ref()
                .map(|r| r.exempt_from_probalance)
                .unwrap_or(false);
            let exempt_trim = matched_rule
                .as_ref()
                .map(|r| r.exempt_from_trim)
                .unwrap_or(false);

            let raw_protection = protected_map.get(&pid).copied();
            let is_throttling_rule = matched_rule
                .as_ref()
                .map(|r| {
                    matches!(r.priority, Some(PriorityTarget::Idle | PriorityTarget::BelowNormal))
                        || matches!(r.eco_qos, Some(EcoQosTarget::Enabled))
                        || matches!(
                            r.core_tier,
                            Some(CoreTierTarget::Efficiency | CoreTierTarget::BackgroundPool)
                        )
                        || r.affinity_mask.is_some()
                })
                .unwrap_or(false);
            let protection = match raw_protection {
                Some(ProtectionReason::ForegroundSubtree) if is_throttling_rule => None,
                other => other,
            };
            // B3: Use EFFECTIVE protection (post-throttling-rule resolution) for backoff history
            // so a foreground descendant subject to a compiler rule still breaks backoff immediately
            // if it later becomes the actual ForegroundWindow or a WctBlocker!
            let is_effectively_protected = protection.is_some();

            if let Some(entry) = self.tracked.get_mut(&proc.identity) {
                if entry.fsm.is_backed_off(now_ms) {
                    continue;
                }
                if entry
                    .retry_backoff_until_ms
                    .map(|until| now_ms < until)
                    .unwrap_or(false)
                {
                    if is_effectively_protected && !entry.retry_backoff_was_protected {
                        entry.retry_backoff_until_ms = None;
                    } else {
                        continue;
                    }
                }
                entry.last_tick_protected = is_effectively_protected;

                // STRICT RESTORATION PRECEDENCE (`B1`, `B4`, `B5`):
                // Any outstanding OS restoration (`PendingRestore` from ProBalance or
                // `PartialRollbackFailed`, OR `static_pending_restore`) ALWAYS takes strict
                // priority over new static-rule applications, new ProBalance restraints, and
                // MemoryGuard — even when ProBalance is disabled or exempt!
                if entry.fsm.is_pending_restore() || entry.static_pending_restore {
                    let (fsm_cores, fsm_eco, fsm_saved) = match &entry.fsm {
                        ProcessGovState::PendingRestore {
                            assigned_cores,
                            enabled_eco,
                            saved,
                            ..
                        }
                        | ProcessGovState::Restrained {
                            assigned_cores,
                            enabled_eco,
                            saved,
                            ..
                        } => (*assigned_cores, *enabled_eco, saved.clone()),
                        _ => (false, false, None),
                    };
                    let canonical = entry.original_os_snapshot.clone().or(fsm_saved);
                    let (source, reason) = if protection == Some(ProtectionReason::WctBlocker) {
                        (
                            RuleSource::WctPriorityInheritance,
                            "Pending OS restoration (uPIP-WCT priority)".into(),
                        )
                    } else {
                        (
                            RuleSource::ProBalance,
                            "Retrying pending OS restoration before any further mutation".into(),
                        )
                    };
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: Some(pid),
                        identity: Some(proc.identity),
                        process_name: proc.name.clone(),
                        source,
                        reason,
                        action: GovernorAction::RestoreProcess {
                            priority: canonical
                                .as_ref()
                                .map(|s| s.priority)
                                .unwrap_or(PriorityTarget::Normal),
                            restore_cpu_sets: canonical
                                .as_ref()
                                .map(|s| s.default_cpu_sets.clone()),
                            restore_affinity_mask: canonical.and_then(|s| s.affinity_mask),
                            restore_cores_to_all: fsm_cores || entry.static_assigned_cores,
                            restore_eco_qos: fsm_eco || entry.static_enabled_eco,
                        },
                        dry_run: false,
                        outcome: DecisionOutcome::Planned,
                    });
                    continue;
                }
            }

            // 3a. Static declarative rules (suppress throttling on protected FG/WCT;
            // stickily retry restoration via `static_pending_restore` until confirmed: B4, M2).
            let strong_protection = matches!(
                protection,
                Some(
                    ProtectionReason::WctBlocker
                        | ProtectionReason::ForegroundWindow
                        | ProtectionReason::ForegroundAppGroup
                )
            );
            let static_blocked_by_protection = is_throttling_rule && strong_protection;

            if let Some(entry) = self.tracked.get_mut(&proc.identity) {
                if entry.static_rule_enforced_on_os
                    && entry.static_rule_is_throttling
                    && strong_protection
                    && !entry.fsm.is_enforced_on_os()
                {
                    entry.static_pending_restore = true;
                    let orig = entry.original_os_snapshot.clone();
                    let (source, reason) = if protection == Some(ProtectionReason::WctBlocker) {
                        (
                            RuleSource::WctPriorityInheritance,
                            "uPIP-WCT: releasing enforced throttling static rule on foreground blocker"
                                .into(),
                        )
                    } else {
                        (
                            RuleSource::ProBalance,
                            "Protected process: releasing enforced throttling static rule".into(),
                        )
                    };
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: Some(pid),
                        identity: Some(proc.identity),
                        process_name: proc.name.clone(),
                        source,
                        reason,
                        action: GovernorAction::RestoreProcess {
                            priority: orig
                                .as_ref()
                                .map(|s| s.priority)
                                .unwrap_or(PriorityTarget::Normal),
                            restore_cpu_sets: orig.as_ref().map(|s| s.default_cpu_sets.clone()),
                            restore_affinity_mask: orig.and_then(|s| s.affinity_mask),
                            restore_cores_to_all: entry.static_assigned_cores,
                            restore_eco_qos: entry.static_enabled_eco,
                        },
                        dry_run: false,
                        outcome: DecisionOutcome::Planned,
                    });
                    continue;
                }
            }

            // 3a. Typestate ProBalance + uPIP-WCT + Conformal Lattice FSM FIRST so a fresh
            // real OS restoration (`must_restore_os == true`) immediately `continue`s and can
            // NEVER share a tick with `ApplyStaticRule` (`B5`) or `MemoryGuard` (`B4`)!
            if self.config.probalance.enabled && !exempt_probalance {
                let entry = self.tracked.entry(proc.identity).or_default();
                entry.last_tick_protected = is_effectively_protected;
                let cmd = step_probalance_fsm(
                    &mut entry.fsm,
                    FsmTickInput {
                        now_ms,
                        dry_run: self.config.dry_run,
                        protection,
                        exceeds_proc_cpu: proc.cpu_percent
                            >= self.config.probalance.cpu_threshold_percent,
                        system_busy: sys_cpu >= self.config.probalance.system_cpu_trigger_percent,
                        below_release_cpu: proc.cpu_percent
                            <= self.config.probalance.release_cpu_percent,
                        target_level,
                        assign_cores: target_core_tier.is_some(),
                        enable_eco: target_eco_qos.is_some(),
                        sustain_ticks: self.config.probalance.sustain_ticks,
                        release_ticks: self.config.probalance.release_ticks,
                    },
                );

                match cmd {
                    FsmCommand::None => {}
                    FsmCommand::Restrain {
                        level,
                        escalation,
                        dry_run_reconcile,
                    } => {
                        let tag = if dry_run_reconcile {
                            "Enforce reconciliation"
                        } else if escalation {
                            "Conformal latency escalation"
                        } else {
                            "Sustained background hog"
                        };
                        decisions.push(GovernorDecision {
                            timestamp_unix_ms: now_ms,
                            pid: Some(pid),
                            identity: Some(proc.identity),
                            process_name: proc.name.clone(),
                            source: RuleSource::ProBalance,
                            reason: format!(
                                "{tag} -> {level:?} (proc {:.1}% >= {:.1}%, sys {:.1}%, partition={:?})",
                                proc.cpu_percent,
                                self.config.probalance.cpu_threshold_percent,
                                sys_cpu,
                                topology.partition.mode
                            ),
                            action: GovernorAction::RestrainProcess {
                                level,
                                priority: self.config.probalance.target_priority,
                                core_tier: target_core_tier,
                                eco_qos: target_eco_qos,
                            },
                            dry_run: self.config.dry_run,
                            outcome: DecisionOutcome::Planned,
                        });
                    }
                    FsmCommand::Restore {
                        saved,
                        restore_cores,
                        restore_eco,
                        must_restore_os,
                        immediate_protection,
                    } => {
                        let (source, reason) = match immediate_protection {
                            Some(ProtectionReason::WctBlocker) => (
                                RuleSource::WctPriorityInheritance,
                                "uPIP-WCT: process is transitively blocking foreground; immediately restoring saved state".into(),
                            ),
                            Some(other) => (
                                RuleSource::ProBalance,
                                format!("Protected ({other:?}); immediately restoring saved state"),
                            ),
                            None => (
                                RuleSource::ProBalance,
                                format!(
                                    "CPU subsided to {:.1}% <= {:.1}% for {} ticks; restoring saved settings",
                                    proc.cpu_percent,
                                    self.config.probalance.release_cpu_percent,
                                    self.config.probalance.release_ticks
                                ),
                            ),
                        };
                        let canonical = entry.original_os_snapshot.clone().or(saved);
                        let restore_priority = canonical
                            .as_ref()
                            .map(|s| s.priority)
                            .unwrap_or(PriorityTarget::Normal);
                        let restore_cpu_sets =
                            canonical.as_ref().map(|s| s.default_cpu_sets.clone());
                        let restore_aff = canonical.and_then(|s| s.affinity_mask);
                        decisions.push(GovernorDecision {
                            timestamp_unix_ms: now_ms,
                            pid: Some(pid),
                            identity: Some(proc.identity),
                            process_name: proc.name.clone(),
                            source,
                            reason,
                            action: GovernorAction::RestoreProcess {
                                priority: restore_priority,
                                restore_cpu_sets,
                                restore_affinity_mask: restore_aff,
                                restore_cores_to_all: restore_cores || entry.static_assigned_cores,
                                restore_eco_qos: restore_eco || entry.static_enabled_eco,
                            },
                            // B2 FIX: NEVER touch the OS unless `must_restore_os == true`!
                            // Conversely, if `must_restore_os == true`, ALWAYS restore even under Dry-Run!
                            dry_run: !must_restore_os,
                            outcome: DecisionOutcome::Planned,
                        });
                        if must_restore_os {
                            continue;
                        }
                    }
                }
            }

            // 3b. Static declarative rules (runs only when no real OS restoration occurred this tick).
            if let Some(rule) = matched_rule {
                let effective_tier = rule.core_tier.filter(|tier| match tier {
                    CoreTierTarget::All => true,
                    CoreTierTarget::Efficiency => topology.is_hybrid,
                    CoreTierTarget::Performance => {
                        topology.is_hybrid || !topology.partition.interactive_core_ids.is_empty()
                    }
                    CoreTierTarget::BackgroundPool => {
                        !topology.partition.background_pool_ids.is_empty()
                    }
                });
                let has_action = rule.priority.is_some()
                    || effective_tier.is_some()
                    || rule.affinity_mask.is_some()
                    || rule.eco_qos.is_some();

                if has_action && !static_blocked_by_protection {
                    let entry = self.tracked.entry(proc.identity).or_default();
                    entry.last_tick_protected = is_effectively_protected;
                    let already_satisfied = entry.static_rule_applied.as_deref()
                        == Some(rule.name.as_str())
                        && (self.config.dry_run || entry.static_rule_enforced_on_os);

                    if !already_satisfied {
                        if self.config.dry_run {
                            entry.static_rule_applied = Some(rule.name.clone());
                        }
                        decisions.push(GovernorDecision {
                            timestamp_unix_ms: now_ms,
                            pid: Some(pid),
                            identity: Some(proc.identity),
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

            // 3c. Refault-Aware SmartTrim (`MemoryGuard v2`).
            if self.config.memory_guard.enabled && !exempt_trim && protection.is_none() {
                self.evaluate_memory_guard(proc, now_ms, mem_load, &mut decisions);
            }
        }

        // 4. Evaluate App Power Profiles.
        self.evaluate_power_profiles(snapshot, now_ms, &mut decisions);

        decisions
    }
}

pub fn find_process_identity(
    processes: &[ProcessSnapshot],
    pid: u32,
) -> Option<ProcessIdentity> {
    processes
        .iter()
        .find(|p| p.identity.pid == pid)
        .map(|p| p.identity)
}
