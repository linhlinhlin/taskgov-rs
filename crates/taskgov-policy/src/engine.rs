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
use taskgov_core::{
    CpuTopologySnapshot, LatencyClass, ProcessIdentity, ProcessSnapshot, SystemSnapshot,
};

use crate::config::{
    wildcard_match_ci, CoreTierTarget, EcoQosTarget, GovernorConfig, PowerPlanPreset,
    PriorityTarget,
};
use crate::engine_subsystems::{build_restore_action, clear_entry_os_state, has_remaining_os_work};
use crate::fsm::{
    step_probalance_fsm, FsmCommand, FsmTickInput, ProcessGovState, ProtectionReason,
    ResourceOwnership, RestraintLevel, SavedProcessSnapshot,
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
    ManualUser,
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
        #[serde(default)]
        memory_priority: Option<u8>,
        #[serde(default)]
        io_priority: Option<u8>,
    },
    RestoreProcess {
        priority: PriorityTarget,
        restore_cpu_sets: Option<Vec<u32>>,
        #[serde(default)]
        restore_affinity_mask: Option<usize>,
        #[serde(default)]
        restore_power_throttling: Option<(u32, u32)>,
        #[serde(default)]
        restore_memory_priority: Option<u8>,
        #[serde(default)]
        restore_io_priority: Option<u8>,
        #[serde(default)]
        restore_mask: ResourceOwnership,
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
    TerminateProcess,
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
    /// Highest protection urgency active when `retry_backoff_until_ms` was recorded (`B03`).
    pub(crate) retry_backoff_protection_urgency: u8,
    pub(crate) last_tick_protection_urgency: u8,
    /// `true` once an externally promoted `Realtime` priority is observed while enforced (`B02`).
    pub(crate) preserve_external_realtime: bool,
    pub(crate) static_rule_applied: Option<String>,
    pub(crate) static_rule_enforced_on_os: bool,
    pub(crate) static_rule_is_throttling: bool,
    pub(crate) static_pending_restore: bool,
    pub(crate) static_mutated: ResourceOwnership,
    pub(crate) last_trim_ms: Option<u64>,
    pub(crate) last_trim_preview_ms: Option<u64>,
    pub(crate) refault_backoff_exp: u32,
    pub(crate) refault_recorded_for_last_trim: bool,
    pub(crate) deadlock_reported: bool,
    pub(crate) upip_lease_until_ms: Option<u64>,
}

#[derive(Debug, Clone)]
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

    /// Commits a successful OS restraint execution onto the FSM (`M1`, `B5`, `B01`).
    /// Always records confirmed OS enforcement even if another action in the same tick
    /// mutated `entry.fsm`, so confirmed OS mutations can NEVER become untracked!
    pub fn confirm_restraint_enforced(
        &mut self,
        id: ProcessIdentity,
        applied_level: RestraintLevel,
        saved: SavedProcessSnapshot,
        applied_mutated: ResourceOwnership,
    ) {
        let entry = self.tracked.entry(id).or_default();
        match &mut entry.original_os_snapshot {
            None => entry.original_os_snapshot = Some(saved.clone()),
            Some(orig) => orig.merge_missing_originals(&saved),
        }
        let canonical = entry.original_os_snapshot.clone().unwrap_or(saved);
        let (prev_mutated, prev_low) = match &entry.fsm {
            ProcessGovState::Restrained {
                mutated,
                low_cpu_streak,
                ..
            } => (*mutated, *low_cpu_streak),
            ProcessGovState::PendingRestore { mutated, .. } => (*mutated, 0),
            _ => (ResourceOwnership::default(), 0),
        };
        entry.fsm = ProcessGovState::Restrained {
            level: applied_level,
            enforced_level: applied_level,
            enforced_on_os: true,
            mutated: prev_mutated.union(applied_mutated),
            low_cpu_streak: prev_low,
            saved: Some(canonical),
        };
    }

    /// Transitions a process whose transactional rollback partially failed into `PendingRestore`
    /// carrying its exact pre-mutation snapshot and mutated-resource mask (`B1`, `B01`).
    pub fn record_partial_rollback_pending_restore(
        &mut self,
        id: ProcessIdentity,
        saved: SavedProcessSnapshot,
        applied_mutated: ResourceOwnership,
    ) {
        let entry = self.tracked.entry(id).or_default();
        match &mut entry.original_os_snapshot {
            None => entry.original_os_snapshot = Some(saved.clone()),
            Some(orig) => orig.merge_missing_originals(&saved),
        }
        let canonical = entry.original_os_snapshot.clone().unwrap_or(saved);
        let prev_level = entry.fsm.enforced_level();
        let (prev_mutated, prev_preserve_rt) = match &entry.fsm {
            ProcessGovState::Restrained { mutated, .. } => {
                (*mutated, entry.preserve_external_realtime)
            }
            ProcessGovState::PendingRestore {
                mutated,
                preserve_external_realtime,
                ..
            } => (
                *mutated,
                *preserve_external_realtime || entry.preserve_external_realtime,
            ),
            _ => (
                ResourceOwnership::default(),
                entry.preserve_external_realtime,
            ),
        };
        entry.fsm = ProcessGovState::PendingRestore {
            enforced_level: if prev_level == RestraintLevel::L0Unrestricted {
                RestraintLevel::L1PriorityOnly
            } else {
                prev_level
            },
            mutated: prev_mutated.union(applied_mutated),
            preserve_external_realtime: prev_preserve_rt,
            saved: Some(canonical),
        };
    }

    /// Commits a successful OS static rule execution (`B5`, `M2`, `B01`).
    pub fn confirm_static_rule_enforced(
        &mut self,
        id: ProcessIdentity,
        rule_name: String,
        saved: SavedProcessSnapshot,
        applied_mutated: ResourceOwnership,
        is_throttling: bool,
    ) {
        let entry = self.tracked.entry(id).or_default();
        match &mut entry.original_os_snapshot {
            None => entry.original_os_snapshot = Some(saved),
            Some(orig) => orig.merge_missing_originals(&saved),
        }
        entry.static_rule_applied = Some(rule_name);
        entry.static_rule_enforced_on_os = true;
        entry.static_rule_is_throttling |= is_throttling;
        entry.static_pending_restore = false;
        entry.static_mutated = entry.static_mutated.union(applied_mutated);
    }

    /// Commits a confirmed OS restoration (or process exit / PID recycle) and clears
    /// `PendingRestore` and static-rule enforcement flags (`B4`, `B5`).
    pub fn confirm_restore_completed(&mut self, id: ProcessIdentity) {
        if let Some(entry) = self.tracked.get_mut(&id) {
            clear_entry_os_state(entry);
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
            entry.retry_backoff_protection_urgency = entry.last_tick_protection_urgency;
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
                if let Some(proc) = snapshot
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == blocker_pid)
                {
                    let entry = self.tracked.entry(proc.identity).or_default();
                    entry.upip_lease_until_ms = Some(now_ms.saturating_add(lease_ms));
                }
            }
            for &dead_pid in &snapshot.wct_dependency.deadlock_cycle_pids {
                if let Some(proc) = snapshot
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == dead_pid)
                {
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
                    if let Some(proc) = snapshot
                        .processes
                        .iter()
                        .find(|p| p.identity.pid == dead_pid)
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
                cf.e_cusum_alarm
                    || ((cf.pressure_exceeded || cf.conformal_upper_ms > budget_ms)
                        && cf.latest_jitter_ms > budget_ms)
            })
            .unwrap_or(sys_cpu >= self.config.probalance.system_cpu_trigger_percent);

        let target_level =
            RestraintLevel::target_for(&self.config.probalance, topology, latency_pressure);
        let (target_core_tier, target_eco_qos) =
            target_level.actuator_targets(&self.config.probalance, topology);
        let (target_memory_priority, target_io_priority) =
            target_level.multi_resource_targets(&self.config.probalance);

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

            let raw_protection = protected_map.get(&pid).copied();
            let is_throttling_rule = matched_rule
                .as_ref()
                .map(|r| {
                    matches!(
                        r.priority,
                        Some(PriorityTarget::Idle | PriorityTarget::BelowNormal)
                    ) || matches!(r.eco_qos, Some(EcoQosTarget::Enabled))
                        || matches!(
                            r.core_tier,
                            Some(CoreTierTarget::Efficiency | CoreTierTarget::BackgroundPool)
                        )
                        || r.affinity_mask.is_some()
                })
                .unwrap_or(false);
            let is_realtime = proc.base_priority >= 24;
            let lavd_protected = self.config.probalance.enable_lavd_protection
                && proc.lavd.class == LatencyClass::LatencyCritical
                && proc.lavd.latency_criticality_score
                    >= self.config.probalance.lavd_min_protection_score;
            let protection = match raw_protection {
                Some(ProtectionReason::ForegroundSubtree) if is_realtime => {
                    Some(ProtectionReason::RealtimeProcess)
                }
                Some(ProtectionReason::ForegroundSubtree) if is_throttling_rule => None,
                Some(other) => Some(other),
                None if is_realtime => Some(ProtectionReason::RealtimeProcess),
                None if lavd_protected && !is_throttling_rule => {
                    Some(ProtectionReason::LavdLatencyCritical)
                }
                None => None,
            };
            // B03: Preserve the exact urgency tier (`0..=4`) so a newly urgent ForegroundWindow,
            // WctBlocker, or Realtime promotion ALWAYS breaks out of a backoff entered while
            // unprotected (`0`) or only soft `LavdLatencyCritical` (`1`).
            let current_urgency = protection.map(ProtectionReason::urgency).unwrap_or(0);

            if let Some(entry) = self.tracked.get_mut(&proc.identity) {
                if is_realtime
                    && (entry.fsm.is_enforced_on_os()
                        || entry.static_rule_enforced_on_os
                        || entry.static_pending_restore)
                {
                    entry.preserve_external_realtime = true;
                    if !has_remaining_os_work(entry, true) {
                        clear_entry_os_state(entry);
                        continue;
                    }
                }
                if entry.fsm.is_backed_off(now_ms) {
                    continue;
                }
                if entry
                    .retry_backoff_until_ms
                    .map(|until| now_ms < until)
                    .unwrap_or(false)
                {
                    if current_urgency > entry.retry_backoff_protection_urgency {
                        entry.retry_backoff_until_ms = None;
                        entry.retry_backoff_protection_urgency = 0;
                    } else {
                        continue;
                    }
                } else {
                    entry.retry_backoff_until_ms = None;
                    entry.retry_backoff_protection_urgency = 0;
                }
                entry.last_tick_protection_urgency = current_urgency;

                // STRICT RESTORATION PRECEDENCE (`B1`, `B4`, `B5`, `B01`, `B02`):
                // Any outstanding OS restoration (`PendingRestore` from ProBalance or
                // `PartialRollbackFailed`, OR `static_pending_restore`) ALWAYS takes strict
                // priority over new static-rule applications, new ProBalance restraints, and
                // MemoryGuard — even when ProBalance is disabled or exempt!
                if entry.fsm.is_pending_restore() || entry.static_pending_restore {
                    let (fsm_mutated, fsm_preserve_rt, fsm_saved) = match &entry.fsm {
                        ProcessGovState::PendingRestore {
                            mutated,
                            preserve_external_realtime,
                            saved,
                            ..
                        } => (*mutated, *preserve_external_realtime, saved.clone()),
                        ProcessGovState::Restrained { mutated, saved, .. } => {
                            (*mutated, false, saved.clone())
                        }
                        _ => (ResourceOwnership::default(), false, None),
                    };
                    let canonical = entry.original_os_snapshot.clone().or(fsm_saved);
                    let preserve_rt =
                        fsm_preserve_rt || entry.preserve_external_realtime || is_realtime;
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
                        action: build_restore_action(
                            canonical,
                            fsm_mutated.union(entry.static_mutated),
                            preserve_rt,
                        ),
                        dry_run: false,
                        outcome: DecisionOutcome::Planned,
                    });
                    continue;
                }
            }

            // 3a. Static declarative rules (suppress throttling on protected FG/WCT/Realtime;
            // stickily retry restoration via `static_pending_restore` until confirmed: B4, M2, B02).
            let strong_protection = is_realtime
                || matches!(
                    protection,
                    Some(
                        ProtectionReason::WctBlocker
                            | ProtectionReason::ForegroundWindow
                            | ProtectionReason::ForegroundAppGroup
                            | ProtectionReason::RealtimeProcess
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
                    if is_realtime {
                        entry.preserve_external_realtime = true;
                    }
                    let orig = entry.original_os_snapshot.clone();
                    let preserve_rt = entry.preserve_external_realtime || is_realtime;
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
                        action: build_restore_action(orig, entry.static_mutated, preserve_rt),
                        dry_run: false,
                        outcome: DecisionOutcome::Planned,
                    });
                    continue;
                }
            }

            // 3a. Typestate ProBalance + uPIP-WCT + Conformal PID/e-CUSUM + WinLAVD FSM FIRST.
            // B02: Never skip the FSM for Realtime processes — `ProtectionReason::RealtimeProcess`
            // prevents fresh restraint while immediately restoring cores/QoS on already-enforced
            // processes externally promoted to Realtime without demoting their Realtime priority.
            if self.config.probalance.enabled && !exempt_probalance {
                let entry = self.tracked.entry(proc.identity).or_default();
                entry.last_tick_protection_urgency = current_urgency;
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
                                memory_priority: target_memory_priority,
                                io_priority: target_io_priority,
                            },
                            dry_run: self.config.dry_run,
                            outcome: DecisionOutcome::Planned,
                        });
                    }
                    FsmCommand::Restore {
                        saved,
                        mutated,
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
                        let preserve_rt = entry.preserve_external_realtime || is_realtime;
                        decisions.push(GovernorDecision {
                            timestamp_unix_ms: now_ms,
                            pid: Some(pid),
                            identity: Some(proc.identity),
                            process_name: proc.name.clone(),
                            source,
                            reason,
                            action: build_restore_action(
                                canonical,
                                mutated.union(entry.static_mutated),
                                preserve_rt,
                            ),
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
            if let Some(rule) = matched_rule.as_ref() {
                self.evaluate_static_rule_for_process(
                    proc,
                    rule,
                    topology,
                    now_ms,
                    current_urgency,
                    static_blocked_by_protection,
                    &mut decisions,
                );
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

pub fn find_process_identity(processes: &[ProcessSnapshot], pid: u32) -> Option<ProcessIdentity> {
    processes
        .iter()
        .find(|p| p.identity.pid == pid)
        .map(|p| p.identity)
}
