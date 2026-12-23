//! Hidden child worker processes spawned by `wtm bench` for real multi-process OS experiments:
//! - `__stress-worker`: N-thread CPU + L3 streaming saturation workload
//! - `__pi-helper`: Multi-threaded Win32 `NamedMutex` holder for real WCT priority-inversion tests
//! - `__mem-worker`: Warm 280 MiB working-set process for Refault-Aware SmartTrim evaluation

use std::hint::black_box;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use taskgov_sys::{HighResTimer, NamedMutex, QpcClock};

/// Saturates `threads` worker threads with mixed ALU + L3 cache-line streaming for `duration_secs`.
pub fn run_stress_worker(threads: usize, duration_secs: u64, l3_mib: usize) {
    let stop = Arc::new(AtomicBool::new(false));
    let total_ops = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::with_capacity(threads);

    let buf_bytes = l3_mib.min(8) * 1024 * 1024;

    let started = Instant::now();
    for tid in 0..threads {
        let stop_flag = Arc::clone(&stop);
        let counter = Arc::clone(&total_ops);
        handles.push(thread::spawn(move || {
            let mut x: u64 = 0x9E37_79B9_7F4A_7C15u64
                ^ (tid as u64)
                    .wrapping_add(1)
                    .wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let mut buf = if buf_bytes > 0 {
                vec![(tid as u8).wrapping_add(1); buf_bytes]
            } else {
                Vec::new()
            };
            let mask = if buf.len().is_power_of_two() && !buf.is_empty() {
                buf.len() - 1
            } else {
                0
            };
            let mut idx: usize = tid.wrapping_mul(4096) & mask;
            let mut local_ops: u64 = 0;

            while !stop_flag.load(Ordering::Relaxed) {
                for _ in 0..4096 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
                }
                if mask > 0 {
                    // Touch 16 cache lines across the buffer to exert realistic L3 pressure.
                    for _ in 0..16 {
                        idx = idx.wrapping_add(4096) & mask;
                        buf[idx] = buf[idx].wrapping_add(x as u8);
                        x ^= buf[idx] as u64;
                    }
                }
                black_box(x);
                local_ops += 4096;
            }
            if !buf.is_empty() {
                black_box(buf[0]);
            }
            counter.fetch_add(local_ops, Ordering::Relaxed);
        }));
    }

    thread::sleep(Duration::from_secs(duration_secs));
    stop.store(true, Ordering::Relaxed);

    for h in handles {
        if let Err(err) = h.join() {
            eprintln!("stress worker thread panicked: {err:?}");
            std::process::exit(2);
        }
    }

    let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
    println!("OPS={}", total_ops.load(Ordering::Relaxed));
    println!("ELAPSED_SECS={elapsed_secs:.6}");
}

/// Real Win32 NamedMutex holder simulating a multi-threaded background service/LSP/DB helper
/// that consumes CPU (> 20% across 2 threads) while holding a shared mutex needed by foreground.
pub fn run_pi_helper(mutex_name: &str, duration_secs: u64, work_iters: u64) {
    let mutex = match NamedMutex::create(mutex_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("pi-helper failed to create mutex `{mutex_name}`: {e}");
            return;
        }
    };
    let timer = HighResTimer::new().ok();
    let stop = Arc::new(AtomicBool::new(false));
    let aux_stop = Arc::clone(&stop);

    // Second compute thread inside the helper process models background indexing/worker pool
    // activity so naive CPU-only ProBalance classifies this process as a background CPU hog.
    let aux_handle = thread::spawn(move || {
        let mut x = 0xD1B5_4A32_D192_ED03u64;
        while !aux_stop.load(Ordering::Relaxed) {
            for _ in 0..8192 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
            }
            black_box(x);
        }
    });

    println!("READY");
    let _ = io::stdout().flush();

    let deadline = Instant::now() + Duration::from_secs(duration_secs);
    let mut cycles: u64 = 0;
    let mut acc = 0x1234_5678_9ABC_DEF0u64;

    while Instant::now() < deadline {
        if let Ok(true) = mutex.lock_timeout_ms(500) {
            // CPU-bound critical section: fast (~3-5 ms) at Normal priority, severely starved
            // if naive ProBalance demotes this mutex holder to BelowNormal + EcoQoS under load.
            for _ in 0..work_iters {
                acc ^= acc << 13;
                acc ^= acc >> 7;
                acc ^= acc << 17;
                acc = acc.wrapping_mul(0x2545_F491_4F6C_DD1D);
            }
            black_box(acc);
            let _ = mutex.unlock();
            cycles += 1;
        }
        // Brief 1ms handoff gap so the foreground client can acquire the mutex cleanly.
        if let Some(t) = timer.as_ref() {
            let _ = t.sleep_and_measure_jitter_us(1_000);
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }

    stop.store(true, Ordering::Relaxed);
    let _ = aux_handle.join();
    println!("CYCLES={cycles}");
}

/// Warm working-set memory worker: commits `alloc_mib` MiB, touches every 4 KiB page once,
/// signals `READY`, then gently sweeps pages every `touch_interval_ms` at < 1.5% CPU.
pub fn run_mem_worker(alloc_mib: usize, duration_secs: u64, touch_interval_ms: u64) {
    let bytes = alloc_mib.clamp(32, 1024) * 1024 * 1024;
    let mut buf = vec![0u8; bytes];

    // Touch every 4 KiB page to commit & fault the full working set into physical RAM.
    let mut checksum: u64 = 0;
    for (idx, chunk) in buf.chunks_mut(4096).enumerate() {
        chunk[0] = (idx & 0xFF) as u8;
        checksum = checksum.wrapping_add(chunk[0] as u64);
    }
    black_box(checksum);

    println!("READY");
    let _ = io::stdout().flush();

    let deadline = Instant::now() + Duration::from_secs(duration_secs);
    let mut sweeps: u64 = 0;
    let cadence = Duration::from_millis(touch_interval_ms.max(50));

    while Instant::now() < deadline {
        thread::sleep(cadence);
        for chunk in buf.chunks_mut(4096) {
            chunk[0] = chunk[0].wrapping_add(1);
            checksum = checksum.wrapping_add(chunk[0] as u64);
        }
        black_box(checksum);
        sweeps += 1;
    }

    println!("SWEEPS={sweeps}");
}

/// Latency-critical background RPC/DSP service simulator (`__lc-worker`):
/// spawns `threads` event-driven workers that wake on `HighResTimer` every `interval_ms`,
/// perform a short sub-millisecond deterministic burst (`work_iters`), and yield back to wait.
///
/// Naturally consumes ~18-26% total CPU (crossing naive CPU-only ProBalance thresholds) while
/// maintaining short slices (`<= 1.5 ms`) and high switch cadence (`> 1,500 Hz`), allowing
/// `WinLAVD` to distinguish it from batch compute hogs with identical executable names (`wtm.exe`).
pub fn run_lc_worker(duration_secs: u64, interval_ms: u64, work_iters: u64, threads: usize) {
    let worker_count = threads.clamp(1, 12);
    let delay_us = interval_ms.max(1) * 1_000;
    let stop = Arc::new(AtomicBool::new(false));
    let all_high_res = Arc::new(AtomicBool::new(true));
    let workers_ok = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::with_capacity(worker_count);

    println!("READY");
    let _ = io::stdout().flush();

    for tid in 0..worker_count {
        let stop_flag = Arc::clone(&stop);
        let hr_flag = Arc::clone(&all_high_res);
        let ok_counter = Arc::clone(&workers_ok);
        handles.push(thread::spawn(move || -> Result<Vec<f64>, String> {
            let timer = HighResTimer::new().map_err(|e| format!("HighResTimer init: {e}"))?;
            if !timer.is_high_resolution() {
                hr_flag.store(false, Ordering::Release);
            }
            let clock = QpcClock::new().map_err(|e| format!("QpcClock init: {e}"))?;
            let mut latencies_ms = Vec::with_capacity(2048);
            let mut scratch = vec![0x3Cu8; 32 * 1024];
            let mut acc: u64 = 0xA5A5_5A5A_1234_5678u64 ^ ((tid as u64 + 1) * 0x9E37_79B9);
            let warmup_deadline = Instant::now() + Duration::from_millis(1_000);

            while !stop_flag.load(Ordering::Relaxed) {
                let jit_us = timer
                    .sleep_and_measure_jitter_us(delay_us)
                    .map_err(|e| format!("HighResTimer wait: {e}"))?;
                let work_start = clock.now_ticks();
                for i in 0..work_iters {
                    acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i);
                }
                for chunk in scratch.chunks_mut(4096) {
                    chunk[0] = chunk[0].wrapping_add(acc as u8);
                    acc ^= chunk[0] as u64;
                }
                black_box(acc);
                let work_us = clock.elapsed_us(work_start, clock.now_ticks());
                if Instant::now() >= warmup_deadline {
                    latencies_ms.push((jit_us + work_us) / 1_000.0);
                }
            }
            ok_counter.fetch_add(1, Ordering::Release);
            Ok(latencies_ms)
        }));
    }

    thread::sleep(Duration::from_secs(duration_secs));
    stop.store(true, Ordering::Relaxed);

    let mut all_samples = Vec::with_capacity(worker_count * 2048);
    for (tid, h) in handles.into_iter().enumerate() {
        match h.join() {
            Ok(Ok(mut v)) => all_samples.append(&mut v),
            Ok(Err(err)) => {
                eprintln!("lc-worker thread {tid} failed: {err}");
                std::process::exit(2);
            }
            Err(err) => {
                eprintln!("lc-worker thread {tid} panicked: {err:?}");
                std::process::exit(2);
            }
        }
    }

    println!("HIGH_RES={}", all_high_res.load(Ordering::Acquire));
    println!(
        "WORKERS_OK={}/{}",
        workers_ok.load(Ordering::Acquire),
        worker_count
    );
    println!("LC_COUNT={}", all_samples.len());
    // Emit raw millisecond samples in compact CSV chunks so the harness computes exact
    // pooled percentiles across counterbalanced AB/BA runs.
    let mut out = io::BufWriter::new(io::stdout().lock());
    for chunk in all_samples.chunks(256) {
        let _ = write!(out, "LC_SAMPLES=");
        for (i, ms) in chunk.iter().enumerate() {
            if i > 0 {
                let _ = write!(out, ",");
            }
            let _ = write!(out, "{ms:.3}");
        }
        let _ = writeln!(out);
    }
    let _ = out.flush();
}
