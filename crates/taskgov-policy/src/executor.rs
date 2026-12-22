//! Runtime executor connecting [`GovernorEngine`] decisions to `taskgov-sys` Win32 actuators,
//! with Dry-Run logging, bounded decision history, and safe restoration on shutdown.

use taskgov_core::{CoreTierDto, CpuTopologySnapshot, RingBuffer, SystemSnapshot};
use taskgov_sys::{
    get_active_power_scheme, get_process_priority, set_active_power_scheme,
    set_process_affinity_mask, set_process_default_cpu_sets, set_process_eco_qos,
    set_process_priority, trim_process_working_set, EcoQosState, PowerSchemeGuid, PriorityClass,
    SysResult,
};

use crate::config::{CoreTierTarget, GovernorConfig};
use crate::engine::{
    find_process_identity, DecisionOutcome, GovernorAction, GovernorDecision, GovernorEngine,
};

/// Summary returned after evaluating and dispatching a single governor tick.
#[derive(Debug, Clone)]
pub struct TickSummary {
    pub decisions: Vec<GovernorDecision>,
    pub active_restraints: usize,
    pub dry_run: bool,
}

/// Manages the lifecycle of the Resource Governor: policy evaluation, Win32 enforcement
/// (when `dry_run == false`), bounded audit history, and automatic state restoration.
pub struct GovernorRuntime {
    engine: GovernorEngine,
    decision_log: RingBuffer<GovernorDecision>,
    p_core_ids: Vec<u32>,
    e_core_ids: Vec<u32>,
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
            p_core_ids,
            e_core_ids,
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

    /// Evaluates one snapshot, executes actions if `dry_run == false`, and appends decisions
    /// to the bounded audit ring buffer.
    pub fn process_tick(
        &mut self,
        snapshot: &SystemSnapshot,
        topology: &CpuTopologySnapshot,
    ) -> TickSummary {
        let mut decisions = self.engine.evaluate(snapshot, topology);
        let dry_run = self.engine.config().dry_run;

        for decision in &mut decisions {
            if dry_run {
                decision.outcome = DecisionOutcome::DryRunLogged;
            } else {
                let outcome = self.execute_decision(decision, snapshot);
                decision.outcome = outcome;
            }
            self.decision_log.push(decision.clone());
        }

        TickSummary {
            decisions,
            active_restraints: self.engine.active_restraint_count(),
            dry_run,
        }
    }

    /// Restores every currently restrained process and any switched Windows Power Plan.
    pub fn restore_all(&mut self, now_ms: u64) -> Vec<GovernorDecision> {
        let mut decisions = self.engine.build_shutdown_restore_decisions(now_ms);
        let dry_run = self.engine.config().dry_run;

        for decision in &mut decisions {
            if dry_run {
                decision.outcome = DecisionOutcome::DryRunLogged;
            } else {
                decision.outcome = self.execute_restore_only(decision);
            }
            self.decision_log.push(decision.clone());
        }
        decisions
    }

    fn execute_decision(
        &mut self,
        decision: &GovernorDecision,
        snapshot: &SystemSnapshot,
    ) -> DecisionOutcome {
        let result: SysResult<()> = match &decision.action {
            GovernorAction::RestrainProcess {
                priority,
                core_tier,
                eco_qos,
            } => {
                let Some(pid) = decision.pid else {
                    return DecisionOutcome::Failed("missing PID".into());
                };
                if let Some(id) = find_process_identity(&snapshot.processes, pid) {
                    if let Ok(orig) = get_process_priority(pid) {
                        self.engine.record_saved_priority(id, orig.into());
                    }
                }
                self.apply_process_controls(pid, Some(*priority), *core_tier, None, *eco_qos)
            }
            GovernorAction::RestoreProcess {
                priority,
                restore_cores_to_all,
                restore_eco_qos,
            } => {
                let Some(pid) = decision.pid else {
                    return DecisionOutcome::Failed("missing PID".into());
                };
                let tier = restore_cores_to_all.then_some(CoreTierTarget::All);
                let eco = restore_eco_qos.then_some(crate::config::EcoQosTarget::Default);
                self.apply_process_controls(pid, Some(*priority), tier, None, eco)
            }
            GovernorAction::ApplyStaticRule {
                priority,
                core_tier,
                affinity_mask,
                eco_qos,
            } => {
                let Some(pid) = decision.pid else {
                    return DecisionOutcome::Failed("missing PID".into());
                };
                self.apply_process_controls(pid, *priority, *core_tier, *affinity_mask, *eco_qos)
            }
            GovernorAction::TrimWorkingSet { .. } => {
                let Some(pid) = decision.pid else {
                    return DecisionOutcome::Failed("missing PID".into());
                };
                trim_process_working_set(pid)
            }
            GovernorAction::SwitchPowerPlan { preset, .. } => {
                if let Ok(current) = get_active_power_scheme() {
                    self.engine.record_saved_power_scheme(current.to_string());
                }
                match preset.to_guid() {
                    Ok(guid) => set_active_power_scheme(&guid),
                    Err(err) => return DecisionOutcome::Failed(err.to_string()),
                }
            }
            GovernorAction::RestorePowerPlan { target_guid } => {
                match PowerSchemeGuid::parse(target_guid) {
                    Some(guid) => set_active_power_scheme(&guid),
                    None => {
                        return DecisionOutcome::Failed(format!(
                            "invalid saved power scheme GUID `{target_guid}`"
                        ));
                    }
                }
            }
        };

        match result {
            Ok(()) => DecisionOutcome::Applied,
            Err(err) if err.is_access_denied() => {
                if let Some(pid) = decision.pid {
                    if let Some(id) = find_process_identity(&snapshot.processes, pid) {
                        self.engine
                            .record_access_denied(id, decision.timestamp_unix_ms);
                    }
                }
                DecisionOutcome::AccessDeniedBackoff
            }
            Err(err) => DecisionOutcome::Failed(err.to_string()),
        }
    }

    fn execute_restore_only(&self, decision: &GovernorDecision) -> DecisionOutcome {
        let result: SysResult<()> = match &decision.action {
            GovernorAction::RestoreProcess {
                priority,
                restore_cores_to_all,
                restore_eco_qos,
            } => {
                let Some(pid) = decision.pid else {
                    return DecisionOutcome::Failed("missing PID".into());
                };
                let tier = restore_cores_to_all.then_some(CoreTierTarget::All);
                let eco = restore_eco_qos.then_some(crate::config::EcoQosTarget::Default);
                self.apply_process_controls(pid, Some(*priority), tier, None, eco)
            }
            GovernorAction::RestorePowerPlan { target_guid } => {
                match PowerSchemeGuid::parse(target_guid) {
                    Some(guid) => set_active_power_scheme(&guid),
                    None => {
                        return DecisionOutcome::Failed(format!(
                            "invalid saved power scheme GUID `{target_guid}`"
                        ));
                    }
                }
            }
            _ => Ok(()),
        };

        match result {
            Ok(()) => DecisionOutcome::Applied,
            Err(err) if err.is_access_denied() => DecisionOutcome::AccessDeniedBackoff,
            Err(err) => DecisionOutcome::Failed(err.to_string()),
        }
    }

    fn apply_process_controls(
        &self,
        pid: u32,
        priority: Option<crate::config::PriorityTarget>,
        core_tier: Option<CoreTierTarget>,
        affinity_mask: Option<usize>,
        eco_qos: Option<crate::config::EcoQosTarget>,
    ) -> SysResult<()> {
        if let Some(p) = priority {
            set_process_priority(pid, PriorityClass::from(p))?;
        }
        if let Some(tier) = core_tier {
            match tier {
                CoreTierTarget::Efficiency if !self.e_core_ids.is_empty() => {
                    set_process_default_cpu_sets(pid, &self.e_core_ids)?;
                }
                CoreTierTarget::Performance if !self.p_core_ids.is_empty() => {
                    set_process_default_cpu_sets(pid, &self.p_core_ids)?;
                }
                CoreTierTarget::All => {
                    set_process_default_cpu_sets(pid, &[])?;
                }
                _ => {}
            }
        }
        if let Some(mask) = affinity_mask {
            set_process_affinity_mask(pid, mask)?;
        }
        if let Some(eco) = eco_qos {
            set_process_eco_qos(pid, EcoQosState::from(eco))?;
        }
        Ok(())
    }
}
