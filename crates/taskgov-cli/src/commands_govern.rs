//! Governor loop and direct Win32 process/power actuator subcommands for `wtm`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use taskgov_core::{CoreTierDto, SampleOptions, SystemCollector};
use taskgov_policy::{GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    get_active_power_scheme, get_process_priority, install_ctrl_c_flag, set_active_power_scheme,
    set_current_thread_above_normal, set_process_affinity_mask, set_process_default_cpu_sets,
    set_process_eco_qos, set_process_priority, EcoQosState, ForegroundEventWatcher,
    PowerSchemeGuid, PriorityClass,
};

use crate::cli_args::{CliCoreTier, CliEcoState, CliPowerPlan, CliPriority};
use crate::format::{
    fmt_mib, parse_hex_or_dec, unix_now_ms, write_governor_decision, write_stdout_line,
};

pub fn cmd_govern(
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

    // B04/B7: Declare `fg_watcher` BEFORE `RestoreGuard` so reverse-order Drop ALWAYS
    // executes OS restoration before tearing down the WinEvent watcher thread.
    let fg_watcher = ForegroundEventWatcher::start().ok();
    let mut last_fg_seq = fg_watcher.as_ref().map(|w| w.sequence()).unwrap_or(0);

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
        if !write_stdout_line(&format!("TaskGov-RS v0.3 Resource Governor | Mode: {mode}"))?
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
            if let Some(w) = fg_watcher.as_ref() {
                let (next_seq, changed) =
                    w.wait_for_change(last_fg_seq, Duration::from_millis(step));
                last_fg_seq = next_seq;
                if changed {
                    break;
                }
            } else {
                thread::sleep(Duration::from_millis(step));
            }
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
                .map(|c| format!("{:.2}ms/e{:.1}", c.conformal_upper_ms, c.e_cusum_value))
                .unwrap_or_else(|| "n/a".into());
            let mut ok = write_stdout_line(&format!(
                "[Tick {:>4}] CPU {:5.1}% | RAM {:>3}% | PID/eC {:>12} | FG {:>6} | Rest:{}/{} | WCT:{} | Self {:.2}% {} H:{}",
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
        let _ = write_stdout_line(&format!(
            "\nRestoring {} governor adjustment(s) on exit:",
            restored.len()
        ));
        for d in &restored {
            let _ = write_governor_decision(d);
        }
    }

    if !json && tick > 0 {
        let _ = write_stdout_line(&format!(
            "\n=== Resource Governor Summary ({tick} ticks) ==="
        ));
        let _ = write_stdout_line(&format!("  Total Decisions: {total_decisions}"));
        let _ = write_stdout_line(&format!(
            "  Avg Self CPU   : {:.3}% (KPI target: < 0.5-1.0%)",
            self_cpu_sum / tick as f64
        ));
        let _ = write_stdout_line(&format!(
            "  Peak Self RSS  : {} (KPI target: < 35.0 MiB)",
            fmt_mib(max_peak_rss)
        ));
        let _ = write_stdout_line(&format!(
            "  Self Handles   : start={start_handles} -> end={last_handles} (delta={:+})",
            last_handles as i64 - start_handles as i64
        ));
    }
    Ok(())
}

pub fn cmd_priority(
    pid: u32,
    class: Option<CliPriority>,
) -> Result<(), Box<dyn std::error::Error>> {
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

pub fn cmd_place(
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
            let chosen = if ids.is_empty() {
                &topo.partition.interactive_core_ids
            } else {
                &ids
            };
            if chosen.is_empty() {
                return Err("No interactive/P-core CPU Sets available".into());
            }
            set_process_default_cpu_sets(pid, chosen)?;
            println!(
                "PID {pid}: placed onto interactive/P-core CPU Sets ({:?})",
                chosen
            );
        }
    }
    Ok(())
}

pub fn cmd_eco(pid: u32, state: CliEcoState) -> Result<(), Box<dyn std::error::Error>> {
    let win_state = EcoQosState::from(state);
    set_process_eco_qos(pid, win_state)?;
    println!("PID {pid}: EcoQoS (Efficiency Mode) set to {win_state:?}");
    Ok(())
}

pub fn cmd_power(set: Option<CliPowerPlan>) -> Result<(), Box<dyn std::error::Error>> {
    match set {
        Some(preset) => {
            let guid = PowerSchemeGuid::from(preset);
            set_active_power_scheme(&guid)?;
            println!(
                "Switched Windows Power Plan to {} ({guid})",
                guid.friendly_name()
            );
        }
        None => {
            let current = get_active_power_scheme()?;
            println!(
                "Active Windows Power Plan: {} ({current})",
                current.friendly_name()
            );
        }
    }
    Ok(())
}
