//! Quantitative 16-thread 100% CPU stress & foreground responsiveness benchmark (`wtm bench`).
//!
//! Spawns a real child worker process (`wtm.exe __stress-worker`) saturating CPU cores across
//! N threads while measuring interactive foreground frame/dispatch latency (`p50`, `p95`, `p99`,
//! `max`, and stutters > 16.67ms) and background compute throughput (Mops/s) across 4 strategies:
//!   1. Baseline (Windows default)
//!   2. Priority Only (`BelowNormal`)
//!   3. Hybrid E-Core CPU Sets (`SetProcessDefaultCpuSets`)
//!   4. Full TaskGov-RS Governor (`BelowNormal` + E-Cores + EcoQoS)

use std::hint::black_box;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use taskgov_core::{CoreTierDto, SampleOptions, SystemCollector};
use taskgov_sys::{
    set_process_default_cpu_sets, set_process_eco_qos, set_process_priority, EcoQosState,
    PriorityClass,
};

/// Benchmark configuration passed from `wtm bench`.
#[derive(Debug, Clone)]
pub struct BenchOptions {
    pub threads: usize,
    pub duration_secs: u64,
    pub probe_interval_ms: u64,
    pub json: bool,
}

#[derive(Debug, Clone, Copy)]
enum BenchStrategy {
    Baseline,
    PriorityOnly,
    ECoreCpuSets,
    FullGovernor,
}

impl BenchStrategy {
    const fn label(self) -> &'static str {
        match self {
            Self::Baseline => "1. Baseline (Windows Default)",
            Self::PriorityOnly => "2. Priority Only (BelowNormal)",
            Self::ECoreCpuSets => "3. Hybrid E-Core CPU Sets",
            Self::FullGovernor => "4. TaskGov-RS Full (Prio+E+Eco)",
        }
    }
}

/// Serializable quantitative result for one benchmark strategy.
#[derive(Debug, Clone, Serialize)]
pub struct ScenarioResult {
    pub strategy: String,
    pub worker_threads: usize,
    pub duration_secs: u64,
    pub samples: usize,
    pub p50_latency_ms: f64,
    pub p95_latency_ms: f64,
    pub p99_latency_ms: f64,
    pub max_latency_ms: f64,
    pub avg_latency_ms: f64,
    pub stutters_gt_16ms: usize,
    pub worker_mops_per_sec: f64,
    pub avg_system_cpu_percent: f32,
}

/// Hidden stress-worker entry point (`wtm __stress-worker`) that saturates `threads` CPU threads
/// for `duration_secs` and prints `OPS=<total_iterations>` on stdout.
pub fn run_stress_worker(threads: usize, duration_secs: u64) {
    let stop = Arc::new(AtomicBool::new(false));
    let total_ops = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::with_capacity(threads);

    for tid in 0..threads {
        let stop_flag = Arc::clone(&stop);
        let counter = Arc::clone(&total_ops);
        handles.push(thread::spawn(move || {
            let mut x: u64 = 0x9E37_79B9_7F4A_7C15u64 ^ ((tid as u64).wrapping_add(1) * 0xBF58_476D_1CE4_E5B9);
            let mut local_ops: u64 = 0;
            while !stop_flag.load(Ordering::Relaxed) {
                for _ in 0..4096 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
                }
                black_box(x);
                local_ops += 4096;
            }
            counter.fetch_add(local_ops, Ordering::Relaxed);
        }));
    }

    thread::sleep(Duration::from_secs(duration_secs));
    stop.store(true, Ordering::Relaxed);

    for h in handles {
        let _ = h.join();
    }

    println!("OPS={}", total_ops.load(Ordering::Relaxed));
}

/// Executes the comparative multi-strategy stress benchmark on the local Windows machine.
pub fn run_benchmark(opts: BenchOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut collector = SystemCollector::new(64)?;
    let topo = collector.cpu_topology().clone();
    let e_cores: Vec<u32> = topo
        .cores
        .iter()
        .filter(|c| c.tier == CoreTierDto::Efficiency)
        .map(|c| c.cpu_set_id)
        .collect();
    let p_cores: Vec<u32> = topo
        .cores
        .iter()
        .filter(|c| c.tier == CoreTierDto::Performance)
        .map(|c| c.cpu_set_id)
        .collect();

    let mut strategies = vec![BenchStrategy::Baseline, BenchStrategy::PriorityOnly];
    if !e_cores.is_empty() {
        strategies.push(BenchStrategy::ECoreCpuSets);
    }
    strategies.push(BenchStrategy::FullGovernor);

    if !opts.json {
        println!(
            "TaskGov-RS Phase 3 Stress Benchmark | {} stress threads | {}s per scenario | Probe cadence: {}ms",
            opts.threads, opts.duration_secs, opts.probe_interval_ms
        );
        println!(
            "  Host CPU: {} logical cores | Hybrid={} (P-cores={}, E-cores={})",
            topo.logical_count,
            topo.is_hybrid,
            p_cores.len(),
            e_cores.len()
        );
        println!("{}", "-".repeat(108));
    }

    let mut results = Vec::with_capacity(strategies.len());
    for strategy in strategies {
        if !opts.json {
            eprintln!("Running {} ...", strategy.label());
        }
        let res = run_single_scenario(&mut collector, strategy, &e_cores, &opts)?;
        results.push(res);
        // Short thermal/scheduler cooldown between scenarios.
        thread::sleep(Duration::from_millis(600));
    }

    if opts.json {
        let payload = serde_json::json!({
            "topology": topo,
            "options": {
                "threads": opts.threads,
                "duration_secs": opts.duration_secs,
                "probe_interval_ms": opts.probe_interval_ms,
            },
            "results": results,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "\n{:<34} {:>7} {:>7} {:>7} {:>7} {:>6} {:>10} {:>7}",
            "STRATEGY", "p50 ms", "p95 ms", "p99 ms", "MAX ms", "JANK", "MOPS/s", "SYS_CPU"
        );
        println!("{}", "-".repeat(108));
        for r in &results {
            println!(
                "{:<34} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6} {:>10.1} {:>6.1}%",
                r.strategy,
                r.p50_latency_ms,
                r.p95_latency_ms,
                r.p99_latency_ms,
                r.max_latency_ms,
                r.stutters_gt_16ms,
                r.worker_mops_per_sec,
                r.avg_system_cpu_percent
            );
        }

        if let (Some(base), Some(gov)) = (results.first(), results.last()) {
            let p99_delta = if base.p99_latency_ms > 0.01 {
                ((base.p99_latency_ms - gov.p99_latency_ms) / base.p99_latency_ms) * 100.0
            } else {
                0.0
            };
            let max_delta = if base.max_latency_ms > 0.01 {
                ((base.max_latency_ms - gov.max_latency_ms) / base.max_latency_ms) * 100.0
            } else {
                0.0
            };
            println!("\n=== Benchmark Summary (Baseline vs. TaskGov-RS Full) ===");
            println!(
                "  p99 Foreground Latency : {:.2} ms -> {:.2} ms ({:+.1}% reduction)",
                base.p99_latency_ms, gov.p99_latency_ms, p99_delta
            );
            println!(
                "  Max Foreground Spike   : {:.2} ms -> {:.2} ms ({:+.1}% reduction)",
                base.max_latency_ms, gov.max_latency_ms, max_delta
            );
            println!(
                "  Jank Frames (>16.67ms) : {} -> {}",
                base.stutters_gt_16ms, gov.stutters_gt_16ms
            );
            println!(
                "  Background Throughput  : {:.1} -> {:.1} Mops/s",
                base.worker_mops_per_sec, gov.worker_mops_per_sec
            );
        }
    }

    Ok(())
}

fn run_single_scenario(
    collector: &mut SystemCollector,
    strategy: BenchStrategy,
    e_cores: &[u32],
    opts: &BenchOptions,
) -> Result<ScenarioResult, Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let child = Command::new(exe)
        .arg("__stress-worker")
        .arg("--threads")
        .arg(opts.threads.to_string())
        .arg("--duration-secs")
        .arg(opts.duration_secs.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let worker_pid = child.id();

    // Give worker a moment to spawn its threads, then apply the selected governance strategy.
    thread::sleep(Duration::from_millis(150));
    match strategy {
        BenchStrategy::Baseline => {}
        BenchStrategy::PriorityOnly => {
            let _ = set_process_priority(worker_pid, PriorityClass::BelowNormal);
        }
        BenchStrategy::ECoreCpuSets => {
            if !e_cores.is_empty() {
                let _ = set_process_default_cpu_sets(worker_pid, e_cores);
            }
        }
        BenchStrategy::FullGovernor => {
            let _ = set_process_priority(worker_pid, PriorityClass::BelowNormal);
            if !e_cores.is_empty() {
                let _ = set_process_default_cpu_sets(worker_pid, e_cores);
            }
            let _ = set_process_eco_qos(worker_pid, EcoQosState::Enabled);
        }
    }

    // Spawn foreground responsiveness probe thread simulating interactive 60-100Hz UI frames.
    let probe_stop = Arc::new(AtomicBool::new(false));
    let probe_stop_clone = Arc::clone(&probe_stop);
    let cadence = Duration::from_millis(opts.probe_interval_ms.max(5));

    let probe_handle = thread::spawn(move || {
        let mut latencies_ms = Vec::with_capacity(512);
        let mut next_deadline = Instant::now() + cadence;

        while !probe_stop_clone.load(Ordering::Relaxed) {
            let now = Instant::now();
            if next_deadline > now {
                thread::sleep(next_deadline - now);
            }
            let wake_time = Instant::now();
            // Simulate a lightweight foreground UI input/paint work burst (~150us on an unloaded core).
            let mut acc: u64 = 0x1234_5678_9ABC_DEF0;
            for i in 0..8_000u64 {
                acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i);
            }
            black_box(acc);
            let done_time = Instant::now();

            // Measure total responsiveness delay beyond the scheduled wake deadline.
            let delay_ms = done_time
                .saturating_duration_since(next_deadline)
                .as_secs_f64()
                * 1000.0;
            latencies_ms.push(delay_ms);

            // Prevent catch-up spiral if a severe stall happened.
            next_deadline = wake_time + cadence;
        }
        latencies_ms
    });

    // Sample real system CPU% once per second while stress runs.
    let sample_opts = SampleOptions::lightweight(false);
    let _ = collector.sample_with_options(sample_opts);
    let mut cpu_samples: Vec<f32> = Vec::new();
    let measure_secs = opts.duration_secs.saturating_sub(1).max(1);
    for _ in 0..measure_secs {
        thread::sleep(Duration::from_millis(900));
        if let Ok(snap) = collector.sample_with_options(sample_opts) {
            cpu_samples.push(snap.sample.total_cpu_percent);
        }
    }

    probe_stop.store(true, Ordering::Relaxed);
    let mut latencies = probe_handle.join().unwrap_or_default();

    let output = child.wait_with_output()?;
    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let total_ops: u64 = stdout_str
        .lines()
        .find_map(|line| line.strip_prefix("OPS="))
        .and_then(|num| num.trim().parse::<u64>().ok())
        .unwrap_or(0);

    latencies.sort_by(|a, b| a.total_cmp(b));
    let samples = latencies.len();
    let p50 = percentile(&latencies, 0.50);
    let p95 = percentile(&latencies, 0.95);
    let p99 = percentile(&latencies, 0.99);
    let max_lat = latencies.last().copied().unwrap_or(0.0);
    let avg_lat = if samples > 0 {
        latencies.iter().sum::<f64>() / samples as f64
    } else {
        0.0
    };
    let stutters = latencies.iter().filter(|&&ms| ms > 16.67).count();
    let avg_sys_cpu = if !cpu_samples.is_empty() {
        cpu_samples.iter().sum::<f32>() / cpu_samples.len() as f32
    } else {
        0.0
    };
    let mops_per_sec = (total_ops as f64 / 1_000_000.0) / (opts.duration_secs.max(1) as f64);

    Ok(ScenarioResult {
        strategy: strategy.label().to_string(),
        worker_threads: opts.threads,
        duration_secs: opts.duration_secs,
        samples,
        p50_latency_ms: p50,
        p95_latency_ms: p95,
        p99_latency_ms: p99,
        max_latency_ms: max_lat,
        avg_latency_ms: avg_lat,
        stutters_gt_16ms: stutters,
        worker_mops_per_sec: mops_per_sec,
        avg_system_cpu_percent: avg_sys_cpu,
    })
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * p).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn percentile_computes_expected_quantiles() {
        let data = vec![1.0, 2.0, 3.0, 4.0, 5.0, 10.0, 20.0, 30.0, 40.0, 100.0];
        assert!((percentile(&data, 0.50) - 5.0).abs() < 1e-6);
        assert!((percentile(&data, 0.90) - 40.0).abs() < 1e-6);
        assert!((percentile(&data, 0.99) - 100.0).abs() < 1e-6);
    }
}
