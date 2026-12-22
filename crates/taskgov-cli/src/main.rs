//! `wtm`: CLI, TUI, Local MCP Server & Benchmark tool for TaskGov-RS (Phase 1 + 2 + 3).

#![forbid(unsafe_code)]

mod bench;
mod mcp;
mod tui;

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use taskgov_core::{
    build_app_groups, build_process_tree, CoreTierDto, ProcessSnapshot, ProcessTreeNode,
    SampleOptions, SystemCollector,
};
use taskgov_policy::{
    ConfigFormat, DecisionOutcome, GovernorAction, GovernorConfig, GovernorDecision,
    GovernorRuntime, RuleSource,
};
use taskgov_sys::{
    get_active_power_scheme, get_process_priority, set_active_power_scheme,
    set_process_affinity_mask, set_process_default_cpu_sets, set_process_eco_qos,
    set_process_priority, trim_process_working_set, EcoQosState, PowerSchemeGuid, PriorityClass,
};

#[derive(Debug, Parser)]
#[command(
    name = "wtm",
    version,
    about = "TaskGov-RS CLI — Windows Process Manager & Proactive Resource Governor"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SortBy {
    Cpu,
    Mem,
    Handles,
    Threads,
    Pid,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliConfigFormat {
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
enum CliPriority {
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
enum CliEcoState {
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
enum CliCoreTier {
    ECores,
    PCores,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPowerPlan {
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

#[derive(Debug, Subcommand)]
enum ConfigCommands {
    /// Generate a documented starter Resource Governor config (Dry-Run enabled by default)
    Init {
        /// Output config path (e.g. taskgov.toml or taskgov.yaml)
        #[arg(long, default_value = "taskgov.toml")]
        path: PathBuf,

        /// Explicit format override (defaults to file extension)
        #[arg(long, value_enum)]
        format: Option<CliConfigFormat>,

        /// Overwrite existing config file if present
        #[arg(long)]
        force: bool,
    },

    /// Print the active effective configuration (from file or built-in defaults)
    Show {
        /// Optional TOML/YAML config file path
        #[arg(long)]
        config: Option<PathBuf>,

        /// Output format (toml or yaml)
        #[arg(long, value_enum, default_value_t = CliConfigFormat::Toml)]
        format: CliConfigFormat,

        /// Emit JSON instead of TOML/YAML
        #[arg(long)]
        json: bool,
    },

    /// Parse and validate a TOML/YAML configuration file
    Validate {
        /// Config file path to validate
        #[arg(long)]
        config: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// List running processes (flat, parent-child tree, or app-grouped)
    List {
        /// Render as a parent-child process tree
        #[arg(long)]
        tree: bool,

        /// Group processes by executable name
        #[arg(long)]
        group: bool,

        /// Sort criterion for flat view
        #[arg(long, value_enum, default_value_t = SortBy::Cpu)]
        sort: SortBy,

        /// Limit number of rows displayed (0 = all)
        #[arg(long, default_value_t = 30)]
        top: usize,

        /// Sampling window in ms to compute real-time CPU% and I/O rates
        #[arg(long, default_value_t = 350)]
        sample_ms: u64,

        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },

    /// Deep-inspect a single process (threads, handles, wait-chain)
    Inspect {
        /// Target Windows Process ID
        pid: u32,

        /// Include kernel handle summary via NtQuerySystemInformation
        #[arg(long)]
        handles: bool,

        /// Include Wait Chain Traversal (WCT) deadlock/blocking diagnostics
        #[arg(long)]
        wait_chain: bool,

        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },

    /// List active or listening TCP/UDP network ports with owning PIDs
    Ports {
        /// Show only LISTENING TCP sockets (and bound UDP sockets)
        #[arg(long)]
        listening: bool,

        /// Show TCP sockets only
        #[arg(long)]
        tcp: bool,

        /// Show UDP sockets only
        #[arg(long)]
        udp: bool,

        /// Filter by owning PID
        #[arg(long)]
        pid: Option<u32>,

        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },

    /// Display logical CPU Sets and hybrid P-core / E-core topology
    Topology {
        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },

    /// Run continuous ring-buffer telemetry loop and report self KPI (CPU%, Peak RSS, Handles)
    Watch {
        /// Sampling interval in milliseconds (default: 1000ms)
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,

        /// Number of samples to collect (0 = run until Ctrl+C)
        #[arg(long, default_value_t = 10)]
        count: usize,

        /// Fixed capacity of the telemetry ring buffer
        #[arg(long, default_value_t = 300)]
        ring_capacity: usize,

        /// Disable Windows PDH GPU polling (skips loading pdh.dll for minimal RSS footprint)
        #[arg(long)]
        no_gpu: bool,

        /// Emit one JSON telemetry sample per line (NDJSON)
        #[arg(long)]
        json: bool,
    },

    /// Manage Resource Governor TOML/YAML configuration files
    Config {
        #[command(subcommand)]
        action: ConfigCommands,
    },

    /// Run the proactive Resource Governor loop (safe Dry-Run mode by default; pass --enforce to act)
    Govern {
        /// Path to TOML/YAML governor config (uses built-in safe defaults if omitted)
        #[arg(long)]
        config: Option<PathBuf>,

        /// Force safe Dry-Run mode (logs decisions without modifying any process)
        #[arg(long, conflicts_with = "enforce")]
        dry_run: bool,

        /// Enable active Win32 enforcement (Priority, E-core CPU Sets, EcoQoS, SmartTrim, Power Plan)
        #[arg(long, conflicts_with = "dry_run")]
        enforce: bool,

        /// Override sampling interval in milliseconds
        #[arg(long)]
        interval_ms: Option<u64>,

        /// Number of governor ticks to run (0 = run continuously)
        #[arg(long, default_value_t = 0)]
        count: usize,

        /// Disable Windows PDH GPU polling during governance for minimum RSS footprint
        #[arg(long)]
        no_gpu: bool,

        /// Emit NDJSON decision and tick events
        #[arg(long)]
        json: bool,
    },

    /// Set Win32 PriorityClass on a target PID
    Priority {
        /// Target Windows Process ID
        pid: u32,

        /// Desired priority class
        #[arg(long, value_enum)]
        class: Option<CliPriority>,
    },

    /// Place a target PID onto P-cores, E-cores, All cores (CPU Sets), or an explicit affinity bitmask
    Place {
        /// Target Windows Process ID
        pid: u32,

        /// Soft core tier placement via SetProcessDefaultCpuSets (recommended on hybrid CPUs)
        #[arg(long, value_enum, conflicts_with = "affinity")]
        tier: Option<CliCoreTier>,

        /// Hard CPU affinity mask (decimal or 0x-prefixed hex, e.g. 0xff0)
        #[arg(long, conflicts_with = "tier")]
        affinity: Option<String>,
    },

    /// Toggle Windows Efficiency Mode (EcoQoS / ProcessPowerThrottling) on a target PID
    Eco {
        /// Target Windows Process ID
        pid: u32,

        /// EcoQoS state: on (Efficiency Mode), off (HighQoS), default (OS-managed)
        #[arg(long, value_enum, default_value_t = CliEcoState::On)]
        state: CliEcoState,
    },

    /// Trim working-set RAM of a target PID via K32EmptyWorkingSet
    Trim {
        /// Target Windows Process ID
        pid: u32,
    },

    /// Inspect or switch the active Windows Power Plan
    Power {
        /// Switch to a standard Windows Power Plan preset
        #[arg(long, value_enum)]
        set: Option<CliPowerPlan>,
    },

    /// Launch the interactive 4-tab live TUI dashboard (ratatui)
    Tui {
        /// Optional TOML/YAML governor config file path
        #[arg(long)]
        config: Option<PathBuf>,

        /// Start TUI with active Win32 enforcement enabled (default: safe Dry-Run)
        #[arg(long)]
        enforce: bool,

        /// Telemetry refresh cadence in milliseconds (default: 1000ms)
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,

        /// Disable Windows PDH GPU polling for lowest RSS footprint
        #[arg(long)]
        no_gpu: bool,
    },

    /// Run the Local MCP Server over stdio (JSON-RPC 2.0) for AI coding agents
    Mcp {
        /// Optional TOML/YAML governor config path for Dry-Run preview & denylist
        #[arg(long)]
        config: Option<PathBuf>,

        /// Unlock mutating process control tool (still enforces Safe Denylist)
        #[arg(long)]
        allow_control: bool,
    },

    /// Run quantitative 16-thread 100% CPU stress benchmark comparing Baseline vs. TaskGov-RS strategies
    Bench {
        /// Number of CPU-saturating worker threads (default: 16)
        #[arg(long, default_value_t = 16)]
        threads: usize,

        /// Duration in seconds per benchmark scenario (default: 5)
        #[arg(long, default_value_t = 5)]
        duration_secs: u64,

        /// Foreground responsiveness probe interval in milliseconds (default: 10ms)
        #[arg(long, default_value_t = 10)]
        probe_interval_ms: u64,

        /// Emit structured JSON benchmark report
        #[arg(long)]
        json: bool,
    },

    /// Internal hidden CPU stress worker spawned by `wtm bench`
    #[command(name = "__stress-worker", hide = true)]
    StressWorker {
        #[arg(long, default_value_t = 16)]
        threads: usize,

        #[arg(long, default_value_t = 5)]
        duration_secs: u64,
    },
}

fn fmt_mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

fn fmt_kib_s(bps: u64) -> String {
    if bps >= 1024 * 1024 {
        format!("{:.1} MiB/s", bps as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KiB/s", bps as f64 / 1024.0)
    }
}

fn print_tree_node(node: &ProcessTreeNode, prefix: &str, is_last: bool, depth: usize) {
    let branch = if depth == 0 {
        ""
    } else if is_last {
        "`-- "
    } else {
        "|-- "
    };
    let fg = if node.is_foreground {
        " [FG]"
    } else if node.subtree_has_foreground {
        " [FG-TREE]"
    } else {
        ""
    };
    let sub = if node.subtree_process_count > 1 {
        format!(
            "  [Sub:{}p CPU {:5.1}% RSS {}]",
            node.subtree_process_count,
            node.subtree_cpu_percent,
            fmt_mib(node.subtree_working_set_bytes)
        )
    } else {
        String::new()
    };
    println!(
        "{prefix}{branch}{} (PID {})  CPU {:5.1}%  RSS {:>10}  H:{:<5} T:{}{}{}",
        node.name,
        node.pid,
        node.cpu_percent,
        fmt_mib(node.working_set_bytes),
        node.handle_count,
        node.thread_count,
        sub,
        fg
    );

    let next_prefix = if depth == 0 {
        String::new()
    } else if is_last {
        format!("{prefix}    ")
    } else {
        format!("{prefix}|   ")
    };

    let len = node.children.len();
    for (idx, child) in node.children.iter().enumerate() {
        print_tree_node(child, &next_prefix, idx + 1 == len, depth + 1);
    }
}

fn sort_processes(procs: &mut [ProcessSnapshot], sort: SortBy) {
    match sort {
        SortBy::Cpu => procs.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
        }),
        SortBy::Mem => procs.sort_by(|a, b| b.working_set_bytes.cmp(&a.working_set_bytes)),
        SortBy::Handles => procs.sort_by(|a, b| b.handle_count.cmp(&a.handle_count)),
        SortBy::Threads => procs.sort_by(|a, b| b.thread_count.cmp(&a.thread_count)),
        SortBy::Pid => procs.sort_by(|a, b| a.identity.pid.cmp(&b.identity.pid)),
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Commands::List {
            tree,
            group,
            sort,
            top,
            sample_ms,
            json,
        } => {
            let mut collector = SystemCollector::new(16)?;
            let list_opts = SampleOptions::lightweight(false);
            let _ = collector.sample_with_options(list_opts)?;
            if sample_ms > 0 {
                thread::sleep(Duration::from_millis(sample_ms));
            }
            let mut snap = collector.sample_with_options(list_opts)?;

            if tree {
                let forest = build_process_tree(&snap.processes);
                if json {
                    println!("{}", serde_json::to_string_pretty(&forest)?);
                } else {
                    println!(
                        "System CPU: {:.1}% | RAM: {} / {} ({}%) | Procs: {} | Threads: {} | Handles: {}",
                        snap.sample.total_cpu_percent,
                        fmt_mib(snap.sample.used_phys_bytes),
                        fmt_mib(snap.sample.total_phys_bytes),
                        snap.sample.memory_load_percent,
                        snap.sample.process_count,
                        snap.sample.thread_count,
                        snap.sample.handle_count
                    );
                    let limit = if top == 0 { forest.len() } else { top.min(forest.len()) };
                    for (idx, root) in forest.iter().take(limit).enumerate() {
                        print_tree_node(root, "", idx + 1 == limit, 0);
                    }
                }
            } else if group {
                let groups = build_app_groups(&snap.processes);
                let limit = if top == 0 { groups.len() } else { top.min(groups.len()) };
                if json {
                    println!("{}", serde_json::to_string_pretty(&groups[..limit])?);
                } else {
                    println!(
                        "{:<30} {:>5} {:>7} {:>12} {:>12} {:>8} {:>7}",
                        "APP GROUP", "PROCS", "CPU %", "RSS", "PRIVATE", "HANDLES", "THREADS"
                    );
                    println!("{}", "-".repeat(88));
                    for g in groups.iter().take(limit) {
                        let fg = if g.has_foreground { "*" } else { "" };
                        println!(
                            "{:<30} {:>5} {:>6.1}% {:>12} {:>12} {:>8} {:>7}",
                            format!("{}{}", g.name, fg),
                            g.process_count,
                            g.total_cpu_percent,
                            fmt_mib(g.total_working_set_bytes),
                            fmt_mib(g.total_private_bytes),
                            g.total_handles,
                            g.total_threads
                        );
                    }
                }
            } else {
                sort_processes(&mut snap.processes, sort);
                let limit = if top == 0 {
                    snap.processes.len()
                } else {
                    top.min(snap.processes.len())
                };
                if json {
                    snap.processes.truncate(limit);
                    println!("{}", serde_json::to_string_pretty(&snap)?);
                } else {
                    println!(
                        "System CPU: {:.1}% | RAM: {} / {} ({}%) | FG PID: {:?} | Self RSS: {}",
                        snap.sample.total_cpu_percent,
                        fmt_mib(snap.sample.used_phys_bytes),
                        fmt_mib(snap.sample.total_phys_bytes),
                        snap.sample.memory_load_percent,
                        snap.sample.foreground_pid,
                        fmt_mib(snap.sample.self_kpi.rss_bytes)
                    );
                    println!(
                        "{:>7} {:>7} {:<26} {:>7} {:>11} {:>11} {:>8} {:>6}",
                        "PID", "PPID", "NAME", "CPU %", "RSS", "PRIVATE", "HANDLES", "THRDS"
                    );
                    println!("{}", "-".repeat(90));
                    for p in snap.processes.iter().take(limit) {
                        let marker = if p.is_foreground { "*" } else { " " };
                        println!(
                            "{:>7} {:>7} {}{:<25} {:>6.1}% {:>11} {:>11} {:>8} {:>6}",
                            p.identity.pid,
                            p.parent_pid,
                            marker,
                            truncate_str(&p.name, 25),
                            p.cpu_percent,
                            fmt_mib(p.working_set_bytes),
                            fmt_mib(p.private_bytes),
                            p.handle_count,
                            p.thread_count
                        );
                    }
                }
            }
        }

        Commands::Inspect {
            pid,
            handles,
            wait_chain,
            json,
        } => {
            let mut collector = SystemCollector::new(4)?;
            let _ = collector.sample_with_options(SampleOptions::lightweight(false))?;
            thread::sleep(Duration::from_millis(250));
            let snap = collector.sample_with_options(SampleOptions::detailed())?;

            let proc = snap
                .processes
                .iter()
                .find(|p| p.identity.pid == pid)
                .ok_or_else(|| format!("Process with PID {pid} not found"))?;

            let handle_summary = if handles {
                Some(collector.inspect_process_handles(pid, 20)?)
            } else {
                None
            };
            let wait_chains = if wait_chain {
                Some(collector.inspect_wait_chains(&proc.threads, 32)?)
            } else {
                None
            };

            if json {
                let payload = serde_json::json!({
                    "process": proc,
                    "handles": handle_summary,
                    "wait_chains": wait_chains,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!("Process: {} (PID {}, PPID {})", proc.name, pid, proc.parent_pid);
                println!("  Image Path  : {}", proc.image_path.as_deref().unwrap_or("<unavailable>"));
                println!("  Foreground  : {}", proc.is_foreground);
                println!("  Base Prio   : {} | Session: {}", proc.base_priority, proc.session_id);
                println!(
                    "  CPU         : {:.1}% | I/O Read: {} | I/O Write: {}",
                    proc.cpu_percent,
                    fmt_kib_s(proc.io_read_bytes_per_sec),
                    fmt_kib_s(proc.io_write_bytes_per_sec)
                );
                println!(
                    "  Memory      : RSS {} (Peak {}) | Private {}",
                    fmt_mib(proc.working_set_bytes),
                    fmt_mib(proc.peak_working_set_bytes),
                    fmt_mib(proc.private_bytes)
                );
                println!(
                    "  Counts      : {} threads | {} handles | {} page faults",
                    proc.thread_count, proc.handle_count, proc.page_fault_count
                );

                println!("\nThreads (first 15):");
                println!(
                    "  {:>7} {:>5} {:>5} {:>10} {:<13} {:<18} {:>9}",
                    "TID", "PRIO", "BASE", "CTX_SW", "STATE", "WAIT_REASON", "CPU_MS"
                );
                for t in proc.threads.iter().take(15) {
                    println!(
                        "  {:>7} {:>5} {:>5} {:>10} {:<13} {:<18} {:>9}",
                        t.tid,
                        t.priority,
                        t.base_priority,
                        t.context_switches,
                        t.state,
                        t.wait_reason,
                        t.cpu_time_ms
                    );
                }

                if let Some(hs) = handle_summary {
                    println!("\nKernel Handles: {} total", hs.total_handles);
                    let top_types: Vec<String> = hs
                        .by_type
                        .iter()
                        .take(10)
                        .map(|t| format!("{}: {}", t.type_name, t.count))
                        .collect();
                    println!("  Top Object Types: {}", top_types.join(", "));
                }

                if let Some(wcs) = wait_chains {
                    println!("\nWait Chain Traversal ({} threads queried):", wcs.len());
                    for wc in wcs.iter().take(15) {
                        let cycle = if wc.is_deadlock_cycle { " [DEADLOCK CYCLE!]" } else { "" };
                        let chain: Vec<String> = wc
                            .nodes
                            .iter()
                            .map(|n| format!("{}({})", n.object_type, n.object_status))
                            .collect();
                        println!("  TID {:>6}: {}{}", wc.thread_id, chain.join(" -> "), cycle);
                    }
                }
            }
        }

        Commands::Ports {
            listening,
            tcp,
            udp,
            pid,
            json,
        } => {
            let mut collector = SystemCollector::new(4)?;
            let snap = collector.sample(false)?;
            let mut ports = collector.snapshot_ports(&snap.processes)?;

            ports.retain(|p| {
                if let Some(target) = pid {
                    if p.pid != target {
                        return false;
                    }
                }
                if tcp && !p.protocol.starts_with("TCP") {
                    return false;
                }
                if udp && !p.protocol.starts_with("UDP") {
                    return false;
                }
                if listening {
                    if p.protocol.starts_with("TCP") {
                        return p.state.as_deref() == Some("LISTEN");
                    }
                }
                true
            });

            if json {
                println!("{}", serde_json::to_string_pretty(&ports)?);
            } else {
                println!(
                    "{:<6} {:<24} {:<24} {:<12} {:>7} {:<22}",
                    "PROTO", "LOCAL", "REMOTE", "STATE", "PID", "PROCESS"
                );
                println!("{}", "-".repeat(98));
                for p in &ports {
                    let local = format!("{}:{}", p.local_addr, p.local_port);
                    let remote = match (&p.remote_addr, p.remote_port) {
                        (Some(addr), Some(port)) if port > 0 => format!("{addr}:{port}"),
                        _ => "*:*".to_string(),
                    };
                    println!(
                        "{:<6} {:<24} {:<24} {:<12} {:>7} {:<22}",
                        p.protocol,
                        truncate_str(&local, 24),
                        truncate_str(&remote, 24),
                        p.state.as_deref().unwrap_or("-"),
                        p.pid,
                        truncate_str(&p.process_name, 22)
                    );
                }
                println!("\nTotal endpoints: {}", ports.len());
            }
        }

        Commands::Topology { json } => {
            let collector = SystemCollector::new(4)?;
            let topo = collector.cpu_topology();
            if json {
                println!("{}", serde_json::to_string_pretty(topo)?);
            } else {
                println!(
                    "CPU Topology: {} logical cores | Hybrid: {} (P-cores: {}, E-cores: {})",
                    topo.logical_count,
                    topo.is_hybrid,
                    topo.performance_core_count,
                    topo.efficiency_core_count
                );
                println!(
                    "{:>6} {:>10} {:>6} {:>6} {:>5} {:>6} {:<12} {:<6}",
                    "IDX", "CPU_SET_ID", "GROUP", "CORE", "NUMA", "EFF", "TIER", "PARKED"
                );
                for c in &topo.cores {
                    println!(
                        "{:>6} {:>10} {:>6} {:>6} {:>5} {:>6} {:<12} {:<6}",
                        c.logical_index,
                        c.cpu_set_id,
                        c.group,
                        c.core_index,
                        c.numa_node,
                        c.efficiency_class,
                        format!("{:?}", c.tier),
                        c.parked
                    );
                }
            }
        }

        Commands::Watch {
            interval_ms,
            count,
            ring_capacity,
            no_gpu,
            json,
        } => {
            let mut collector = SystemCollector::new(ring_capacity)?;
            let opts = SampleOptions::lightweight(!no_gpu);
            // Warm-up tick for accurate delta CPU%, I/O, Network, and GPU rates on sample #1.
            let warmup = collector.sample_with_options(opts)?;
            let start_handles = warmup.sample.self_kpi.handle_count;

            if !json {
                println!(
                    "TaskGov-RS Phase 1 Collector | SeDebugPrivilege: {} | GPU PDH: {} | RingBuffer: {} | Interval: {}ms",
                    collector.debug_privilege_enabled(),
                    !no_gpu,
                    ring_capacity,
                    interval_ms
                );
                println!(
                    "{:>4} {:>7} {:>6} {:>6} {:>10} {:>10} {:>10} {:>10} {:>6} {:>8} {:>9} {:>9} {:>6} {:>8}",
                    "TICK",
                    "SYS_CPU",
                    "RAM_%",
                    "GPU_%",
                    "IO_READ",
                    "IO_WRITE",
                    "NET_RX",
                    "NET_TX",
                    "FG_PID",
                    "SELF_CPU",
                    "SELF_RSS",
                    "PEAK_RSS",
                    "SELF_H",
                    "RING_BUF"
                );
                println!("{}", "-".repeat(126));
            }

            let mut tick: usize = 0;
            let mut self_cpu_sum: f64 = 0.0;
            let mut max_peak_rss: u64 = warmup.sample.self_kpi.peak_rss_bytes;
            let mut last_handles: u32;
            let mut last_vram_bytes: Option<u64>;
            let mut last_shared_gpu_bytes: Option<u64>;

            loop {
                thread::sleep(Duration::from_millis(interval_ms));
                tick += 1;
                let snap = collector.sample_with_options(opts)?;
                let s = snap.sample;

                self_cpu_sum += s.self_kpi.cpu_percent as f64;
                max_peak_rss = max_peak_rss.max(s.self_kpi.peak_rss_bytes);
                last_handles = s.self_kpi.handle_count;
                last_vram_bytes = s.gpu_dedicated_used_bytes;
                last_shared_gpu_bytes = s.gpu_shared_used_bytes;

                if json {
                    println!("{}", serde_json::to_string(&s)?);
                } else {
                    let gpu_col = match s.gpu_percent {
                        Some(pct) => format!("{pct:>5.1}%"),
                        None => "   n/a".to_string(),
                    };
                    println!(
                        "{:>4} {:>6.1}% {:>5}% {:>6} {:>10} {:>10} {:>10} {:>10} {:>6} {:>7.2}% {:>9} {:>9} {:>6} {:>3}/{:<4}",
                        tick,
                        s.total_cpu_percent,
                        s.memory_load_percent,
                        gpu_col,
                        fmt_kib_s(s.total_io_read_bps),
                        fmt_kib_s(s.total_io_write_bps),
                        fmt_kib_s(s.net_rx_bps),
                        fmt_kib_s(s.net_tx_bps),
                        s.foreground_pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
                        s.self_kpi.cpu_percent,
                        fmt_mib(s.self_kpi.rss_bytes),
                        fmt_mib(s.self_kpi.peak_rss_bytes),
                        s.self_kpi.handle_count,
                        collector.history().len(),
                        collector.history().capacity()
                    );
                }

                if count > 0 && tick >= count {
                    break;
                }
            }

            if !json && tick > 0 {
                let avg_self_cpu = self_cpu_sum / tick as f64;
                println!("\n=== Phase 1 KPI Summary ({tick} measured ticks) ===");
                println!("  Avg Self CPU   : {:.3}% (KPI target: < 0.5-1.0%)", avg_self_cpu);
                println!("  Peak Self RSS  : {} (KPI target: < 35.0 MiB)", fmt_mib(max_peak_rss));
                println!(
                    "  Self Handles   : start={} -> end={} (delta={:+})",
                    start_handles,
                    last_handles,
                    last_handles as i64 - start_handles as i64
                );
                if let (Some(vram), Some(shared)) = (last_vram_bytes, last_shared_gpu_bytes) {
                    println!(
                        "  GPU Memory     : Dedicated {} | Shared {}",
                        fmt_mib(vram),
                        fmt_mib(shared)
                    );
                }
            }
        }

        Commands::Config { action } => match action {
            ConfigCommands::Init {
                path,
                format,
                force,
            } => {
                if path.exists() && !force {
                    return Err(format!(
                        "Config file `{}` already exists (pass --force to overwrite)",
                        path.display()
                    )
                    .into());
                }
                let fmt = format
                    .map(ConfigFormat::from)
                    .unwrap_or_else(|| ConfigFormat::from_path(&path));
                let cfg = GovernorConfig::default_recommended();
                cfg.save_to_file(&path, fmt)?;
                println!(
                    "Created Resource Governor config at `{}` (format: {:?}, dry_run: true)",
                    path.display(),
                    fmt
                );
            }
            ConfigCommands::Show {
                config,
                format,
                json,
            } => {
                let cfg = match config {
                    Some(p) => GovernorConfig::load_from_file(&p)?,
                    None => GovernorConfig::default_recommended(),
                };
                if json {
                    println!("{}", serde_json::to_string_pretty(&cfg)?);
                } else {
                    println!("{}", cfg.to_string_formatted(ConfigFormat::from(format))?);
                }
            }
            ConfigCommands::Validate { config } => {
                let cfg = GovernorConfig::load_from_file(&config)?;
                println!(
                    "Config `{}` is VALID | dry_run={} | interval={}ms | denylist={} | rules={} | power_profiles={}",
                    config.display(),
                    cfg.dry_run,
                    cfg.sample_interval_ms,
                    cfg.denylist.len(),
                    cfg.rules.len(),
                    cfg.power_profiles.len()
                );
            }
        },

        Commands::Govern {
            config,
            dry_run,
            enforce,
            interval_ms,
            count,
            no_gpu,
            json,
        } => {
            let mut cfg = match config {
                Some(ref p) => GovernorConfig::load_from_file(p)?,
                None => GovernorConfig::default_recommended(),
            };
            if dry_run {
                cfg.dry_run = true;
            } else if enforce {
                cfg.dry_run = false;
            }
            let effective_interval = interval_ms.unwrap_or(cfg.sample_interval_ms).max(100);

            let mut collector = SystemCollector::new(300)?;
            let topo = collector.cpu_topology().clone();
            let mut runtime = GovernorRuntime::new(cfg, &topo, 256);

            let opts = SampleOptions::lightweight(!no_gpu);
            let warmup = collector.sample_with_options(opts)?;
            let start_handles = warmup.sample.self_kpi.handle_count;

            if !json {
                let mode = if runtime.config().dry_run {
                    "DRY-RUN (safe preview — pass --enforce to apply)"
                } else {
                    "ENFORCE (active Win32 resource governance)"
                };
                println!("TaskGov-RS Phase 2 Resource Governor | Mode: {mode}");
                println!(
                    "  CPU Topology: {} logical (Hybrid={}, P-cores={}, E-cores={}) | Interval: {}ms | Rules: {} | Denylist: {}",
                    topo.logical_count,
                    topo.is_hybrid,
                    topo.performance_core_count,
                    topo.efficiency_core_count,
                    effective_interval,
                    runtime.config().rules.len(),
                    runtime.config().denylist.len()
                );
                println!("{}", "-".repeat(110));
            }

            let mut tick: usize = 0;
            let mut total_decisions: usize = 0;
            let mut self_cpu_sum: f64 = 0.0;
            let mut max_peak_rss: u64 = warmup.sample.self_kpi.peak_rss_bytes;
            let mut last_handles: u32;

            loop {
                thread::sleep(Duration::from_millis(effective_interval));
                tick += 1;

                let snap = collector.sample_with_options(opts)?;
                let summary = runtime.process_tick(&snap, &topo);
                let s = snap.sample;

                self_cpu_sum += s.self_kpi.cpu_percent as f64;
                max_peak_rss = max_peak_rss.max(s.self_kpi.peak_rss_bytes);
                last_handles = s.self_kpi.handle_count;
                total_decisions += summary.decisions.len();

                if json {
                    let event = serde_json::json!({
                        "tick": tick,
                        "dry_run": summary.dry_run,
                        "active_restraints": summary.active_restraints,
                        "sample": s,
                        "decisions": summary.decisions,
                    });
                    println!("{}", serde_json::to_string(&event)?);
                } else {
                    println!(
                        "[Tick {:>4}] CPU {:5.1}% | RAM {:>3}% | FG {:>6} | Restrained: {:<2} | Decisions: {:<2} | Self CPU {:5.2}% RSS {:>8} H:{}",
                        tick,
                        s.total_cpu_percent,
                        s.memory_load_percent,
                        s.foreground_pid
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "-".into()),
                        summary.active_restraints,
                        summary.decisions.len(),
                        s.self_kpi.cpu_percent,
                        fmt_mib(s.self_kpi.rss_bytes),
                        s.self_kpi.handle_count,
                    );
                    for d in &summary.decisions {
                        print_governor_decision(d);
                    }
                }

                if count > 0 && tick >= count {
                    break;
                }
            }

            // Restore any temporarily restrained processes & power plan on clean exit.
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let restored = runtime.restore_all(now_ms);
            if !json && !restored.is_empty() {
                println!("\nRestoring {} governor adjustment(s) on exit:", restored.len());
                for d in &restored {
                    print_governor_decision(d);
                }
            }

            if !json && tick > 0 {
                println!("\n=== Phase 2 Governor Summary ({tick} ticks) ===");
                println!(
                    "  Mode           : {}",
                    if runtime.config().dry_run {
                        "Dry-Run"
                    } else {
                        "Enforce"
                    }
                );
                println!("  Total Decisions: {total_decisions}");
                println!(
                    "  Avg Self CPU   : {:.3}% (KPI target: < 0.5-1.0%)",
                    self_cpu_sum / tick as f64
                );
                println!(
                    "  Peak Self RSS  : {} (KPI target: < 35.0 MiB)",
                    fmt_mib(max_peak_rss)
                );
                println!(
                    "  Self Handles   : start={} -> end={} (delta={:+})",
                    start_handles,
                    last_handles,
                    last_handles as i64 - start_handles as i64
                );
            }
        }

        Commands::Priority { pid, class } => match class {
            Some(target) => {
                let win_prio = PriorityClass::from(target);
                set_process_priority(pid, win_prio)?;
                println!("PID {pid}: priority set to {win_prio:?}");
            }
            None => {
                let current = get_process_priority(pid)?;
                println!("PID {pid}: current priority = {current:?}");
            }
        },

        Commands::Place {
            pid,
            tier,
            affinity,
        } => {
            if let Some(mask_str) = affinity {
                let mask = parse_hex_or_dec(&mask_str)?;
                set_process_affinity_mask(pid, mask)?;
                println!("PID {pid}: hard CPU affinity mask set to {mask:#x}");
            } else {
                let target_tier = tier.unwrap_or(CliCoreTier::All);
                let collector = SystemCollector::new(4)?;
                let topo = collector.cpu_topology();
                match target_tier {
                    CliCoreTier::All => {
                        set_process_default_cpu_sets(pid, &[])?;
                        println!("PID {pid}: default CPU Sets cleared (scheduled across all cores)");
                    }
                    CliCoreTier::ECores => {
                        let ids: Vec<u32> = topo
                            .cores
                            .iter()
                            .filter(|c| c.tier == CoreTierDto::Efficiency)
                            .map(|c| c.cpu_set_id)
                            .collect();
                        if ids.is_empty() {
                            return Err("CPU is not hybrid (no Efficiency cores detected)".into());
                        }
                        set_process_default_cpu_sets(pid, &ids)?;
                        println!(
                            "PID {pid}: placed onto {} E-core CPU Sets ({:?})",
                            ids.len(),
                            ids
                        );
                    }
                    CliCoreTier::PCores => {
                        let ids: Vec<u32> = topo
                            .cores
                            .iter()
                            .filter(|c| c.tier == CoreTierDto::Performance)
                            .map(|c| c.cpu_set_id)
                            .collect();
                        if ids.is_empty() {
                            return Err("CPU is not hybrid (no Performance cores detected)".into());
                        }
                        set_process_default_cpu_sets(pid, &ids)?;
                        println!(
                            "PID {pid}: placed onto {} P-core CPU Sets ({:?})",
                            ids.len(),
                            ids
                        );
                    }
                }
            }
        }

        Commands::Eco { pid, state } => {
            let win_state = EcoQosState::from(state);
            set_process_eco_qos(pid, win_state)?;
            println!("PID {pid}: EcoQoS (Efficiency Mode) set to {win_state:?}");
        }

        Commands::Trim { pid } => {
            trim_process_working_set(pid)?;
            println!("PID {pid}: working set trimmed via K32EmptyWorkingSet");
        }

        Commands::Power { set } => match set {
            Some(preset) => {
                let guid = PowerSchemeGuid::from(preset);
                set_active_power_scheme(&guid)?;
                println!(
                    "Switched Windows Power Plan to {} ({})",
                    guid.friendly_name(),
                    guid
                );
            }
            None => {
                let current = get_active_power_scheme()?;
                println!(
                    "Active Windows Power Plan: {} ({})",
                    current.friendly_name(),
                    current
                );
            }
        },

        Commands::Tui {
            config,
            enforce,
            interval_ms,
            no_gpu,
        } => {
            tui::run_tui(tui::TuiOptions {
                config,
                enforce,
                interval_ms,
                no_gpu,
            })?;
        }

        Commands::Mcp {
            config,
            allow_control,
        } => {
            mcp::run_mcp_server(config, allow_control)?;
        }

        Commands::Bench {
            threads,
            duration_secs,
            probe_interval_ms,
            json,
        } => {
            bench::run_benchmark(bench::BenchOptions {
                threads,
                duration_secs,
                probe_interval_ms,
                json,
            })?;
        }

        Commands::StressWorker {
            threads,
            duration_secs,
        } => {
            bench::run_stress_worker(threads, duration_secs);
        }
    }

    Ok(())
}

fn parse_hex_or_dec(raw: &str) -> Result<usize, Box<dyn std::error::Error>> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(usize::from_str_radix(hex, 16)?)
    } else {
        Ok(s.parse::<usize>()?)
    }
}

fn print_governor_decision(d: &GovernorDecision) {
    let tag = match &d.outcome {
        DecisionOutcome::DryRunLogged => "DRY-RUN",
        DecisionOutcome::Applied => "APPLIED",
        DecisionOutcome::AccessDeniedBackoff => "DENIED ",
        DecisionOutcome::Planned => "PLANNED",
        DecisionOutcome::Failed(_) => "FAILED ",
    };
    let source = match &d.source {
        RuleSource::ProBalance => "ProBalance".to_string(),
        RuleSource::StaticRule(name) => format!("Rule:{name}"),
        RuleSource::MemoryGuard => "SmartTrim".to_string(),
        RuleSource::PowerProfile(name) => format!("Power:{name}"),
        RuleSource::ShutdownRestore => "Shutdown".to_string(),
    };
    let action_desc = match &d.action {
        GovernorAction::RestrainProcess {
            priority,
            core_tier,
            eco_qos,
        } => format!("Restrain(prio={priority:?}, cores={core_tier:?}, eco={eco_qos:?})"),
        GovernorAction::RestoreProcess {
            priority,
            restore_cores_to_all,
            restore_eco_qos,
        } => format!(
            "Restore(prio={priority:?}, cores_all={restore_cores_to_all}, eco_default={restore_eco_qos})"
        ),
        GovernorAction::ApplyStaticRule {
            priority,
            core_tier,
            affinity_mask,
            eco_qos,
        } => format!(
            "StaticRule(prio={priority:?}, cores={core_tier:?}, affinity={affinity_mask:?}, eco={eco_qos:?})"
        ),
        GovernorAction::TrimWorkingSet {
            rss_bytes,
            system_memory_load_percent,
        } => format!(
            "TrimWorkingSet(rss={}, sys_ram={system_memory_load_percent}%)",
            fmt_mib(*rss_bytes)
        ),
        GovernorAction::SwitchPowerPlan { plan_name, .. } => {
            format!("SwitchPowerPlan({plan_name})")
        }
        GovernorAction::RestorePowerPlan { target_guid } => {
            format!("RestorePowerPlan({target_guid})")
        }
    };
    let pid_str = d
        .pid
        .map(|p| format!("PID {p}"))
        .unwrap_or_else(|| "SYSTEM".to_string());
    println!(
        "  [{tag}] ({source}) {} ({pid_str}) -> {action_desc} | {}",
        d.process_name, d.reason
    );
    if let DecisionOutcome::Failed(err) = &d.outcome {
        println!("           error: {err}");
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('~');
        out
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
