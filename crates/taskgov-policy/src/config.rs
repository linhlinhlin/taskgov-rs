//! Declarative TOML and YAML configuration for the TaskGov-RS Resource Governor.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use taskgov_sys::{EcoQosState, PowerSchemeGuid, PriorityClass};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("I/O error reading/writing config `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Failed to parse TOML config: {0}")]
    TomlParse(#[from] toml::de::Error),

    #[error("Failed to serialize TOML config: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("Failed to parse YAML config: {0}")]
    YamlParse(#[from] serde_yaml::Error),

    #[error("Invalid governor configuration: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFormat {
    Toml,
    Yaml,
}

impl ConfigFormat {
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("yaml") | Some("yml") => Self::Yaml,
            _ => Self::Toml,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PriorityTarget {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    Realtime,
}

impl From<PriorityTarget> for PriorityClass {
    fn from(value: PriorityTarget) -> Self {
        match value {
            PriorityTarget::Idle => Self::Idle,
            PriorityTarget::BelowNormal => Self::BelowNormal,
            PriorityTarget::Normal => Self::Normal,
            PriorityTarget::AboveNormal => Self::AboveNormal,
            PriorityTarget::High => Self::High,
            PriorityTarget::Realtime => Self::Realtime,
        }
    }
}

impl From<PriorityClass> for PriorityTarget {
    fn from(value: PriorityClass) -> Self {
        match value {
            PriorityClass::Idle => Self::Idle,
            PriorityClass::BelowNormal => Self::BelowNormal,
            PriorityClass::Normal => Self::Normal,
            PriorityClass::AboveNormal => Self::AboveNormal,
            PriorityClass::High => Self::High,
            PriorityClass::Realtime => Self::Realtime,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoreTierTarget {
    /// Route process to E-cores on hybrid CPUs (soft hint via `SetProcessDefaultCpuSets`).
    Efficiency,
    /// Route process to P-cores / interactive reserve core via `SetProcessDefaultCpuSets`.
    Performance,
    /// Hardware-universal background compute pool: E-cores on hybrid CPUs OR C-1 physical
    /// cores on uniform multi-core SMT CPUs (keeping one complete physical core isolated).
    BackgroundPool,
    /// Clear default CPU Sets and let Windows schedule across all cores.
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EcoQosTarget {
    Enabled,
    Disabled,
    Default,
}

impl From<EcoQosTarget> for EcoQosState {
    fn from(value: EcoQosTarget) -> Self {
        match value {
            EcoQosTarget::Enabled => Self::Enabled,
            EcoQosTarget::Disabled => Self::Disabled,
            EcoQosTarget::Default => Self::Default,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerPlanPreset {
    Balanced,
    HighPerformance,
    PowerSaver,
    UltimatePerformance,
    Custom(String),
}

impl PowerPlanPreset {
    pub fn to_guid(&self) -> Result<PowerSchemeGuid, PolicyError> {
        match self {
            Self::Balanced => Ok(PowerSchemeGuid::BALANCED),
            Self::HighPerformance => Ok(PowerSchemeGuid::HIGH_PERFORMANCE),
            Self::PowerSaver => Ok(PowerSchemeGuid::POWER_SAVER),
            Self::UltimatePerformance => Ok(PowerSchemeGuid::ULTIMATE_PERFORMANCE),
            Self::Custom(raw) => PowerSchemeGuid::parse(raw).ok_or_else(|| {
                PolicyError::Validation(format!("Invalid custom power plan GUID: `{raw}`"))
            }),
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            Self::Balanced => "Balanced".to_string(),
            Self::HighPerformance => "High Performance".to_string(),
            Self::PowerSaver => "Power Saver".to_string(),
            Self::UltimatePerformance => "Ultimate Performance".to_string(),
            Self::Custom(g) => format!("Custom({g})"),
        }
    }
}

/// Adaptive background restraint settings (ProBalance-inspired).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProBalanceConfig {
    pub enabled: bool,
    /// Per-process CPU% threshold to classify a background process as a CPU hog.
    pub cpu_threshold_percent: f32,
    /// Minimum total system CPU% before ProBalance intervenes (0.0 = always evaluate per-process).
    pub system_cpu_trigger_percent: f32,
    /// Consecutive ticks a process must exceed `cpu_threshold_percent` before restraining.
    pub sustain_ticks: u32,
    /// Lower CPU% bound (hysteresis) below which a restrained process begins recovering.
    pub release_cpu_percent: f32,
    /// Consecutive ticks below `release_cpu_percent` before restoring original priority/cores.
    pub release_ticks: u32,
    /// Priority class applied while restrained.
    pub target_priority: PriorityTarget,
    /// On hybrid CPUs (P/E-cores), steer restrained background hogs onto E-cores via CPU Sets.
    pub assign_efficiency_cores: bool,
    /// On uniform multi-core SMT CPUs (no E-cores), reserve one complete physical core (all
    /// SMT siblings) for interactive latency and steer restrained hogs onto the C-1 pool.
    pub enable_smt_reserve_on_uniform: bool,
    /// Enable Windows EcoQoS (Efficiency Mode) while restrained.
    pub enable_eco_qos: bool,
    /// Protect all processes sharing the foreground window's executable name (e.g. Chrome/VS Code).
    pub protect_foreground_app_group: bool,
    /// Protect interactive child processes spawned under the foreground window root
    /// (unless explicitly matched by a background compiler/encoder static rule).
    pub protect_foreground_subtree: bool,
    /// Enable live Wait-Chain Traversal Userspace Priority Inheritance (uPIP-WCT):
    /// exempt and immediately restore any background process transitively blocking foreground.
    pub enable_wct_priority_inheritance: bool,
    /// Bounded sticky exemption lease (seconds) granted after WCT detects a foreground blocker,
    /// preventing discrete-polling priority-inversion chattering between consecutive lock holds.
    pub upip_lease_secs: u64,
    /// Enable online Adaptive Conformal Inference (ACI) latency gating: cap restraint at
    /// L1 (Priority-Only) when dispatch jitter stays within `latency_budget_ms`, escalating
    /// to L2/L3 (Core Pool + EcoQoS) only under verified scheduler latency pressure.
    pub enable_conformal_gating: bool,
    /// Conformal upper tail latency budget in milliseconds (default: 2.0 ms).
    pub latency_budget_ms: f64,
    /// Enable zero-syscall `WinLAVD` latency-criticality protection for background services
    /// (audio DSP, RPC/LSP, DB) exhibiting short slices (`<= 1.5 ms`) and high switch rates.
    pub enable_lavd_protection: bool,
    /// Minimum normalized `WinLAVD` score `[0, 100]` required for automatic protection.
    pub lavd_min_protection_score: f32,
    /// Enable joint multi-resource QoS actuation on `L3FullEcoIsolated`: lowers
    /// `ProcessMemoryPriority` (`Low`) and `ProcessIoPriority` (`Low`) alongside EcoQoS,
    /// and faithfully restores exact pre-intervention OS state upon release.
    pub enable_multi_resource_qos: bool,
}

impl Default for ProBalanceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cpu_threshold_percent: 20.0,
            system_cpu_trigger_percent: 45.0,
            sustain_ticks: 2,
            release_cpu_percent: 10.0,
            release_ticks: 3,
            target_priority: PriorityTarget::BelowNormal,
            assign_efficiency_cores: true,
            enable_smt_reserve_on_uniform: true,
            enable_eco_qos: true,
            protect_foreground_app_group: true,
            protect_foreground_subtree: true,
            enable_wct_priority_inheritance: true,
            upip_lease_secs: 5,
            enable_conformal_gating: true,
            latency_budget_ms: 2.0,
            enable_lavd_protection: true,
            lavd_min_protection_score: 45.0,
            enable_multi_resource_qos: true,
        }
    }
}

/// Conditional working-set trimming policy (Refault-Aware SmartTrim v2).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryGuardConfig {
    pub enabled: bool,
    /// Trigger trimming only when physical system RAM load >= this percentage.
    pub system_memory_threshold_percent: u32,
    /// Only trim background processes whose RSS exceeds this size (MiB).
    pub min_process_rss_mib: u64,
    /// Only trim idle processes whose CPU% is at or below this value.
    pub max_process_cpu_percent: f32,
    /// Minimum seconds between trims of the same process to prevent page-fault thrashing.
    pub cooldown_secs: u64,
    /// Post-trim page-fault rate (faults/sec) threshold that triggers exponential refault backoff.
    pub refault_rate_threshold_per_sec: f64,
    /// Observation window (seconds) after trimming during which refault spikes are monitored.
    pub refault_watch_window_secs: u64,
    /// Maximum exponential backoff multiplier applied to `cooldown_secs` after refault storms.
    pub max_backoff_multiplier: u32,
}

impl Default for MemoryGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            system_memory_threshold_percent: 85,
            min_process_rss_mib: 256,
            max_process_cpu_percent: 2.0,
            cooldown_secs: 120,
            refault_rate_threshold_per_sec: 500.0,
            refault_watch_window_secs: 15,
            max_backoff_multiplier: 16,
        }
    }
}

/// Automatic Windows Power Plan switch triggered by running workloads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerProfileRule {
    pub name: String,
    pub process_names: Vec<String>,
    pub power_plan: PowerPlanPreset,
    #[serde(default)]
    pub min_cpu_percent: f32,
}

/// Declarative rule targeting processes by name pattern (supports `*` wildcards, case-insensitive).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessRule {
    pub name: String,
    pub match_names: Vec<String>,
    #[serde(default)]
    pub priority: Option<PriorityTarget>,
    #[serde(default)]
    pub core_tier: Option<CoreTierTarget>,
    #[serde(default)]
    pub affinity_mask: Option<usize>,
    #[serde(default)]
    pub eco_qos: Option<EcoQosTarget>,
    #[serde(default)]
    pub exempt_from_probalance: bool,
    #[serde(default)]
    pub exempt_from_trim: bool,
}

/// Root configuration document for TaskGov-RS Resource Governor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GovernorConfig {
    /// Safe-by-default Dry-Run mode: logs all decisions without mutating Windows processes.
    pub dry_run: bool,
    /// Sampling interval in milliseconds (minimum 100ms, default 1000ms).
    pub sample_interval_ms: u64,
    /// Seconds to back off after `ERROR_ACCESS_DENIED` on a protected/PPL process.
    pub access_denied_backoff_secs: u64,
    /// Critical Windows system processes that the governor must never modify.
    pub denylist: Vec<String>,
    pub probalance: ProBalanceConfig,
    pub memory_guard: MemoryGuardConfig,
    pub power_profiles: Vec<PowerProfileRule>,
    pub rules: Vec<ProcessRule>,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self::default_recommended()
    }
}

impl GovernorConfig {
    /// Built-in recommended configuration with safe Dry-Run enabled, Windows critical
    /// denylist, and sensible developer workload rules.
    pub fn default_recommended() -> Self {
        Self {
            dry_run: true,
            sample_interval_ms: 1000,
            access_denied_backoff_secs: 60,
            denylist: vec![
                "System".into(),
                "System Idle Process".into(),
                "Registry".into(),
                "Memory Compression".into(),
                "smss.exe".into(),
                "csrss.exe".into(),
                "wininit.exe".into(),
                "winlogon.exe".into(),
                "services.exe".into(),
                "lsass.exe".into(),
                "svchost.exe".into(),
                "dwm.exe".into(),
                "audiodg.exe".into(),
                "explorer.exe".into(),
                "MsMpEng.exe".into(),
                "NisSrv.exe".into(),
                "SecurityHealthService.exe".into(),
                "wtm.exe".into(),
                "taskgov.exe".into(),
            ],
            probalance: ProBalanceConfig::default(),
            memory_guard: MemoryGuardConfig::default(),
            power_profiles: vec![PowerProfileRule {
                name: "Heavy Build & Media Encoding".into(),
                process_names: vec![
                    "rustc.exe".into(),
                    "cargo.exe".into(),
                    "ffmpeg.exe".into(),
                    "HandBrakeCLI.exe".into(),
                ],
                power_plan: PowerPlanPreset::HighPerformance,
                min_cpu_percent: 15.0,
            }],
            rules: vec![
                ProcessRule {
                    name: "Background Compilers & Encoders -> Background Pool + EcoQoS".into(),
                    match_names: vec![
                        "rustc.exe".into(),
                        "cargo.exe".into(),
                        "clang*.exe".into(),
                        "cl.exe".into(),
                        "ffmpeg.exe".into(),
                    ],
                    priority: Some(PriorityTarget::BelowNormal),
                    core_tier: Some(CoreTierTarget::BackgroundPool),
                    affinity_mask: None,
                    eco_qos: Some(EcoQosTarget::Enabled),
                    exempt_from_probalance: false,
                    exempt_from_trim: false,
                },
                ProcessRule {
                    name: "Interactive Editors & Terminals -> Exempt from Restraint".into(),
                    match_names: vec![
                        "Code.exe".into(),
                        "WindowsTerminal.exe".into(),
                        "Antigravity.exe".into(),
                    ],
                    priority: None,
                    core_tier: Some(CoreTierTarget::Performance),
                    affinity_mask: None,
                    eco_qos: Some(EcoQosTarget::Disabled),
                    exempt_from_probalance: true,
                    exempt_from_trim: true,
                },
            ],
        }
    }

    /// Loads and validates a TOML or YAML configuration file (auto-detected by extension).
    pub fn load_from_file(path: &Path) -> Result<Self, PolicyError> {
        let raw = fs::read_to_string(path).map_err(|source| PolicyError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let fmt = ConfigFormat::from_path(path);
        let cfg = Self::parse_str(&raw, fmt)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn parse_str(content: &str, format: ConfigFormat) -> Result<Self, PolicyError> {
        let cfg: Self = match format {
            ConfigFormat::Toml => toml::from_str(content)?,
            ConfigFormat::Yaml => serde_yaml::from_str(content)?,
        };
        Ok(cfg)
    }

    pub fn to_string_formatted(&self, format: ConfigFormat) -> Result<String, PolicyError> {
        match format {
            ConfigFormat::Toml => Ok(toml::to_string_pretty(self)?),
            ConfigFormat::Yaml => Ok(serde_yaml::to_string(self)?),
        }
    }

    pub fn save_to_file(&self, path: &Path, format: ConfigFormat) -> Result<(), PolicyError> {
        self.validate()?;
        let body = self.to_string_formatted(format)?;
        fs::write(path, body).map_err(|source| PolicyError::Io {
            path: path.display().to_string(),
            source,
        })
    }

    /// Validates numeric ranges, hysteresis invariants, and power plan GUIDs.
    pub fn validate(&self) -> Result<(), PolicyError> {
        if self.sample_interval_ms < 100 {
            return Err(PolicyError::Validation(
                "sample_interval_ms must be >= 100ms".into(),
            ));
        }
        if !self.probalance.cpu_threshold_percent.is_finite()
            || !(1.0..=100.0).contains(&self.probalance.cpu_threshold_percent)
        {
            return Err(PolicyError::Validation(
                "probalance.cpu_threshold_percent must be finite between 1.0 and 100.0".into(),
            ));
        }
        if !self.probalance.release_cpu_percent.is_finite()
            || self.probalance.release_cpu_percent < 0.0
            || self.probalance.release_cpu_percent >= self.probalance.cpu_threshold_percent
        {
            return Err(PolicyError::Validation(
                "probalance.release_cpu_percent must be finite, >= 0, and strictly less than cpu_threshold_percent (hysteresis required)".into(),
            ));
        }
        if !self.probalance.latency_budget_ms.is_finite()
            || self.probalance.latency_budget_ms <= 0.0
        {
            return Err(PolicyError::Validation(
                "probalance.latency_budget_ms must be finite and > 0.0".into(),
            ));
        }
        if !self.probalance.lavd_min_protection_score.is_finite()
            || !(0.0..=100.0).contains(&self.probalance.lavd_min_protection_score)
        {
            return Err(PolicyError::Validation(
                "probalance.lavd_min_protection_score must be finite between 0.0 and 100.0".into(),
            ));
        }
        if self.probalance.target_priority == PriorityTarget::Realtime {
            return Err(PolicyError::Validation(
                "probalance.target_priority cannot be `realtime` (`B02`: reserved for faithful snapshot/restore only)".into(),
            ));
        }
        if self.probalance.sustain_ticks == 0 || self.probalance.release_ticks == 0 {
            return Err(PolicyError::Validation(
                "probalance.sustain_ticks and release_ticks must be >= 1".into(),
            ));
        }
        if !(1..=60).contains(&self.probalance.upip_lease_secs) {
            return Err(PolicyError::Validation(
                "probalance.upip_lease_secs must be between 1 and 60 seconds".into(),
            ));
        }
        if self.memory_guard.system_memory_threshold_percent > 100 {
            return Err(PolicyError::Validation(
                "memory_guard.system_memory_threshold_percent must be <= 100".into(),
            ));
        }
        if !self.memory_guard.refault_rate_threshold_per_sec.is_finite()
            || self.memory_guard.refault_rate_threshold_per_sec < 0.0
        {
            return Err(PolicyError::Validation(
                "memory_guard.refault_rate_threshold_per_sec must be finite and >= 0".into(),
            ));
        }
        if self.memory_guard.max_backoff_multiplier == 0 {
            return Err(PolicyError::Validation(
                "memory_guard.max_backoff_multiplier must be >= 1".into(),
            ));
        }
        for profile in &self.power_profiles {
            if profile.process_names.is_empty() {
                return Err(PolicyError::Validation(format!(
                    "power_profile `{}` must specify at least one process_name",
                    profile.name
                )));
            }
            let _ = profile.power_plan.to_guid()?;
        }
        for rule in &self.rules {
            if rule.match_names.is_empty() {
                return Err(PolicyError::Validation(format!(
                    "rule `{}` must specify at least one pattern in match_names",
                    rule.name
                )));
            }
            if rule.priority == Some(PriorityTarget::Realtime) {
                return Err(PolicyError::Validation(format!(
                    "rule `{}` cannot target `realtime` priority (`B02`)",
                    rule.name
                )));
            }
            if rule.affinity_mask == Some(0) {
                return Err(PolicyError::Validation(format!(
                    "rule `{}` has invalid affinity_mask = 0",
                    rule.name
                )));
            }
        }
        Ok(())
    }
}

/// Case-insensitive wildcard matcher supporting `*` (e.g., `clang*.exe`, `rustc.exe`).
pub fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::{wildcard_match_ci, ConfigFormat, GovernorConfig};

    #[test]
    fn toml_and_yaml_round_trip_and_validate() {
        let cfg = GovernorConfig::default_recommended();
        assert!(cfg.dry_run, "Dry-Run must be enabled by default");
        cfg.validate().expect("default config must be valid");

        let toml_text = cfg
            .to_string_formatted(ConfigFormat::Toml)
            .expect("serialize TOML");
        let parsed_toml =
            GovernorConfig::parse_str(&toml_text, ConfigFormat::Toml).expect("parse TOML");
        parsed_toml.validate().expect("validate TOML");
        assert!(parsed_toml.dry_run);
        assert_eq!(parsed_toml.rules.len(), cfg.rules.len());

        let yaml_text = cfg
            .to_string_formatted(ConfigFormat::Yaml)
            .expect("serialize YAML");
        let parsed_yaml =
            GovernorConfig::parse_str(&yaml_text, ConfigFormat::Yaml).expect("parse YAML");
        parsed_yaml.validate().expect("validate YAML");
        assert_eq!(parsed_yaml.power_profiles.len(), cfg.power_profiles.len());
    }

    #[test]
    fn rejects_invalid_hysteresis_config() {
        let mut cfg = GovernorConfig::default_recommended();
        cfg.probalance.release_cpu_percent = cfg.probalance.cpu_threshold_percent;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn wildcard_matching_is_case_insensitive() {
        assert!(wildcard_match_ci("clang*.exe", "CLANG-CL.EXE"));
        assert!(wildcard_match_ci("rustc.exe", "Rustc.exe"));
        assert!(!wildcard_match_ci("clang*.exe", "gcc.exe"));
    }
}
