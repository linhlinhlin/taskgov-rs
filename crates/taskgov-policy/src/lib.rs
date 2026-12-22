//! `taskgov-policy`: 100% safe Rust Resource Governor policy engine and runtime executor.
//!
//! Designed around RustWTM's safe-by-default **Dry-Run** principle: every evaluation tick
//! produces explicit [`GovernorDecision`] records explaining *why* an intervention would happen
//! before enforcement is enabled.

#![forbid(unsafe_code)]

pub mod config;
pub mod engine;
pub mod executor;

pub use config::{
    ConfigFormat, CoreTierTarget, EcoQosTarget, GovernorConfig, MemoryGuardConfig, PolicyError,
    PowerPlanPreset, PowerProfileRule, PriorityTarget, ProBalanceConfig, ProcessRule,
};
pub use engine::{
    DecisionOutcome, GovernorAction, GovernorDecision, GovernorEngine, RuleSource,
};
pub use executor::{GovernorRuntime, TickSummary};
