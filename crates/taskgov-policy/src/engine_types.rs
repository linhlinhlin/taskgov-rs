//! Pure data transfer types and per-process tracking state for [`crate::engine::GovernorEngine`].

use serde::{Deserialize, Serialize};
use taskgov_core::ProcessIdentity;

use crate::config::{CoreTierTarget, EcoQosTarget, PowerPlanPreset, PriorityTarget};
use crate::fsm::{ProcessGovState, ResourceOwnership, RestraintLevel, SavedProcessSnapshot};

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
