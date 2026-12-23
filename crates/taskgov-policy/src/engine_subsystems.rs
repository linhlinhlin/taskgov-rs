//! Pure policy engine subsystems: Refault-Aware SmartTrim (`MemoryGuard v2`),
//! App Power Profiles (Dry-Run vs Enforced separation), Safe Denylist, and Foreground/uPIP BFS.

use std::collections::{HashMap, HashSet};

use taskgov_core::{ProcessIdentity, ProcessSnapshot, SystemSnapshot};

use crate::config::{wildcard_match_ci, CoreTierTarget, EcoQosTarget, PriorityTarget, ProcessRule};
use crate::engine::{
    DecisionOutcome, GovernorAction, GovernorDecision, GovernorEngine, RuleSource,
    TrackedProcessEntry,
};
use crate::fsm::{
    ProcessGovState, ProtectionReason, ResourceOwnership, RestraintLevel, SavedProcessSnapshot,
};

/// Clears all OS-enforced tracking state on `entry` once restoration completes or external
/// Realtime promotion supersedes the sole priority-only mutation (`B02`).
pub(crate) fn clear_entry_os_state(entry: &mut TrackedProcessEntry) {
    entry.fsm = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
    entry.static_rule_enforced_on_os = false;
    entry.static_rule_is_throttling = false;
    entry.static_pending_restore = false;
    entry.static_rule_applied = None;
    entry.static_mutated = ResourceOwnership::default();
    entry.preserve_external_realtime = false;
    entry.original_os_snapshot = None;
    entry.retry_backoff_until_ms = None;
    entry.retry_backoff_protection_urgency = 0;
}

/// Returns `true` iff any TaskGov OS mutation remains to be restored after honoring
/// `preserve_external_realtime` (`B02`).
pub(crate) fn has_remaining_os_work(
    entry: &TrackedProcessEntry,
    preserve_external_realtime: bool,
) -> bool {
    let fsm_mutated = match &entry.fsm {
        ProcessGovState::Restrained {
            enforced_on_os: true,
            mutated,
            ..
        }
        | ProcessGovState::PendingRestore { mutated, .. } => *mutated,
        _ => ResourceOwnership::default(),
    };
    let mut mask = fsm_mutated.union(entry.static_mutated);
    if preserve_external_realtime {
        mask.priority = false;
    }
    let has_affinity = entry
        .original_os_snapshot
        .as_ref()
        .and_then(|s| s.affinity_mask)
        .is_some();
    mask.any() || has_affinity
}

/// Canonical constructor for `GovernorAction::RestoreProcess` so EVERY restore path
/// (PendingRestore retry, uPIP-WCT release, ProBalance release, StaticRule release, Shutdown)
/// faithfully carries all 6 captured pre-intervention OS attributes and the exact per-resource
/// restoration mask (`B1`, `B4`, `B5`, `B01`, `B02`).
pub(crate) fn build_restore_action(
    canonical: Option<SavedProcessSnapshot>,
    mut restore_mask: ResourceOwnership,
    preserve_external_realtime: bool,
) -> GovernorAction {
    if preserve_external_realtime {
        restore_mask.priority = false;
    }
    let priority = canonical
        .as_ref()
        .map(|s| s.priority)
        .unwrap_or(PriorityTarget::Normal);
    let restore_cpu_sets = canonical.as_ref().map(|s| s.default_cpu_sets.clone());
    let restore_affinity_mask = canonical.as_ref().and_then(|s| s.affinity_mask);
    let restore_power_throttling = canonical.as_ref().and_then(|s| s.power_throttling);
    let restore_memory_priority = canonical.as_ref().and_then(|s| s.memory_priority);
    let restore_io_priority = canonical.and_then(|s| s.io_priority);
    GovernorAction::RestoreProcess {
        priority,
        restore_cpu_sets,
        restore_affinity_mask,
        restore_power_throttling,
        restore_memory_priority,
        restore_io_priority,
        restore_mask,
    }
}

impl GovernorEngine {
    /// Returns `true` iff the engine currently holds an enforced OS mutation (or pending restore)
    /// for `id`, preventing manual operator actions from clobbering the engine's canonical snapshot.
    pub(crate) fn has_enforced_state_for(&self, id: taskgov_core::ProcessIdentity) -> bool {
        self.tracked.get(&id).is_some_and(|e| {
            e.fsm.is_enforced_on_os() || e.static_rule_enforced_on_os || e.static_pending_restore
        })
    }

    /// Evaluates a matched declarative static rule for one process (after ProBalance FSM
    /// confirmed no real OS restoration occurred on this tick).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn evaluate_static_rule_for_process(
        &mut self,
        proc: &ProcessSnapshot,
        rule: &ProcessRule,
        topology: &taskgov_core::CpuTopologySnapshot,
        now_ms: u64,
        current_urgency: u8,
        static_blocked_by_protection: bool,
        decisions: &mut Vec<GovernorDecision>,
    ) {
        let is_realtime = proc.base_priority >= 24;
        // B02-R1: Every valid configured priority target is strictly below `Realtime` (`>= 24`),
        // so NEVER demote a fresh Realtime process via `rule.priority` and never clear its
        // HighQoS override via `EcoQosTarget::Default` or throttle it via `EcoQosTarget::Enabled`.
        let effective_priority = if is_realtime { None } else { rule.priority };
        let effective_eco = if is_realtime
            && matches!(
                rule.eco_qos,
                Some(EcoQosTarget::Enabled | EcoQosTarget::Default)
            ) {
            None
        } else {
            rule.eco_qos
        };
        let effective_tier = rule.core_tier.filter(|tier| match tier {
            CoreTierTarget::All => true,
            CoreTierTarget::Efficiency => topology.is_hybrid,
            CoreTierTarget::Performance => {
                topology.is_hybrid || !topology.partition.interactive_core_ids.is_empty()
            }
            CoreTierTarget::BackgroundPool => !topology.partition.background_pool_ids.is_empty(),
        });
        let has_action = effective_priority.is_some()
            || effective_tier.is_some()
            || rule.affinity_mask.is_some()
            || effective_eco.is_some();

        if !has_action || static_blocked_by_protection {
            return;
        }

        let entry = self.tracked.entry(proc.identity).or_default();
        entry.last_tick_protection_urgency = current_urgency;
        let already_satisfied = entry.static_rule_applied.as_deref() == Some(rule.name.as_str())
            && (self.config.dry_run || entry.static_rule_enforced_on_os);

        if !already_satisfied {
            if self.config.dry_run {
                entry.static_rule_applied = Some(rule.name.clone());
            }
            decisions.push(GovernorDecision {
                timestamp_unix_ms: now_ms,
                pid: Some(proc.identity.pid),
                identity: Some(proc.identity),
                process_name: proc.name.clone(),
                source: RuleSource::StaticRule(rule.name.clone()),
                reason: format!("Matched declarative rule `{}`", rule.name),
                action: GovernorAction::ApplyStaticRule {
                    priority: effective_priority,
                    core_tier: effective_tier,
                    affinity_mask: rule.affinity_mask,
                    eco_qos: effective_eco,
                },
                dry_run: self.config.dry_run,
                outcome: DecisionOutcome::Planned,
            });
        }
    }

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
                let saved_snap = entry
                    .original_os_snapshot
                    .clone()
                    .or_else(|| match &entry.fsm {
                        ProcessGovState::Restrained { saved, .. }
                        | ProcessGovState::PendingRestore { saved, .. } => saved.clone(),
                        _ => None,
                    });
                let (fsm_mutated, fsm_preserve_rt) = match &entry.fsm {
                    ProcessGovState::Restrained { mutated, .. } => (*mutated, false),
                    ProcessGovState::PendingRestore {
                        mutated,
                        preserve_external_realtime,
                        ..
                    } => (*mutated, *preserve_external_realtime),
                    _ => (ResourceOwnership::default(), false),
                };
                let preserve_rt = fsm_preserve_rt || entry.preserve_external_realtime;
                if !has_remaining_os_work(entry, preserve_rt) {
                    clear_entry_os_state(entry);
                    continue;
                }
                decisions.push(GovernorDecision {
                    timestamp_unix_ms: now_ms,
                    pid: Some(id.pid),
                    identity: Some(id),
                    process_name: format!("PID {}", id.pid),
                    source: RuleSource::ShutdownRestore,
                    reason: "Governor shutting down; restoring original OS scheduling state".into(),
                    action: build_restore_action(
                        saved_snap,
                        fsm_mutated.union(entry.static_mutated),
                        preserve_rt,
                    ),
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
                let mult =
                    (1u64 << entry.refault_backoff_exp).min(mg.max_backoff_multiplier as u64);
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

    /// Commits a successful OS restraint execution onto the FSM (`M1`, `B5`, `B01`).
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
}
