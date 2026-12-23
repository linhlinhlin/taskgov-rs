//! `taskgov-policy`: Pure deterministic Resource Governor policy engine, typestate FSM,
//! WCT-aware uPIP, conformal latency lattice, Refault-Aware SmartTrim, and Zero-TOCTOU executor.

#![forbid(unsafe_code)]

pub mod config;
pub mod engine;
mod engine_subsystems;
pub mod executor;
pub mod fsm;
pub mod manual;
mod manual_ext;

pub use config::{
    wildcard_match_ci, ConfigFormat, CoreTierTarget, EcoQosTarget, GovernorConfig,
    MemoryGuardConfig, PolicyError, PowerPlanPreset, PowerProfileRule, PriorityTarget,
    ProBalanceConfig, ProcessRule,
};
pub use engine::{
    find_process_identity, DecisionOutcome, GovernorAction, GovernorDecision, GovernorEngine,
    RuleSource,
};
pub use executor::{GovernorRuntime, TickSummary};
pub use fsm::{
    step_probalance_fsm, FsmCommand, FsmTickInput, ProcessGovState, ProtectionReason,
    ResourceOwnership, RestraintLevel, SavedProcessSnapshot,
};
pub use manual::{check_manual_target_safety, ManualActionKind, ManualActionResult};
