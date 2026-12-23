//! Suite 5 (`mixed`): Real Multi-Process Mixed Batch Hog + Latency-Critical Background RPC Service.
//!
//! Spawns TWO concurrent background child processes sharing the EXACT SAME executable name (`wtm.exe`)
//! with ZERO allowlists or name-based rules:
//!   1. `__stress-worker`: 16-thread sustained batch compute + L3 hog (`avg_slice_us >> 3,000 us`)
//!   2. `__lc-worker`: 6-thread event-driven RPC/DSP service waking every 2ms (`~18-26%` CPU,
//!      `avg_slice_us <= 1,500 us`, `cs_rate > 1,500 Hz`)
//!
//! Compares in AB/BA counterbalanced order (holding Multi-Resource QoS constant across
//! governed arms for a clean single-variable `WinLAVD` ablation — closes `B08`):
//!   - 1. Baseline (No Governor)
//!   - 2. Naive ProBalance (`WinLAVD OFF`, Multi-Resource QoS ON — misclassifies LC RPC service!)
//!   - 3. TaskGov-RS v0.3 (`WinLAVD ON`, Multi-Resource QoS ON)

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use taskgov_core::{SampleOptions, SystemCollector};
use taskgov_policy::{DecisionOutcome, GovernorAction, GovernorRuntime};
use taskgov_sys::set_current_thread_above_normal;

use super::{benchmark_governor_config, compute_latency_stats, LatencyStats};
use crate::format::unix_now_ms;

#[derive(Debug, Clone, Serialize)]
pub struct MixedLcScenarioResult {
    pub strategy: String,
    pub runs: usize,
    pub per_run_p99_ms: Vec<f64>,
    pub lc_rpcs_completed: usize,
    pub lc_rpc_latency: LatencyStats,
    pub lc_avg_lavd_score: f64,
    pub hog_avg_lavd_score: f64,
    pub lc_restraints: usize,
    pub hog_restraints: usize,
    pub hog_mops_per_sec: f64,
    pub avg_system_cpu_percent: f32,
}

#[derive(Debug, Clone, Copy)]
enum MixedStrategy {
    Baseline,
    NaiveNoLavd,
    TaskGovV03WinLavd,
}

impl MixedStrategy {
    const fn label(self) -> &'static str {
        match self {
            Self::Baseline => "1. Baseline (No Governor)",
            Self::NaiveNoLavd => "2. Naive ProBalance (WinLAVD OFF)",
            Self::TaskGovV03WinLavd => "3. TaskGov-RS v0.3 (WinLAVD ON)",
        }
    }
}

/// Runs AB/BA counterbalanced Suite 5 comparing Baseline, Naive ProBalance, and TaskGov-RS v0.3.
pub fn run_mixed_lc_suite(
    threads: usize,
    duration_secs: u64,
    repeats: usize,
    quiet: bool,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<Vec<MixedLcScenarioResult>, Box<dyn std::error::Error>> {
    let base_order = [
        MixedStrategy::Baseline,
        MixedStrategy::NaiveNoLavd,
        MixedStrategy::TaskGovV03WinLavd,
    ];
    let mut agg_lat: [Vec<f64>; 3] = Default::default();
    let mut per_run_p99: [Vec<f64>; 3] = Default::default();
    let mut agg_lc_lavd: [Vec<f64>; 3] = Default::default();
    let mut agg_hog_lavd: [Vec<f64>; 3] = Default::default();
    let mut agg_lc_rest = [0usize; 3];
    let mut agg_hog_rest = [0usize; 3];
    let mut agg_mops: [Vec<f64>; 3] = Default::default();
    let mut agg_cpu: [Vec<f32>; 3] = Default::default();
    let mut runs_per = [0usize; 3];

    let total_passes = repeats.max(1) * 2;
    for pass in 0..total_passes {
        let indices: [usize; 3] = if pass % 2 == 0 { [0, 1, 2] } else { [2, 1, 0] };
        for idx in indices {
            let strat = base_order[idx];
            if !quiet {
                eprintln!(
                    "  [Suite 5 pass {}/{total_passes}] {} ...",
                    pass + 1,
                    strat.label()
                );
            }
            let mut single =
                run_single_mixed_run(strat, threads, duration_secs.max(5), actual_high_res)?;
            let run_stats = compute_latency_stats(&mut single.lc_latencies_ms);
            per_run_p99[idx].push(run_stats.p99_ms);
            agg_lat[idx].extend(single.lc_latencies_ms);
            agg_lc_lavd[idx].extend(single.lc_lavd_scores);
            agg_hog_lavd[idx].extend(single.hog_lavd_scores);
            agg_lc_rest[idx] += single.lc_restraints;
            agg_hog_rest[idx] += single.hog_restraints;
            agg_mops[idx].push(single.hog_mops_per_sec);
            agg_cpu[idx].extend(single.cpu_samples);
            runs_per[idx] += 1;
            thread::sleep(Duration::from_millis(600));
        }
    }

    let mut out = Vec::with_capacity(3);
    for (idx, strat) in base_order.iter().enumerate() {
        let mean_f64 = |v: &[f64]| {
            if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f64>() / v.len() as f64
            }
        };
        let avg_cpu = if agg_cpu[idx].is_empty() {
            0.0
        } else {
            agg_cpu[idx].iter().sum::<f32>() / agg_cpu[idx].len() as f32
        };
        out.push(MixedLcScenarioResult {
            strategy: strat.label().to_string(),
            runs: runs_per[idx],
            per_run_p99_ms: per_run_p99[idx].clone(),
            lc_rpcs_completed: agg_lat[idx].len(),
            lc_rpc_latency: compute_latency_stats(&mut agg_lat[idx]),
            lc_avg_lavd_score: mean_f64(&agg_lc_lavd[idx]),
            hog_avg_lavd_score: mean_f64(&agg_hog_lavd[idx]),
            lc_restraints: agg_lc_rest[idx],
            hog_restraints: agg_hog_rest[idx],
            hog_mops_per_sec: mean_f64(&agg_mops[idx]),
            avg_system_cpu_percent: avg_cpu,
        });
    }
    Ok(out)
}

struct SingleMixedRun {
    lc_latencies_ms: Vec<f64>,
    lc_lavd_scores: Vec<f64>,
    hog_lavd_scores: Vec<f64>,
    lc_restraints: usize,
    hog_restraints: usize,
    hog_mops_per_sec: f64,
    cpu_samples: Vec<f32>,
}

struct MixedGovMetrics {
    cpu_samples: Vec<f32>,
    lc_lavd_scores: Vec<f64>,
    hog_lavd_scores: Vec<f64>,
}

fn run_single_mixed_run(
    strategy: MixedStrategy,
    threads: usize,
    duration_secs: u64,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<SingleMixedRun, Box<dyn std::error::Error>> {
    const LC_WORKER_THREADS: usize = 6;
    let exe = std::env::current_exe()?;
    let stop = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(false));
    let lc_pid_slot = Arc::new(AtomicU32::new(0));
    let hog_pid_slot = Arc::new(AtomicU32::new(0));
    let lc_restraints = Arc::new(AtomicUsize::new(0));
    let hog_restraints = Arc::new(AtomicUsize::new(0));

    // B8 RAII teardown guard created BEFORE spawning any child process:
    // guarantees monitor thread joins WHILE both child HANDLEs stay open (preventing PID reuse),
    // and terminates/waits both children on normal exit or any early `?` error.
    struct MixedRunGuard {
        stop: Arc<AtomicBool>,
        gov: Option<thread::JoinHandle<Result<MixedGovMetrics, String>>>,
        lc_child: Option<std::process::Child>,
        hog_child: Option<std::process::Child>,
    }
    impl Drop for MixedRunGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(h) = self.gov.take() {
                let _ = h.join();
            }
            if let Some(mut c) = self.lc_child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            if let Some(mut c) = self.hog_child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    // Pre-warm governor thread BEFORE spawning workloads (matching a real 24/7 service and Suite 1).
    let gov_stop = Arc::clone(&stop);
    let gov_ready = Arc::clone(&ready);
    let gov_lc_pid = Arc::clone(&lc_pid_slot);
    let gov_hog_pid = Arc::clone(&hog_pid_slot);
    let gov_lc_rest = Arc::clone(&lc_restraints);
    let gov_hog_rest = Arc::clone(&hog_restraints);
    let gov_handle = thread::spawn(move || -> Result<MixedGovMetrics, String> {
        let _ = set_current_thread_above_normal();
        let mut out = MixedGovMetrics {
            cpu_samples: Vec::new(),
            lc_lavd_scores: Vec::new(),
            hog_lavd_scores: Vec::new(),
        };
        let mut collector = match SystemCollector::new(32) {
            Ok(c) => c,
            Err(err) => {
                gov_ready.store(true, Ordering::Release);
                return Err(format!("Suite 5 SystemCollector::new failed: {err}"));
            }
        };
        let topo = collector.cpu_topology().clone();
        let mut cfg = benchmark_governor_config();
        cfg.probalance.cpu_threshold_percent = 14.0;
        cfg.probalance.system_cpu_trigger_percent = 30.0;
        cfg.probalance.sustain_ticks = 1;
        cfg.probalance.enable_conformal_gating = false;
        // B08: Hold `enable_multi_resource_qos = true` CONSTANT across BOTH Naive and v0.3 so
        // `enable_lavd_protection` is the sole isolated policy variable between arms 2 and 3!
        cfg.probalance.enable_multi_resource_qos = true;
        cfg.probalance.enable_lavd_protection =
            matches!(strategy, MixedStrategy::TaskGovV03WinLavd);
        cfg.dry_run = matches!(strategy, MixedStrategy::Baseline);

        let mut runtime = GovernorRuntime::new(cfg, &topo, 128);
        let init_opts = SampleOptions::governor_with_restraints(false, false);
        if let Err(err) = collector.sample_with_options(init_opts) {
            gov_ready.store(true, Ordering::Release);
            return Err(format!("Suite 5 initial warmup sample failed: {err}"));
        }
        gov_ready.store(true, Ordering::Release);

        while !gov_stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(250));
            if gov_stop.load(Ordering::Acquire) {
                break;
            }
            let lc_pid = gov_lc_pid.load(Ordering::Acquire);
            let hog_pid = gov_hog_pid.load(Ordering::Acquire);
            if lc_pid == 0 || hog_pid == 0 {
                continue;
            }
            let tick_opts = SampleOptions::governor_with_restraints(false, false);
            if let Ok(mut snap) = collector.sample_with_options(tick_opts) {
                out.cpu_samples.push(snap.sample.total_cpu_percent);
                for p in &snap.processes {
                    if p.identity.pid == lc_pid && p.cpu_percent >= 2.0 {
                        out.lc_lavd_scores
                            .push(p.lavd.latency_criticality_score as f64);
                    } else if p.identity.pid == hog_pid && p.cpu_percent >= 2.0 {
                        out.hog_lavd_scores
                            .push(p.lavd.latency_criticality_score as f64);
                    }
                }
                // B8: Strictly isolate governance to our two benchmark children only!
                snap.processes
                    .retain(|p| p.identity.pid == lc_pid || p.identity.pid == hog_pid);
                let summary = runtime.process_tick(&snap, &topo);
                for d in &summary.decisions {
                    if d.outcome == DecisionOutcome::Applied
                        && matches!(d.action, GovernorAction::RestrainProcess { .. })
                    {
                        if d.pid == Some(lc_pid) {
                            gov_lc_rest.fetch_add(1, Ordering::Relaxed);
                        } else if d.pid == Some(hog_pid) {
                            gov_hog_rest.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
        }
        let _ = runtime.restore_all(unix_now_ms());
        Ok(out)
    });

    let mut guard = MixedRunGuard {
        stop: Arc::clone(&stop),
        gov: Some(gov_handle),
        lc_child: None,
        hog_child: None,
    };

    while !ready.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(10));
    }

    let mut lc_child = Command::new(&exe)
        .args([
            "__lc-worker",
            "--duration-secs",
            &duration_secs.to_string(),
            "--interval-ms",
            "2",
            "--work-iters",
            "4000000",
            "--threads",
            "6",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let lc_pid = lc_child.id();
    let lc_stdout = lc_child.stdout.take().ok_or("missing lc-worker stdout")?;
    guard.lc_child = Some(lc_child);
    lc_pid_slot.store(lc_pid, Ordering::Release);

    let mut lc_reader = BufReader::new(lc_stdout);
    let mut ready_line = String::new();
    let _ = lc_reader.read_line(&mut ready_line);

    let mut hog_child = Command::new(&exe)
        .args([
            "__stress-worker",
            "--threads",
            &threads.to_string(),
            "--duration-secs",
            &duration_secs.to_string(),
            "--l3-mib",
            "2",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let hog_pid = hog_child.id();
    let hog_stdout = hog_child
        .stdout
        .take()
        .ok_or("missing stress-worker stdout")?;
    guard.hog_child = Some(hog_child);
    hog_pid_slot.store(hog_pid, Ordering::Release);

    // Read both worker outputs concurrently so neither pipe buffer can block.
    let hog_read_thread = thread::spawn(move || -> Result<String, String> {
        let mut s = String::new();
        let mut r = hog_stdout;
        r.read_to_string(&mut s).map_err(|e| e.to_string())?;
        Ok(s)
    });

    let mut lc_latencies_ms = Vec::with_capacity(8192);
    let mut reported_high_res: Option<bool> = None;
    let mut reported_workers_ok: Option<String> = None;
    let mut line = String::new();
    while lc_reader.read_line(&mut line)? > 0 {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("HIGH_RES=") {
            reported_high_res = Some(v == "true");
        } else if let Some(v) = trimmed.strip_prefix("WORKERS_OK=") {
            reported_workers_ok = Some(v.to_string());
        } else if let Some(csv) = trimmed.strip_prefix("LC_SAMPLES=") {
            for tok in csv.split(',') {
                if let Ok(v) = tok.parse::<f64>() {
                    lc_latencies_ms.push(v);
                }
            }
        }
        line.clear();
    }

    let hog_str = hog_read_thread
        .join()
        .map_err(|_| "hog stdout reader panicked")??;

    stop.store(true, Ordering::Release);
    let gov_metrics = guard
        .gov
        .take()
        .ok_or("missing mixed governor thread handle")?
        .join()
        .map_err(|_| "mixed governor thread panicked")??;

    let lc_status = guard
        .lc_child
        .take()
        .ok_or("missing lc-worker child handle")?
        .wait()?;
    let hog_status = guard
        .hog_child
        .take()
        .ok_or("missing stress-worker child handle")?
        .wait()?;
    if !lc_status.success() {
        return Err(format!("lc-worker exited with status {lc_status}").into());
    }
    if !hog_status.success() {
        return Err(format!("stress-worker exited with status {hog_status}").into());
    }
    if reported_high_res != Some(true) {
        actual_high_res.store(false, Ordering::Release);
    }
    let expected_workers = format!("{LC_WORKER_THREADS}/{LC_WORKER_THREADS}");
    if reported_workers_ok.as_deref() != Some(expected_workers.as_str()) {
        return Err(format!(
            "lc-worker reported WORKERS_OK={reported_workers_ok:?}, expected {expected_workers}"
        )
        .into());
    }
    if lc_latencies_ms.is_empty() {
        return Err("lc-worker produced zero latency samples".into());
    }
    if gov_metrics.cpu_samples.is_empty() {
        return Err("Suite 5 governor collected zero telemetry ticks".into());
    }

    let total_ops: u64 = hog_str
        .lines()
        .find_map(|l| l.strip_prefix("OPS="))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .ok_or("stress-worker missing OPS")?;
    let elapsed_secs: f64 = hog_str
        .lines()
        .find_map(|l| l.strip_prefix("ELAPSED_SECS="))
        .and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(duration_secs.max(1) as f64)
        .max(0.001);
    let hog_mops_per_sec = (total_ops as f64 / 1_000_000.0) / elapsed_secs;

    Ok(SingleMixedRun {
        lc_latencies_ms,
        lc_lavd_scores: gov_metrics.lc_lavd_scores,
        hog_lavd_scores: gov_metrics.hog_lavd_scores,
        lc_restraints: lc_restraints.load(Ordering::Relaxed),
        hog_restraints: hog_restraints.load(Ordering::Relaxed),
        hog_mops_per_sec,
        cpu_samples: gov_metrics.cpu_samples,
    })
}
