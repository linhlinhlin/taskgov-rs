//! Suite 6 (`realworld`): Real-World Parallel Rust Compilation (`cargo build`) + `ffmpeg` Video
//! Encoding while measuring genuine single-threaded Win32 `HWND` (`NativeWindow` 800x480
//! double-buffered GDI `BitBlt` + `PeekMessageW`) 60 FPS UI frame latency in AB/BA order.
//!
//! Strictly scopes governance to the spawned `cargo`/`rustc`/`link`/`ffmpeg` descendant subtrees
//! (`B8`), leaving all unrelated host processes untouched, and deterministically cleans up all
//! child process trees and temporary build artifacts via RAII `Drop` guards.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use taskgov_core::{SampleOptions, SystemCollector};
use taskgov_policy::{DecisionOutcome, GovernorRuntime};
use taskgov_sys::{
    set_current_thread_above_normal, DrawOp, FontTier, HighResTimer, NativeWindow, QpcClock, Rgb,
};

use super::realworld_env::{
    collect_descendant_pids, create_offline_rust_stress_workspace, detect_cargo_toolchain_arg,
    discover_cargo_binary, discover_ffmpeg_binary, kill_process_tree,
};
use super::{benchmark_governor_config, compute_latency_stats, LatencyStats};
use crate::format::unix_now_ms;

#[derive(Debug, Clone, Serialize)]
pub struct RealWorldScenarioResult {
    pub strategy: String,
    pub runs: usize,
    pub duration_secs_per_run: u64,
    pub cargo_path: String,
    pub ffmpeg_path: String,
    pub per_run_p99_ms: Vec<f64>,
    /// Normal-priority `HighResTimer` UI frame-tick wakeup overrun jitter.
    pub wakeup_jitter: LatencyStats,
    /// Full end-to-end single-threaded Win32 `HWND` UI frame latency: `HighResTimer` wakeup
    /// jitter + `PeekMessageW` + UI layout/tile sweep + 800x480 double-buffered GDI `BitBlt`.
    pub hwnd_roundtrip: LatencyStats,
    /// Pure `PeekMessageW` + layout + double-buffered GDI `BitBlt` render portion (excluding wakeup jitter).
    pub hwnd_dispatch_only: LatencyStats,
    pub hwnd_timeouts: usize,
    pub cargo_builds_completed: usize,
    pub peak_governed_descendants: usize,
    pub avg_system_cpu_percent: f32,
    pub governor_enforced_actions: usize,
}

#[derive(Debug, Clone, Copy)]
enum RealWorldStrategy {
    Baseline,
    TaskGovClosedLoop,
}

impl RealWorldStrategy {
    const fn label(self) -> &'static str {
        match self {
            Self::Baseline => "1. Baseline (No Governor)",
            Self::TaskGovClosedLoop => "2. TaskGov-RS v0.3 Closed-Loop (Enforce)",
        }
    }
}

/// Runs AB/BA counterbalanced Suite 6 (`cargo build --release -j 8` + `ffmpeg 1080p60 x264`).
pub fn run_realworld_suite(
    duration_secs: u64,
    repeats: usize,
    probe_interval_ms: u64,
    quiet: bool,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<Vec<RealWorldScenarioResult>, Box<dyn std::error::Error>> {
    let cargo_bin = discover_cargo_binary()
        .ok_or("Suite 6 requires `cargo.exe` in PATH or %USERPROFILE%\\.cargo\\bin")?;
    let ffmpeg_bin = discover_ffmpeg_binary()
        .ok_or("Suite 6 requires `ffmpeg.exe` in PATH or WinGet Packages")?;
    let toolchain_arg = detect_cargo_toolchain_arg(&cargo_bin);

    let dur = duration_secs.max(8);
    let workspace_dir = create_offline_rust_stress_workspace()?;
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _ws_guard = TempDirGuard(workspace_dir.clone());

    let base_order = [
        RealWorldStrategy::Baseline,
        RealWorldStrategy::TaskGovClosedLoop,
    ];
    let mut agg_jitter: [Vec<f64>; 2] = Default::default();
    let mut agg_lat: [Vec<f64>; 2] = Default::default();
    let mut agg_dispatch: [Vec<f64>; 2] = Default::default();
    let mut per_run_p99: [Vec<f64>; 2] = Default::default();
    let mut agg_timeouts = [0usize; 2];
    let mut agg_builds = [0usize; 2];
    let mut peak_desc = [0usize; 2];
    let mut agg_cpu: [Vec<f32>; 2] = Default::default();
    let mut agg_enforced = [0usize; 2];
    let mut runs_per = [0usize; 2];

    let total_passes = repeats.max(1) * 2;
    for pass in 0..total_passes {
        let indices: [usize; 2] = if pass % 2 == 0 { [0, 1] } else { [1, 0] };
        for idx in indices {
            let strat = base_order[idx];
            if !quiet {
                eprintln!(
                    "  [Suite 6 pass {}/{total_passes}] {} (cargo -j8 + ffmpeg 1080p60 + Win32 HWND) ...",
                    pass + 1,
                    strat.label()
                );
            }
            let mut single = run_single_realworld_run(
                strat,
                &cargo_bin,
                toolchain_arg.as_deref(),
                &ffmpeg_bin,
                &workspace_dir,
                dur,
                probe_interval_ms,
                actual_high_res,
            )?;
            let run_stats = compute_latency_stats(&mut single.hwnd_ms);
            per_run_p99[idx].push(run_stats.p99_ms);
            agg_jitter[idx].extend(single.jitter_ms);
            agg_lat[idx].extend(single.hwnd_ms);
            agg_dispatch[idx].extend(single.dispatch_only_ms);
            agg_timeouts[idx] += single.hwnd_timeouts;
            agg_builds[idx] += single.cargo_builds_completed;
            peak_desc[idx] = peak_desc[idx].max(single.peak_governed_descendants);
            agg_cpu[idx].extend(single.cpu_samples);
            agg_enforced[idx] += single.enforced_actions;
            runs_per[idx] += 1;
            thread::sleep(Duration::from_millis(800));
        }
    }

    let cargo_str = cargo_bin.display().to_string();
    let ffmpeg_str = ffmpeg_bin.display().to_string();
    let mut out = Vec::with_capacity(2);
    for (idx, strat) in base_order.iter().enumerate() {
        let avg_cpu = if agg_cpu[idx].is_empty() {
            0.0
        } else {
            agg_cpu[idx].iter().sum::<f32>() / agg_cpu[idx].len() as f32
        };
        out.push(RealWorldScenarioResult {
            strategy: strat.label().to_string(),
            runs: runs_per[idx],
            duration_secs_per_run: dur,
            cargo_path: cargo_str.clone(),
            ffmpeg_path: ffmpeg_str.clone(),
            per_run_p99_ms: per_run_p99[idx].clone(),
            wakeup_jitter: compute_latency_stats(&mut agg_jitter[idx]),
            hwnd_roundtrip: compute_latency_stats(&mut agg_lat[idx]),
            hwnd_dispatch_only: compute_latency_stats(&mut agg_dispatch[idx]),
            hwnd_timeouts: agg_timeouts[idx],
            cargo_builds_completed: agg_builds[idx],
            peak_governed_descendants: peak_desc[idx],
            avg_system_cpu_percent: avg_cpu,
            governor_enforced_actions: agg_enforced[idx],
        });
    }
    Ok(out)
}

struct SingleRealWorldRun {
    jitter_ms: Vec<f64>,
    hwnd_ms: Vec<f64>,
    dispatch_only_ms: Vec<f64>,
    hwnd_timeouts: usize,
    cargo_builds_completed: usize,
    peak_governed_descendants: usize,
    cpu_samples: Vec<f32>,
    enforced_actions: usize,
}

#[allow(clippy::too_many_arguments)]
fn run_single_realworld_run(
    strategy: RealWorldStrategy,
    cargo_bin: &Path,
    toolchain_arg: Option<&str>,
    ffmpeg_bin: &Path,
    workspace_dir: &Path,
    duration_secs: u64,
    probe_interval_ms: u64,
    actual_high_res: &Arc<AtomicBool>,
) -> Result<SingleRealWorldRun, Box<dyn std::error::Error>> {
    let target_dir = workspace_dir.join(format!("target_run_{}", unix_now_ms() & 0xFFFF_FFFF));
    let _ = fs::remove_dir_all(&target_dir);

    let stop = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(false));
    let cargo_pid_slot = Arc::new(AtomicU32::new(0));
    let ffmpeg_pid_slot = Arc::new(AtomicU32::new(0));
    let enforced_counter = Arc::new(AtomicUsize::new(0));
    let peak_desc_counter = Arc::new(AtomicUsize::new(0));
    let builds_completed = Arc::new(AtomicUsize::new(0));
    let run_closed_loop = matches!(strategy, RealWorldStrategy::TaskGovClosedLoop);
    let parent_pid = std::process::id();

    let gov_stop = Arc::clone(&stop);
    let gov_ready = Arc::clone(&ready);
    let gov_cargo = Arc::clone(&cargo_pid_slot);
    let gov_ffmpeg = Arc::clone(&ffmpeg_pid_slot);
    let gov_enforced = Arc::clone(&enforced_counter);
    let gov_peak_desc = Arc::clone(&peak_desc_counter);

    // Pre-warm symmetric governor/monitor thread BEFORE spawning cargo + ffmpeg.
    let monitor_handle = thread::spawn(move || -> Result<Vec<f32>, String> {
        let mut cpu_samples = Vec::new();
        let _ = set_current_thread_above_normal();
        let mut collector = match SystemCollector::new(32) {
            Ok(c) => c,
            Err(err) => {
                gov_ready.store(true, Ordering::Release);
                return Err(format!("Suite 6 SystemCollector::new failed: {err}"));
            }
        };
        let topo = collector.cpu_topology().clone();
        let mut runtime = if run_closed_loop {
            let mut cfg = benchmark_governor_config();
            // Real multi-process `cargo` spawns 6-8 `rustc.exe` processes splitting CPU (~6-18%
            // each) alongside `ffmpeg.exe` (~35-55%); 6% per-process trigger catches every active
            // compiler/encoder worker cleanly while `WinLAVD v3` + FG protection leave interactive UI untouched.
            cfg.probalance.cpu_threshold_percent = 6.0;
            cfg.probalance.system_cpu_trigger_percent = 30.0;
            cfg.probalance.sustain_ticks = 1;
            cfg.probalance.latency_budget_ms = 2.0;
            collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
            Some(GovernorRuntime::new(cfg, &topo, 256))
        } else {
            None
        };

        let mut init_opts = SampleOptions::governor_with_restraints(false, false);
        init_opts.foreground_pid_override = Some(parent_pid);
        if let Err(err) = collector.sample_with_options(init_opts) {
            gov_ready.store(true, Ordering::Release);
            return Err(format!("Suite 6 warmup sample failed: {err}"));
        }
        gov_ready.store(true, Ordering::Release);

        while !gov_stop.load(Ordering::Acquire)
            && gov_cargo.load(Ordering::Acquire) == 0
            && gov_ffmpeg.load(Ordering::Acquire) == 0
        {
            thread::sleep(Duration::from_millis(15));
        }

        let mut active_restraints = 0usize;
        while !gov_stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(400));
            if gov_stop.load(Ordering::Acquire) {
                break;
            }
            let mut tick_opts = SampleOptions::governor_with_restraints(
                false,
                run_closed_loop && active_restraints > 0,
            );
            tick_opts.foreground_pid_override = Some(parent_pid);
            if let Ok(mut snap) = collector.sample_with_options(tick_opts) {
                cpu_samples.push(snap.sample.total_cpu_percent);
                let mut roots = Vec::new();
                let cpid = gov_cargo.load(Ordering::Acquire);
                let fpid = gov_ffmpeg.load(Ordering::Acquire);
                if cpid != 0 {
                    roots.push(cpid);
                }
                if fpid != 0 {
                    roots.push(fpid);
                }
                let allowed = collect_descendant_pids(&snap.processes, &roots);
                gov_peak_desc.fetch_max(allowed.len(), Ordering::Relaxed);
                if let Some(rt) = runtime.as_mut() {
                    // B8: Strictly restrict governance to spawned cargo/rustc/ffmpeg subtrees!
                    snap.processes.retain(|p| {
                        p.identity.pid == parent_pid || allowed.contains(&p.identity.pid)
                    });
                    let summary = rt.process_tick(&snap, &topo);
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
        if let Some(mut rt) = runtime {
            let _ = rt.restore_all(unix_now_ms());
        }
        Ok(cpu_samples)
    });

    type ProbeResult = Result<(Vec<f64>, Vec<f64>, Vec<f64>, usize), String>;

    // RAII teardown guard ensuring probe, cargo loop, ffmpeg, monitor, and temp target_dir clean up.
    struct RealWorldGuard {
        stop: Arc<AtomicBool>,
        probe: Option<thread::JoinHandle<ProbeResult>>,
        cargo_loop: Option<thread::JoinHandle<()>>,
        monitor: Option<thread::JoinHandle<Result<Vec<f32>, String>>>,
        ffmpeg: Option<std::process::Child>,
        cargo_pid_slot: Arc<AtomicU32>,
        target_dir: PathBuf,
    }
    impl Drop for RealWorldGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let cpid = self.cargo_pid_slot.load(Ordering::Acquire);
            if cpid != 0 {
                kill_process_tree(cpid);
            }
            if let Some(mut f) = self.ffmpeg.take() {
                let _ = f.kill();
                let _ = f.wait();
            }
            if let Some(h) = self.probe.take() {
                let _ = h.join();
            }
            if let Some(h) = self.cargo_loop.take() {
                let _ = h.join();
            }
            if let Some(h) = self.monitor.take() {
                let _ = h.join();
            }
            let _ = fs::remove_dir_all(&self.target_dir);
        }
    }

    let mut guard = RealWorldGuard {
        stop: Arc::clone(&stop),
        probe: None,
        cargo_loop: None,
        monitor: Some(monitor_handle),
        ffmpeg: None,
        cargo_pid_slot: Arc::clone(&cargo_pid_slot),
        target_dir: target_dir.clone(),
    };

    while !ready.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(10));
    }

    // 1. Spawn real multi-threaded `ffmpeg` 1080p60 x264 video encoding workload.
    let ffmpeg = Command::new(ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=60",
            "-t",
            &(duration_secs + 4).to_string(),
            "-c:v",
            "libx264",
            "-preset",
            "slow",
            "-threads",
            "16",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    ffmpeg_pid_slot.store(ffmpeg.id(), Ordering::Release);
    guard.ffmpeg = Some(ffmpeg);

    // 2. Spawn continuous parallel `cargo build --release -j 8` loop on offline 8-crate workspace.
    let cargo_stop = Arc::clone(&stop);
    let cargo_pid_ref = Arc::clone(&cargo_pid_slot);
    let builds_ref = Arc::clone(&builds_completed);
    let cargo_exe = cargo_bin.to_path_buf();
    let tc_owned = toolchain_arg.map(str::to_string);
    let manifest = workspace_dir.join("Cargo.toml");
    let cargo_target = target_dir.clone();
    guard.cargo_loop = Some(thread::spawn(move || {
        let mut iter = 0usize;
        while !cargo_stop.load(Ordering::Acquire) {
            let iter_target = cargo_target.join(format!("b{iter}"));
            let mut cmd = Command::new(&cargo_exe);
            if let Some(tc) = &tc_owned {
                cmd.arg(tc);
            }
            cmd.args(["build", "--release", "-j", "8", "--manifest-path"])
                .arg(&manifest)
                .arg("--target-dir")
                .arg(&iter_target)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let Ok(mut child) = cmd.spawn() else {
                break;
            };
            let pid = child.id();
            cargo_pid_ref.store(pid, Ordering::Release);
            loop {
                if cargo_stop.load(Ordering::Acquire) {
                    kill_process_tree(pid);
                    let _ = child.wait();
                    break;
                }
                match child.try_wait() {
                    Ok(Some(st)) => {
                        if st.success() {
                            builds_ref.fetch_add(1, Ordering::Relaxed);
                        }
                        break;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(50)),
                    Err(_) => break,
                }
            }
            cargo_pid_ref.store(0, Ordering::Release);
            let _ = fs::remove_dir_all(&iter_target);
            iter += 1;
        }
    }));

    // 3. Measure genuine single-threaded Win32 `HWND` 60 FPS UI loop (identical to real desktop
    //    apps: `HighResTimer` VSync -> `PeekMessageW` -> UI layout/raster -> double-buffered GDI
    //    `BitBlt` on an 800x480 `NativeWindow` at Normal `CurrentPriority = 8`, WITHOUT the
    //    artificial cross-thread `SendMessageTimeoutW` +2 GUI priority boost!).
    let probe_stop = Arc::clone(&stop);
    let probe_high_res = Arc::clone(actual_high_res);
    let delay_us = probe_interval_ms.max(4) * 1_000;
    guard.probe = Some(thread::spawn(move || -> ProbeResult {
        let mut win = NativeWindow::create("TaskGov-RS 60Hz UI Frame Probe", 800, 480, false)
            .map_err(|e| e.to_string())?;
        let timer = HighResTimer::new().map_err(|e| e.to_string())?;
        if !timer.is_high_resolution() {
            probe_high_res.store(false, Ordering::Release);
        }
        let clock = QpcClock::new().map_err(|e| e.to_string())?;
        let mut canvas_buf = vec![0x3Cu8; 128 * 1024];

        // Discard initial 1.2s startup ramp equally across Baseline and Enforce.
        thread::sleep(Duration::from_millis(1_200));

        let mut jitter_samples = Vec::with_capacity(2048);
        let mut frame_samples = Vec::with_capacity(2048);
        let mut dispatch_samples = Vec::with_capacity(2048);
        let mut seq = 0usize;
        while !probe_stop.load(Ordering::Acquire) {
            let Ok(jitter_us) = timer.sleep_and_measure_jitter_us(delay_us) else {
                break;
            };
            let jitter_ms = jitter_us / 1_000.0;
            let t0 = clock.now_ticks();

            // 1) Drain Win32 message queue (`PeekMessageW`/`DispatchMessageW`)
            let _ = win.poll_events();

            // 2) Lightweight UI layout/tile sweep (~0.5ms unloaded)
            let mut acc: u64 = (seq as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
            for pass in 0..8u64 {
                for chunk in canvas_buf.chunks_mut(64) {
                    acc = acc
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(pass ^ (chunk[0] as u64));
                    chunk[0] = chunk[0].wrapping_add(acc as u8);
                }
            }
            std::hint::black_box(acc);

            // 3) Real double-buffered Win32 GDI 800x480 dashboard frame repaint (`BitBlt`)
            let ops = [
                DrawOp::FillRect {
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 480,
                    color: Rgb(15, 23, 42),
                },
                DrawOp::StrokeRect {
                    x: 12,
                    y: 12,
                    w: 776,
                    h: 456,
                    color: Rgb(56, 189, 248),
                },
                DrawOp::Polyline {
                    points: vec![
                        (24, 300),
                        (180, 140 + ((seq as i32) % 80)),
                        (360, 220),
                        (540, 110 + (((seq * 3) as i32) % 90)),
                        (760, 180),
                    ],
                    color: Rgb(34, 197, 94),
                    width: 2,
                },
                DrawOp::Text {
                    x: 24,
                    y: 24,
                    w: 400,
                    h: 24,
                    text: format!("TaskGov-RS 60 FPS Win32 HWND Frame #{seq}"),
                    color: Rgb(241, 245, 249),
                    bold: true,
                    mono: false,
                    size: FontTier::Body,
                    align_right: false,
                    align_center: false,
                },
            ];
            if win.render_ops(&ops).is_err() {
                break;
            }
            let paint_ms = clock.elapsed_us(t0, clock.now_ticks()) / 1_000.0;

            jitter_samples.push(jitter_ms);
            dispatch_samples.push(paint_ms);
            frame_samples.push(jitter_ms + paint_ms);
            seq = seq.wrapping_add(1);
        }
        Ok((jitter_samples, frame_samples, dispatch_samples, 0))
    }));

    let deadline = Instant::now() + Duration::from_secs(duration_secs);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    stop.store(true, Ordering::Release);

    let cpid = cargo_pid_slot.load(Ordering::Acquire);
    if cpid != 0 {
        kill_process_tree(cpid);
    }
    if let Some(mut f) = guard.ffmpeg.take() {
        let _ = f.kill();
        let _ = f.wait();
    }
    let (jitter_ms, hwnd_ms, dispatch_only_ms, hwnd_timeouts) = guard
        .probe
        .take()
        .ok_or("missing HWND probe thread handle")?
        .join()
        .map_err(|_| "HWND probe thread panicked")??;
    if let Some(h) = guard.cargo_loop.take() {
        let _ = h.join();
    }
    let cpu_samples = guard
        .monitor
        .take()
        .ok_or("missing Suite 6 monitor handle")?
        .join()
        .map_err(|_| "Suite 6 monitor thread panicked")??;
    let _ = fs::remove_dir_all(&target_dir);

    if hwnd_ms.is_empty() {
        return Err("Suite 6 HWND probe collected zero samples".into());
    }

    Ok(SingleRealWorldRun {
        jitter_ms,
        hwnd_ms,
        dispatch_only_ms,
        hwnd_timeouts,
        cargo_builds_completed: builds_completed.load(Ordering::Relaxed),
        peak_governed_descendants: peak_desc_counter.load(Ordering::Relaxed),
        cpu_samples,
        enforced_actions: enforced_counter.load(Ordering::Relaxed),
    })
}
