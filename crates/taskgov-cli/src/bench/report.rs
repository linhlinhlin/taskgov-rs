//! Benchmark quantile statistics and formatted human-readable terminal reporting (`wtm bench`).

use super::{FullBenchReport, LatencyStats};

pub(crate) fn compute_latency_stats(samples: &mut [f64]) -> LatencyStats {
    if samples.is_empty() {
        return LatencyStats {
            samples: 0,
            p50_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            p999_ms: 0.0,
            max_ms: 0.0,
            avg_ms: 0.0,
            stutters_gt_16ms: 0,
        };
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    LatencyStats {
        samples: n,
        p50_ms: percentile(samples, 0.50),
        p95_ms: percentile(samples, 0.95),
        p99_ms: percentile(samples, 0.99),
        p999_ms: percentile(samples, 0.999),
        max_ms: samples[n - 1],
        avg_ms: samples.iter().sum::<f64>() / n as f64,
        stutters_gt_16ms: samples.iter().filter(|&&ms| ms > 16.67).count(),
    }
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

pub(super) fn print_human_report(report: &FullBenchReport) {
    if let Some(sat) = &report.saturation {
        println!(
            "\n=== Suite 1: 16-Thread CPU+Mem Saturation (Interactive Frame Latency, AB/BA, jank > {:.2}ms) ===",
            report.stutter_threshold_ms
        );
        println!(
            "{:<32} {:>6} {:>7} {:>7} {:>7} {:>7} {:>6} {:>9} {:>7} {:>5}",
            "STRATEGY",
            "N",
            "p50ms",
            "p95ms",
            "p99ms",
            "MAXms",
            "JANK",
            "MOPS/s",
            "SYS_CPU",
            "ACTS"
        );
        println!("{}", "-".repeat(108));
        for r in sat {
            let f = &r.interactive_frame;
            println!(
                "{:<32} {:>6} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6} {:>9.1} {:>6.1}% {:>5}",
                r.strategy,
                f.samples,
                f.p50_ms,
                f.p95_ms,
                f.p99_ms,
                f.max_ms,
                f.stutters_gt_16ms,
                r.worker_mops_per_sec,
                r.avg_system_cpu_percent,
                r.governor_enforced_actions
            );
        }
    }

    if let Some(pi) = &report.priority_inversion {
        println!("\n=== Suite 2: Real Win32 NamedMutex Priority Inversion (uPIP-WCT) ===");
        println!(
            "{:<36} {:>6} {:>7} {:>7} {:>7} {:>7} {:>6} {:>6} {:>6}",
            "STRATEGY", "ACQS", "p50ms", "p95ms", "p99ms", "MAXms", "TMOUT", "WCT", "uPIP"
        );
        println!("{}", "-".repeat(102));
        for r in pi {
            let l = &r.latency;
            println!(
                "{:<36} {:>6} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6} {:>6} {:>6}",
                r.strategy,
                r.mutex_acquisitions,
                l.p50_ms,
                l.p95_ms,
                l.p99_ms,
                l.max_ms,
                r.mutex_timeouts,
                r.wct_blocker_detections,
                r.upip_actions
            );
        }
    }

    if let Some(rf) = &report.refault {
        println!("\n=== Suite 3: Refault-Aware SmartTrim v2 (280 MiB Warm Working Set) ===");
        println!(
            "{:<42} {:>6} {:>8} {:>12} {:>10} {:>10}",
            "STRATEGY", "TRIMS", "BACKOFF", "PAGE_FAULTS", "PEAK_PF/s", "AVG_RSS"
        );
        println!("{}", "-".repeat(98));
        for r in rf {
            println!(
                "{:<42} {:>6} {:>8} {:>12} {:>10.0} {:>8.1}MiB",
                r.strategy,
                r.trims_executed,
                r.refault_backoffs,
                r.total_page_faults,
                r.peak_page_fault_rate_per_sec,
                r.avg_rss_mib
            );
        }
    }

    if let Some(k) = &report.kpi {
        println!(
            "\n=== Suite 4: Steady-State Self Overhead KPI ({} ticks @ {}ms) ===",
            k.ticks, k.interval_ms
        );
        println!(
            "  Avg Self CPU : {:.3}% (max {:.2}%) | PASS (<1.0%): {}",
            k.avg_self_cpu_percent, k.max_self_cpu_percent, k.pass_cpu_lt_1pct
        );
        println!(
            "  Peak RSS     : {:.2} MiB           | PASS (<35MiB): {}",
            k.peak_rss_mib, k.pass_rss_lt_35mib
        );
        println!(
            "  Self Handles : {} -> {} (delta {:+}) | PASS (0 leak): {}",
            k.handle_start, k.handle_end, k.handle_delta, k.pass_zero_handle_leak
        );
    }

    if let Some(mx) = &report.mixed_lc {
        println!("\n=== Suite 5: Mixed Batch Hog + Latency-Critical Background RPC Service (WinLAVD) ===");
        println!(
            "{:<36} {:>6} {:>7} {:>7} {:>7} {:>6} {:>7} {:>7} {:>5} {:>5} {:>8}",
            "STRATEGY",
            "RPCS",
            "p50ms",
            "p95ms",
            "p99ms",
            "JANK",
            "LC_LAVD",
            "HG_LAVD",
            "LC_R",
            "HG_R",
            "HOG_MOPS"
        );
        println!("{}", "-".repeat(114));
        for r in mx {
            let l = &r.lc_rpc_latency;
            println!(
                "{:<36} {:>6} {:>7.2} {:>7.2} {:>7.2} {:>6} {:>7.1} {:>7.1} {:>5} {:>5} {:>8.1}",
                r.strategy,
                r.lc_rpcs_completed,
                l.p50_ms,
                l.p95_ms,
                l.p99_ms,
                l.stutters_gt_16ms,
                r.lc_avg_lavd_score,
                r.hog_avg_lavd_score,
                r.lc_restraints,
                r.hog_restraints,
                r.hog_mops_per_sec
            );
        }
    }

    if let Some(rw) = &report.real_world {
        println!(
            "\n=== Suite 6: Real-World Parallel Cargo Build + FFmpeg 1080p60 Encode (Win32 HWND Latency) ==="
        );
        println!(
            "{:<42} {:>6} {:>7} {:>7} {:>7} {:>7} {:>6} {:>6} {:>6} {:>7} {:>5}",
            "STRATEGY",
            "N",
            "p50ms",
            "p95ms",
            "p99ms",
            "MAXms",
            "JANK",
            "TMOUT",
            "BUILDS",
            "SYS_CPU",
            "ACTS"
        );
        println!("{}", "-".repeat(118));
        for r in rw {
            let l = &r.hwnd_roundtrip;
            println!(
                "{:<42} {:>6} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6} {:>6} {:>6} {:>6.1}% {:>5}",
                r.strategy,
                l.samples,
                l.p50_ms,
                l.p95_ms,
                l.p99_ms,
                l.max_ms,
                l.stutters_gt_16ms,
                r.hwnd_timeouts,
                r.cargo_builds_completed,
                r.avg_system_cpu_percent,
                r.governor_enforced_actions
            );
        }
    }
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
