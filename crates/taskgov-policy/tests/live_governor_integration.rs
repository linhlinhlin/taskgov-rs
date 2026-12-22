//! Live Windows integration tests for Phase 2 Win32 actuators and GovernorRuntime.

#![forbid(unsafe_code)]

use std::thread;
use std::time::Duration;

use taskgov_core::{SampleOptions, SystemCollector};
use taskgov_policy::{DecisionOutcome, GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    get_active_power_scheme, get_process_default_cpu_sets, get_process_priority,
    set_process_default_cpu_sets, set_process_eco_qos, set_process_priority,
    trim_process_working_set, EcoQosState, PriorityClass,
};

#[test]
fn live_win32_actuators_round_trip_on_current_process_with_zero_handle_leak() {
    let my_pid = std::process::id();
    let mut collector = SystemCollector::new(16).expect("collector init");
    let topo = collector.cpu_topology().clone();

    let before = collector
        .sample_with_options(SampleOptions::lightweight(false))
        .expect("baseline sample");
    let baseline_handles = before.sample.self_kpi.handle_count;

    // 1. PriorityClass round-trip: Normal -> BelowNormal -> original
    let orig_prio = get_process_priority(my_pid).expect("get_process_priority");
    set_process_priority(my_pid, PriorityClass::BelowNormal).expect("set BelowNormal");
    assert_eq!(
        get_process_priority(my_pid).expect("verify BelowNormal"),
        PriorityClass::BelowNormal
    );
    set_process_priority(my_pid, orig_prio).expect("restore original priority");
    assert_eq!(
        get_process_priority(my_pid).expect("verify restored priority"),
        orig_prio
    );

    // 2. Hybrid CPU Sets round-trip: assign E-cores (or all cores if uniform) -> verify -> restore &[]
    let e_cores: Vec<u32> = topo
        .cores
        .iter()
        .filter(|c| c.tier == taskgov_core::CoreTierDto::Efficiency)
        .map(|c| c.cpu_set_id)
        .collect();
    if !e_cores.is_empty() {
        set_process_default_cpu_sets(my_pid, &e_cores).expect("assign E-cores via CPU Sets");
        let applied = get_process_default_cpu_sets(my_pid).expect("read back default CPU sets");
        assert_eq!(applied, e_cores);
        set_process_default_cpu_sets(my_pid, &[]).expect("restore OS default CPU sets");
        let cleared = get_process_default_cpu_sets(my_pid).expect("verify cleared CPU sets");
        assert!(cleared.is_empty());
    }

    // 3. EcoQoS (Efficiency Mode) round-trip: Enabled -> Default
    set_process_eco_qos(my_pid, EcoQosState::Enabled).expect("enable EcoQoS");
    set_process_eco_qos(my_pid, EcoQosState::Default).expect("restore default EcoQoS");

    // 4. Working-set trim via K32EmptyWorkingSet
    trim_process_working_set(my_pid).expect("trim working set");

    // 5. Active Windows Power Plan query
    let scheme = get_active_power_scheme().expect("query active Windows Power Plan");
    assert_eq!(scheme.to_string().len(), 36);

    // 6. Verify GovernorRuntime in safe Dry-Run mode runs live ticks cleanly with zero handle leak
    let cfg = GovernorConfig::default_recommended();
    assert!(cfg.dry_run);
    let mut runtime = GovernorRuntime::new(cfg, &topo, 64);

    for _ in 0..3 {
        thread::sleep(Duration::from_millis(50));
        let snap = collector
            .sample_with_options(SampleOptions::lightweight(false))
            .expect("governor tick sample");
        let summary = runtime.process_tick(&snap, &topo);
        assert!(summary.dry_run);
        for d in &summary.decisions {
            assert_eq!(d.outcome, DecisionOutcome::DryRunLogged);
        }
    }

    let after = collector
        .sample_with_options(SampleOptions::lightweight(false))
        .expect("final sample");
    let handle_growth = after
        .sample
        .self_kpi
        .handle_count
        .saturating_sub(baseline_handles);
    assert!(
        handle_growth <= 4,
        "possible handle leak in Phase 2 actuators: baseline={baseline_handles}, final={}",
        after.sample.self_kpi.handle_count
    );
}
