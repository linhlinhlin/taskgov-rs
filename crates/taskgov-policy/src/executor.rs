//! Zero-TOCTOU transactional runtime executor connecting [`GovernorEngine`] decisions
//! to `taskgov-sys` identity-verified Win32 actuators, with bounded audit history and
//! confirmation-gated state transitions (`B1`-`B6`, `M1`, `M5`).

use std::collections::{HashMap, HashSet};

use taskgov_core::{CoreTierDto, CpuTopologySnapshot, ProcessIdentity, RingBuffer, SystemSnapshot};
use taskgov_sys::{
    apply_verified_controls, get_active_power_scheme, restore_verified_controls,
    restore_verified_controls_preserving_realtime, set_active_power_scheme,
    trim_verified_working_set, EcoQosState, IoPriorityHint, MemoryPriorityLevel, PowerSchemeGuid,
    PowerThrottlingRaw, PriorityClass, ProcessControlPatch, ResourceRestoreMask, SavedProcessState,
    SysError, SysResult,
};

use crate::config::{CoreTierTarget, EcoQosTarget, GovernorConfig, PriorityTarget};
use crate::engine::{
    find_process_identity, DecisionOutcome, GovernorAction, GovernorDecision, GovernorEngine,
    RuleSource,
};
use crate::fsm::{ResourceOwnership, SavedProcessSnapshot};
use crate::manual::{
    is_process_gone_or_recycled, restore_action_from_record, ManualRestraintRecord,
};

#[derive(Debug, Clone)]
pub struct TickSummary {
    pub decisions: Vec<GovernorDecision>,
    pub active_restraints: usize,
    pub enforced_restraints: usize,
    pub dry_run: bool,
}

pub struct GovernorRuntime {
    pub(crate) engine: GovernorEngine,
    pub(crate) decision_log: RingBuffer<GovernorDecision>,
    pub(crate) manual_restraints: HashMap<ProcessIdentity, ManualRestraintRecord>,
    p_core_ids: Vec<u32>,
    e_core_ids: Vec<u32>,
    background_pool_ids: Vec<u32>,
    interactive_core_ids: Vec<u32>,
}

impl GovernorRuntime {
    pub fn new(
        config: GovernorConfig,
        topology: &CpuTopologySnapshot,
        log_capacity: usize,
    ) -> Self {
        let p_core_ids: Vec<u32> = topology
            .cores
            .iter()
            .filter(|c| c.tier == CoreTierDto::Performance)
            .map(|c| c.cpu_set_id)
            .collect();
        let e_core_ids: Vec<u32> = topology
            .cores
            .iter()
            .filter(|c| c.tier == CoreTierDto::Efficiency)
            .map(|c| c.cpu_set_id)
            .collect();

        Self {
            engine: GovernorEngine::new(config),
            decision_log: RingBuffer::with_capacity(log_capacity.max(16)),
            manual_restraints: HashMap::new(),
            p_core_ids,
            e_core_ids,
            background_pool_ids: topology.partition.background_pool_ids.clone(),
            interactive_core_ids: topology.partition.interactive_core_ids.clone(),
        }
    }

    pub fn config(&self) -> &GovernorConfig {
        self.engine.config()
    }

    pub fn set_dry_run(&mut self, dry_run: bool) {
        self.engine.set_dry_run(dry_run);
    }

    pub fn decision_log(&self) -> &RingBuffer<GovernorDecision> {
        &self.decision_log
    }

    pub fn e_core_ids(&self) -> &[u32] {
        &self.e_core_ids
    }

    pub fn p_core_ids(&self) -> &[u32] {
        &self.p_core_ids
    }

    pub fn background_pool_ids(&self) -> &[u32] {
        &self.background_pool_ids
    }

    pub fn interactive_core_ids(&self) -> &[u32] {
        &self.interactive_core_ids
    }

    pub fn active_restraint_count(&self) -> usize {
        self.engine
            .active_restraint_count()
            .saturating_add(self.manual_restraints.len())
    }

    pub fn enforced_restraint_count(&self) -> usize {
        self.engine
            .enforced_restraint_count()
            .saturating_add(self.manual_restraints.len())
    }

    pub fn has_any_enforced_os_state(&self) -> bool {
        self.engine.has_any_enforced_os_state() || !self.manual_restraints.is_empty()
    }

    pub fn has_any_active_governance(&self) -> bool {
        self.engine.has_any_active_governance() || !self.manual_restraints.is_empty()
    }

    /// Sorted list of live PIDs currently held under an explicit manual operator restraint.
    pub fn manual_restrained_pids(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = self.manual_restraints.keys().map(|id| id.pid).collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    pub fn is_manually_restrained_pid(&self, pid: u32) -> bool {
        self.manual_restraints.keys().any(|id| id.pid == pid)
    }

    pub fn process_tick(
        &mut self,
        snapshot: &SystemSnapshot,
        topology: &CpuTopologySnapshot,
    ) -> TickSummary {
        // Prune exited processes from manual restraints so 24/7 uptime never retains stale entries.
        if !self.manual_restraints.is_empty() {
            let live_ids: HashSet<ProcessIdentity> =
                snapshot.processes.iter().map(|p| p.identity).collect();
            self.manual_restraints.retain(|id, _| live_ids.contains(id));
        }
        let mut decisions = self.engine.evaluate(snapshot, topology);
        let dry_run = self.engine.config().dry_run;
        let mut halted_ids: HashSet<ProcessIdentity> = HashSet::new();

        for decision in &mut decisions {
            let mut record_in_log = true;
            if matches!(
                decision.action,
                GovernorAction::RefaultBackoff { .. } | GovernorAction::ReportDeadlockCycle { .. }
            ) {
                decision.outcome = DecisionOutcome::DiagnosticOnly;
            } else if decision.dry_run {
                decision.outcome = DecisionOutcome::DryRunLogged;
            } else if let Some(id) = Self::resolve_identity(decision, snapshot) {
                let is_restore = matches!(decision.action, GovernorAction::RestoreProcess { .. });
                if !is_restore && self.manual_restraints.contains_key(&id) {
                    if matches!(decision.action, GovernorAction::RestrainProcess { .. }) {
                        self.engine.rollback_failed_restraint(id);
                    }
                    decision.outcome = DecisionOutcome::DiagnosticOnly;
                    // Suppress redundant 1–2 Hz automatic decisions on processes currently owned
                    // by an explicit manual operator restraint so the audit ring never floods.
                    record_in_log = false;
                } else if !is_restore
                    && (halted_ids.contains(&id) || self.engine.has_pending_restore(id))
                {
                    // B1 + B5: Once ANY action for `id` fails/denies OR enters `PendingRestore`
                    // mid-tick (e.g., `PartialRollbackFailed`), NEVER execute subsequent non-restore
                    // mutations for `id` in the same tick!
                    if matches!(decision.action, GovernorAction::RestrainProcess { .. }) {
                        self.engine.rollback_failed_restraint(id);
                    }
                    decision.outcome = DecisionOutcome::Failed(
                        "skipped remaining mutation after earlier failure or pending restore in same tick".into(),
                    );
                } else {
                    decision.outcome = self.execute_decision(decision, snapshot);
                    if matches!(
                        decision.outcome,
                        DecisionOutcome::AccessDeniedBackoff
                            | DecisionOutcome::Failed(_)
                            | DecisionOutcome::IdentityMismatchSkipped
                    ) {
                        halted_ids.insert(id);
                    }
                }
            } else {
                decision.outcome = self.execute_decision(decision, snapshot);
            }
            if record_in_log {
                self.decision_log.push(decision.clone());
            }
        }

        TickSummary {
            decisions,
            active_restraints: self.active_restraint_count(),
            enforced_restraints: self.enforced_restraint_count(),
            dry_run,
        }
    }

    /// Restores every process modified on the OS (both automatic engine restraints AND explicit
    /// manual operator restraints) plus any switched Windows Power Plan, clearing tracked state
    /// ONLY for restorations confirmed on the OS (`B4`, `B6`).
    pub fn restore_all(&mut self, now_ms: u64) -> Vec<GovernorDecision> {
        let mut decisions = self.engine.build_shutdown_restore_decisions(now_ms);

        for decision in &mut decisions {
            if decision.dry_run {
                decision.outcome = DecisionOutcome::DryRunLogged;
            } else {
                decision.outcome = self.execute_restore_only(decision);
            }
            self.decision_log.push(decision.clone());
        }

        let manual_entries: Vec<(ProcessIdentity, ManualRestraintRecord)> = self
            .manual_restraints
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        for (id, rec) in manual_entries {
            let restore_action = restore_action_from_record(&rec);
            let outcome = match restore_verified_controls_preserving_realtime(
                rec.identity.pid,
                rec.identity.creation_time_100ns,
                &rec.saved,
                rec.mask,
            ) {
                Ok(()) => {
                    self.manual_restraints.remove(&id);
                    DecisionOutcome::Applied
                }
                Err(err) if is_process_gone_or_recycled(&err) => {
                    self.manual_restraints.remove(&id);
                    DecisionOutcome::IdentityMismatchSkipped
                }
                Err(err) if err.is_access_denied() => DecisionOutcome::AccessDeniedBackoff,
                Err(err) => DecisionOutcome::Failed(err.to_string()),
            };
            let decision = GovernorDecision {
                timestamp_unix_ms: now_ms,
                pid: Some(id.pid),
                identity: Some(id),
                process_name: rec.process_name,
                source: RuleSource::ShutdownRestore,
                reason: "Restoring manually restrained process to saved OS state".into(),
                action: restore_action,
                dry_run: false,
                outcome,
            };
            self.decision_log.push(decision.clone());
            decisions.push(decision);
        }
        decisions
    }

    fn resolve_cpu_sets(&self, tier: Option<CoreTierTarget>) -> Option<&[u32]> {
        match tier? {
            CoreTierTarget::Efficiency if !self.e_core_ids.is_empty() => Some(&self.e_core_ids),
            CoreTierTarget::Performance if !self.p_core_ids.is_empty() => Some(&self.p_core_ids),
            CoreTierTarget::Performance if !self.interactive_core_ids.is_empty() => {
                Some(&self.interactive_core_ids)
            }
            CoreTierTarget::BackgroundPool if !self.background_pool_ids.is_empty() => {
                Some(&self.background_pool_ids)
            }
            CoreTierTarget::All => Some(&[]),
            _ => None,
        }
    }

    fn resolve_identity(
        decision: &GovernorDecision,
        snapshot: &SystemSnapshot,
    ) -> Option<ProcessIdentity> {
        decision.identity.or_else(|| {
            decision
                .pid
                .and_then(|pid| find_process_identity(&snapshot.processes, pid))
        })
    }

    fn execute_decision(
        &mut self,
        decision: &GovernorDecision,
        snapshot: &SystemSnapshot,
    ) -> DecisionOutcome {
        match &decision.action {
            GovernorAction::RestrainProcess {
                level,
                priority,
                core_tier,
                eco_qos,
                memory_priority,
                io_priority,
            } => {
                let Some(id) = Self::resolve_identity(decision, snapshot) else {
                    return DecisionOutcome::Failed("missing process identity".into());
                };
                let resolved_sets = self.resolve_cpu_sets(*core_tier);
                let mem_prio = memory_priority.and_then(MemoryPriorityLevel::from_u8);
                let io_prio = io_priority.and_then(IoPriorityHint::from_u8);
                let patch = ProcessControlPatch {
                    priority: Some(PriorityClass::from(*priority)),
                    cpu_sets: resolved_sets,
                    affinity_mask: None,
                    eco_qos: eco_qos.map(EcoQosState::from),
                    memory_priority: mem_prio,
                    io_priority: io_prio,
                };
                let applied_mutated = ResourceOwnership {
                    priority: true,
                    cores: resolved_sets.is_some(),
                    power_throttling: eco_qos.is_some(),
                    memory_priority: mem_prio.is_some(),
                    io_priority: io_prio.is_some(),
                };
                match apply_verified_controls(id.pid, id.creation_time_100ns, &patch) {
                    Ok(saved) => {
                        self.engine.confirm_restraint_enforced(
                            id,
                            *level,
                            snapshot_from_sys(saved),
                            applied_mutated,
                        );
                        DecisionOutcome::Applied
                    }
                    Err(SysError::PartialRollbackFailed {
                        primary,
                        rollback,
                        saved,
                        mutated,
                    }) => {
                        self.engine.record_partial_rollback_pending_restore(
                            id,
                            snapshot_from_sys(*saved),
                            ownership_from_sys_mask(mutated),
                        );
                        DecisionOutcome::Failed(format!(
                            "partial rollback failed (primary={primary}; rollback={rollback}); queued PendingRestore"
                        ))
                    }
                    Err(err) => {
                        self.engine.rollback_failed_restraint(id);
                        self.classify_error(err, Some(id), decision.timestamp_unix_ms)
                    }
                }
            }
            GovernorAction::RestoreProcess {
                priority,
                restore_cpu_sets,
                restore_affinity_mask,
                restore_power_throttling,
                restore_memory_priority,
                restore_io_priority,
                restore_mask,
            } => {
                let Some(id) = Self::resolve_identity(decision, snapshot) else {
                    return DecisionOutcome::Failed("missing process identity".into());
                };
                let saved = sys_state_from_restore(
                    *priority,
                    restore_cpu_sets.clone().unwrap_or_default(),
                    *restore_affinity_mask,
                    *restore_power_throttling,
                    *restore_memory_priority,
                    *restore_io_priority,
                );
                match restore_verified_controls(
                    id.pid,
                    id.creation_time_100ns,
                    &saved,
                    sys_mask_from_ownership(*restore_mask),
                ) {
                    Ok(()) => {
                        self.engine.confirm_restore_completed(id);
                        DecisionOutcome::Applied
                    }
                    Err(err) if err.is_identity_mismatch() => {
                        self.engine.confirm_restore_completed(id);
                        DecisionOutcome::IdentityMismatchSkipped
                    }
                    Err(err) => self.classify_error(err, Some(id), decision.timestamp_unix_ms),
                }
            }
            GovernorAction::ApplyStaticRule {
                priority,
                core_tier,
                affinity_mask,
                eco_qos,
            } => {
                let Some(id) = Self::resolve_identity(decision, snapshot) else {
                    return DecisionOutcome::Failed("missing process identity".into());
                };
                let rule_name = match &decision.source {
                    RuleSource::StaticRule(n) => n.clone(),
                    _ => String::from("static"),
                };
                let cpu_sets = self.resolve_cpu_sets(*core_tier);
                let patch = ProcessControlPatch {
                    priority: priority.map(PriorityClass::from),
                    cpu_sets,
                    affinity_mask: *affinity_mask,
                    eco_qos: eco_qos.map(EcoQosState::from),
                    memory_priority: None,
                    io_priority: None,
                };
                let is_throttling = matches!(
                    priority,
                    Some(PriorityTarget::Idle | PriorityTarget::BelowNormal)
                ) || matches!(eco_qos, Some(EcoQosTarget::Enabled))
                    || matches!(
                        core_tier,
                        Some(CoreTierTarget::Efficiency | CoreTierTarget::BackgroundPool)
                    )
                    || affinity_mask.is_some();
                // B01: Track EVERY mutated resource independently, including `EcoQosTarget::Default`!
                let applied_mutated = ResourceOwnership {
                    priority: priority.is_some(),
                    cores: cpu_sets.is_some(),
                    power_throttling: eco_qos.is_some(),
                    memory_priority: false,
                    io_priority: false,
                };
                match apply_verified_controls(id.pid, id.creation_time_100ns, &patch) {
                    Ok(saved) => {
                        self.engine.confirm_static_rule_enforced(
                            id,
                            rule_name,
                            snapshot_from_sys(saved),
                            applied_mutated,
                            is_throttling,
                        );
                        DecisionOutcome::Applied
                    }
                    Err(SysError::PartialRollbackFailed {
                        primary,
                        rollback,
                        saved,
                        mutated,
                    }) => {
                        self.engine.record_partial_rollback_pending_restore(
                            id,
                            snapshot_from_sys(*saved),
                            ownership_from_sys_mask(mutated),
                        );
                        DecisionOutcome::Failed(format!(
                            "partial rollback failed (primary={primary}; rollback={rollback}); queued PendingRestore"
                        ))
                    }
                    Err(err) => self.classify_error(err, Some(id), decision.timestamp_unix_ms),
                }
            }
            GovernorAction::TrimWorkingSet { .. } => {
                let Some(id) = Self::resolve_identity(decision, snapshot) else {
                    return DecisionOutcome::Failed("missing process identity".into());
                };
                match trim_verified_working_set(id.pid, id.creation_time_100ns) {
                    Ok(()) => {
                        self.engine
                            .confirm_trim_enforced(id, decision.timestamp_unix_ms);
                        DecisionOutcome::Applied
                    }
                    Err(err) => self.classify_error(err, Some(id), decision.timestamp_unix_ms),
                }
            }
            GovernorAction::SwitchPowerPlan { preset, .. } => {
                // B6: NEVER switch active Windows Power Plan unless a verified rollback GUID is captured!
                let prev_guid = match self.engine.saved_power_scheme_guid() {
                    Some(existing) => existing.to_string(),
                    None => match get_active_power_scheme() {
                        Ok(g) => g.to_string(),
                        Err(err) => {
                            return DecisionOutcome::Failed(format!(
                                "aborted power-plan switch because original scheme could not be queried: {err}"
                            ));
                        }
                    },
                };
                let profile_name = match &decision.source {
                    RuleSource::PowerProfile(n) => n.clone(),
                    _ => String::from("profile"),
                };
                let res: SysResult<()> = match preset.to_guid() {
                    Ok(guid) => set_active_power_scheme(&guid),
                    Err(err) => return DecisionOutcome::Failed(err.to_string()),
                };
                match res {
                    Ok(()) => {
                        self.engine
                            .confirm_power_plan_enforced(profile_name, prev_guid);
                        DecisionOutcome::Applied
                    }
                    Err(err) => self.classify_error(err, None, decision.timestamp_unix_ms),
                }
            }
            GovernorAction::RestorePowerPlan { target_guid } => {
                let res = match PowerSchemeGuid::parse(target_guid) {
                    Some(guid) => set_active_power_scheme(&guid),
                    None => {
                        return DecisionOutcome::Failed(format!(
                            "invalid saved power scheme GUID `{target_guid}`"
                        ));
                    }
                };
                match res {
                    Ok(()) => {
                        self.engine.confirm_power_plan_restored();
                        DecisionOutcome::Applied
                    }
                    Err(err) => self.classify_error(err, None, decision.timestamp_unix_ms),
                }
            }
            GovernorAction::RefaultBackoff { .. }
            | GovernorAction::ReportDeadlockCycle { .. }
            | GovernorAction::TerminateProcess => DecisionOutcome::DiagnosticOnly,
        }
    }

    fn execute_restore_only(&mut self, decision: &GovernorDecision) -> DecisionOutcome {
        match &decision.action {
            GovernorAction::RestoreProcess {
                priority,
                restore_cpu_sets,
                restore_affinity_mask,
                restore_power_throttling,
                restore_memory_priority,
                restore_io_priority,
                restore_mask,
            } => {
                let Some(id) = decision.identity else {
                    return DecisionOutcome::Failed("missing process identity".into());
                };
                let saved = sys_state_from_restore(
                    *priority,
                    restore_cpu_sets.clone().unwrap_or_default(),
                    *restore_affinity_mask,
                    *restore_power_throttling,
                    *restore_memory_priority,
                    *restore_io_priority,
                );
                match restore_verified_controls(
                    id.pid,
                    id.creation_time_100ns,
                    &saved,
                    sys_mask_from_ownership(*restore_mask),
                ) {
                    Ok(()) => {
                        self.engine.confirm_restore_completed(id);
                        DecisionOutcome::Applied
                    }
                    Err(err) if err.is_identity_mismatch() => {
                        self.engine.confirm_restore_completed(id);
                        DecisionOutcome::IdentityMismatchSkipped
                    }
                    Err(err) if err.is_access_denied() => DecisionOutcome::AccessDeniedBackoff,
                    Err(err) => DecisionOutcome::Failed(err.to_string()),
                }
            }
            GovernorAction::RestorePowerPlan { target_guid } => {
                match PowerSchemeGuid::parse(target_guid) {
                    Some(guid) => match set_active_power_scheme(&guid) {
                        Ok(()) => {
                            self.engine.confirm_power_plan_restored();
                            DecisionOutcome::Applied
                        }
                        Err(err) if err.is_access_denied() => DecisionOutcome::AccessDeniedBackoff,
                        Err(err) => DecisionOutcome::Failed(err.to_string()),
                    },
                    None => DecisionOutcome::Failed(format!(
                        "invalid saved power scheme GUID `{target_guid}`"
                    )),
                }
            }
            _ => DecisionOutcome::Applied,
        }
    }

    fn classify_error(
        &mut self,
        err: taskgov_sys::SysError,
        id: Option<ProcessIdentity>,
        now_ms: u64,
    ) -> DecisionOutcome {
        if err.is_identity_mismatch() {
            return DecisionOutcome::IdentityMismatchSkipped;
        }
        if err.is_access_denied() {
            if let Some(proc_id) = id {
                self.engine.record_access_denied(proc_id, now_ms);
            }
            return DecisionOutcome::AccessDeniedBackoff;
        }
        DecisionOutcome::Failed(err.to_string())
    }
}

fn sys_mask_from_ownership(m: ResourceOwnership) -> ResourceRestoreMask {
    ResourceRestoreMask {
        priority: m.priority,
        cores: m.cores,
        power_throttling: m.power_throttling,
        memory_priority: m.memory_priority,
        io_priority: m.io_priority,
    }
}

pub(crate) fn ownership_from_sys_mask(m: ResourceRestoreMask) -> ResourceOwnership {
    ResourceOwnership {
        priority: m.priority,
        cores: m.cores,
        power_throttling: m.power_throttling,
        memory_priority: m.memory_priority,
        io_priority: m.io_priority,
    }
}

pub(crate) fn snapshot_from_sys(saved: SavedProcessState) -> SavedProcessSnapshot {
    SavedProcessSnapshot {
        priority: PriorityTarget::from(saved.priority),
        default_cpu_sets: saved.default_cpu_sets,
        affinity_mask: saved.affinity_mask,
        power_throttling: saved
            .power_throttling
            .map(|pt| (pt.control_mask, pt.state_mask)),
        memory_priority: saved.memory_priority.map(|mp| mp as u8),
        io_priority: saved.io_priority.map(|io| io as u8),
    }
}

fn sys_state_from_restore(
    priority: PriorityTarget,
    default_cpu_sets: Vec<u32>,
    affinity_mask: Option<usize>,
    power_throttling: Option<(u32, u32)>,
    memory_priority: Option<u8>,
    io_priority: Option<u8>,
) -> SavedProcessState {
    SavedProcessState {
        priority: PriorityClass::from(priority),
        default_cpu_sets,
        affinity_mask,
        power_throttling: power_throttling.map(|(control_mask, state_mask)| PowerThrottlingRaw {
            control_mask,
            state_mask,
        }),
        memory_priority: memory_priority.and_then(MemoryPriorityLevel::from_u8),
        io_priority: io_priority.and_then(IoPriorityHint::from_u8),
    }
}
