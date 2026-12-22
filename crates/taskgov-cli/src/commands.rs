//! Command handlers for `wtm` CLI subcommands (`list`, `inspect`, `ports`, `topology`,
//! `watch`, `config`, `govern`, `priority`, `place`, `eco`, `trim`, `power`).

use std::cmp::Reverse;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use taskgov_core::{
    build_app_groups, build_process_tree, CoreTierDto, ProcessSnapshot, SampleOptions,
    SystemCollector,
};
use taskgov_policy::{ConfigFormat, GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    get_active_power_scheme, get_process_priority, install_ctrl_c_flag, set_active_power_scheme,
    set_current_thread_above_normal, set_process_affinity_mask, set_process_default_cpu_sets,
    set_process_eco_qos, set_process_priority, trim_process_working_set, EcoQosState,
    PowerSchemeGuid, PriorityClass,
};

use crate::bench::{self, BenchOptions};
use crate::cli_args::{
    CliCoreTier, CliEcoState, CliPowerPlan, CliPriority, Commands, ConfigCommands, SortBy,
};
use crate::format::{
    fmt_mib, fmt_rate, parse_hex_or_dec, print_tree_node, truncate_str, unix_now_ms,
    write_governor_decision, write_stdout_line,
};
use crate::{mcp, service_host, tui};

pub fn dispatch(command: Commands) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        Commands::List {
            tree,
            group,
            sort,
            top,
            sample_ms,
            json,
        } => cmd_list(tree, group, sort, top, sample_ms, json),
        Commands::Inspect {
            pid,
            handles,
            wait_chain,
            json,
        } => cmd_inspect(pid, handles, wait_chain, json),
        Commands::Ports {
            listening,
            tcp,
            udp,
            pid,
            json,
        } => cmd_ports(listening, tcp, udp, pid, json),
        Commands::Topology { json } => cmd_topology(json),
        Commands::Watch {
            interval_ms,
            count,
            ring_capacity,
            no_gpu,
            json,
        } => cmd_watch(interval_ms, count, ring_capacity, no_gpu, json),
        Commands::Config { action } => cmd_config(action),
        Commands::Service { action } => service_host::dispatch_service(action),
        Commands::Govern {
            config,
            dry_run,
            enforce,
            interval_ms,
            count,
            no_gpu,
            json,
        } => cmd_govern(config, dry_run, enforce, interval_ms, count, no_gpu, json),
        Commands::Priority { pid, class } => cmd_priority(pid, class),
        Commands::Place {
            pid,
            tier,
            affinity,
        } => cmd_place(pid, tier, affinity),
        Commands::Eco { pid, state } => cmd_eco(pid, state),
        Commands::Trim { pid } => {
            trim_process_working_set(pid)?;
            println!("PID {pid}: working set trimmed via K32EmptyWorkingSet");
            Ok(())
        }
        Commands::Power { set } => cmd_power(set),
        Commands::Tui {
            config,
            enforce,
            interval_ms,
            no_gpu,
        } => tui::run_tui(tui::TuiOptions {
            config,
            enforce,
            interval_ms,
            no_gpu,
        }),
        Commands::Mcp {
            config,
            allow_control,
        } => mcp::run_mcp_server(config, allow_control),
        Commands::Bench {
            suite,
            threads,
            duration_secs,
            repeats,
            probe_interval_ms,
            json,
            out,
        } => bench::run_benchmark(BenchOptions {
            suite,
            threads,
            duration_secs,
            repeats,
            probe_interval_ms,
            json,
            out,
        }),
        Commands::StressWorker {
            threads,
            duration_secs,
            l3_mib,
        } => {
            bench::workers::run_stress_worker(threads, duration_secs, l3_mib);
            Ok(())
        }
        Commands::PiHelper {
            mutex_name,
            duration_secs,
            work_iters,
        } => {
            bench::workers::run_pi_helper(&mutex_name, duration_secs, work_iters);
            Ok(())
        }
        Commands::MemWorker {
            alloc_mib,
            duration_secs,
            touch_interval_ms,
        } => {
            bench::workers::run_mem_worker(alloc_mib, duration_secs, touch_interval_ms);
            Ok(())
        }
    }
}

fn sort_processes(procs: &mut [ProcessSnapshot], sort: SortBy) {
    match sort {
        SortBy::Cpu => procs.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
        }),
        SortBy::Mem => procs.sort_by_key(|p| Reverse(p.working_set_bytes)),
        SortBy::Handles => procs.sort_by_key(|p| Reverse(p.handle_count)),
        SortBy::Threads => procs.sort_by_key(|p| Reverse(p.thread_count)),
        SortBy::Pid => procs.sort_by_key(|p| p.identity.pid),
    }
}

fn cmd_list(
    tree: bool,
    group: bool,
    sort: SortBy,
    top: usize,
    sample_ms: u64,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut collector = SystemCollector::new(16)?;
    let list_opts = SampleOptions::lightweight(false);
    let _ = collector.sample_with_options(list_opts)?;
    if sample_ms > 0 {
        thread::sleep(Duration::from_millis(sample_ms));
    }
    let mut snap = collector.sample_with_options(list_opts)?;

    if tree {
        let forest = build_process_tree(&snap.processes);
        let limit = if top == 0 {
            forest.len()
        } else {
            top.min(forest.len())
        };
        if json {
            println!("{}", serde_json::to_string_pretty(&forest[..limit])?);
            return Ok(());
        }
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
        for (idx, root) in forest.iter().take(limit).enumerate() {
            print_tree_node(root, "", idx + 1 == limit, 0);
        }
    } else if group {
        let groups = build_app_groups(&snap.processes);
        let limit = if top == 0 {
            groups.len()
        } else {
            top.min(groups.len())
        };
        if json {
            println!("{}", serde_json::to_string_pretty(&groups[..limit])?);
            return Ok(());
        }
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
            return Ok(());
        }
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
    Ok(())
}

fn cmd_inspect(
    pid: u32,
    handles: bool,
    wait_chain: bool,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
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
        return Ok(());
    }

    println!("Process: {} (PID {}, PPID {})", proc.name, pid, proc.parent_pid);
    println!("  Image Path  : {}", proc.image_path.as_deref().unwrap_or("<unavailable>"));
    println!("  Foreground  : {}", proc.is_foreground);
    println!("  Base Prio   : {} | Session: {}", proc.base_priority, proc.session_id);
    println!(
        "  CPU         : {:.1}% | I/O Read: {} | I/O Write: {}",
        proc.cpu_percent,
        fmt_rate(proc.io_read_bytes_per_sec),
        fmt_rate(proc.io_write_bytes_per_sec)
    );
    println!(
        "  Memory      : RSS {} (Peak {}) | Private {} | PF/s {:.1}",
        fmt_mib(proc.working_set_bytes),
        fmt_mib(proc.peak_working_set_bytes),
        fmt_mib(proc.private_bytes),
        proc.page_fault_rate_per_sec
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
            t.tid, t.priority, t.base_priority, t.context_switches, t.state, t.wait_reason, t.cpu_time_ms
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
    Ok(())
}

fn cmd_ports(
    listening: bool,
    tcp: bool,
    udp: bool,
    pid: Option<u32>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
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
        if listening && p.protocol.starts_with("TCP") {
            return p.state.as_deref() == Some("LISTEN");
        }
        true
    });

    if json {
        println!("{}", serde_json::to_string_pretty(&ports)?);
        return Ok(());
    }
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
    Ok(())
}

fn cmd_topology(json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let collector = SystemCollector::new(4)?;
    let topo = collector.cpu_topology();
    if json {
        println!("{}", serde_json::to_string_pretty(topo)?);
        return Ok(());
    }
    println!(
        "CPU Topology: {} logical / {} physical cores | Hybrid: {} (P={}, E={})",
        topo.logical_count,
        topo.partition.physical_core_count,
        topo.is_hybrid,
        topo.performance_core_count,
        topo.efficiency_core_count
    );
    println!(
        "  Partition Mode   : {:?} | Interactive Reserve: {:?} | Background Pool: {:?}",
        topo.partition.mode, topo.partition.interactive_core_ids, topo.partition.background_pool_ids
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
    Ok(())
}

fn cmd_watch(
    interval_ms: u64,
    count: usize,
    ring_capacity: usize,
    no_gpu: bool,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut collector = SystemCollector::new(ring_capacity)?;
    let opts = SampleOptions::governor(!no_gpu);
    let warmup = collector.sample_with_options(opts)?;
    let start_handles = warmup.sample.self_kpi.handle_count;

    if !json {
        println!(
            "TaskGov-RS Collector | SeDebug: {} | GPU: {} | Partition: {:?} | Ring: {} | Interval: {}ms",
            collector.debug_privilege_enabled(),
            !no_gpu,
            collector.cpu_topology().partition.mode,
            ring_capacity,
            interval_ms
        );
        println!(
            "{:>4} {:>7} {:>6} {:>6} {:>8} {:>10} {:>10} {:>6} {:>8} {:>9} {:>9} {:>6}",
            "TICK", "SYS_CPU", "RAM_%", "GPU_%", "Q_UPPER", "NET_RX", "NET_TX", "FG_PID", "SELF_CPU", "SELF_RSS", "PEAK_RSS", "SELF_H"
        );
        println!("{}", "-".repeat(108));
    }

    let mut tick: usize = 0;
    let mut self_cpu_sum: f64 = 0.0;
    let mut max_peak_rss: u64 = warmup.sample.self_kpi.peak_rss_bytes;
    let mut last_handles: u32;

    loop {
        thread::sleep(Duration::from_millis(interval_ms));
        tick += 1;
        let snap = collector.sample_with_options(opts)?;
        let s = snap.sample;

        self_cpu_sum += s.self_kpi.cpu_percent as f64;
        max_peak_rss = max_peak_rss.max(s.self_kpi.peak_rss_bytes);
        last_handles = s.self_kpi.handle_count;

        if json {
            println!("{}", serde_json::to_string(&s)?);
        } else {
            let gpu_col = s
                .gpu_percent
                .map(|pct| format!("{pct:>5.1}%"))
                .unwrap_or_else(|| "   n/a".to_string());
            let q_col = s
                .conformal_latency
                .map(|c| format!("{:>6.2}ms", c.conformal_upper_ms))
                .unwrap_or_else(|| "     n/a".to_string());
            println!(
                "{:>4} {:>6.1}% {:>5}% {:>6} {:>8} {:>10} {:>10} {:>6} {:>7.2}% {:>9} {:>9} {:>6}",
                tick,
                s.total_cpu_percent,
                s.memory_load_percent,
                gpu_col,
                q_col,
                fmt_rate(s.net_rx_bps),
                fmt_rate(s.net_tx_bps),
                s.foreground_pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
                s.self_kpi.cpu_percent,
                fmt_mib(s.self_kpi.rss_bytes),
                fmt_mib(s.self_kpi.peak_rss_bytes),
                s.self_kpi.handle_count,
            );
        }

        if count > 0 && tick >= count {
            break;
        }
    }

    if !json && tick > 0 {
        let avg_self_cpu = self_cpu_sum / tick as f64;
        println!("\n=== Steady-State KPI Summary ({tick} measured ticks) ===");
        println!("  Avg Self CPU   : {avg_self_cpu:.3}% (KPI target: < 0.5-1.0%)");
        println!("  Peak Self RSS  : {} (KPI target: < 35.0 MiB)", fmt_mib(max_peak_rss));
        println!(
            "  Self Handles   : start={start_handles} -> end={last_handles} (delta={:+})",
            last_handles as i64 - start_handles as i64
        );
    }
    Ok(())
}

fn cmd_config(action: ConfigCommands) -> Result<(), Box<dyn std::error::Error>> {
    match action {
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
                "Config `{}` is VALID | dry_run={} | interval={}ms | budget={:.1}ms | denylist={} | rules={}",
                config.display(),
                cfg.dry_run,
                cfg.sample_interval_ms,
                cfg.probalance.latency_budget_ms,
                cfg.denylist.len(),
                cfg.rules.len(),
            );
        }
    }
    Ok(())
}

fn cmd_govern(
    config: Option<PathBuf>,
    dry_run: bool,
    enforce: bool,
    interval_ms: Option<u64>,
    count: usize,
    no_gpu: bool,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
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

    struct RestoreGuard(GovernorRuntime);
    impl Drop for RestoreGuard {
        fn drop(&mut self) {
            if self.0.has_any_enforced_os_state() {
                let restored = self.0.restore_all(unix_now_ms());
                for d in restored {
                    if !matches!(
                        d.outcome,
                        taskgov_policy::DecisionOutcome::Applied
                            | taskgov_policy::DecisionOutcome::DryRunLogged
                            | taskgov_policy::DecisionOutcome::IdentityMismatchSkipped
                    ) {
                        eprintln!(
                            "[taskgov-rs] shutdown restore failed for {}: {:?}",
                            d.process_name, d.outcome
                        );
                    }
                }
            }
        }
    }

    let mut collector = SystemCollector::new(300)?;
    let _ = set_current_thread_above_normal();
    collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
    let topo = collector.cpu_topology().clone();
    let mut guard = RestoreGuard(GovernorRuntime::new(cfg, &topo, 256));
    let runtime = &mut guard.0;
    let ctrl_c = install_ctrl_c_flag();

    let opts = SampleOptions::governor_with_restraints(!no_gpu, false);
    let warmup = collector.sample_with_options(opts)?;
    let start_handles = warmup.sample.self_kpi.handle_count;

    if !json {
        let mode = if runtime.config().dry_run {
            "DRY-RUN (safe preview — pass --enforce to apply)"
        } else {
            "ENFORCE (Zero-TOCTOU Win32 closed-loop governance)"
        };
        if !write_stdout_line(&format!("TaskGov-RS v0.2 Resource Governor | Mode: {mode}"))?
            || !write_stdout_line(&format!(
                "  Topology: {} logical ({:?}, interactive={:?}, bg_pool={:?}) | Budget: {:.1}ms | Interval: {}ms",
                topo.logical_count,
                topo.partition.mode,
                topo.partition.interactive_core_ids,
                topo.partition.background_pool_ids,
                runtime.config().probalance.latency_budget_ms,
                effective_interval,
            ))?
            || !write_stdout_line(&"-".repeat(112))?
        {
            return Ok(());
        }
    }

    let mut tick: usize = 0;
    let mut total_decisions: usize = 0;
    let mut self_cpu_sum: f64 = 0.0;
    let mut max_peak_rss: u64 = warmup.sample.self_kpi.peak_rss_bytes;
    let mut last_handles: u32 = start_handles;

    while !ctrl_c.load(Ordering::Acquire) {
        let mut slept = 0u64;
        while slept < effective_interval && !ctrl_c.load(Ordering::Acquire) {
            let step = (effective_interval - slept).min(100);
            thread::sleep(Duration::from_millis(step));
            slept += step;
        }
        if ctrl_c.load(Ordering::Acquire) {
            break;
        }
        tick += 1;

        let tick_opts =
            SampleOptions::governor_with_restraints(!no_gpu, runtime.has_any_active_governance());
        let snap = collector.sample_with_options(tick_opts)?;
        let summary = runtime.process_tick(&snap, &topo);
        let s = snap.sample;

        self_cpu_sum += s.self_kpi.cpu_percent as f64;
        max_peak_rss = max_peak_rss.max(s.self_kpi.peak_rss_bytes);
        last_handles = s.self_kpi.handle_count;
        total_decisions += summary.decisions.len();

        let pipe_open = if json {
            let event = serde_json::json!({
                "tick": tick,
                "dry_run": summary.dry_run,
                "active_restraints": summary.active_restraints,
                "enforced_restraints": summary.enforced_restraints,
                "sample": s,
                "wct_dependency": snap.wct_dependency,
                "decisions": summary.decisions,
            });
            write_stdout_line(&serde_json::to_string(&event)?)?
        } else {
            let q_str = s
                .conformal_latency
                .map(|c| format!("{:.2}ms", c.conformal_upper_ms))
                .unwrap_or_else(|| "n/a".into());
            let mut ok = write_stdout_line(&format!(
                "[Tick {:>4}] CPU {:5.1}% | RAM {:>3}% | q_hat {:>7} | FG {:>6} | Rest:{}/{} | WCT_blk:{} | Self {:.2}% {} H:{}",
                tick,
                s.total_cpu_percent,
                s.memory_load_percent,
                q_str,
                s.foreground_pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
                summary.enforced_restraints,
                summary.active_restraints,
                snap.wct_dependency.acyclic_blocker_pids.len(),
                s.self_kpi.cpu_percent,
                fmt_mib(s.self_kpi.rss_bytes),
                s.self_kpi.handle_count,
            ))?;
            for d in &summary.decisions {
                if ok {
                    ok = write_governor_decision(d)?;
                }
            }
            ok
        };
        if !pipe_open || (count > 0 && tick >= count) {
            break;
        }
    }

    let restored = runtime.restore_all(unix_now_ms());
    if !json && !restored.is_empty() {
        let _ = write_stdout_line(&format!("\nRestoring {} governor adjustment(s) on exit:", restored.len()));
        for d in &restored {
            let _ = write_governor_decision(d);
        }
    }

    if !json && tick > 0 {
        let _ = write_stdout_line(&format!("\n=== Resource Governor Summary ({tick} ticks) ==="));
        let _ = write_stdout_line(&format!("  Total Decisions: {total_decisions}"));
        let _ = write_stdout_line(&format!("  Avg Self CPU   : {:.3}% (KPI target: < 0.5-1.0%)", self_cpu_sum / tick as f64));
        let _ = write_stdout_line(&format!("  Peak Self RSS  : {} (KPI target: < 35.0 MiB)", fmt_mib(max_peak_rss)));
        let _ = write_stdout_line(&format!(
            "  Self Handles   : start={start_handles} -> end={last_handles} (delta={:+})",
            last_handles as i64 - start_handles as i64
        ));
    }
    Ok(())
}

fn cmd_priority(pid: u32, class: Option<CliPriority>) -> Result<(), Box<dyn std::error::Error>> {
    match class {
        Some(target) => {
            let win_prio = PriorityClass::from(target);
            set_process_priority(pid, win_prio)?;
            println!("PID {pid}: priority set to {win_prio:?}");
        }
        None => {
            let current = get_process_priority(pid)?;
            println!("PID {pid}: current priority = {current:?}");
        }
    }
    Ok(())
}

fn cmd_place(
    pid: u32,
    tier: Option<CliCoreTier>,
    affinity: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(mask_str) = affinity {
        let mask = parse_hex_or_dec(&mask_str)?;
        set_process_affinity_mask(pid, mask)?;
        println!("PID {pid}: hard CPU affinity mask set to {mask:#x}");
        return Ok(());
    }
    let target_tier = tier.unwrap_or(CliCoreTier::All);
    let collector = SystemCollector::new(4)?;
    let topo = collector.cpu_topology();
    match target_tier {
        CliCoreTier::All => {
            set_process_default_cpu_sets(pid, &[])?;
            println!("PID {pid}: default CPU Sets cleared (scheduled across all cores)");
        }
        CliCoreTier::BackgroundPool => {
            let ids = &topo.partition.background_pool_ids;
            if ids.is_empty() {
                return Err("Single-core host has no background CPU pool".into());
            }
            set_process_default_cpu_sets(pid, ids)?;
            println!(
                "PID {pid}: placed onto {:?} BackgroundPool ({} logical cores: {:?})",
                topo.partition.mode,
                ids.len(),
                ids
            );
        }
        CliCoreTier::ECores => {
            let ids: Vec<u32> = topo
                .cores
                .iter()
                .filter(|c| c.tier == CoreTierDto::Efficiency)
                .map(|c| c.cpu_set_id)
                .collect();
            if ids.is_empty() {
                return Err(
                    "CPU is not hybrid (no Efficiency cores; use --tier background-pool on uniform SMT CPUs)".into(),
                );
            }
            set_process_default_cpu_sets(pid, &ids)?;
            println!("PID {pid}: placed onto {} E-core CPU Sets ({:?})", ids.len(), ids);
        }
        CliCoreTier::PCores => {
            let ids: Vec<u32> = topo
                .cores
                .iter()
                .filter(|c| c.tier == CoreTierDto::Performance)
                .map(|c| c.cpu_set_id)
                .collect();
            let chosen = if ids.is_empty() {
                &topo.partition.interactive_core_ids
            } else {
                &ids
            };
            if chosen.is_empty() {
                return Err("No interactive/P-core CPU Sets available".into());
            }
            set_process_default_cpu_sets(pid, chosen)?;
            println!("PID {pid}: placed onto interactive/P-core CPU Sets ({:?})", chosen);
        }
    }
    Ok(())
}

fn cmd_eco(pid: u32, state: CliEcoState) -> Result<(), Box<dyn std::error::Error>> {
    let win_state = EcoQosState::from(state);
    set_process_eco_qos(pid, win_state)?;
    println!("PID {pid}: EcoQoS (Efficiency Mode) set to {win_state:?}");
    Ok(())
}

fn cmd_power(set: Option<CliPowerPlan>) -> Result<(), Box<dyn std::error::Error>> {
    match set {
        Some(preset) => {
            let guid = PowerSchemeGuid::from(preset);
            set_active_power_scheme(&guid)?;
            println!("Switched Windows Power Plan to {} ({guid})", guid.friendly_name());
        }
        None => {
            let current = get_active_power_scheme()?;
            println!("Active Windows Power Plan: {} ({current})", current.friendly_name());
        }
    }
    Ok(())
}
