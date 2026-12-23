//! Extended Zero-TOCTOU operator process actions (`#![forbid(unsafe_code)]`):
//! - `TerminateTree`: verified descendant subtree termination (causality-checked against PID reuse)
//! - `SetAffinity`: verified CPU affinity override tracked in `manual_restraints` for 100% rollback
//! - `CreateDump`: verified on-demand Windows MiniDump creation (`dbghelp.dll` loaded lazily)

use std::collections::{HashMap, HashSet};

use taskgov_core::{ProcessIdentity, ProcessSnapshot, SystemSnapshot};
use taskgov_sys::{
    set_verified_affinity_mask_non_realtime, terminate_verified_process_non_realtime,
    write_verified_minidump, PriorityClass, ResourceRestoreMask, SavedProcessState,
    TerminateOutcome,
};

use crate::engine::{DecisionOutcome, GovernorAction, GovernorDecision, RuleSource};
use crate::executor::GovernorRuntime;
use crate::manual::{
    check_manual_target_safety, classify_manual_sys_error, is_process_gone_or_recycled,
    ManualActionKind, ManualActionResult, ManualRestraintRecord,
};

/// Collects a process and all causally valid descendants in bottom-up (children-first) order.
///
/// Rejects recycled parent PIDs by enforcing `child.creation_time_100ns >= parent.creation_time_100ns`.
pub(crate) fn collect_verified_subtree_bottom_up<'a>(
    root_pid: u32,
    processes: &'a [ProcessSnapshot],
) -> Vec<&'a ProcessSnapshot> {
    let by_pid: HashMap<u32, &'a ProcessSnapshot> =
        processes.iter().map(|p| (p.identity.pid, p)).collect();
    let Some(&root) = by_pid.get(&root_pid) else {
        return Vec::new();
    };
    let mut children_map: HashMap<u32, Vec<&'a ProcessSnapshot>> = HashMap::new();
    for p in processes {
        if p.parent_pid != 0 && p.parent_pid != p.identity.pid {
            if let Some(parent) = by_pid.get(&p.parent_pid) {
                if p.identity.creation_time_100ns >= parent.identity.creation_time_100ns {
                    children_map.entry(p.parent_pid).or_default().push(p);
                }
            }
        }
    }

    let mut post_order: Vec<&'a ProcessSnapshot> = Vec::new();
    let mut visited: HashSet<ProcessIdentity> = HashSet::new();
    let mut stack: Vec<(&'a ProcessSnapshot, bool)> = vec![(root, false)];
    while let Some((node, expanded)) = stack.pop() {
        if expanded {
            post_order.push(node);
            continue;
        }
        if !visited.insert(node.identity) {
            continue;
        }
        stack.push((node, true));
        if let Some(kids) = children_map.get(&node.identity.pid) {
            for &kid in kids {
                if !visited.contains(&kid.identity) {
                    stack.push((kid, false));
                }
            }
        }
    }
    post_order
}

impl GovernorRuntime {
    pub(crate) fn execute_manual_terminate_tree(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(snap) = snapshot else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::TerminateTree,
                code: "not_found".into(),
                detail: format!("No live snapshot available to resolve process tree for PID {pid}"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.is_manually_restrained_pid(pid),
            };
        };
        let subtree = collect_verified_subtree_bottom_up(pid, &snap.processes);
        let Some(&root) = subtree.last() else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::TerminateTree,
                code: "not_found".into(),
                detail: format!("PID {pid} is not present in the current live process snapshot"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.is_manually_restrained_pid(pid),
            };
        };
        let self_pid = std::process::id();
        for &member in &subtree {
            if let Err((code, detail)) = check_manual_target_safety(
                member.identity.pid,
                self_pid,
                &member.name,
                member.base_priority,
            ) {
                return ManualActionResult {
                    ok: false,
                    pid,
                    process_name: root.name.clone(),
                    action: ManualActionKind::TerminateTree,
                    code: code.into(),
                    detail: format!("Process tree termination refused: {detail}"),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: self.manual_restraints.contains_key(&root.identity),
                };
            }
        }

        let mut terminated = 0usize;
        let mut denied = 0usize;
        let mut critical = 0usize;
        let mut other_err = 0usize;
        for &member in &subtree {
            let id = member.identity;
            match terminate_verified_process_non_realtime(id.pid, id.creation_time_100ns) {
                Ok(TerminateOutcome::Terminated) => {
                    terminated += 1;
                    self.manual_restraints.remove(&id);
                }
                Ok(TerminateOutcome::ProtectedCritical | TerminateOutcome::ProtectedRealtime) => {
                    critical += 1;
                }
                Err(err) if is_process_gone_or_recycled(&err) => {
                    terminated += 1;
                    self.manual_restraints.remove(&id);
                }
                Err(err) if err.is_access_denied() => {
                    denied += 1;
                }
                Err(_) => {
                    other_err += 1;
                }
            }
        }
        let ok = terminated == subtree.len() && critical == 0 && denied == 0 && other_err == 0;
        let code = if ok {
            "terminated_tree"
        } else if critical > 0 {
            "protected_system"
        } else if denied > 0 {
            "access_denied"
        } else {
            "os_error"
        };
        let detail = format!(
            "Process tree {} (PID {pid}): ended {terminated}/{} process(es) (denied={denied}, protected={critical}, errors={other_err})",
            root.name,
            subtree.len()
        );
        self.decision_log.push(GovernorDecision {
            timestamp_unix_ms: now_ms,
            pid: Some(pid),
            identity: Some(root.identity),
            process_name: root.name.clone(),
            source: RuleSource::ManualUser,
            reason: detail.clone(),
            action: GovernorAction::TerminateProcess,
            dry_run: false,
            outcome: if ok {
                DecisionOutcome::Applied
            } else {
                DecisionOutcome::Failed(detail.clone())
            },
        });
        ManualActionResult {
            ok,
            pid,
            process_name: root.name.clone(),
            action: ManualActionKind::TerminateTree,
            code: code.into(),
            detail,
            rss_before_bytes: None,
            rss_after_bytes: None,
            manually_restrained: self.manual_restraints.contains_key(&root.identity),
        }
    }

    pub(crate) fn execute_manual_create_dump(
        &mut self,
        pid: u32,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::CreateDump,
                code: "not_found".into(),
                detail: format!("PID {pid} is not present in the current live process snapshot"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.is_manually_restrained_pid(pid),
            };
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::CreateDump,
                code: code.into(),
                detail,
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&proc.identity),
            };
        }
        let id = proc.identity;
        match write_verified_minidump(id.pid, id.creation_time_100ns, &proc.name) {
            Ok((path, bytes)) => {
                let mib = bytes as f64 / (1024.0 * 1024.0);
                let detail = format!("Dump written ({mib:.2} MiB): {}", path.display());
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: detail.clone(),
                    action: GovernorAction::ApplyStaticRule {
                        priority: None,
                        core_tier: None,
                        affinity_mask: None,
                        eco_qos: None,
                    },
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::CreateDump,
                    code: "dump_created".into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: Some(bytes),
                    manually_restrained: self.manual_restraints.contains_key(&id),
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
                    reason: format!("Create dump failed: {detail}"),
                    action: GovernorAction::ApplyStaticRule {
                        priority: None,
                        core_tier: None,
                        affinity_mask: None,
                        eco_qos: None,
                    },
                    dry_run: false,
                    outcome,
                });
                ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::CreateDump,
                    code: code.into(),
                    detail,
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: self.manual_restraints.contains_key(&id),
                }
            }
        }
    }

    /// Applies an explicit operator CPU affinity mask on a Zero-TOCTOU verified process and tracks
    /// the original mask in `manual_restraints` so `Restore` / `restore_all()` / `Drop` restore it.
    pub fn execute_manual_set_affinity_verified(
        &mut self,
        pid: u32,
        expected_creation_time_100ns: Option<i64>,
        affinity_mask: u64,
        snapshot: Option<&SystemSnapshot>,
        now_ms: u64,
    ) -> ManualActionResult {
        let Some(proc) = snapshot.and_then(|s| s.processes.iter().find(|p| p.identity.pid == pid))
        else {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: format!("PID {pid}"),
                action: ManualActionKind::Restrain,
                code: "not_found".into(),
                detail: format!("PID {pid} is not present in the current live process snapshot"),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.is_manually_restrained_pid(pid),
            };
        };
        if let Err((code, detail)) =
            check_manual_target_safety(pid, std::process::id(), &proc.name, proc.base_priority)
        {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: code.into(),
                detail,
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&proc.identity),
            };
        }
        if let Some(exp_ct) = expected_creation_time_100ns {
            if exp_ct <= 0 || proc.identity.creation_time_100ns != exp_ct {
                return ManualActionResult {
                    ok: false,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: "identity_mismatch".into(),
                    detail: format!("PID {pid} identity mismatch; refused SetAffinity"),
                    rss_before_bytes: None,
                    rss_after_bytes: None,
                    manually_restrained: self.manual_restraints.contains_key(&proc.identity),
                };
            }
        }
        let id = proc.identity;
        if self.engine.has_enforced_state_for(id) {
            return ManualActionResult {
                ok: false,
                pid,
                process_name: proc.name.clone(),
                action: ManualActionKind::Restrain,
                code: "governed_by_engine".into(),
                detail: format!(
                    "{} (PID {pid}) is already governed by the automatic engine",
                    proc.name
                ),
                rss_before_bytes: None,
                rss_after_bytes: None,
                manually_restrained: self.manual_restraints.contains_key(&id),
            };
        }
        match set_verified_affinity_mask_non_realtime(
            id.pid,
            id.creation_time_100ns,
            affinity_mask as usize,
        ) {
            Ok((prev_mask, applied_mask)) => {
                // Keep `mask.cores = false` so `restore_verified_controls_preserving_realtime`
                // restores ONLY `saved.affinity_mask` and NEVER clobbers pre-existing OS CPU Sets (`B2`).
                self.manual_restraints
                    .entry(id)
                    .and_modify(|rec| {
                        if rec.saved.affinity_mask.is_none() {
                            rec.saved.affinity_mask = Some(prev_mask);
                        }
                    })
                    .or_insert_with(|| ManualRestraintRecord {
                        identity: id,
                        process_name: proc.name.clone(),
                        saved: SavedProcessState {
                            priority: PriorityClass::Normal,
                            default_cpu_sets: Vec::new(),
                            affinity_mask: Some(prev_mask),
                            power_throttling: None,
                            memory_priority: None,
                            io_priority: None,
                        },
                        mask: ResourceRestoreMask {
                            priority: false,
                            cores: false,
                            power_throttling: false,
                            memory_priority: false,
                            io_priority: false,
                        },
                    });
                let detail = format!(
                    "{} (PID {pid}) CPU affinity set to 0x{applied_mask:X} (saved 0x{prev_mask:X})",
                    proc.name
                );
                self.decision_log.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(pid),
                    identity: Some(id),
                    process_name: proc.name.clone(),
                    source: RuleSource::ManualUser,
                    reason: detail.clone(),
                    action: GovernorAction::ApplyStaticRule {
                        priority: None,
                        core_tier: None,
                        affinity_mask: Some(applied_mask),
                        eco_qos: None,
                    },
                    dry_run: false,
                    outcome: DecisionOutcome::Applied,
                });
                ManualActionResult {
                    ok: true,
                    pid,
                    process_name: proc.name.clone(),
                    action: ManualActionKind::Restrain,
                    code: "affinity_applied".into(),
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
                    reason: format!("Set affinity failed: {detail}"),
                    action: GovernorAction::ApplyStaticRule {
                        priority: None,
                        core_tier: None,
                        affinity_mask: Some(affinity_mask as usize),
                        eco_qos: None,
                    },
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
}
