//! Live Zero-TOCTOU integration tests for operator manual process actions
//! (`Restrain`, `Restore`, `Trim`, `Terminate`) and critical-process safety barriers.

use std::process::{Command, Stdio};

use taskgov_core::{SampleOptions, SystemCollector};
use taskgov_policy::{
    check_manual_target_safety, GovernorConfig, GovernorRuntime, ManualActionKind,
    ManualActionResult,
};
use taskgov_sys::{get_process_priority, PriorityClass};

struct KillOnDrop(std::process::Child);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn safety_guard_rejects_kernel_self_realtime_and_critical_daemons() {
    assert_eq!(
        check_manual_target_safety(0, 9999, "System Idle Process", 0)
            .expect_err("PID 0 rejected")
            .0,
        "protected_system"
    );
    assert_eq!(
        check_manual_target_safety(4, 9999, "System", 8)
            .expect_err("PID 4 rejected")
            .0,
        "protected_system"
    );
    assert_eq!(
        check_manual_target_safety(9999, 9999, "wtm.exe", 8)
            .expect_err("self PID rejected")
            .0,
        "protected_self"
    );
    assert_eq!(
        check_manual_target_safety(4120, 9999, "synth.exe", 24)
            .expect_err("Realtime process rejected")
            .0,
        "protected_realtime"
    );
    for critical in [
        "csrss.exe",
        "DWM.exe",
        "LSASS.EXE",
        "MsMpEng.exe",
        "audiodg.exe",
        "taskgov-service.exe",
    ] {
        assert_eq!(
            check_manual_target_safety(1200, 9999, critical, 8)
                .expect_err("critical daemon rejected")
                .0,
            "protected_system",
            "critical process `{critical}` must be blocked"
        );
    }
    assert!(check_manual_target_safety(4242, 9999, "notepad.exe", 8).is_ok());
}

#[test]
fn manual_action_types_round_trip_serde() {
    let res = ManualActionResult {
        ok: true,
        pid: 4242,
        process_name: "notepad.exe".into(),
        action: ManualActionKind::Trim,
        code: "trimmed".into(),
        detail: "Reclaimed 12.5 MiB".into(),
        rss_before_bytes: Some(40_000_000),
        rss_after_bytes: Some(26_892_800),
        manually_restrained: false,
    };
    let encoded = toml::to_string(&res).expect("serialize");
    let parsed: ManualActionResult = toml::from_str(&encoded).expect("deserialize");
    assert_eq!(parsed, res);
}

#[test]
fn live_manual_restrain_trim_restore_and_terminate_roundtrip_on_ephemeral_child() {
    let child = KillOnDrop(
        Command::new("ping.exe")
            .args(["-n", "20", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ephemeral ping.exe child"),
    );
    let child_pid = child.0.id();

    let mut collector = SystemCollector::new(4).expect("collector");
    let topo = collector.cpu_topology().clone();
    let snap = collector
        .sample_with_options(SampleOptions::lightweight(false))
        .expect("snapshot");
    let mut runtime = GovernorRuntime::new(GovernorConfig::default_recommended(), &topo, 32);

    let denied = runtime.execute_manual_action(4, ManualActionKind::Restrain, Some(&snap), 100);
    assert!(!denied.ok);
    assert_eq!(denied.code, "protected_system");
    assert!(!runtime.has_any_enforced_os_state());

    let r1 = runtime.execute_manual_action(child_pid, ManualActionKind::Restrain, Some(&snap), 200);
    assert!(r1.ok, "restrain failed: {r1:?}");
    assert!(r1.manually_restrained);
    assert!(runtime.is_manually_restrained_pid(child_pid));
    assert_eq!(
        get_process_priority(child_pid).expect("read lowered priority"),
        PriorityClass::BelowNormal
    );

    let r_trim = runtime.execute_manual_action(child_pid, ManualActionKind::Trim, Some(&snap), 300);
    assert!(r_trim.ok, "trim failed: {r_trim:?}");
    assert!(r_trim.rss_before_bytes.unwrap_or(0) > 0);
    assert!(r_trim.rss_after_bytes.is_some());

    let r2 = runtime.execute_manual_action(child_pid, ManualActionKind::Restore, Some(&snap), 400);
    assert!(r2.ok, "restore failed: {r2:?}");
    assert!(!r2.manually_restrained);
    assert!(!runtime.has_any_enforced_os_state());
    assert_eq!(
        get_process_priority(child_pid).expect("read restored priority"),
        PriorityClass::Normal
    );

    runtime.set_dry_run(false);
    let r3 = runtime.execute_manual_action(child_pid, ManualActionKind::Restrain, Some(&snap), 500);
    assert!(r3.ok);
    let log_before_ticks = runtime.decision_log().len();
    let mut hot_snap = snap.clone();
    hot_snap.processes.retain(|p| p.identity.pid == child_pid);
    if let Some(p) = hot_snap.processes.first_mut() {
        p.cpu_percent = 92.0;
    }
    hot_snap.sample.total_cpu_percent = 92.0;
    for _ in 0..8 {
        let _ = runtime.process_tick(&hot_snap, &topo);
    }
    assert_eq!(
        runtime.decision_log().len(),
        log_before_ticks,
        "manually restrained process must not flood decision_log under Enforce mode"
    );
    let restored = runtime.restore_all(600);
    assert!(!restored.is_empty());
    assert!(!runtime.has_any_enforced_os_state());
    assert_eq!(
        get_process_priority(child_pid).expect("read priority after restore_all"),
        PriorityClass::Normal
    );

    let deny_term = runtime.execute_manual_action(4, ManualActionKind::Terminate, Some(&snap), 650);
    assert!(!deny_term.ok && deny_term.code == "protected_system");

    // Cross-tick PID reuse barrier: mismatched expected_creation_time_100ns MUST be refused!
    let child_ct = snap
        .processes
        .iter()
        .find(|p| p.identity.pid == child_pid)
        .expect("child in snapshot")
        .identity
        .creation_time_100ns;
    let stale_term = runtime.execute_manual_action_verified(
        child_pid,
        Some(child_ct.wrapping_add(1)),
        ManualActionKind::Terminate,
        Some(&snap),
        680,
    );
    assert!(
        !stale_term.ok && stale_term.code == "identity_mismatch",
        "mismatched expected_creation_time_100ns must be refused: {stale_term:?}"
    );

    let term = runtime.execute_manual_action_verified(
        child_pid,
        Some(child_ct),
        ManualActionKind::Terminate,
        Some(&snap),
        700,
    );
    assert!(
        term.ok && term.code == "terminated",
        "terminate failed: {term:?}"
    );
}

#[test]
fn live_manual_affinity_restore_and_terminate_tree_on_ephemeral_child() {
    let child = KillOnDrop(
        Command::new("ping.exe")
            .args(["-n", "20", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ephemeral ping.exe child"),
    );
    let child_pid = child.0.id();

    let mut collector = SystemCollector::new(4).expect("collector");
    let topo = collector.cpu_topology().clone();
    let snap = collector
        .sample_with_options(SampleOptions::lightweight(false))
        .expect("snapshot");
    let mut runtime = GovernorRuntime::new(GovernorConfig::default_recommended(), &topo, 32);

    // Protected PID 4 refused for both SetAffinity and TerminateTree
    let deny_aff = runtime.execute_manual_set_affinity_verified(4, None, 1, Some(&snap), 100);
    assert!(!deny_aff.ok && deny_aff.code == "protected_system");
    let deny_tree =
        runtime.execute_manual_action(4, ManualActionKind::TerminateTree, Some(&snap), 110);
    assert!(!deny_tree.ok && deny_tree.code == "protected_system");

    let child_ct = snap
        .processes
        .iter()
        .find(|p| p.identity.pid == child_pid)
        .expect("child in snapshot")
        .identity
        .creation_time_100ns;
    let (orig_mask, _sys_mask) =
        taskgov_sys::query_verified_affinity_masks(child_pid, child_ct).expect("orig affinity");

    // B2 regression: SetAffinity -> Restrain MUST actually lower priority (never silent no-op!)
    // AND restore_all() MUST restore BOTH priority and affinity cleanly!
    let r_aff = runtime.execute_manual_set_affinity_verified(
        child_pid,
        Some(child_ct),
        1,
        Some(&snap),
        200,
    );
    assert!(
        r_aff.ok && r_aff.code == "affinity_applied",
        "set_affinity failed: {r_aff:?}"
    );
    let (cur_mask, _) =
        taskgov_sys::query_verified_affinity_masks(child_pid, child_ct).expect("cur affinity");
    assert_eq!(cur_mask, 1);

    let r_res = runtime.execute_manual_action_verified(
        child_pid,
        Some(child_ct),
        ManualActionKind::Restrain,
        Some(&snap),
        250,
    );
    assert!(
        r_res.ok && r_res.code == "applied",
        "Restrain after SetAffinity must apply priority+EcoQoS (not no-op): {r_res:?}"
    );
    assert_eq!(
        get_process_priority(child_pid).expect("priority after SetAffinity+Restrain"),
        PriorityClass::BelowNormal
    );

    let restored = runtime.restore_all(300);
    assert!(!restored.is_empty());
    let (after_mask, _) =
        taskgov_sys::query_verified_affinity_masks(child_pid, child_ct).expect("restored affinity");
    assert_eq!(
        after_mask, orig_mask,
        "restore_all must restore original CPU affinity mask"
    );
    assert_eq!(
        get_process_priority(child_pid).expect("priority after restore_all"),
        PriorityClass::Normal,
        "restore_all must also restore priority after merged SetAffinity+Restrain"
    );

    // TerminateTree cleanly terminates the verified target subtree
    let r_tree = runtime.execute_manual_action_verified(
        child_pid,
        Some(child_ct),
        ManualActionKind::TerminateTree,
        Some(&snap),
        400,
    );
    assert!(
        r_tree.ok && r_tree.code == "terminated_tree",
        "terminate tree failed: {r_tree:?}"
    );
}
