//! Publication-grade AB/BA counterbalanced multi-suite Windows benchmark harness (`wtm bench`).
//!
//! Uses `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (`HighResTimer`) + `QueryPerformanceCounter`
//! (`QpcClock`) to eliminate the 15.625 ms Windows default sleep-timer artifact.

pub mod mixed_suite;
mod realworld_env;
pub mod realworld_suite;
mod report;
pub mod suites;
pub mod workers;

pub(super) use report::compute_latency_stats;
use report::print_human_report;

use std::fs;
use std::hint::black_box;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use taskgov_core::{CpuTopologySnapshot, SampleOptions, SystemCollector};
use taskgov_policy::{DecisionOutcome, GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    set_current_thread_above_normal, set_process_default_cpu_sets, set_process_eco_qos,
    set_process_priority, EcoQosState, HighResTimer, PriorityClass, QpcClock,
};

use crate::cli_args::BenchSuite;
use crate::format::unix_now_ms;
use mixed_suite::{run_mixed_lc_suite, MixedLcScenarioResult};
use realworld_suite::{run_realworld_suite, RealWorldScenarioResult};
use suites::{
    run_kpi_suite, run_priority_inversion_suite, run_refault_suite, KpiSuiteResult,
    PriorityInversionScenarioResult, RefaultScenarioResult,
};

/// Benchmark CLI configuration passed from `wtm bench`.
#[derive(Debug, Clone)]
pub struct BenchOptions {
    pub suite: BenchSuite,
    pub threads: usize,
    pub duration_secs: u64,
    pub repeats: usize,
    pub probe_interval_ms: u64,
    pub json: bool,
    pub out: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LatencyStats {
    pub samples: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub max_ms: f64,
    pub avg_ms: f64,
    pub stutters_gt_16ms: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaturationScenarioResult {
    pub strategy: String,
    pub runs: usize,
    pub worker_threads: usize,
    pub duration_secs_per_run: u64,
    pub per_run_p99_ms: Vec<f64>,
    pub wakeup_jitter: LatencyStats,
    pub interactive_frame: LatencyStats,
    pub worker_mops_per_sec: f64,
    pub avg_system_cpu_percent: f32,
    pub governor_enforced_actions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FullBenchReport {
    pub timestamp_unix_ms: u64,
    pub version: &'static str,
    pub build_profile: &'static str,
    pub debug_assertions: bool,
    pub high_res_timer_active: bool,
    pub stutter_threshold_ms: f64,
    pub topology: CpuTopologySnapshot,
    pub threads: usize,
    pub duration_secs: u64,
    pub repeats: usize,
    pub probe_interval_ms: u64,
    pub saturation: Option<Vec<SaturationScenarioResult>>,
    pub priority_inversion: Option<Vec<PriorityInversionScenarioResult>>,
    pub refault: Option<Vec<RefaultScenarioResult>>,
    pub kpi: Option<KpiSuiteResult>,
    pub mixed_lc: Option<Vec<MixedLcScenarioResult>>,
    pub real_world: Option<Vec<RealWorldScenarioResult>>,
}

#[derive(Debug, Clone, Copy)]
enum SatStrategy {
    Baseline,
    PriorityOnly,
    BackgroundPoolCpuSets,
    StaticFullL3,
    ClosedLoopGovernor,
}

impl SatStrategy {
    const fn label(self) -> &'static str {
        match self {
            Self::Baseline => "1. Baseline (Windows Default)",
            Self::PriorityOnly => "2. Priority Only (BelowNormal)",
            Self::BackgroundPoolCpuSets => "3. BackgroundPool Only (SMT)",
            Self::StaticFullL3 => "4. Static Full L3 (Prio+Pool+Eco)",
            Self::ClosedLoopGovernor => "5. TaskGov-RS v0.3 Closed-Loop",
        }
    }
}

/// Builds a pure ProBalance benchmark governor config: keeps all Windows OS denylist entries
/// while isolating ProBalance + Conformal ACI + SMT Reserve + uPIP-WCT from unrelated static rules.
pub(super) fn benchmark_governor_config() -> GovernorConfig {
    let mut cfg = GovernorConfig::default_recommended();
    cfg.denylist.retain(|pat| {
        !pat.eq_ignore_ascii_case("wtm.exe") && !pat.eq_ignore_ascii_case("taskgov.exe")
    });
    cfg.rules.clear();
    cfg.power_profiles.clear();
    cfg.memory_guard.enabled = false;
    cfg.probalance.sustain_ticks = 1;
    cfg.probalance.system_cpu_trigger_percent = 30.0;
    cfg.probalance.cpu_threshold_percent = 15.0;
    cfg.probalance.latency_budget_ms = 2.0;
    cfg.probalance.upip_lease_secs = 5;
    cfg.probalance.protect_foreground_app_group = false;
    cfg.probalance.protect_foreground_subtree = false;
    cfg.dry_run = false;
    cfg
}

pub fn run_benchmark(opts: BenchOptions) -> Result<(), Box<dyn std::error::Error>> {
    let collector = SystemCollector::new(16)?;
    let topo = collector.cpu_topology().clone();

    if !opts.json {
        println!(
            "TaskGov-RS v0.3 AB/BA Benchmark Suite | Suite={:?} | Threads={} | Dur={}s | AB/BA repeats={} | Probe={}ms",
            opts.suite, opts.threads, opts.duration_secs, opts.repeats, opts.probe_interval_ms
        );
        println!(
            "  Host Topology: {} logical / {} physical | Partition={:?} | Interactive={:?} | BgPool={:?}",
            topo.logical_count,
            topo.partition.physical_core_count,
            topo.partition.mode,
            topo.partition.interactive_core_ids,
            topo.partition.background_pool_ids,
        );
        println!("{}", "=".repeat(114));
    }

    let run_sat = matches!(opts.suite, BenchSuite::All | BenchSuite::Saturation);
    let run_pi = matches!(opts.suite, BenchSuite::All | BenchSuite::PriorityInversion);
    let run_ref = matches!(opts.suite, BenchSuite::All | BenchSuite::Refault);
    let run_kpi = matches!(opts.suite, BenchSuite::All | BenchSuite::Kpi);
    let run_mixed = matches!(opts.suite, BenchSuite::All | BenchSuite::Mixed);
    let run_rw = matches!(opts.suite, BenchSuite::All | BenchSuite::RealWorld);

    let actual_high_res = Arc::new(AtomicBool::new(true));
    let any_probe_ran = run_sat || run_pi || run_mixed || run_rw;

    let saturation = if run_sat {
        Some(run_saturation_suite(&topo, &opts, &actual_high_res)?)
    } else {
        None
    };
    let priority_inversion = if run_pi {
        Some(run_priority_inversion_suite(
            opts.threads,
            opts.duration_secs,
            opts.repeats,
            opts.json,
            &actual_high_res,
        )?)
    } else {
        None
    };
    let refault = if run_ref {
        Some(run_refault_suite(opts.duration_secs.max(8), opts.json)?)
    } else {
        None
    };
    let kpi = if run_kpi {
        Some(run_kpi_suite(15, 1_000, opts.json)?)
    } else {
        None
    };
    let mixed_lc = if run_mixed {
        Some(run_mixed_lc_suite(
            opts.threads,
            opts.duration_secs,
            opts.repeats,
            opts.json,
            &actual_high_res,
        )?)
    } else {
        None
    };
    let real_world = if run_rw {
        Some(run_realworld_suite(
            opts.duration_secs,
            opts.repeats,
            opts.probe_interval_ms,
            opts.json,
            &actual_high_res,
        )?)
    } else {
        None
    };

    let high_res_timer_active = if any_probe_ran {
        actual_high_res.load(Ordering::Acquire)
    } else {
        HighResTimer::new()
            .map(|t| t.is_high_resolution())
            .unwrap_or(false)
    };
    let debug_assertions = cfg!(debug_assertions);
    let build_profile = if debug_assertions {
        "debug-assertions-on"
    } else {
        "debug-assertions-off"
    };

    let report = FullBenchReport {
        timestamp_unix_ms: unix_now_ms(),
        version: env!("CARGO_PKG_VERSION"),
        build_profile,
        debug_assertions,
        high_res_timer_active,
        stutter_threshold_ms: 16.67,
        topology: topo,
        threads: opts.threads,
        duration_secs: opts.duration_secs,
        repeats: opts.repeats,
        probe_interval_ms: opts.probe_interval_ms,
        saturation,
        priority_inversion,
        refault,
        kpi,
        mixed_lc,
        real_world,
    };

    if let Some(out_path) = &opts.out {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(out_path, serde_json::to_string_pretty(&report)?)?;
        if !opts.json {
            println!(
                "\nSaved JSON benchmark artifact to `{}`",
                out_path.display()
            );
        }
    }

    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_human_report(&report);
    }

    Ok(())
}

fn run_saturation_suite(
    topo: &CpuTopologySnapshot,
    opts: &BenchOptions,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<Vec<SaturationScenarioResult>, Box<dyn std::error::Error>> {
    let base_order = [
        SatStrategy::Baseline,
        SatStrategy::PriorityOnly,
        SatStrategy::BackgroundPoolCpuSets,
        SatStrategy::StaticFullL3,
        SatStrategy::ClosedLoopGovernor,
    ];
    let mut agg_jitter: [Vec<f64>; 5] = Default::default();
    let mut agg_frame: [Vec<f64>; 5] = Default::default();
    let mut per_run_p99: [Vec<f64>; 5] = Default::default();
    let mut agg_mops: [Vec<f64>; 5] = Default::default();
    let mut agg_cpu: [Vec<f32>; 5] = Default::default();
    let mut agg_enforced = [0usize; 5];
    let mut runs_per = [0usize; 5];

    let total_passes = opts.repeats.max(1) * 2;
    for pass in 0..total_passes {
        let indices: [usize; 5] = if pass % 2 == 0 {
            [0, 1, 2, 3, 4]
        } else {
            [4, 3, 2, 1, 0]
        };
        for idx in indices {
            let strat = base_order[idx];
            if !opts.json {
                eprintln!(
                    "  [Suite 1 pass {}/{total_passes}] {} ...",
                    pass + 1,
                    strat.label()
                );
            }
            let mut r = run_single_saturation_run(strat, topo, opts, actual_high_res)?;
            let run_stats = compute_latency_stats(&mut r.frame_ms);
            per_run_p99[idx].push(run_stats.p99_ms);
            agg_jitter[idx].extend(r.jitter_ms);
            agg_frame[idx].extend(r.frame_ms);
            agg_mops[idx].push(r.mops_per_sec);
            agg_cpu[idx].extend(r.cpu_samples);
            agg_enforced[idx] += r.enforced_actions;
            runs_per[idx] += 1;
            thread::sleep(Duration::from_millis(600));
        }
    }

    let mut results = Vec::with_capacity(5);
    for (idx, strat) in base_order.iter().enumerate() {
        let avg_mops = agg_mops[idx].iter().sum::<f64>() / agg_mops[idx].len().max(1) as f64;
        let avg_cpu = if agg_cpu[idx].is_empty() {
            0.0
        } else {
            agg_cpu[idx].iter().sum::<f32>() / agg_cpu[idx].len() as f32
        };
        results.push(SaturationScenarioResult {
            strategy: strat.label().to_string(),
            runs: runs_per[idx],
            worker_threads: opts.threads,
            duration_secs_per_run: opts.duration_secs,
            per_run_p99_ms: per_run_p99[idx].clone(),
            wakeup_jitter: compute_latency_stats(&mut agg_jitter[idx]),
            interactive_frame: compute_latency_stats(&mut agg_frame[idx]),
            worker_mops_per_sec: avg_mops,
            avg_system_cpu_percent: avg_cpu,
            governor_enforced_actions: agg_enforced[idx],
        });
    }
    Ok(results)
}

struct SingleSatRun {
    jitter_ms: Vec<f64>,
    frame_ms: Vec<f64>,
    mops_per_sec: f64,
    cpu_samples: Vec<f32>,
    enforced_actions: usize,
}

fn run_single_saturation_run(
    strategy: SatStrategy,
    topo: &CpuTopologySnapshot,
    opts: &BenchOptions,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<SingleSatRun, Box<dyn std::error::Error>> {
    let stop = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(false));
    let target_worker_pid = Arc::new(AtomicU32::new(0));
    let enforced_counter = Arc::new(AtomicUsize::new(0));
    let gov_stop = Arc::clone(&stop);
    let gov_ready = Arc::clone(&ready);
    let gov_target = Arc::clone(&target_worker_pid);
    let gov_enforced = Arc::clone(&enforced_counter);
    let run_closed_loop = matches!(strategy, SatStrategy::ClosedLoopGovernor);

    // Pre-warm the governor/monitor thread BEFORE spawning the stress workload (matching a real
    // 24/7 running Windows Service) with IDENTICAL thread priority and network-disabled telemetry
    // across ALL 5 strategies for strict experimental symmetry, strictly isolating enforcement to
    // `target_worker_pid` (`B8`).
    let monitor_handle = thread::spawn(move || -> Result<Vec<f32>, String> {
        let mut cpu_samples = Vec::new();
        let _ = set_current_thread_above_normal();
        let mut collector = match SystemCollector::new(32) {
            Ok(c) => c,
            Err(err) => {
                gov_ready.store(true, Ordering::Release);
                return Err(format!("Suite 1 SystemCollector::new failed: {err}"));
            }
        };
        let local_topo = collector.cpu_topology().clone();
        let mut runtime = if run_closed_loop {
            let cfg = benchmark_governor_config();
            collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
            Some(GovernorRuntime::new(cfg, &local_topo, 128))
        } else {
            None
        };

        let init_opts = SampleOptions::governor_with_restraints(false, false);
        if let Err(err) = collector.sample_with_options(init_opts) {
            gov_ready.store(true, Ordering::Release);
            return Err(format!("Suite 1 initial warmup sample failed: {err}"));
        }
        gov_ready.store(true, Ordering::Release);

        let tick_ms = 500u64;
        let mut active_restraints = 0usize;

        // Align the governor's 500ms tick phase AND baseline CPU counters to workload spawn
        // (preventing OS CreateProcess startup idle time from diluting Tick 1's CPU% denominator).
        while !gov_stop.load(Ordering::Acquire) && gov_target.load(Ordering::Acquire) == 0 {
            thread::sleep(Duration::from_millis(10));
        }
        if !gov_stop.load(Ordering::Acquire) {
            let _ = collector.sample_with_options(init_opts);
        }

        while !gov_stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(tick_ms));
            if gov_stop.load(Ordering::Acquire) {
                break;
            }
            let tick_opts = SampleOptions::governor_with_restraints(
                false,
                run_closed_loop && active_restraints > 0,
            );
            if let Ok(mut snap) = collector.sample_with_options(tick_opts) {
                cpu_samples.push(snap.sample.total_cpu_percent);
                if let Some(rt) = runtime.as_mut() {
                    let allowed_pid = gov_target.load(Ordering::Acquire);
                    if allowed_pid != 0 {
                        // B8: Restrict governor strictly to the benchmark stress worker PID!
                        snap.processes.retain(|p| p.identity.pid == allowed_pid);
                        let summary = rt.process_tick(&snap, &local_topo);
                        active_restraints = summary.active_restraints;
                        let applied = summary
                            .decisions
                            .iter()
                            .filter(|d| d.outcome == DecisionOutcome::Applied)
                            .count();
                        gov_enforced.fetch_add(applied, Ordering::Relaxed);
                    }
                }
            }
        }
        if let Some(mut rt) = runtime {
            let _ = rt.restore_all(unix_now_ms());
        }
        Ok(cpu_samples)
    });

    // B8 RAII teardown guard: guarantees on BOTH normal return AND every early `?` error path
    // that `stop` is signaled and BOTH probe & monitor threads join WHILE `child` STILL holds
    // its open Win32 process HANDLE (pinning `worker_pid` against Windows PID reuse), and only
    // THEN reaps/closes `child`!
    struct SatRunGuard {
        stop: Arc<AtomicBool>,
        probe: Option<thread::JoinHandle<(Vec<f64>, Vec<f64>)>>,
        monitor: Option<thread::JoinHandle<Result<Vec<f32>, String>>>,
        child: Option<std::process::Child>,
    }
    impl Drop for SatRunGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(h) = self.probe.take() {
                let _ = h.join();
            }
            if let Some(h) = self.monitor.take() {
                let _ = h.join();
            }
            if let Some(mut c) = self.child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    let mut run_guard = SatRunGuard {
        stop: Arc::clone(&stop),
        probe: None,
        monitor: Some(monitor_handle),
        child: None,
    };

    while !ready.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(10));
    }

    let exe = std::env::current_exe()?;
    let child = Command::new(exe)
        .args([
            "__stress-worker",
            "--threads",
            &opts.threads.to_string(),
            "--duration-secs",
            &opts.duration_secs.to_string(),
            "--l3-mib",
            "2",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let worker_pid = child.id();
    run_guard.child = Some(child);
    target_worker_pid.store(worker_pid, Ordering::Release);

    // Give stress worker 150ms to spawn threads before applying static strategies (`M22`: propagate errors).
    thread::sleep(Duration::from_millis(150));
    match strategy {
        SatStrategy::Baseline => {}
        SatStrategy::PriorityOnly => {
            set_process_priority(worker_pid, PriorityClass::BelowNormal)?;
        }
        SatStrategy::BackgroundPoolCpuSets => {
            if !topo.partition.background_pool_ids.is_empty() {
                set_process_default_cpu_sets(worker_pid, &topo.partition.background_pool_ids)?;
            }
        }
        SatStrategy::StaticFullL3 => {
            set_process_priority(worker_pid, PriorityClass::BelowNormal)?;
            if !topo.partition.background_pool_ids.is_empty() {
                set_process_default_cpu_sets(worker_pid, &topo.partition.background_pool_ids)?;
            }
            set_process_eco_qos(worker_pid, EcoQosState::Enabled)?;
        }
        SatStrategy::ClosedLoopGovernor => {}
    }

    // High-resolution foreground responsiveness probe (`HighResTimer` + `QpcClock`).
    let probe_stop = Arc::clone(&stop);
    let probe_high_res = Arc::clone(actual_high_res);
    let delay_us = opts.probe_interval_ms.max(2) * 1_000;
    run_guard.probe = Some(thread::spawn(move || -> (Vec<f64>, Vec<f64>) {
        let Ok(timer) = HighResTimer::new() else {
            probe_high_res.store(false, Ordering::Release);
            return (Vec::new(), Vec::new());
        };
        if !timer.is_high_resolution() {
            probe_high_res.store(false, Ordering::Release);
        }
        let Ok(clock) = QpcClock::new() else {
            return (Vec::new(), Vec::new());
        };
        let mut jitter_ms = Vec::with_capacity(1024);
        let mut frame_ms = Vec::with_capacity(1024);
        let mut scratch = vec![0x5Au8; 128 * 1024];

        // Discard initial 700ms warm-up equally across all 5 strategies so steady-state
        // governance (including 500ms closed-loop tick #1) is measured fairly.
        thread::sleep(Duration::from_millis(700));

        while !probe_stop.load(Ordering::Acquire) {
            let Ok(jit_us) = timer.sleep_and_measure_jitter_us(delay_us) else {
                break;
            };
            let work_start = clock.now_ticks();
            // Simulate interactive UI layout/paint + 128 KiB L2 touch (~150-300 us unloaded).
            let mut acc: u64 = 0x1234_5678_9ABC_DEF0;
            for i in 0..16_000u64 {
                acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i);
            }
            for chunk in scratch.chunks_mut(4096) {
                chunk[0] = chunk[0].wrapping_add(acc as u8);
                acc ^= chunk[0] as u64;
            }
            black_box(acc);
            let work_us = clock.elapsed_us(work_start, clock.now_ticks());

            jitter_ms.push(jit_us / 1_000.0);
            frame_ms.push((jit_us + work_us) / 1_000.0);
        }
        (jitter_ms, frame_ms)
    }));

    // Read worker stdout to EOF while `run_guard.child` STILL owns the Win32 process HANDLE.
    // On any `?` error below, `SatRunGuard::drop` stops+joins threads BEFORE dropping `child`!
    let mut stdout_str = String::new();
    if let Some(mut stdout) = run_guard.child.as_mut().and_then(|c| c.stdout.take()) {
        stdout.read_to_string(&mut stdout_str)?;
    }
    stop.store(true, Ordering::Release);

    let probe_res = run_guard
        .probe
        .take()
        .ok_or("missing foreground probe handle")?
        .join();
    // Always join monitor BEFORE checking probe panic or closing child HANDLE!
    let monitor_res = run_guard
        .monitor
        .take()
        .ok_or("missing monitor thread handle")?
        .join();
    let status = run_guard
        .child
        .take()
        .ok_or("missing stress worker child handle")?
        .wait()?;

    let (jitter_ms, frame_ms) = probe_res.map_err(|_| "foreground probe thread panicked")?;
    let cpu_samples = monitor_res.map_err(|_| "monitor thread panicked")??;

    if !status.success() {
        return Err(format!("stress worker exited with status {status}").into());
    }
    if frame_ms.is_empty() {
        return Err("foreground probe produced zero samples".into());
    }
    let total_ops: u64 = stdout_str
        .lines()
        .find_map(|line| line.strip_prefix("OPS="))
        .and_then(|num| num.trim().parse::<u64>().ok())
        .ok_or("stress worker did not report OPS")?;
    if total_ops == 0 {
        return Err("stress worker reported OPS=0".into());
    }
    let elapsed_secs: f64 = stdout_str
        .lines()
        .find_map(|line| line.strip_prefix("ELAPSED_SECS="))
        .and_then(|num| num.trim().parse::<f64>().ok())
        .unwrap_or(opts.duration_secs.max(1) as f64)
        .max(0.001);
    let mops_per_sec = (total_ops as f64 / 1_000_000.0) / elapsed_secs;

    Ok(SingleSatRun {
        jitter_ms,
        frame_ms,
        mops_per_sec,
        cpu_samples,
        enforced_actions: enforced_counter.load(Ordering::Relaxed),
    })
}
