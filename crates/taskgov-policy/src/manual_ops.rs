//! Verified manual working-set trim and process termination handlers for [`GovernorRuntime`].

use taskgov_core::SystemSnapshot;
use taskgov_sys::{
    terminate_verified_process_non_realtime, trim_verified_working_set_measured, TerminateOutcome,
};

use crate::engine::{DecisionOutcome, GovernorAction, GovernorDecision, RuleSource};
use crate::executor::GovernorRuntime;
use crate::manual::{
    check_manual_target_safety, classify_manual_sys_error, ManualActionKind, ManualActionResult,
};

impl GovernorRuntime {
    pub(crate) fn execute_manual_trim(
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

    pub(crate) fn execute_manual_terminate(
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
