//! Benchmark Suites 2, 3, and 4:
//! - Suite 2 (`priority-inversion`): Real multi-process Win32 `NamedMutex` + live `GetThreadWaitChain` uPIP
//! - Suite 3 (`refault`): Real 280 MiB working-set process under Blind Trim vs Refault-Aware SmartTrim v2
//! - Suite 4 (`kpi`): Continuous steady-state self CPU%, Peak RSS, and handle delta proof

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use taskgov_core::{SampleOptions, SystemCollector};
use taskgov_policy::{GovernorAction, GovernorConfig, GovernorRuntime, RuleSource};
use taskgov_sys::{
    set_current_thread_above_normal, trim_verified_working_set, HighResTimer, NamedMutex, QpcClock,
};

use super::{benchmark_governor_config, compute_latency_stats, LatencyStats};
use crate::format::unix_now_ms;

#[derive(Debug, Clone, Serialize)]
pub struct PriorityInversionScenarioResult {
    pub strategy: String,
    pub runs: usize,
    pub per_run_p99_ms: Vec<f64>,
    pub mutex_acquisitions: usize,
    pub mutex_timeouts: usize,
    pub latency: LatencyStats,
    pub wct_blocker_detections: usize,
    pub upip_actions: usize,
    pub avg_system_cpu_percent: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefaultScenarioResult {
    pub strategy: String,
    pub duration_secs: u64,
    pub alloc_mib: usize,
    pub trims_executed: usize,
    pub refault_backoffs: usize,
    pub total_page_faults: u64,
    pub peak_page_fault_rate_per_sec: f64,
    pub avg_rss_mib: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct KpiSuiteResult {
    pub ticks: usize,
    pub interval_ms: u64,
    pub avg_self_cpu_percent: f64,
    pub max_self_cpu_percent: f32,
    pub peak_rss_mib: f64,
    pub handle_start: u32,
    pub handle_end: u32,
    pub handle_delta: i64,
    pub last_conformal_upper_ms: Option<f64>,
    pub pass_cpu_lt_1pct: bool,
    pub pass_rss_lt_35mib: bool,
    pub pass_zero_handle_leak: bool,
}

#[derive(Debug, Clone, Copy)]
enum PiStrategy {
    Baseline,
    NaiveProBalanceNoUpip,
    TaskGovUpipWct,
}

impl PiStrategy {
    const fn label(self) -> &'static str {
        match self {
            Self::Baseline => "1. Baseline (No Governor)",
            Self::NaiveProBalanceNoUpip => "2. Naive ProBalance (uPIP-WCT OFF)",
            Self::TaskGovUpipWct => "3. TaskGov-RS (uPIP-WCT ON)",
        }
    }
}

/// Suite 2: AB/BA counterbalanced real multi-process NamedMutex priority inversion benchmark.
pub fn run_priority_inversion_suite(
    threads: usize,
    duration_secs: u64,
    repeats: usize,
    quiet: bool,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<Vec<PriorityInversionScenarioResult>, Box<dyn std::error::Error>> {
    let base_order = [
        PiStrategy::Baseline,
        PiStrategy::NaiveProBalanceNoUpip,
        PiStrategy::TaskGovUpipWct,
    ];
    let mut agg_lat: [Vec<f64>; 3] = Default::default();
    let mut per_run_p99: [Vec<f64>; 3] = Default::default();
    let mut agg_timeouts = [0usize; 3];
    let mut agg_wct = [0usize; 3];
    let mut agg_upip = [0usize; 3];
    let mut agg_cpu: [Vec<f32>; 3] = Default::default();
    let mut runs_per = [0usize; 3];

    let total_passes = repeats.max(1) * 2;
    for pass in 0..total_passes {
        let indices: [usize; 3] = if pass % 2 == 0 { [0, 1, 2] } else { [2, 1, 0] };
        for idx in indices {
            let strat = base_order[idx];
            if !quiet {
                eprintln!(
                    "  [Suite 2 pass {}/{total_passes}] {} ...",
                    pass + 1,
                    strat.label()
                );
            }
            let mut single =
                run_single_pi_run(strat, threads, duration_secs.max(4), actual_high_res)?;
            let run_stats = compute_latency_stats(&mut single.latencies_ms);
            per_run_p99[idx].push(run_stats.p99_ms);
            agg_lat[idx].extend(single.latencies_ms);
            agg_timeouts[idx] += single.timeouts;
            agg_wct[idx] += single.wct_detections;
            agg_upip[idx] += single.upip_actions;
            agg_cpu[idx].extend(single.cpu_samples);
            runs_per[idx] += 1;
            thread::sleep(Duration::from_millis(500));
        }
    }

    let mut out = Vec::with_capacity(3);
    for (idx, strat) in base_order.iter().enumerate() {
        let avg_cpu = if agg_cpu[idx].is_empty() {
            0.0
        } else {
            agg_cpu[idx].iter().sum::<f32>() / agg_cpu[idx].len() as f32
        };
        out.push(PriorityInversionScenarioResult {
            strategy: strat.label().to_string(),
            runs: runs_per[idx],
            per_run_p99_ms: per_run_p99[idx].clone(),
            mutex_acquisitions: agg_lat[idx].len(),
            mutex_timeouts: agg_timeouts[idx],
            latency: compute_latency_stats(&mut agg_lat[idx]),
            wct_blocker_detections: agg_wct[idx],
            upip_actions: agg_upip[idx],
            avg_system_cpu_percent: avg_cpu,
        });
    }
    Ok(out)
}

struct SinglePiRun {
    latencies_ms: Vec<f64>,
    timeouts: usize,
    wct_detections: usize,
    upip_actions: usize,
    cpu_samples: Vec<f32>,
}

fn run_single_pi_run(
    strategy: PiStrategy,
    threads: usize,
    duration_secs: u64,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<SinglePiRun, Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let mutex_name = format!(
        "Local\\TaskGovPI_{}_{}",
        std::process::id(),
        unix_now_ms() & 0xFFFF_FFFF
    );
    let _holder_guard = NamedMutex::create(&mutex_name)?;
    let stop = Arc::new(AtomicBool::new(false));

    // B8 RAII teardown guard: constructed BEFORE spawning the very first child so even a
    // startup failure on the second child (e.g. Win32 error 1816 quota limit) immediately
    // terminates & waits on already-spawned children, and ALWAYS joins `gov` before closing handles!
    struct PiRunGuard {
        stop: Arc<AtomicBool>,
        gov: Option<thread::JoinHandle<Result<Vec<f32>, String>>>,
        helper: Option<std::process::Child>,
        stress: Option<std::process::Child>,
    }
    impl Drop for PiRunGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(h) = self.gov.take() {
                let _ = h.join();
            }
            if let Some(mut h) = self.helper.take() {
                let _ = h.kill();
                let _ = h.wait();
            }
            if let Some(mut s) = self.stress.take() {
                let _ = s.kill();
                let _ = s.wait();
            }
        }
    }

    let mut pi_guard = PiRunGuard {
        stop: Arc::clone(&stop),
        gov: None,
        helper: None,
        stress: None,
    };

    let mut helper = Command::new(&exe)
        .args([
            "__pi-helper",
            "--mutex-name",
            &mutex_name,
            "--duration-secs",
            &(duration_secs + 2).to_string(),
            "--work-iters",
            "2500000",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let helper_pid = helper.id();
    let helper_stdout = helper.stdout.take();
    pi_guard.helper = Some(helper);

    if let Some(stdout) = helper_stdout {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
    }

    let stress = Command::new(&exe)
        .args([
            "__stress-worker",
            "--threads",
            &threads.to_string(),
            "--duration-secs",
            &(duration_secs + 2).to_string(),
            "--l3-mib",
            "1",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let stress_pid = stress.id();
    pi_guard.stress = Some(stress);

    let wct_hits = Arc::new(AtomicUsize::new(0));
    let upip_hits = Arc::new(AtomicUsize::new(0));
    let parent_pid = std::process::id();

    // Closed-loop Governor thread running real WCT + real GovernorRuntime strictly scoped
    // to the benchmark's participating PIDs (`B8`: zero mutation of unrelated host processes!).
    let gov_stop = Arc::clone(&stop);
    let gov_wct = Arc::clone(&wct_hits);
    let gov_upip = Arc::clone(&upip_hits);
    pi_guard.gov = Some(thread::spawn(move || -> Result<Vec<f32>, String> {
        let _ = set_current_thread_above_normal();
        let mut cpu_samples = Vec::new();
        let mut collector = SystemCollector::new(32)
            .map_err(|e| format!("Suite 2 SystemCollector::new failed: {e}"))?;
        let topo = collector.cpu_topology().clone();
        let mut opts = SampleOptions::governor_with_restraints(false, true);
        opts.foreground_pid_override = Some(parent_pid);

        let mut cfg = benchmark_governor_config();
        cfg.probalance.cpu_threshold_percent = 12.0;
        cfg.probalance.system_cpu_trigger_percent = 30.0;
        cfg.probalance.sustain_ticks = 1;
        cfg.probalance.protect_foreground_subtree = false;
        cfg.probalance.protect_foreground_app_group = false;
        cfg.probalance.enable_conformal_gating = false;
        cfg.probalance.enable_wct_priority_inheritance =
            matches!(strategy, PiStrategy::TaskGovUpipWct);
        cfg.dry_run = matches!(strategy, PiStrategy::Baseline);

        let mut runtime = GovernorRuntime::new(cfg, &topo, 256);
        let _ = collector.sample_with_options(opts);

        while !gov_stop.load(Ordering::Acquire) {
            // Adaptive fast WCT cadence: 35ms while any restraint is active (minimizing
            // priority-inversion detection window), relaxing to 120ms when idle.
            let sleep_ms = if runtime.has_any_active_governance() {
                35
            } else {
                120
            };
            thread::sleep(Duration::from_millis(sleep_ms));
            if gov_stop.load(Ordering::Acquire) {
                break;
            }
            if let Ok(mut snap) = collector.sample_with_options(opts) {
                cpu_samples.push(snap.sample.total_cpu_percent);
                if snap
                    .wct_dependency
                    .acyclic_blocker_pids
                    .contains(&helper_pid)
                {
                    gov_wct.fetch_add(1, Ordering::Relaxed);
                }
                // B8: Restrict governor strictly to benchmark participant PIDs!
                snap.processes.retain(|p| {
                    p.identity.pid == parent_pid
                        || p.identity.pid == helper_pid
                        || p.identity.pid == stress_pid
                });
                let summary = runtime.process_tick(&snap, &topo);
                for d in &summary.decisions {
                    if d.source == RuleSource::WctPriorityInheritance
                        && d.outcome == taskgov_policy::DecisionOutcome::Applied
                    {
                        gov_upip.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        let _ = runtime.restore_all(unix_now_ms());
        Ok(cpu_samples)
    }));

    // Foreground client thread measuring Win32 NamedMutex acquisition latency via QPC.
    let client_mutex = NamedMutex::open(&mutex_name)?;
    let clock = QpcClock::new()?;
    let timer = HighResTimer::new()?;
    if !timer.is_high_resolution() {
        actual_high_res.store(false, Ordering::Relaxed);
    }
    let deadline = Instant::now() + Duration::from_secs(duration_secs);
    let mut latencies_ms = Vec::with_capacity(512);
    let mut timeouts = 0usize;

    // Warm-up 400ms so governor detects the stress workload first.
    thread::sleep(Duration::from_millis(400));

    while Instant::now() < deadline {
        let t0 = clock.now_ticks();
        match client_mutex.lock_timeout_ms(1_500) {
            Ok(true) => {
                let t1 = clock.now_ticks();
                let _ = client_mutex.unlock();
                latencies_ms.push(clock.elapsed_us(t0, t1) / 1_000.0);
            }
            Ok(false) => {
                // Keep timeout counter separate from successful mutex acquisitions (`m14`).
                timeouts += 1;
            }
            Err(_) => break,
        }
        let _ = timer.sleep_and_measure_jitter_us(4_000);
    }

    stop.store(true, Ordering::Release);
    let cpu_samples = pi_guard
        .gov
        .take()
        .ok_or("missing Suite 2 governor handle")?
        .join()
        .map_err(|_| "Suite 2 governor thread panicked")??;
    if let Some(mut h) = pi_guard.helper.take() {
        let _ = h.kill();
        let _ = h.wait();
    }
    if let Some(mut s) = pi_guard.stress.take() {
        let _ = s.kill();
        let _ = s.wait();
    }

    Ok(SinglePiRun {
        latencies_ms,
        timeouts,
        wct_detections: wct_hits.load(Ordering::Relaxed),
        upip_actions: upip_hits.load(Ordering::Relaxed),
        cpu_samples,
    })
}

/// Suite 3: Real 280 MiB working-set process comparing Blind Periodic Trim vs Refault-Aware SmartTrim v2.
pub fn run_refault_suite(
    duration_secs: u64,
    quiet: bool,
) -> Result<Vec<RefaultScenarioResult>, Box<dyn std::error::Error>> {
    let dur = duration_secs.clamp(6, 16);
    let alloc_mib = 280usize;

    if !quiet {
        eprintln!("  [Suite 3] 1. Blind Periodic SmartTrim (no refault backoff) ...");
    }
    let blind = run_single_refault_run(false, alloc_mib, dur)?;
    thread::sleep(Duration::from_millis(500));

    if !quiet {
        eprintln!("  [Suite 3] 2. TaskGov-RS Refault-Aware SmartTrim (MemoryGuard v2) ...");
    }
    let smart = run_single_refault_run(true, alloc_mib, dur)?;

    Ok(vec![blind, smart])
}

fn run_single_refault_run(
    refault_aware: bool,
    alloc_mib: usize,
    duration_secs: u64,
) -> Result<RefaultScenarioResult, Box<dyn std::error::Error>> {
    struct ChildKillGuard(Option<std::process::Child>);
    impl Drop for ChildKillGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    let exe = std::env::current_exe()?;
    let mut worker = Command::new(exe)
        .args([
            "__mem-worker",
            "--alloc-mib",
            &alloc_mib.to_string(),
            "--duration-secs",
            &(duration_secs + 3).to_string(),
            "--touch-interval-ms",
            "250",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let worker_pid = worker.id();
    let worker_stdout = worker.stdout.take();
    let _worker_guard = ChildKillGuard(Some(worker));

    if let Some(stdout) = worker_stdout {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
    }

    let mut collector = SystemCollector::new(32)?;
    let topo = collector.cpu_topology().clone();
    let opts = SampleOptions::lightweight(false);

    let mut cfg = benchmark_governor_config();
    cfg.dry_run = false;
    cfg.probalance.enabled = false;
    cfg.probalance.protect_foreground_app_group = false;
    cfg.probalance.protect_foreground_subtree = false;
    cfg.memory_guard.enabled = true;
    cfg.memory_guard.system_memory_threshold_percent = 1;
    cfg.memory_guard.min_process_rss_mib = 128;
    cfg.memory_guard.max_process_cpu_percent = 8.0;
    cfg.memory_guard.cooldown_secs = 2;
    cfg.memory_guard.refault_rate_threshold_per_sec = 500.0;
    cfg.memory_guard.refault_watch_window_secs = 5;
    cfg.memory_guard.max_backoff_multiplier = 16;

    let mut runtime = GovernorRuntime::new(cfg, &topo, 128);
    let init_snap = collector.sample_with_options(opts)?;
    let init_proc = init_snap
        .processes
        .iter()
        .find(|p| p.identity.pid == worker_pid);
    let start_faults = init_proc.map(|p| p.page_fault_count as u64).unwrap_or(0);
    let worker_ct = init_proc
        .map(|p| p.identity.creation_time_100ns)
        .unwrap_or(0);

    let mut trims_executed = 0usize;
    let mut refault_backoffs = 0usize;
    let mut peak_pf_rate = 0.0f64;
    let mut rss_samples_mib = Vec::new();
    let mut last_faults = start_faults;

    for sec in 1..=duration_secs {
        thread::sleep(Duration::from_secs(1));
        let snap = collector.sample_with_options(opts)?;
        if let Some(p) = snap.processes.iter().find(|p| p.identity.pid == worker_pid) {
            last_faults = p.page_fault_count as u64;
            peak_pf_rate = peak_pf_rate.max(p.page_fault_rate_per_sec);
            rss_samples_mib.push(p.working_set_bytes as f64 / (1024.0 * 1024.0));
        }

        if refault_aware {
            // Isolate policy evaluation to the worker process snapshot so unrelated host procs
            // are not trimmed during the controlled benchmark.
            let mut filtered = snap.clone();
            filtered.processes.retain(|p| p.identity.pid == worker_pid);
            let summary = runtime.process_tick(&filtered, &topo);
            for d in &summary.decisions {
                match d.action {
                    GovernorAction::TrimWorkingSet { .. }
                        if d.outcome == taskgov_policy::DecisionOutcome::Applied =>
                    {
                        trims_executed += 1;
                    }
                    GovernorAction::RefaultBackoff { .. } => {
                        refault_backoffs += 1;
                    }
                    _ => {}
                }
            }
        } else if sec % 2 == 1 && trim_verified_working_set(worker_pid, worker_ct).is_ok() {
            trims_executed += 1;
        }
    }

    drop(_worker_guard);

    let avg_rss = if rss_samples_mib.is_empty() {
        0.0
    } else {
        rss_samples_mib.iter().sum::<f64>() / rss_samples_mib.len() as f64
    };

    Ok(RefaultScenarioResult {
        strategy: if refault_aware {
            "2. TaskGov-RS Refault-Aware SmartTrim v2".into()
        } else {
            "1. Blind Periodic SmartTrim (2s cadence)".into()
        },
        duration_secs,
        alloc_mib,
        trims_executed,
        refault_backoffs,
        total_page_faults: last_faults.saturating_sub(start_faults),
        peak_page_fault_rate_per_sec: peak_pf_rate,
        avg_rss_mib: avg_rss,
    })
}

/// Suite 4: Real steady-state overhead KPI verification (< 1% CPU, < 35 MiB RSS, 0 handle leaks).
pub fn run_kpi_suite(
    ticks: usize,
    interval_ms: u64,
    quiet: bool,
) -> Result<KpiSuiteResult, Box<dyn std::error::Error>> {
    if !quiet {
        eprintln!("  [Suite 4] Steady-State KPI proof ({ticks} ticks @ {interval_ms}ms) ...");
    }
    let mut collector = SystemCollector::new(300)?;
    let cfg = GovernorConfig::default_recommended();
    collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
    let topo = collector.cpu_topology().clone();
    let mut runtime = GovernorRuntime::new(cfg, &topo, 256);
    let opts = SampleOptions::governor(false);

    // Warm-up two ticks so lazy WCT/HighResTimer handles settle cleanly before handle baseline.
    let _ = collector.sample_with_options(opts)?;
    thread::sleep(Duration::from_millis(200));
    let baseline = collector.sample_with_options(opts)?;
    let handle_start = baseline.sample.self_kpi.handle_count;

    let mut cpu_sum = 0.0f64;
    let mut max_cpu = 0.0f32;
    let mut peak_rss_bytes = baseline.sample.self_kpi.peak_rss_bytes;
    let mut handle_end = handle_start;
    let mut last_q = baseline
        .sample
        .conformal_latency
        .map(|c| c.conformal_upper_ms);

    let mut active_restraints = 0usize;
    for _ in 0..ticks {
        thread::sleep(Duration::from_millis(interval_ms));
        let tick_opts = SampleOptions::governor_with_restraints(false, active_restraints > 0);
        let snap = collector.sample_with_options(tick_opts)?;
        let summary = runtime.process_tick(&snap, &topo);
        active_restraints = summary.active_restraints;
        let kpi = snap.sample.self_kpi;
        cpu_sum += kpi.cpu_percent as f64;
        max_cpu = max_cpu.max(kpi.cpu_percent);
        peak_rss_bytes = peak_rss_bytes.max(kpi.peak_rss_bytes);
        handle_end = kpi.handle_count;
        if let Some(c) = snap.sample.conformal_latency {
            last_q = Some(c.conformal_upper_ms);
        }
    }

    let avg_cpu = cpu_sum / ticks.max(1) as f64;
    let peak_rss_mib = peak_rss_bytes as f64 / (1024.0 * 1024.0);
    let handle_delta = handle_end as i64 - handle_start as i64;

    Ok(KpiSuiteResult {
        ticks,
        interval_ms,
        avg_self_cpu_percent: avg_cpu,
        max_self_cpu_percent: max_cpu,
        peak_rss_mib,
        handle_start,
        handle_end,
        handle_delta,
        last_conformal_upper_ms: last_q,
        pass_cpu_lt_1pct: avg_cpu < 1.0,
        pass_rss_lt_35mib: peak_rss_mib < 35.0,
        pass_zero_handle_leak: handle_delta <= 0,
    })
}
