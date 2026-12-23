//! Safe Zero-TOCTOU operator-initiated manual process actions (`Restrain`, `Restore`, `Trim`).
//!
//! Strictly refuses kernel/system PIDs (`<= 4`), self PID, Realtime processes (`base_priority >= 24`),
//! and critical Windows system daemons, while preserving original pre-intervention Win32/NT state so
//! `restore_all()` and process exit `Drop` never leave orphaned OS mutations.

use serde::{Deserialize, Serialize};
use taskgov_core::{ProcessIdentity, SystemSnapshot};
use taskgov_sys::{
    apply_verified_controls_non_realtime, restore_verified_controls_preserving_realtime,
    terminate_verified_process_non_realtime, trim_verified_working_set_measured, EcoQosState,
    PriorityClass, ProcessControlPatch, ResourceRestoreMask, SavedProcessState, SysError,
    TerminateOutcome,
};

use crate::config::{EcoQosTarget, PriorityTarget};
use crate::engine::{DecisionOutcome, GovernorAction, GovernorDecision, RuleSource};
use crate::executor::{ownership_from_sys_mask, snapshot_from_sys, GovernorRuntime};
use crate::fsm::RestraintLevel;

/// Explicit direct-manipulation action requested by the operator from `wtm gui` or `wtm web`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualActionKind {
    /// Lower priority to `BelowNormal` and enable Windows Efficiency Mode (`EcoQoS`).
    Restrain,
    /// Faithfully restore the process's saved pre-intervention priority & EcoQoS state.
    Restore,
    /// Trim idle working-set RAM on a Zero-TOCTOU verified handle and measure real reclaimed bytes.
    Trim,
    /// Terminate a non-critical, non-Realtime process on a Zero-TOCTOU verified handle.
    Terminate,
    /// Terminate a process and all causally valid descendants bottom-up (Zero-TOCTOU verified).
    TerminateTree,
    /// Write an on-demand Windows MiniDump (`MiniDumpNormal`) to `%TEMP%\TaskGov-Dumps`.
    CreateDump,
}

impl ManualActionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Restrain => "restrain",
            Self::Restore => "restore",
            Self::Trim => "trim",
            Self::Terminate => "terminate",
            Self::TerminateTree => "terminate_tree",
            Self::CreateDump => "create_dump",
        }
    }
}

/// Real OS execution result returned synchronously to `wtm gui` / `wtm web` after a manual action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualActionResult {
    pub ok: bool,
    pub pid: u32,
    pub process_name: String,
    pub action: ManualActionKind,
    pub code: String,
    pub detail: String,
    pub rss_before_bytes: Option<u64>,
    pub rss_after_bytes: Option<u64>,
    pub manually_restrained: bool,
}

impl ManualActionResult {
    fn fail(
        pid: u32,
        process_name: String,
        action: ManualActionKind,
        code: &str,
        detail: String,
        manually_restrained: bool,
    ) -> Self {
        Self {
            ok: false,
            pid,
            process_name,
            action,
            code: code.into(),
            detail,
            rss_before_bytes: None,
            rss_after_bytes: None,
            manually_restrained,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ManualRestraintRecord {
    pub(crate) identity: ProcessIdentity,
    pub(crate) process_name: String,
    pub(crate) saved: SavedProcessState,
    pub(crate) mask: ResourceRestoreMask,
}

const CRITICAL_MANUAL_PROTECTED_NAMES: &[&str] = &[
    "system",
    "system idle process",
    "idle",
    "registry",
    "memory compression",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "msmpeng.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "ntoskrnl.exe",
    "audiodg.exe",
    "taskgov.exe",
    "taskgov-rs.exe",
    "taskgov-service.exe",
    "wtm.exe",
];

/// Validates that `(pid, process_name, base_priority)` is safe for direct operator restraint/trim.
pub fn check_manual_target_safety(
    pid: u32,
    self_pid: u32,
    process_name: &str,
    base_priority: i32,
) -> Result<(), (&'static str, String)> {
    if pid <= 4 {
        return Err((
            "protected_system",
            format!("PID {pid} is a protected Windows kernel process"),
        ));
    }
    if pid == self_pid {
        return Err((
            "protected_self",
            format!("PID {pid} is the active TaskGov control-plane process"),
        ));
    }
    if base_priority >= 24 {
        return Err((
            "protected_realtime",
            format!(
                "{process_name} (PID {pid}) runs at Realtime priority ({base_priority}) and is protected"
            ),
        ));
    }
    let lower = process_name.trim().to_ascii_lowercase();
    if CRITICAL_MANUAL_PROTECTED_NAMES.contains(&lower.as_str()) {
        return Err((
            "protected_system",
            format!("{process_name} (PID {pid}) is a critical Windows OS process"),
        ));
    }
    Ok(())
}

pub(crate) fn is_process_gone_or_recycled(err: &SysError) -> bool {
    err.is_identity_mismatch() || matches!(err, SysError::Win32 { code: 87, .. })
}

pub(crate) fn classify_manual_sys_error(err: &SysError) -> (&'static str, DecisionOutcome) {
    if err.is_identity_mismatch() {
        (
            "identity_mismatch",
            DecisionOutcome::IdentityMismatchSkipped,
        )
    } else if err.is_access_denied() {
        ("access_denied", DecisionOutcome::AccessDeniedBackoff)
    } else {
        ("os_error", DecisionOutcome::Failed(err.to_string()))
    }
}

pub(crate) fn restore_action_from_record(rec: &ManualRestraintRecord) -> GovernorAction {
    let snap = snapshot_from_sys(rec.saved.clone());
    GovernorAction::RestoreProcess {
        priority: snap.priority,
        restore_cpu_sets: Some(snap.default_cpu_sets),
        restore_affinity_mask: snap.affinity_mask,
        restore_power_throttling: snap.power_throttling,
        restore_memory_priority: snap.memory_priority,
        restore_io_priority: snap.io_priority,
        restore_mask: ownership_from_sys_mask(rec.mask),
    }
}

impl GovernorRuntime {
    /// Executes an explicit operator-requested live OS action (`Restrain`, `Restore`, `Trim`, or
    /// `Terminate`) with Zero-TOCTOU identity verification, critical-process guards, and guaranteed
    /// rollback tracking.
    pub fn execute_manual_action(
        &mut self,
        pid: u32,
        action: ManualActionKind,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        self.execute_manual_action_verified(pid, None, action, snapshot, now_ms)
    }

    /// Executes an operator-requested manual OS action while strictly verifying that the target
    /// process still matches the caller's anchored `expected_creation_time_100ns` (when provided),
    /// closing cross-tick PID recycling races before any Win32 handle is opened.
    pub fn execute_manual_action_verified(
        &mut self,
        pid: u32,
        expected_creation_time_100ns: Option<i64>,
        action: ManualActionKind,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        if action != ManualActionKind::Restore {
            if let Some(proc) =
                snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
            {
                if let Err((code, detail)) = check_manual_target_safety(
                    pid,
                    std::process::id(),
                    &proc.name,
                    proc.base_priority,
                ) {
                    return ManualActionResult::fail(
                        pid,
                        proc.name.clone(),
                        action,
                        code,
                        detail,
                        self.manual_restraints.contains_key(&proc.identity),
                    );
                }
            }
        }
        if let Some(exp_ct) = expected_creation_time_100ns {
            if exp_ct <= 0 {
                return ManualActionResult::fail(
                    pid,
                    format!("PID {pid}"),
                    action,
                    "identity_mismatch",
                    format!("PID {pid} rejected: invalid non-positive expected creation timestamp"),
                    self.is_manually_restrained_pid(pid),
                );
            }
            if let Some(proc) =
                snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
            {
                if proc.identity.creation_time_100ns != exp_ct {
                    return ManualActionResult::fail(
                        pid,
                        proc.name.clone(),
                        action,
                        "identity_mismatch",
                        format!(
                            "PID {pid} was recycled (expected creation_time={exp_ct}, live={}); refused {action:?}",
                            proc.identity.creation_time_100ns
                        ),
                        self.is_manually_restrained_pid(pid),
                    );
                }
            }
        }
        match action {
            ManualActionKind::Restore => {
                self.execute_manual_restore(pid, expected_creation_time_100ns, snapshot, now_ms)
            }
            ManualActionKind::Restrain => self.execute_manual_restrain(pid, snapshot, now_ms),
            ManualActionKind::Trim => self.execute_manual_trim(pid, snapshot, now_ms),
            ManualActionKind::Terminate => self.execute_manual_terminate(pid, snapshot, now_ms),
            ManualActionKind::TerminateTree => {
                self.execute_manual_terminate_tree(pid, snapshot, now_ms)
            }
            ManualActionKind::CreateDump => self.execute_manual_create_dump(pid, snapshot, now_ms),
        }
    }

    fn execute_manual_restrain(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult::fail(
                pid,
                format!("PID {pid}"),
                ManualActionKind::Restrain,
                "not_found",
                format!("PID {pid} is not present in the current live process snapshot"),
                self.is_manually_restrained_pid(pid),
            );
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult::fail(
                pid,
                proc.name.clone(),
                ManualActionKind::Restrain,
                code,
                detail,
                false,
            );
        }
        let id = proc.identity;
        if self
            .manual_restraints
            .get(&id)
            .is_some_and(|rec| rec.mask.priority && rec.mask.power_throttling)
        {
            return ManualActionResult {
                ok: true,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: "already_restrained".into(),
                detail: format!("{} (PID {pid}) is already restrained", proc.name),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: true,
            };
        }
        if self.engine.has_enforced_state_for(id) {
            return ManualActionResult::fail(
                pid,
                proc.name.clone(),
                ManualActionKind::Restrain,
                "governed_by_engine",
                format!(
                    "{} (PID {pid}) is already governed by the automatic engine",
                    proc.name
                ),
                false,
            );
        }
        let patch = ProcessControlPatch {
            priority: Some(PriorityClass::BelowNormal),
            cpu_sets: None,
            affinity_mask: None,
            eco_qos: Some(EcoQosState::Enabled),
            memory_priority: None,
            io_priority: None,
        };
        let applied_mask = ResourceRestoreMask {
            priority: true,
            cores: false,
            power_throttling: true,
            memory_priority: false,
            io_priority: false,
        };
        let decision_action = GovernorAction::RestrainProcess {
            level: RestraintLevel::L1PriorityOnly,
            priority: PriorityTarget::BelowNormal,
            core_tier: None,
            eco_qos: Some(EcoQosTarget::Enabled),
            memory_priority: None,
            io_priority: None,
        };
        match apply_verified_controls_non_realtime(id.pid, id.creation_time_100ns, &patch) {
            Ok(None) => ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: "protected_realtime".into(),
                detail: format!(
                    "{} (PID {pid}) was promoted to Realtime priority and is protected",
                    proc.name
                ),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&id),
            },
            Ok(Some(saved)) => {
                self.manual_restraints
                    .entry(id)
                    .and_modify(|rec| {
                        if !rec.mask.priority {
                            rec.saved.priority = saved.priority;
                            rec.mask.priority = true;
                        }
                        if !rec.mask.power_throttling {
                            rec.saved.power_throttling = saved.power_throttling;
                            rec.mask.power_throttling = true;
                        }
                    })
                    .or_insert_with(|| ManualRestraintRecord {
                        identity: id,
                        process_name: proc.name.clone(),
                        saved,
                        mask: applied_mask,
                    });
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Operator lowered priority to BelowNormal + Efficiency Mode (EcoQoS)"
                        .into(),
                    action: decision_action,
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: "applied".into(),
                    detail: format!("{} (PID {pid}) lowered to BelowNormal + EcoQoS", proc.name),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: true,
                }
            }
            Err(SysError::PartialRollbackFailed {
                primary,
                rollback,
                saved,
                mutated,
            }) => {
                let prev_aff = self
                    .manual_restraints
                    .get(&id)
                    .and_then(|r| r.saved.affinity_mask);
                let mut merged_saved = *saved;
                if merged_saved.affinity_mask.is_none() {
                    merged_saved.affinity_mask = prev_aff;
                }
                self.manual_restraints.insert(
                    id,
                    ManualRestraintRecord {
                        identity: id,
                        process_name: proc.name.clone(),
                        saved: merged_saved,
                        mask: mutated,
                    },
                );
                let detail = format!("partial rollback failed ({primary}; {rollback})");
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: detail.clone(),
                    action: decision_action,
                    dry_run: false,
                    outcome: DecisionOutcome::Failed(detail.clone()),
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: "partial_rollback".into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: true,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual restrain rejected: {detail}"),
                    action: decision_action,
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: self.manual_restraints.contains_key(&id),
                }
            }
        }
    }

    fn execute_manual_restore(
        &mut self,
        pid: u32,
        expected_creation_time_100ns: Option<i64>,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let live_id = snapshot
            .and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
            .map(|p| p.identity);
        let id_opt = if let Some(exp_ct) = expected_creation_time_100ns {
            let anchored = taskgov_core::ProcessIdentity {
                pid,
                creation_time_100ns: exp_ct,
            };
            self.manual_restraints
                .contains_key(&anchored)
                .then_some(anchored)
        } else {
            live_id
                .filter(|id| self.manual_restraints.contains_key(id))
                .or_else(|| {
                    self.manual_restraints
                        .keys()
                        .copied()
                        .find(|k| k.pid == pid)
                })
        };
        let Some(id) = id_opt else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Restore,
                code: "not_restrained".into(),
                detail: format!("PID {pid} has no active manual restraint to restore"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            };
        };
        let Some(rec) = self.manual_restraints.get(&id).cloned() else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Restore,
                code: "not_restrained".into(),
                detail: format!("PID {pid} has no active manual restraint to restore"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: false,
            };
        };
        let restore_action = restore_action_from_record(&rec);
        match restore_verified_controls_preserving_realtime(
            rec.identity.pid,
            rec.identity.creation_time_100ns,
            &rec.saved,
            rec.mask,
        ) {
            Ok(()) => {
                self.manual_restraints.remove(&id);
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: rec.process_name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Operator restored original priority and EcoQoS state".into(),
                    action: restore_action,
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: rec.process_name.clone(),
                    action: ManualActionKind::Restore,
                    code: "restored".into(),
                    detail: format!(
                        "{} (PID {pid}) restored to {:?}",
                        rec.process_name, rec.saved.priority
                    ),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: false,
                }
            }
            Err(err) if is_process_gone_or_recycled(&err) => {
                self.manual_restraints.remove(&id);
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: rec.process_name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Process exited before manual restore; cleared tracking".into(),
                    action: restore_action,
                    dry_run: false,
                    outcome: DecisionOutcome::IdentityMismatchSkipped,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: rec.process_name,
                    action: ManualActionKind::Restore,
                    code: "already_exited".into(),
                    detail: format!("PID {pid} already exited; cleared tracking"),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: false,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: rec.process_name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual restore failed: {detail}"),
                    action: restore_action,
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: rec.process_name,
                    action: ManualActionKind::Restore,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: true,
                }
            }
        }
    }

    fn execute_manual_trim(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult::fail(
                pid,
                format!("PID {pid}"),
                ManualActionKind::Trim,
                "not_found",
                format!("PID {pid} is not present in the current live process snapshot"),
                self.is_manually_restrained_pid(pid),
            );
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult::fail(
                pid,
                proc.name.clone(),
                ManualActionKind::Trim,
                code,
                detail,
                self.manual_restraints.contains_key(&proc.identity),
            );
        }
        let id = proc.identity;
        let mem_load = snapshot.map(|s| s.sample.memory_load_percent).unwrap_or(0);
        let manually_restrained = self.manual_restraints.contains_key(&id);
        match trim_verified_working_set_measured(id.pid, id.creation_time_100ns) {
            Ok((before, after)) => {
                let saved_mib = before.saturating_sub(after) as f64 / (1024.0 * 1024.0);
                let after_mib = after as f64 / (1024.0 * 1024.0);
                let detail = format!(
                    "Trimmed {} (PID {pid}): reclaimed {:.1} MiB -> {:.1} MiB RSS",
                    proc.name, saved_mib, after_mib
                );
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: detail.clone(),
                    action: GovernorAction::TrimWorkingSet {
                        rss_bytes: before,
                        system_memory_load_percent: mem_load,
                    },
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Trim,
                    code: "trimmed".into(),
                    detail,
                    rss_before_bytes: Some(before),
                    rss_after_bytes: Some(after),
                    manually_restrained,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual working-set trim failed: {detail}"),
                    action: GovernorAction::TrimWorkingSet {
                        rss_bytes: proc.working_set_bytes,
                        system_memory_load_percent: mem_load,
                    },
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Trim,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained,
                }
            }
        }
    }

    fn execute_manual_terminate(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult::fail(
                pid,
                format!("PID {pid}"),
                ManualActionKind::Terminate,
                "not_found",
                format!("PID {pid} is not present in the current live process snapshot"),
                self.is_manually_restrained_pid(pid),
            );
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult::fail(
                pid,
                proc.name.clone(),
                ManualActionKind::Terminate,
                code,
                detail,
                self.manual_restraints.contains_key(&proc.identity),
            );
        }
        let id = proc.identity;
        match terminate_verified_process_non_realtime(id.pid, id.creation_time_100ns) {
            Ok(TerminateOutcome::ProtectedRealtime) => ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Terminate,
                code: "protected_realtime".into(),
                detail: format!(
                    "{} (PID {pid}) runs at Realtime priority and is protected",
                    proc.name
                ),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&id),
            },
            Ok(TerminateOutcome::ProtectedCritical) => ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Terminate,
                code: "protected_system".into(),
                detail: format!(
                    "{} (PID {pid}) is marked critical by Windows and is protected",
                    proc.name
                ),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&id),
            },
            Ok(TerminateOutcome::Terminated) => {
                self.manual_restraints.remove(&id);
                let detail = format!("Terminated {} (PID {pid})", proc.name);
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: "Operator ended task via verified Zero-TOCTOU handle".into(),
                    action: GovernorAction::TerminateProcess,
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Terminate,
                    code: "terminated".into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: false,
                }
            }
            Err(err) => {
                let (code, outcome) = classify_manual_sys_error(&err);
                let detail = err.to_string();
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: format!("Manual terminate failed: {detail}"),
                    action: GovernorAction::TerminateProcess,
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Terminate,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: self.manual_restraints.contains_key(&id),
                }
            }
        }
    }
}
