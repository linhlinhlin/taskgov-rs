//! Hidden child worker processes spawned by `wtm bench` for real multi-process OS experiments:
//! - `__stress-worker`: N-thread CPU + L3 streaming saturation workload
//! - `__pi-helper`: Multi-threaded Win32 `NamedMutex` holder for real WCT priority-inversion tests
//! - `__mem-worker`: Warm 280 MiB working-set process for Refault-Aware SmartTrim evaluation

use std::hint::black_box;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use taskgov_sys::{HighResTimer, NamedMutex};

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
