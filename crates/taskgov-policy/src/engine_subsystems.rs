//! Pure policy engine subsystems: Refault-Aware SmartTrim (`MemoryGuard v2`),
//! App Power Profiles (Dry-Run vs Enforced separation), Safe Denylist, and Foreground/uPIP BFS.

use std::collections::{HashMap, HashSet};

use taskgov_core::{ProcessSnapshot, SystemSnapshot};

use crate::config::{wildcard_match_ci, PriorityTarget};
use crate::engine::{DecisionOutcome, GovernorAction, GovernorDecision, GovernorEngine, RuleSource};
use crate::fsm::{ProcessGovState, ProtectionReason};

impl GovernorEngine {
    /// Produces unified shutdown restoration decisions for EVERY process modified on the OS
    /// (combining ProBalance + StaticRule into one canonical restore to `original_os_snapshot`,
    /// closing `B4` & `B5`), WITHOUT clearing state until `confirm_restore_completed` runs!
    pub fn build_shutdown_restore_decisions(&mut self, now_ms: u64) -> Vec<GovernorDecision> {
        let mut decisions = Vec::new();
        for (&id, entry) in &mut self.tracked {
            let needs_os_restore = entry.fsm.is_enforced_on_os()
                || entry.static_rule_enforced_on_os
                || entry.static_pending_restore;
            if needs_os_restore {
                let saved_snap = entry.original_os_snapshot.clone().or_else(|| match &entry.fsm {
                    ProcessGovState::Restrained { saved, .. }
                    | ProcessGovState::PendingRestore { saved, .. } => saved.clone(),
                    _ => None,
                });
                let restore_prio = saved_snap
                    .as_ref()
                    .map(|s| s.priority)
                    .unwrap_or(PriorityTarget::Normal);
                let restore_sets = saved_snap.as_ref().map(|s| s.default_cpu_sets.clone());
                let restore_aff = saved_snap.as_ref().and_then(|s| s.affinity_mask);
                let (fsm_cores, fsm_eco) = match &entry.fsm {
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
                decisions.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(id.pid),
                    identity: Some(id),
                    process_name: format!("PID {}", id.pid),
                    source: RuleSource::ShutdownRestore,
                    reason: "Governor shutting down; restoring original OS scheduling state".into(),
                    action: GovernorAction::RestoreProcess {
                        priority: restore_prio,
                        restore_cpu_sets: restore_sets,
                        restore_affinity_mask: restore_aff,
                        restore_cores_to_all: fsm_cores || entry.static_assigned_cores,
                        restore_eco_qos: fsm_eco || entry.static_enabled_eco,
                    },
                    dry_run: false,
                    outcome: DecisionOutcome::Planned,
                });
            } else if entry.fsm.is_restrained() && self.config.dry_run {
                entry.fsm = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
            }
        }

        if let Some(prev_guid) = self.saved_power_scheme_guid.clone() {
            decisions.push(GovernorDecision {
                timestamp_unix_ms: now_ms,
                pid: None,
                identity: None,
                process_name: "<system>".into(),
                source: RuleSource::ShutdownRestore,
                reason: "Governor shutting down; restoring original Windows Power Plan".into(),
                action: GovernorAction::RestorePowerPlan {
                    target_guid: prev_guid,
                },
                dry_run: false,
                outcome: DecisionOutcome::Planned,
            });
        }

        decisions
    }

    pub(crate) fn evaluate_memory_guard(
        &mut self,
        proc: &ProcessSnapshot,
        now_ms: u64,
        mem_load: u32,
        decisions: &mut Vec<GovernorDecision>,
    ) {
        let mg = &self.config.memory_guard;
        let entry = self.tracked.entry(proc.identity).or_default();

        // Monitor post-trim refault rate ONLY after a confirmed OS trim (`last_trim_ms`, M5).
        if let Some(last_trim) = entry.last_trim_ms {
            let elapsed_ms = now_ms.saturating_sub(last_trim);
            let watch_ms = mg.refault_watch_window_secs.saturating_mul(1000);
            if elapsed_ms <= watch_ms
                && !entry.refault_recorded_for_last_trim
                && proc.page_fault_rate_per_sec > mg.refault_rate_threshold_per_sec
            {
                entry.refault_recorded_for_last_trim = true;
                entry.refault_backoff_exp = entry.refault_backoff_exp.saturating_add(1).min(8);
                let mult = (1u64 << entry.refault_backoff_exp).min(mg.max_backoff_multiplier as u64);
                let next_cooldown_secs = mg.cooldown_secs.saturating_mul(mult);
                decisions.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(proc.identity.pid),
                    identity: Some(proc.identity),
                    process_name: proc.name.clone(),
                    source: RuleSource::MemoryGuard,
                    reason: format!(
                        "Post-trim refault spike {:.0} PF/s > {:.0} PF/s; backing off trim cooldown to {}s",
                        proc.page_fault_rate_per_sec,
                        mg.refault_rate_threshold_per_sec,
                        next_cooldown_secs
                    ),
                    action: GovernorAction::RefaultBackoff {
                        page_fault_rate_per_sec: proc.page_fault_rate_per_sec,
                        next_cooldown_secs,
                    },
                    dry_run: self.config.dry_run,
                    outcome: DecisionOutcome::DiagnosticOnly,
                });
                return;
            }
        }

        if mem_load < mg.system_memory_threshold_percent {
            return;
        }
        let min_bytes = mg.min_process_rss_mib.saturating_mul(1024 * 1024);
        if proc.working_set_bytes < min_bytes || proc.cpu_percent > mg.max_process_cpu_percent {
            return;
        }
        if proc.page_fault_rate_per_sec > mg.refault_rate_threshold_per_sec {
            return;
        }

        let mult = (1u64 << entry.refault_backoff_exp.min(8)).min(mg.max_backoff_multiplier as u64);
        let effective_cooldown_ms = mg.cooldown_secs.saturating_mul(mult).saturating_mul(1000);
        let relevant_last = if self.config.dry_run {
            entry.last_trim_preview_ms.or(entry.last_trim_ms)
        } else {
            entry.last_trim_ms
        };
        let cooldown_ok = relevant_last
            .map(|last| now_ms.saturating_sub(last) >= effective_cooldown_ms)
            .unwrap_or(true);

        if cooldown_ok {
            if self.config.dry_run {
                // Dry-Run preview never consumes real Enforce cooldown (`last_trim_ms`).
                entry.last_trim_preview_ms = Some(now_ms);
            }
            decisions.push(GovernorDecision {
                timestamp_unix_ms: now_ms,
                pid: Some(proc.identity.pid),
                identity: Some(proc.identity),
                process_name: proc.name.clone(),
                source: RuleSource::MemoryGuard,
                reason: format!(
                    "RAM load {}% >= {}%, idle RSS {:.1} MiB >= {} MiB (PF/s {:.0})",
                    mem_load,
                    mg.system_memory_threshold_percent,
                    proc.working_set_bytes as f64 / (1024.0 * 1024.0),
                    mg.min_process_rss_mib,
                    proc.page_fault_rate_per_sec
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

    /// Evaluates App Power Profiles with strict separation between preview state and confirmed
    /// OS state (`B6`): Dry-Run never prevents later Enforce switching, never restores a plan
    /// that was not switched on the OS, and ALWAYS restores an enforced switch when workload ends.
    pub(crate) fn evaluate_power_profiles(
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
                let needs_emit = if self.config.dry_run {
                    self.preview_power_profile.as_deref() != Some(profile.name.as_str())
                } else {
                    self.enforced_power_profile.as_deref() != Some(profile.name.as_str())
                };
                if needs_emit {
                    if self.config.dry_run {
                        self.preview_power_profile = Some(profile.name.clone());
                    }
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: Some(proc.identity.pid),
                        identity: Some(proc.identity),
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
                if let Some(saved_guid) = self.saved_power_scheme_guid.clone() {
                    let prev_name = self
                        .enforced_power_profile
                        .clone()
                        .unwrap_or_else(|| "active".into());
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: None,
                        identity: None,
                        process_name: "<system>".into(),
                        source: RuleSource::PowerProfile(prev_name.clone()),
                        reason: format!(
                            "Power profile `{prev_name}` workload finished; restoring previous Power Plan"
                        ),
                        action: GovernorAction::RestorePowerPlan {
                            target_guid: saved_guid,
                        },
                        // Must execute real OS restore because we actually switched the OS plan.
                        dry_run: false,
                        outcome: DecisionOutcome::Planned,
                    });
                } else if let Some(prev_preview) = self.preview_power_profile.take() {
                    // Preview-only cleanup (never touches OS: dry_run = true).
                    decisions.push(GovernorDecision {
                        timestamp_unix_ms: now_ms,
                        pid: None,
                        identity: None,
                        process_name: "<system>".into(),
                        source: RuleSource::PowerProfile(prev_preview.clone()),
                        reason: format!(
                            "Dry-Run preview profile `{prev_preview}` finished (no OS plan switch to undo)"
                        ),
                        action: GovernorAction::RestorePowerPlan {
                            target_guid: taskgov_sys::PowerSchemeGuid::BALANCED.to_string(),
                        },
                        dry_run: true,
                        outcome: DecisionOutcome::Planned,
                    });
                }
            }
        }
    }

    pub(crate) fn is_denylisted(&self, name: &str) -> bool {
        self.config
            .denylist
            .iter()
            .any(|pat| wildcard_match_ci(pat, name))
    }

    pub(crate) fn compute_protected_pids(
        &self,
        snapshot: &SystemSnapshot,
        now_ms: u64,
    ) -> HashMap<u32, ProtectionReason> {
        let mut protected = HashMap::new();

        // 1. Highest priority: WCT acyclic blockers + active bounded uPIP leases.
        if self.config.probalance.enable_wct_priority_inheritance {
            for &blocker_pid in &snapshot.wct_dependency.acyclic_blocker_pids {
                protected.insert(blocker_pid, ProtectionReason::WctBlocker);
            }
            for proc in &snapshot.processes {
                if let Some(entry) = self.tracked.get(&proc.identity) {
                    if entry
                        .upip_lease_until_ms
                        .map(|until| now_ms < until)
                        .unwrap_or(false)
                    {
                        protected
                            .entry(proc.identity.pid)
                            .or_insert(ProtectionReason::WctBlocker);
                    }
                }
            }
        }

        let Some(fg_pid) = snapshot.sample.foreground_pid else {
            return protected;
        };
        protected
            .entry(fg_pid)
            .or_insert(ProtectionReason::ForegroundWindow);

        // 2. Foreground app group (same executable name).
        if self.config.probalance.protect_foreground_app_group {
            if let Some(fg_proc) = snapshot.processes.iter().find(|p| p.identity.pid == fg_pid) {
                let fg_name = fg_proc.name.to_ascii_lowercase();
                for p in &snapshot.processes {
                    if p.name.to_ascii_lowercase() == fg_name {
                        protected
                            .entry(p.identity.pid)
                            .or_insert(ProtectionReason::ForegroundAppGroup);
                    }
                }
            }
        }

        // 3. PID-reuse-safe foreground subtree descendants (bounded BFS depth 4).
        // Track `visited` separately from `protected` so BFS traverses THROUGH already-protected
        // AppGroup/WCT nodes to reach their interactive descendants (`M4`).
        if self.config.probalance.protect_foreground_subtree {
            let by_pid: HashMap<u32, &ProcessSnapshot> = snapshot
                .processes
                .iter()
                .map(|p| (p.identity.pid, p))
                .collect();
            let mut visited: HashSet<u32> = HashSet::new();
            visited.insert(fg_pid);
            let mut frontier = vec![fg_pid];
            for _depth in 0..4 {
                if frontier.is_empty() {
                    break;
                }
                let mut next = Vec::new();
                for p in &snapshot.processes {
                    if frontier.contains(&p.parent_pid)
                        && p.identity.pid != p.parent_pid
                        && !visited.contains(&p.identity.pid)
                    {
                        let chronological_ok = by_pid
                            .get(&p.parent_pid)
                            .map(|par| {
                                par.identity.creation_time_100ns == 0
                                    || p.identity.creation_time_100ns == 0
                                    || par.identity.creation_time_100ns
                                        <= p.identity.creation_time_100ns
                            })
                            .unwrap_or(false);
                        if chronological_ok && !self.is_denylisted(&p.name) {
                            visited.insert(p.identity.pid);
                            protected
                                .entry(p.identity.pid)
                                .or_insert(ProtectionReason::ForegroundSubtree);
                            next.push(p.identity.pid);
                        }
                    }
                }
                frontier = next;
            }
        }

        protected
    }
}
