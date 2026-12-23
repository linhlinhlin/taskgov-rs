//! Live Windows integration tests for Phase 1 telemetry, handle type decoding & RAII leak verification.

#![forbid(unsafe_code)]

use std::thread;
use std::time::Duration;

use taskgov_core::{build_app_groups, build_process_tree, SampleOptions, SystemCollector};

#[test]
fn live_collector_snapshots_processes_tree_handles_ports_and_zero_handle_leak() {
    let mut collector = SystemCollector::new(16).expect("collector init");

    // 1. Verify CPU topology query succeeded
    let topo = collector.cpu_topology();
    assert!(
        topo.logical_count >= 1,
        "must report at least 1 logical CPU"
    );

    // 2. Take warm-up + 6 consecutive lightweight samples (with Network & GPU polling enabled)
    // and verify zero handle leak + Peak RSS < 35 MiB.
    let opts = SampleOptions::lightweight(true);
    let _ = collector.sample_with_options(opts).expect("warm-up sample");
    let baseline_handles = collector
        .history()
        .latest()
        .expect("latest sample")
        .self_kpi
        .handle_count;

    for _ in 0..6 {
        thread::sleep(Duration::from_millis(50));
        let _ = collector
            .sample_with_options(opts)
            .expect("periodic lightweight sample");
    }

    let latest = collector.history().latest().expect("latest sample");
    let final_handles = latest.self_kpi.handle_count;
    let handle_growth = final_handles.saturating_sub(baseline_handles);
    assert!(
        handle_growth <= 4,
        "possible HANDLE leak detected: baseline={baseline_handles}, final={final_handles}"
    );

    // 3. Verify Peak RSS stays well below KPI (< 35 MiB)
    let peak_rss_mib = latest.self_kpi.peak_rss_bytes as f64 / (1024.0 * 1024.0);
    assert!(
        peak_rss_mib < 35.0,
        "Peak RSS {peak_rss_mib:.2} MiB exceeded 35 MiB KPI"
    );

    // 4. Take a detailed snapshot (with threads + image paths) and verify tree/groups
    let snap = collector
        .sample_with_options(SampleOptions::detailed())
        .expect("detailed snapshot");
    let my_pid = std::process::id();
    let me = snap
        .processes
        .iter()
        .find(|p| p.identity.pid == my_pid)
        .expect("current test process must exist in snapshot");
    assert!(me.thread_count >= 1);
    assert!(!me.threads.is_empty());
    assert!(me.working_set_bytes > 0);

    let forest = build_process_tree(&snap.processes);
    assert!(!forest.is_empty());
    for root in &forest {
        assert!(root.subtree_process_count >= 1);
        assert!(root.subtree_working_set_bytes >= root.working_set_bytes);
    }

    let groups = build_app_groups(&snap.processes);
    assert!(!groups.is_empty());

    // 5. Verify handle enumeration AND kernel ObjectTypeName resolution (File/Event/Key/etc.)
    let handle_summary = collector
        .inspect_process_handles(my_pid, 10)
        .expect("handle enumeration");
    assert!(handle_summary.total_handles > 0);
    assert!(!handle_summary.by_type.is_empty());

    let known_names = [
        "File",
        "Event",
        "Key",
        "Section",
        "Mutant",
        "Thread",
        "Directory",
    ];
    let has_resolved_type = handle_summary
        .by_type
        .iter()
        .any(|t| known_names.contains(&t.type_name.as_str()));
    assert!(
        has_resolved_type,
        "expected NtQueryObject(ObjectTypesInformation) to resolve standard kernel handle types, got: {:?}",
        handle_summary.by_type
    );

    // 6. Verify Wait Chain Traversal on current process
    let wait_chains = collector
        .inspect_wait_chains(&me.threads, 8)
        .expect("wait chain traversal");
    assert!(!wait_chains.is_empty());

    // 7. Verify network port table enumeration succeeds (tolerates ERROR_ACCESS_DENIED=5 inside restricted sandboxes)
    match collector.snapshot_ports(&snap.processes) {
        Ok(ports) => {
            assert!(
                !ports.is_empty(),
                "Windows host should have active/listening sockets"
            );
        }
        Err(err) if format!("{err}").contains("0x00000005") => {
            // Running inside a network-restricted sandbox token; skip socket assertion.
        }
        Err(err) => panic!("port enumeration failed unexpectedly: {err}"),
    }
}
