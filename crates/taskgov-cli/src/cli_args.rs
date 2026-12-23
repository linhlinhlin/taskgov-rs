//! Declarative CLI argument definitions (`clap`) for `wtm`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use taskgov_policy::ConfigFormat;
use taskgov_sys::{
    EcoQosState, PowerSchemeGuid, PriorityClass, DEFAULT_FG_RELAY_PIPE_NAME, DEFAULT_PIPE_NAME,
    DEFAULT_SERVICE_NAME,
};

#[derive(Debug, Parser)]
#[command(
    name = "wtm",
    version,
    about = "TaskGov-RS — Deterministic Windows Process Manager & Proactive Resource Governor"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SortBy {
    Cpu,
    Mem,
    Handles,
    Threads,
    Pid,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliConfigFormat {
    Toml,
    Yaml,
}

impl From<CliConfigFormat> for ConfigFormat {
    fn from(value: CliConfigFormat) -> Self {
        match value {
            CliConfigFormat::Toml => Self::Toml,
            CliConfigFormat::Yaml => Self::Yaml,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliPriority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
}

impl From<CliPriority> for PriorityClass {
    fn from(value: CliPriority) -> Self {
        match value {
            CliPriority::Idle => Self::Idle,
            CliPriority::BelowNormal => Self::BelowNormal,
            CliPriority::Normal => Self::Normal,
            CliPriority::AboveNormal => Self::AboveNormal,
            CliPriority::High => Self::High,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliEcoState {
    On,
    Off,
    Default,
}

impl From<CliEcoState> for EcoQosState {
    fn from(value: CliEcoState) -> Self {
        match value {
            CliEcoState::On => Self::Enabled,
            CliEcoState::Off => Self::Disabled,
            CliEcoState::Default => Self::Default,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliCoreTier {
    ECores,
    PCores,
    BackgroundPool,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliPowerPlan {
    Balanced,
    HighPerformance,
    PowerSaver,
    Ultimate,
}

impl From<CliPowerPlan> for PowerSchemeGuid {
    fn from(value: CliPowerPlan) -> Self {
        match value {
            CliPowerPlan::Balanced => Self::BALANCED,
            CliPowerPlan::HighPerformance => Self::HIGH_PERFORMANCE,
            CliPowerPlan::PowerSaver => Self::POWER_SAVER,
            CliPowerPlan::Ultimate => Self::ULTIMATE_PERFORMANCE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliGuiView {
    Processes,
    Performance,
    Analytics,
    WaitChains,
    Startup,
    Services,
    Activity,
    Ports,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliTheme {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliLocale {
    Vi,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BenchSuite {
    All,
    Saturation,
    PriorityInversion,
    Refault,
    Kpi,
    Mixed,
    RealWorld,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommands {
    /// Generate a documented starter Resource Governor config (Dry-Run enabled by default)
    Init {
        #[arg(long, default_value = "taskgov.toml")]
        path: PathBuf,
        #[arg(long, value_enum)]
        format: Option<CliConfigFormat>,
        #[arg(long)]
        force: bool,
    },
    /// Print the active effective configuration (from file or built-in defaults)
    Show {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliConfigFormat::Toml)]
        format: CliConfigFormat,
        #[arg(long)]
        json: bool,
    },
    /// Parse and validate a TOML/YAML configuration file
    Validate {
        #[arg(long)]
        config: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum ServiceCommands {
    /// Run the 24/7 Resource Governor service + local Named Pipe IPC server
    Run {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        enforce: bool,
        #[arg(long)]
        interval_ms: Option<u64>,
        #[arg(long)]
        no_gpu: bool,
        /// Run attached to the current console (for local debugging/testing without SCM)
        #[arg(long)]
        console: bool,
        /// Windows Service name registered in SCM
        #[arg(long, default_value = DEFAULT_SERVICE_NAME)]
        service_name: String,
        /// Local Named Pipe endpoint
        #[arg(long, default_value = DEFAULT_PIPE_NAME)]
        pipe: String,
    },
    /// Query Windows Service status and live Named Pipe IPC daemon health
    Status {
        #[arg(long, default_value = DEFAULT_SERVICE_NAME)]
        service_name: String,
        #[arg(long, default_value = DEFAULT_PIPE_NAME)]
        pipe: String,
        #[arg(long)]
        json: bool,
    },
    /// Query the running service daemon over local Named Pipe IPC (`ping`, `status`, `snapshot`, `conformal`, `wct`, `decisions`)
    Query {
        #[arg(long, default_value = "status")]
        cmd: String,
        #[arg(long, default_value = DEFAULT_PIPE_NAME)]
        pipe: String,
    },
    /// Run a Session-1 desktop event-driven foreground relay (`SetWinEventHook`) pushing verified
    /// foreground PID updates to a Session-0 Windows Service over the least-privilege `-fg` pipe
    Relay {
        #[arg(long, default_value = DEFAULT_FG_RELAY_PIPE_NAME)]
        pipe: String,
    },
    /// Register the Windows Service in SCM (requires Administrator privileges)
    Install {
        #[arg(long, default_value = DEFAULT_SERVICE_NAME)]
        service_name: String,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        enforce: bool,
        #[arg(long)]
        auto_start: bool,
    },
    /// Unregister the Windows Service from SCM (requires Administrator privileges)
    Uninstall {
        #[arg(long, default_value = DEFAULT_SERVICE_NAME)]
        service_name: String,
    },
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[arg(long)]
    pub tree: bool,
    #[arg(long)]
    pub group: bool,
    #[arg(long, value_enum, default_value_t = SortBy::Cpu)]
    pub sort: SortBy,
    #[arg(long, default_value_t = 30)]
    pub top: usize,
    #[arg(long, default_value_t = 350)]
    pub sample_ms: u64,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct GovernArgs {
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long, conflicts_with = "enforce")]
    pub dry_run: bool,
    #[arg(long, conflicts_with = "dry_run")]
    pub enforce: bool,
    #[arg(long)]
    pub interval_ms: Option<u64>,
    #[arg(long, default_value_t = 0)]
    pub count: usize,
    #[arg(long)]
    pub no_gpu: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct TuiCliArgs {
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long)]
    pub enforce: bool,
    #[arg(long, default_value_t = 1000)]
    pub interval_ms: u64,
    #[arg(long)]
    pub no_gpu: bool,
    /// Local Named Pipe endpoint of a running `wtm service` daemon
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pub pipe: String,
    /// Force standalone local telemetry/governor loop instead of attaching to Service IPC
    #[arg(long)]
    pub standalone: bool,
    /// Render N live ticks into an offscreen TestBackend without requiring a TTY (for soak KPI tests)
    #[arg(long, default_value_t = 0)]
    pub headless_ticks: usize,
}

#[derive(Debug, Args)]
pub struct GuiCliArgs {
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long)]
    pub enforce: bool,
    #[arg(long, default_value_t = 1000)]
    pub interval_ms: u64,
    #[arg(long)]
    pub no_gpu: bool,
    /// Local Named Pipe endpoint of a running `wtm service` daemon
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pub pipe: String,
    /// Force standalone local telemetry/governor loop instead of attaching to Service IPC
    #[arg(long)]
    pub standalone: bool,
    /// Render N live offscreen Win32 GDI frames without showing a window (for automated soak KPI)
    #[arg(long, default_value_t = 0)]
    pub headless_ticks: usize,
    /// Optional path to save a pixel-exact 24-bit BMP snapshot of the rendered Win32 GDI frame
    #[arg(long)]
    pub screenshot: Option<PathBuf>,
    /// Show the 2-step first-run Welcome & Setup onboarding sheet on launch
    #[arg(long)]
    pub welcome: bool,
    /// Open the instant Ctrl+K Command Palette overlay on launch (useful for automated visual QA)
    #[arg(long)]
    pub palette: bool,
    /// Initial desktop navigation view (`processes`, `performance`, `activity`, `diagnostics`)
    #[arg(long, value_enum, default_value_t = CliGuiView::Processes)]
    pub view: CliGuiView,
    /// Optional UI theme override (`dark` or `light`; defaults to saved preference or OS theme)
    #[arg(long, value_enum)]
    pub theme: Option<CliTheme>,
    /// Optional UI language override (`vi` or `en`; defaults to saved preference or OS locale)
    #[arg(long, value_enum)]
    pub lang: Option<CliLocale>,
}

#[derive(Debug, Args)]
pub struct WebCliArgs {
    /// Loopback bind address (`127.0.0.1:<port>` or `[::1]:<port>` only)
    #[arg(long, default_value = "127.0.0.1:7842")]
    pub bind: String,
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long)]
    pub enforce: bool,
    #[arg(long)]
    pub no_gpu: bool,
    /// Local Named Pipe endpoint of a running `wtm service` daemon
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pub pipe: String,
    /// Force standalone local telemetry/governor loop instead of attaching to Service IPC
    #[arg(long)]
    pub standalone: bool,
    /// Stop automatically after handling N HTTP requests (0 = run indefinitely; for automated QA)
    #[arg(long, default_value_t = 0)]
    pub max_requests: usize,
    /// Print the first-run Welcome onboarding URL (`/?welcome=1`)
    #[arg(long)]
    pub welcome: bool,
}

#[derive(Debug, Args)]
pub struct BenchCliArgs {
    #[arg(long, value_enum, default_value_t = BenchSuite::All)]
    pub suite: BenchSuite,
    #[arg(long, default_value_t = 16)]
    pub threads: usize,
    #[arg(long, default_value_t = 5)]
    pub duration_secs: u64,
    /// Number of AB/BA counterbalanced repeat pairs (1 = 2 runs/strategy, 2 = 4 runs/strategy)
    #[arg(long, default_value_t = 1)]
    pub repeats: usize,
    /// High-resolution dispatch probe interval in milliseconds (default: 5ms)
    #[arg(long, default_value_t = 5)]
    pub probe_interval_ms: u64,
    /// Emit structured JSON benchmark report to stdout
    #[arg(long)]
    pub json: bool,
    /// Optional path to write the full JSON benchmark artifact
    #[arg(long)]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// List running processes (flat, parent-child tree, or app-grouped)
    List(Box<ListArgs>),

    /// Deep-inspect a single process (threads, handles, wait-chain)
    Inspect {
        pid: u32,
        #[arg(long)]
        handles: bool,
        #[arg(long)]
        wait_chain: bool,
        #[arg(long)]
        json: bool,
    },

    /// List active or listening TCP/UDP network ports with owning PIDs
    Ports {
        #[arg(long)]
        listening: bool,
        #[arg(long)]
        tcp: bool,
        #[arg(long)]
        udp: bool,
        #[arg(long)]
        pid: Option<u32>,
        #[arg(long)]
        json: bool,
    },

    /// Display logical CPU Sets, hybrid P/E tiers, and interactive/background partition
    Topology {
        #[arg(long)]
        json: bool,
    },

    /// Run continuous ring-buffer telemetry loop and report self KPI (CPU%, Peak RSS, Handles)
    Watch {
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
        #[arg(long, default_value_t = 10)]
        count: usize,
        #[arg(long, default_value_t = 300)]
        ring_capacity: usize,
        #[arg(long)]
        no_gpu: bool,
        #[arg(long)]
        json: bool,
    },

    /// Manage Resource Governor TOML/YAML configuration files
    Config {
        #[command(subcommand)]
        action: ConfigCommands,
    },

    /// Manage the 24/7 Windows Service and local Named Pipe IPC daemon
    Service {
        #[command(subcommand)]
        action: ServiceCommands,
    },

    /// Run the proactive closed-loop Resource Governor (safe Dry-Run by default; pass --enforce)
    Govern(Box<GovernArgs>),

    /// Set or query Win32 PriorityClass on a target PID
    Priority {
        pid: u32,
        #[arg(long, value_enum)]
        class: Option<CliPriority>,
    },

    /// Place a target PID onto E-cores, P-cores, BackgroundPool, All cores, or an affinity mask
    Place {
        pid: u32,
        #[arg(long, value_enum, conflicts_with = "affinity")]
        tier: Option<CliCoreTier>,
        #[arg(long, conflicts_with = "tier")]
        affinity: Option<String>,
    },

    /// Toggle Windows Efficiency Mode (EcoQoS / ProcessPowerThrottling) on a target PID
    Eco {
        pid: u32,
        #[arg(long, value_enum, default_value_t = CliEcoState::On)]
        state: CliEcoState,
    },

    /// Trim working-set RAM of a target PID via K32EmptyWorkingSet
    Trim { pid: u32 },

    /// Inspect or switch the active Windows Power Plan
    Power {
        #[arg(long, value_enum)]
        set: Option<CliPowerPlan>,
    },

    /// Launch the interactive 4-tab live TUI dashboard (auto-attaches to Service IPC when running)
    Tui(Box<TuiCliArgs>),

    /// Launch the ultra-lightweight native Win32 GDI desktop dashboard (5-dim live charts, thin-client IPC)
    Gui(Box<GuiCliArgs>),

    /// Launch the zero-dependency loopback Web Dashboard (127.0.0.1 only, thin-client IPC or standalone)
    Web(Box<WebCliArgs>),

    /// Uninstall TaskGov from the current user profile (removes service task, shortcuts, PATH, and Add/Remove entry)
    Uninstall {
        /// Preserve `<install-dir>\taskgov.toml` while removing binaries and shortcuts
        #[arg(long)]
        keep_config: bool,
        /// Explicit TaskGov installation directory (auto-detected from installed `wtm.exe` or `%LOCALAPPDATA%\TaskGov`)
        #[arg(long)]
        install_dir: Option<PathBuf>,
        /// Local Named Pipe endpoint used to stop the running background service cleanly
        #[arg(long, default_value = DEFAULT_PIPE_NAME)]
        pipe: String,
    },

    /// Run the Local MCP Server over stdio (JSON-RPC 2.0) for AI coding agents
    Mcp {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        allow_control: bool,
    },

    /// Run AB/BA counterbalanced quantitative benchmarks (saturation, priority-inversion, refault, kpi, mixed)
    Bench(Box<BenchCliArgs>),

    #[command(name = "__stress-worker", hide = true)]
    StressWorker {
        #[arg(long, default_value_t = 16)]
        threads: usize,
        #[arg(long, default_value_t = 5)]
        duration_secs: u64,
        #[arg(long, default_value_t = 2)]
        l3_mib: usize,
    },

    #[command(name = "__pi-helper", hide = true)]
    PiHelper {
        #[arg(long)]
        mutex_name: String,
        #[arg(long, default_value_t = 8)]
        duration_secs: u64,
        #[arg(long, default_value_t = 1_500_000)]
        work_iters: u64,
    },

    #[command(name = "__mem-worker", hide = true)]
    MemWorker {
        #[arg(long, default_value_t = 280)]
        alloc_mib: usize,
        #[arg(long, default_value_t = 10)]
        duration_secs: u64,
        #[arg(long, default_value_t = 250)]
        touch_interval_ms: u64,
    },

    #[command(name = "__lc-worker", hide = true)]
    LcWorker {
        #[arg(long, default_value_t = 6)]
        duration_secs: u64,
        #[arg(long, default_value_t = 2)]
        interval_ms: u64,
        #[arg(long, default_value_t = 40_000)]
        work_iters: u64,
        #[arg(long, default_value_t = 4)]
        threads: usize,
    },
}
