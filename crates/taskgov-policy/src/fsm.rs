//! Pure typestate Finite-State Machine (FSM) for per-process governance.
//!
//! Guarantees by construction:
//! - Preview-only restraints (`enforced_on_os == false`) NEVER emit real OS restores (`B2`).
//! - `enforced_level` only advances upon OS actuator confirmation (`M1`).
//! - Enforced OS restraints transition through `PendingRestore` and retain their exact saved
//!   OS attributes until restoration is confirmed on the OS (`B4`).

use serde::{Deserialize, Serialize};
use taskgov_core::{CpuTopologySnapshot, PartitionModeDto};

use crate::config::{CoreTierTarget, EcoQosTarget, PriorityTarget, ProBalanceConfig};

/// Four-level escalating restraint lattice: `L0 < L1 < L2 < L3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestraintLevel {
    L0Unrestricted,
    L1PriorityOnly,
    L2CorePoolIsolated,
    L3FullEcoIsolated,
}

impl RestraintLevel {
    pub fn target_for(
        cfg: &ProBalanceConfig,
        topology: &CpuTopologySnapshot,
        latency_pressure: bool,
    ) -> Self {
        let can_partition = match topology.partition.mode {
            PartitionModeDto::HybridPE => {
                cfg.assign_efficiency_cores && !topology.partition.background_pool_ids.is_empty()
            }
            PartitionModeDto::UniformSmtReserve => {
                cfg.enable_smt_reserve_on_uniform
                    && !topology.partition.background_pool_ids.is_empty()
            }
            PartitionModeDto::SingleCoreNone => false,
        };

        if cfg.enable_conformal_gating && !latency_pressure {
            return Self::L1PriorityOnly;
        }

        match (can_partition, cfg.enable_eco_qos) {
            (true, true) => Self::L3FullEcoIsolated,
            (true, false) => Self::L2CorePoolIsolated,
            (false, true) => Self::L3FullEcoIsolated,
            (false, false) => Self::L1PriorityOnly,
        }
    }

    pub fn actuator_targets(
        self,
        cfg: &ProBalanceConfig,
        topology: &CpuTopologySnapshot,
    ) -> (Option<CoreTierTarget>, Option<EcoQosTarget>) {
        let core_tier = match self {
            Self::L2CorePoolIsolated | Self::L3FullEcoIsolated => match topology.partition.mode {
                PartitionModeDto::HybridPE if cfg.assign_efficiency_cores => {
                    Some(CoreTierTarget::Efficiency)
                }
                PartitionModeDto::UniformSmtReserve if cfg.enable_smt_reserve_on_uniform => {
                    Some(CoreTierTarget::BackgroundPool)
                }
                _ => None,
            },
            Self::L0Unrestricted | Self::L1PriorityOnly => None,
        };
        let eco_qos = match self {
            Self::L3FullEcoIsolated if cfg.enable_eco_qos => Some(EcoQosTarget::Enabled),
            _ => None,
        };
        (core_tier, eco_qos)
    }

    #[inline]
    pub const fn uses_core_pool(self) -> bool {
        matches!(self, Self::L2CorePoolIsolated | Self::L3FullEcoIsolated)
    }

    #[inline]
    pub const fn uses_eco_qos(self) -> bool {
        matches!(self, Self::L3FullEcoIsolated)
    }

    /// Joint multi-resource QoS targets (`ProcessMemoryPriority`, `ProcessIoPriority`) applied
    /// on `L3FullEcoIsolated` when `cfg.enable_multi_resource_qos` is enabled.
    #[inline]
    pub const fn multi_resource_targets(self, cfg: &ProBalanceConfig) -> (Option<u8>, Option<u8>) {
        match self {
            Self::L3FullEcoIsolated if cfg.enable_multi_resource_qos => (Some(2), Some(1)),
            _ => (None, None),
        }
    }
}

/// Exact pre-intervention OS attributes captured via `VerifiedProcessHandle` before mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProcessSnapshot {
    pub priority: PriorityTarget,
    pub default_cpu_sets: Vec<u32>,
    #[serde(default)]
    pub affinity_mask: Option<usize>,
    /// Raw `(ControlMask, StateMask)` captured via `GetProcessInformation(ProcessPowerThrottling)`.
    #[serde(default)]
    pub power_throttling: Option<(u32, u32)>,
    /// Raw `MemoryPriority` (`1..=5`) captured via `GetProcessInformation(ProcessMemoryPriority)`.
    #[serde(default)]
    pub memory_priority: Option<u8>,
    /// Raw `IoPriorityHint` (`0..=3`) captured via `NtQueryInformationProcess(ProcessIoPriority)`.
    #[serde(default)]
    pub io_priority: Option<u8>,
}

impl SavedProcessSnapshot {
    /// Fills any missing optional original OS fields from a later snapshot WITHOUT ever
    /// overwriting an attribute already captured prior to TaskGov's first mutation (`B5`).
    pub fn merge_missing_originals(&mut self, incoming: &Self) {
        if let Some(aff) = incoming.affinity_mask {
            self.affinity_mask.get_or_insert(aff);
        }
        if let Some(pt) = incoming.power_throttling {
            self.power_throttling.get_or_insert(pt);
        }
        if let Some(mp) = incoming.memory_priority {
            self.memory_priority.get_or_insert(mp);
        }
        if let Some(io) = incoming.io_priority {
            self.io_priority.get_or_insert(io);
        }
    }
}

/// Independent per-resource mutation ownership tracked across ProBalance and StaticRule (`B01`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResourceOwnership {
    pub priority: bool,
    pub cores: bool,
    pub power_throttling: bool,
    pub memory_priority: bool,
    pub io_priority: bool,
}

impl ResourceOwnership {
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self {
            priority: self.priority || other.priority,
            cores: self.cores || other.cores,
            power_throttling: self.power_throttling || other.power_throttling,
            memory_priority: self.memory_priority || other.memory_priority,
            io_priority: self.io_priority || other.io_priority,
        }
    }

    #[inline]
    pub const fn any(self) -> bool {
        self.priority
            || self.cores
            || self.power_throttling
            || self.memory_priority
            || self.io_priority
    }
}

/// Reason a process is protected from restraint during a governor tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionReason {
    ForegroundWindow,
    ForegroundAppGroup,
    ForegroundSubtree,
    WctBlocker,
    LavdLatencyCritical,
    RealtimeProcess,
}

impl ProtectionReason {
    /// Strict urgency hierarchy for `B03` retry-backoff breakout:
    /// an urgent foreground, WCT blocker, or Realtime transition MUST immediately break out
    /// of a backoff entered while only soft `LavdLatencyCritical` protection was active.
    #[inline]
    pub const fn urgency(self) -> u8 {
        match self {
            Self::LavdLatencyCritical => 1,
            Self::ForegroundSubtree => 2,
            Self::ForegroundAppGroup => 3,
            Self::ForegroundWindow | Self::WctBlocker | Self::RealtimeProcess => 4,
        }
    }
}

/// Explicit typestate FSM for adaptive ProBalance restraint of a single `ProcessIdentity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessGovState {
    Unrestrained {
        high_cpu_streak: u32,
    },
    Restrained {
        /// Planned/previewed target level.
        level: RestraintLevel,
        /// Confirmed level actually enforced on the Windows OS (`L0Unrestricted` if Dry-Run only).
        enforced_level: RestraintLevel,
        /// `true` iff `enforced_level > L0Unrestricted` (Win32 actuator confirmed OS mutation).
        enforced_on_os: bool,
        mutated: ResourceOwnership,
        low_cpu_streak: u32,
        saved: Option<SavedProcessSnapshot>,
    },
    /// OS restoration has been emitted for an enforced process and is awaiting OS confirmation.
    /// Retains the exact `saved` snapshot so transient restore failures can retry cleanly (`B4`).
    PendingRestore {
        enforced_level: RestraintLevel,
        mutated: ResourceOwnership,
        /// Preserves externally promoted `Realtime` priority when restoring cores/QoS (`B02`).
        preserve_external_realtime: bool,
        saved: Option<SavedProcessSnapshot>,
    },
    /// Used ONLY when a process with zero OS modifications receives `ERROR_ACCESS_DENIED` (`B3`).
    AccessDeniedBackoff {
        until_ms: u64,
        attempts: u32,
    },
}

impl Default for ProcessGovState {
    fn default() -> Self {
        Self::Unrestrained { high_cpu_streak: 0 }
    }
}

impl ProcessGovState {
    pub const fn is_restrained(&self) -> bool {
        matches!(self, Self::Restrained { .. })
    }

    pub const fn is_enforced_on_os(&self) -> bool {
        matches!(
            self,
            Self::Restrained {
                enforced_on_os: true,
                ..
            } | Self::PendingRestore { .. }
        )
    }

    pub const fn is_pending_restore(&self) -> bool {
        matches!(self, Self::PendingRestore { .. })
    }

    pub const fn restraint_level(&self) -> RestraintLevel {
        match self {
            Self::Restrained { level, .. } => *level,
            Self::PendingRestore { enforced_level, .. } => *enforced_level,
            Self::Unrestrained { .. } | Self::AccessDeniedBackoff { .. } => {
                RestraintLevel::L0Unrestricted
            }
        }
    }

    pub const fn enforced_level(&self) -> RestraintLevel {
        match self {
            Self::Restrained { enforced_level, .. } => *enforced_level,
            Self::PendingRestore { enforced_level, .. } => *enforced_level,
            Self::Unrestrained { .. } | Self::AccessDeniedBackoff { .. } => {
                RestraintLevel::L0Unrestricted
            }
        }
    }

    pub const fn is_backed_off(&self, now_ms: u64) -> bool {
        matches!(self, Self::AccessDeniedBackoff { until_ms, .. } if now_ms < *until_ms)
    }
}

/// Pure FSM transition directive returned by [`step_probalance_fsm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsmCommand {
    None,
    Restrain {
        level: RestraintLevel,
        escalation: bool,
        dry_run_reconcile: bool,
    },
    Restore {
        saved: Option<SavedProcessSnapshot>,
        mutated: ResourceOwnership,
        /// `true` iff this process has confirmed OS mutations (`enforced_on_os == true`) that
        /// MUST be restored on the OS regardless of current `dry_run`. When `false`, the process
        /// was NEVER modified on the OS and MUST NOT trigger any Win32 restore syscall (`B2`).
        must_restore_os: bool,
        immediate_protection: Option<ProtectionReason>,
    },
}

/// Pure single-tick input to [`step_probalance_fsm`] (zero OS I/O; directly model-checkable).
#[derive(Debug, Clone, Copy)]
pub struct FsmTickInput {
    pub now_ms: u64,
    pub dry_run: bool,
    pub protection: Option<ProtectionReason>,
    pub exceeds_proc_cpu: bool,
    pub system_busy: bool,
    pub below_release_cpu: bool,
    pub target_level: RestraintLevel,
    pub assign_cores: bool,
    pub enable_eco: bool,
    pub sustain_ticks: u32,
    pub release_ticks: u32,
}

/// Deterministic state transition function for one process under ProBalance + uPIP-WCT + Conformal.
pub fn step_probalance_fsm(state: &mut ProcessGovState, input: FsmTickInput) -> FsmCommand {
    // PendingRestore ALWAYS retries OS restoration until confirmed by executor (`B4`),
    // unless external Realtime promotion left zero non-priority OS mutations to undo (`B02`).
    if let ProcessGovState::PendingRestore {
        mutated,
        preserve_external_realtime,
        saved,
        ..
    } = state
    {
        if input.protection == Some(ProtectionReason::RealtimeProcess) {
            *preserve_external_realtime = true;
        }
        let mut eff_mutated = *mutated;
        if *preserve_external_realtime {
            eff_mutated.priority = false;
        }
        let has_affinity = saved.as_ref().and_then(|s| s.affinity_mask).is_some();
        if !eff_mutated.any() && !has_affinity {
            *state = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
            return FsmCommand::None;
        }
        return FsmCommand::Restore {
            saved: saved.clone(),
            mutated: eff_mutated,
            must_restore_os: true,
            immediate_protection: input.protection,
        };
    }

    // Expire AccessDeniedBackoff cleanly once backoff window elapses.
    if let ProcessGovState::AccessDeniedBackoff { until_ms, .. } = *state {
        if input.now_ms < until_ms {
            return FsmCommand::None;
        }
        *state = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
    }

    // Immediate protection / uPIP-WCT / Realtime restoration path.
    if let Some(reason) = input.protection {
        return match state {
            ProcessGovState::Restrained {
                enforced_level,
                enforced_on_os,
                mutated,
                saved,
                ..
            } => {
                let was_enforced = *enforced_on_os;
                let preserve_rt = reason == ProtectionReason::RealtimeProcess;
                let mut eff_mutated = *mutated;
                if preserve_rt {
                    eff_mutated.priority = false;
                }
                let has_affinity = saved.as_ref().and_then(|s| s.affinity_mask).is_some();
                let needs_os_work = was_enforced && (eff_mutated.any() || has_affinity);
                let saved_clone = saved.clone();
                if needs_os_work {
                    *state = ProcessGovState::PendingRestore {
                        enforced_level: *enforced_level,
                        mutated: *mutated,
                        preserve_external_realtime: preserve_rt,
                        saved: saved_clone.clone(),
                    };
                } else {
                    *state = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
                    if was_enforced {
                        return FsmCommand::None;
                    }
                }
                FsmCommand::Restore {
                    saved: saved_clone,
                    mutated: eff_mutated,
                    must_restore_os: needs_os_work,
                    immediate_protection: Some(reason),
                }
            }
            ProcessGovState::Unrestrained { high_cpu_streak } => {
                *high_cpu_streak = 0;
                FsmCommand::None
            }
            ProcessGovState::PendingRestore { .. }
            | ProcessGovState::AccessDeniedBackoff { .. } => FsmCommand::None,
        };
    }

    match state {
        ProcessGovState::Unrestrained { high_cpu_streak } => {
            if input.exceeds_proc_cpu && input.system_busy {
                *high_cpu_streak = high_cpu_streak.saturating_add(1);
                if *high_cpu_streak >= input.sustain_ticks.max(1) {
                    *state = ProcessGovState::Restrained {
                        level: input.target_level,
                        enforced_level: RestraintLevel::L0Unrestricted,
                        enforced_on_os: false,
                        mutated: ResourceOwnership::default(),
                        low_cpu_streak: 0,
                        saved: None,
                    };
                    return FsmCommand::Restrain {
                        level: input.target_level,
                        escalation: false,
                        dry_run_reconcile: false,
                    };
                }
            } else {
                *high_cpu_streak = 0;
            }
            FsmCommand::None
        }
        ProcessGovState::Restrained {
            level,
            enforced_level,
            enforced_on_os,
            mutated,
            low_cpu_streak,
            saved,
        } => {
            if input.below_release_cpu {
                *low_cpu_streak = low_cpu_streak.saturating_add(1);
                if *low_cpu_streak >= input.release_ticks.max(1) {
                    let was_enforced = *enforced_on_os;
                    let eff_mutated = *mutated;
                    let saved_clone = saved.clone();
                    if was_enforced {
                        *state = ProcessGovState::PendingRestore {
                            enforced_level: *enforced_level,
                            mutated: eff_mutated,
                            preserve_external_realtime: false,
                            saved: saved_clone.clone(),
                        };
                    } else {
                        *state = ProcessGovState::Unrestrained { high_cpu_streak: 0 };
                    }
                    return FsmCommand::Restore {
                        saved: saved_clone,
                        mutated: eff_mutated,
                        must_restore_os: was_enforced,
                        immediate_protection: None,
                    };
                }
                return FsmCommand::None;
            }

            *low_cpu_streak = 0;

            // Live Dry-Run -> Enforce reconciliation: if previously previewed only
            // (`!enforced_on_os`), emit a real OS restraint without mutating `enforced_level`
            // until the Win32 actuator confirms execution.
            if !input.dry_run && !*enforced_on_os && input.exceeds_proc_cpu && input.system_busy {
                *level = input.target_level;
                return FsmCommand::Restrain {
                    level: input.target_level,
                    escalation: false,
                    dry_run_reconcile: true,
                };
            }

            // Escalation: in Enforce mode compare against confirmed `enforced_level` so a
            // preview-only or previously failed escalation is never skipped (`M1`); in Dry-Run
            // compare against planned `level` so preview logs don't spam every tick.
            let baseline_level = if input.dry_run {
                *level
            } else {
                *enforced_level
            };
            if input.exceeds_proc_cpu && input.system_busy && input.target_level > baseline_level {
                *level = input.target_level;
                return FsmCommand::Restrain {
                    level: input.target_level,
                    escalation: *enforced_on_os,
                    dry_run_reconcile: !input.dry_run && !*enforced_on_os,
                };
            }

            FsmCommand::None
        }
        ProcessGovState::PendingRestore { .. } | ProcessGovState::AccessDeniedBackoff { .. } => {
            FsmCommand::None
        }
    }
}
