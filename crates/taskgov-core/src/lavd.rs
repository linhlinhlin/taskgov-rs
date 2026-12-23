//! Zero-syscall Windows Latency-Criticality classifier (`WinLAVD`).
//!
//! Inspired by Changwoo Min's `scx_lavd` (Latency-criticality Aware Virtual Deadline,
//! Linux `sched_ext` 2024–2026), adapted to unmodified Windows 11 userspace with ZERO
//! kernel drivers, ZERO ETW admin privileges, and ZERO extra syscalls by aggregating
//! `SYSTEM_THREAD_INFORMATION.ContextSwitches` and `WaitReason` directly from the
//! existing `NtQuerySystemInformation(SystemProcessInformation)` buffer.
//!
//! Core separation physics:
//! - Interactive / audio DSP / RPC / LSP / DB background services wake frequently on
//!   synchronization or timer events, execute short sub-millisecond CPU bursts
//!   (`avg_slice_us <= 1,500 us`), and voluntarily yield back to `Waiting`.
//! - Compute-bound batch hogs (`rustc`, `ffmpeg`, `7z`, saturation workers) exhaust long
//!   Windows scheduler quanta (`avg_slice_us >= 3,000–25,000 us`) with low sync-wait ratio.

use serde::{Deserialize, Serialize};

/// Behavioral latency-sensitivity class inferred purely from kernel scheduling telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LatencyClass {
    /// Low CPU utilization (< 2%): neither latency-critical load nor batch hog.
    #[default]
    Idle,
    /// High wake/switch cadence with short active slices (e.g., audio DSP, RPC/LSP server).
    LatencyCritical,
    /// Intermediate behavior between interactive and sustained compute.
    Mixed,
    /// Long continuous CPU slices characteristic of batch compilation/encoding/rendering.
    BatchHog,
}

/// Per-process `WinLAVD` telemetry attached to each [`crate::ProcessSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LavdTelemetry {
    /// Observed context switches per second across all threads of this process.
    pub context_switch_rate_hz: f64,
    /// Mean active CPU execution time per context switch in microseconds (`delta_cpu_us / delta_cs`).
    pub avg_slice_us: f64,
    /// Fraction of threads currently in kernel `Waiting` state (`thread_state == 5`).
    #[serde(default)]
    pub waiting_ratio: f32,
    /// Fraction of threads currently waiting on synchronization/timer/IPC primitives (`0.0..=1.0`).
    pub sync_wait_ratio: f32,
    /// Normalized latency-criticality score in `[0.0, 100.0]` (higher = more latency-sensitive).
    pub latency_criticality_score: f32,
    /// Derived behavioral class (`Idle`, `LatencyCritical`, `Mixed`, or `BatchHog`).
    pub class: LatencyClass,
}

/// Classifies a process's latency criticality from a single tick's kernel counter deltas.
///
/// Pure, deterministic, zero-allocation function (`O(1)`).
///
/// **Windows 11 Involuntary-Preemption Disambiguation:** Unlike Linux in-kernel `scx_lavd`
/// which directly distinguishes voluntary sleep (`ops.quiescent`) from involuntary preemption,
/// Windows `SYSTEM_THREAD_INFORMATION.ContextSwitches` sums BOTH. Under heavy multi-thread
/// oversubscription with sub-millisecond timer ticks, a pure CPU-bound batch hog experiences
/// thousands of *involuntary* preemptions/sec while keeping nearly all threads `Running`/`Ready`
/// (`waiting_ratio <= 0.15`, `sync_wait_ratio ~ 0`). Weighting switch cadence by the voluntary
/// wait signal `0.70 * sync_wait_ratio + 0.30 * waiting_ratio` cleanly separates true
/// event-driven latency-critical services from preemption-thrashing batch compute hogs.
pub fn classify_process_lavd(
    cpu_percent: f32,
    delta_cpu_100ns: u64,
    delta_context_switches: u64,
    elapsed_secs: f64,
    thread_count: u32,
    waiting_threads: u32,
    sync_wait_threads: u32,
) -> LavdTelemetry {
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.001 || !cpu_percent.is_finite() {
        return LavdTelemetry::default();
    }

    let waiting_ratio = if thread_count > 0 {
        (waiting_threads as f32 / thread_count as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let sync_wait_ratio = if thread_count > 0 {
        (sync_wait_threads as f32 / thread_count as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cs_rate = (delta_context_switches as f64 / elapsed_secs).max(0.0);
    let delta_cpu_us = delta_cpu_100ns as f64 / 10.0;
    let avg_slice_us = if delta_context_switches > 0 {
        delta_cpu_us / delta_context_switches as f64
    } else if delta_cpu_us > 0.0 {
        // Active CPU time with zero switches -> continuous unbroken execution slice!
        delta_cpu_us
    } else {
        0.0
    };

    if cpu_percent < 2.0 {
        return LavdTelemetry {
            context_switch_rate_hz: cs_rate,
            avg_slice_us,
            waiting_ratio,
            sync_wait_ratio,
            latency_criticality_score: 0.0,
            class: LatencyClass::Idle,
        };
    }

    // Voluntary-wait-gated `WinLAVD` formula:
    // - Pure batch compute hogs have `wait_signal ~ 0.00..0.08` even when involuntarily preempted
    //   at >5,000 Hz -> below the 0.12 voluntary floor -> `voluntary_factor = 0.0` (`BatchHog`).
    // - Busy event-driven LC services (20-35% CPU audio DSP, RPC/LSP, timers, IPC) keep
    //   `wait_signal ~ 0.35..0.85` with short bursts (`<= 1.8 ms`) -> `voluntary_factor ~ 0.85..1.0`
    //   -> score 55..100 (`LatencyCritical`).
    let wait_signal = (0.70 * sync_wait_ratio as f64 + 0.30 * waiting_ratio as f64).clamp(0.0, 1.0);
    let voluntary_factor = ((wait_signal - 0.12) / 0.28).clamp(0.0, 1.0);
    let comm_factor = (1.0 + cs_rate.min(100_000.0)).log2();
    let slice_factor = 1.0 / (1.0 + (avg_slice_us / 1_000.0));
    let score = (comm_factor * slice_factor * voluntary_factor * 13.0).clamp(0.0, 100.0) as f32;

    let class =
        if score >= 45.0 && avg_slice_us <= 1_800.0 && cs_rate >= 40.0 && wait_signal >= 0.25 {
            LatencyClass::LatencyCritical
        } else if avg_slice_us >= 3_000.0 || wait_signal < 0.15 || score < 20.0 {
            LatencyClass::BatchHog
        } else {
            LatencyClass::Mixed
        };

    LavdTelemetry {
        context_switch_rate_hz: cs_rate,
        avg_slice_us,
        waiting_ratio,
        sync_wait_ratio,
        latency_criticality_score: score,
        class,
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_process_lavd, LatencyClass};

    #[test]
    fn winlavd_cleanly_separates_lc_rpc_service_from_batch_compute_hog() {
        // Simulated latency-critical background RPC/audio service:
        // 25% CPU on 8T (~2.0s CPU time over 1s wall), 4,000 short switches/sec -> ~500 us/slice,
        // 6/8 threads waiting, 5/8 on sync/timer waits.
        let lc = classify_process_lavd(25.0, 20_000_000, 4_000, 1.0, 8, 6, 5);
        assert_eq!(lc.class, LatencyClass::LatencyCritical);
        assert!(
            lc.latency_criticality_score >= 60.0,
            "expected high LC score >= 60, got {}",
            lc.latency_criticality_score
        );
        assert!((lc.avg_slice_us - 500.0).abs() < 1.0);

        // Busy 27%-CPU LC RPC service (60% waiting, 30% sync wait, 1.2ms slices, 1,765 Hz)
        // must STILL classify cleanly as LatencyCritical!
        let busy_lc = classify_process_lavd(27.0, 21_600_000, 1_765, 1.0, 10, 6, 3);
        assert_eq!(busy_lc.class, LatencyClass::LatencyCritical);
        assert!(
            busy_lc.latency_criticality_score >= 50.0,
            "expected busy LC service score >= 50, got {}",
            busy_lc.latency_criticality_score
        );

        // Simulated 16-thread batch compute hog (rustc / ffmpeg / stress-worker):
        // 85% CPU on 8T (~6.8s CPU time over 1s wall), 500 switches/sec -> ~13,600 us/slice,
        // 1 main thread waiting on sleep, 0 sync-waiting threads.
        let hog = classify_process_lavd(85.0, 68_000_000, 500, 1.0, 17, 1, 0);
        assert_eq!(hog.class, LatencyClass::BatchHog);
        assert!(
            hog.latency_criticality_score <= 1.0,
            "expected low batch score <= 1, got {}",
            hog.latency_criticality_score
        );
    }

    #[test]
    fn winlavd_rejects_involuntary_preemption_thrashing_of_oversubscribed_batch_hog() {
        // Real Windows 11 stress case: 16 compute threads on 6 cores with 0.5ms timer ticks
        // suffer ~6,000 involuntary preemptions/sec (`avg_slice_us ~ 750 us`), YET only the
        // 1 main coordinator thread is waiting (0 sync waits). MUST classify as BatchHog!
        let thrashing_hog = classify_process_lavd(75.0, 45_000_000, 6_000, 1.0, 17, 1, 0);
        assert_eq!(thrashing_hog.class, LatencyClass::BatchHog);
        assert!(
            thrashing_hog.latency_criticality_score < 5.0,
            "involuntarily preempted batch hog must NOT spoof LatencyCritical, got {}",
            thrashing_hog.latency_criticality_score
        );
    }

    #[test]
    fn winlavd_handles_idle_and_zero_switch_continuous_cpu() {
        let idle = classify_process_lavd(0.5, 50_000, 20, 1.0, 4, 3, 2);
        assert_eq!(idle.class, LatencyClass::Idle);

        // Process consuming 500ms CPU with 0 context switches -> unbroken 500,000 us batch slice.
        let unbroken = classify_process_lavd(50.0, 5_000_000, 0, 1.0, 1, 0, 0);
        assert_eq!(unbroken.class, LatencyClass::BatchHog);
        assert!(unbroken.avg_slice_us >= 499_000.0);
    }
}
