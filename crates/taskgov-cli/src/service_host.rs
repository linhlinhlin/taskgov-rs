//! 24/7 Windows Service + Local Named Pipe IPC (`\\.\pipe\taskgov-rs-v1`) host.
//!
//! Runs the closed-loop Resource Governor on a dedicated background thread while serving
//! bounded JSON telemetry/control requests over `PIPE_REJECT_REMOTE_CLIENTS` Named Pipes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use taskgov_core::{CpuTopologySnapshot, SampleOptions, SystemCollector, SystemSnapshot};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime};
use taskgov_sys::{
    install_ctrl_c_flag, install_service, pipe_request, query_service_status,
    run_service_dispatcher, set_current_thread_above_normal, uninstall_service, NamedPipeServer,
    ServiceStatusReporter, DEFAULT_SERVICE_DISPLAY,
};

use crate::cli_args::ServiceCommands;
use crate::format::unix_now_ms;

#[derive(Debug)]
struct DaemonSharedState {
    started_at: Instant,
    tick_count: u64,
    dry_run: bool,
    pending_dry_run_change: Option<bool>,
    active_restraints: usize,
    enforced_restraints: usize,
    topology: CpuTopologySnapshot,
    latest_snapshot: Option<SystemSnapshot>,
    recent_decisions: Vec<GovernorDecision>,
}

/// Dispatches `wtm service <run|status|query|install|uninstall>`.
pub fn dispatch_service(action: ServiceCommands) -> Result<(), Box<dyn std::error::Error>> {
    match action {
        ServiceCommands::Run {
            config,
            enforce,
            interval_ms,
            no_gpu,
            console,
            service_name,
            pipe,
        } => {
            let opts = ServiceRunOptions {
                config,
                enforce,
                interval_ms,
                no_gpu,
                pipe,
                allow_ipc_stop: console,
            };
            if console {
                let stop = Arc::new(AtomicBool::new(false));
                let ctrl_c = install_ctrl_c_flag();
                let stop_bridge = Arc::clone(&stop);
                let wake_pipe = opts.pipe.clone();
                thread::spawn(move || {
                    while !ctrl_c.load(Ordering::Acquire) && !stop_bridge.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(100));
                    }
                    if ctrl_c.load(Ordering::Acquire) {
                        stop_bridge.store(true, Ordering::Release);
                        let _ = pipe_request(&wake_pipe, br#"{"cmd":"__wake_stop"}"#, 500);
                    }
                });
                run_daemon_loop(opts, stop, None)?;
            } else {
                run_service_dispatcher(&service_name, move |scm_stop, reporter| {
                    let stop = Arc::new(AtomicBool::new(false));
                    let stop_bridge = Arc::clone(&stop);
                    let wake_pipe = opts.pipe.clone();
                    thread::spawn(move || {
                        while !scm_stop.load(Ordering::Acquire)
                            && !stop_bridge.load(Ordering::Acquire)
                        {
                            thread::sleep(Duration::from_millis(100));
                        }
                        if scm_stop.load(Ordering::Acquire) {
                            stop_bridge.store(true, Ordering::Release);
                            let _ = pipe_request(&wake_pipe, br#"{"cmd":"__wake_stop"}"#, 500);
                        }
                    });
                    run_daemon_loop(opts, stop, Some(reporter)).map_err(|e| e.to_string())
                })?;
            }
        }
        ServiceCommands::Status {
            service_name,
            pipe,
            json,
        } => {
            let (scm_state, scm_pid) = query_service_status(&service_name)?;
            let ipc_status = query_daemon_pipe(&pipe, json!({"cmd": "status"})).ok();
            if json {
                let payload = json!({
                    "service_name": service_name,
                    "scm_state": scm_state.as_str(),
                    "scm_pid": scm_pid,
                    "pipe": pipe,
                    "ipc_reachable": ipc_status.is_some(),
                    "ipc_status": ipc_status,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "Windows Service `{service_name}`: {} (PID: {:?})",
                    scm_state.as_str(),
                    scm_pid
                );
                match ipc_status {
                    Some(st) => {
                        println!("  Named Pipe `{pipe}`: ONLINE");
                        println!("  Daemon Status: {}", serde_json::to_string(&st)?);
                    }
                    None => {
                        println!("  Named Pipe `{pipe}`: offline (not listening)");
                    }
                }
            }
        }
        ServiceCommands::Query { cmd, pipe } => {
            let resp = query_daemon_pipe(&pipe, json!({"cmd": cmd}))?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        ServiceCommands::Install {
            service_name,
            config,
            enforce,
            auto_start,
        } => {
            let exe = std::env::current_exe()?;
            let mut cmdline =
                format!("\"{}\" service run --service-name \"{}\"", exe.display(), service_name);
            if let Some(cfg_path) = config {
                // Resolve absolute path because SCM services launch with System32 as cwd (`m7`).
                let abs_cfg = std::fs::canonicalize(&cfg_path).unwrap_or(cfg_path);
                cmdline.push_str(&format!(" --config \"{}\"", abs_cfg.display()));
            }
            if enforce {
                cmdline.push_str(" --enforce");
            }
            install_service(&service_name, DEFAULT_SERVICE_DISPLAY, &cmdline, auto_start)?;
            println!(
                "Registered Windows Service `{service_name}` (auto_start={auto_start})\n  Command: {cmdline}"
            );
        }
        ServiceCommands::Uninstall { service_name } => {
            uninstall_service(&service_name)?;
            println!("Unregistered Windows Service `{service_name}`");
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ServiceRunOptions {
    pub config: Option<PathBuf>,
    pub enforce: bool,
    pub interval_ms: Option<u64>,
    pub no_gpu: bool,
    pub pipe: String,
    pub allow_ipc_stop: bool,
}

/// Sends a single bounded JSON request to a running `wtm service run` Named Pipe daemon.
pub fn query_daemon_pipe(
    pipe_name: &str,
    request: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    let bytes = serde_json::to_vec(&request)?;
    let resp_bytes = pipe_request(pipe_name, &bytes, 2_000)?;
    let val: Value = serde_json::from_slice(&resp_bytes)?;
    Ok(val)
}

/// Runs the governor worker thread and local Named Pipe IPC accept loop until `stop` is set.
/// Announces `SERVICE_RUNNING` via `scm_reporter` ONLY after config, collector, and pipe bind succeed (`M14`).
pub fn run_daemon_loop(
    opts: ServiceRunOptions,
    stop: Arc<AtomicBool>,
    scm_reporter: Option<ServiceStatusReporter>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = match &opts.config {
        Some(p) => GovernorConfig::load_from_file(p)?,
        None => GovernorConfig::default_recommended(),
    };
    if opts.enforce {
        cfg.dry_run = false;
    }
    let interval_ms = opts.interval_ms.unwrap_or(cfg.sample_interval_ms).max(100);
    let initial_dry = cfg.dry_run;
    let topo = SystemCollector::new(4)?.cpu_topology().clone();
    let sample_opts = SampleOptions::governor_with_restraints(!opts.no_gpu, false);

    let shared = Arc::new(Mutex::new(DaemonSharedState {
        started_at: Instant::now(),
        tick_count: 0,
        dry_run: initial_dry,
        pending_dry_run_change: None,
        active_restraints: 0,
        enforced_restraints: 0,
        topology: topo.clone(),
        latest_snapshot: None,
        recent_decisions: Vec::new(),
    }));

    let pipe_server = NamedPipeServer::create(&opts.pipe)?;
    let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    let gov_shared = Arc::clone(&shared);
    let gov_stop = Arc::clone(&stop);
    let gov_thread = thread::spawn(move || {
        let _ = set_current_thread_above_normal();
        let mut collector = match SystemCollector::new(300) {
            Ok(c) => c,
            Err(e) => {
                let _ = init_tx.send(Err(e.to_string()));
                return;
            }
        };
        collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
        let warmup = match collector.sample_with_options(sample_opts) {
            Ok(w) => w,
            Err(e) => {
                let _ = init_tx.send(Err(format!("initial telemetry warm-up failed: {e}")));
                return;
            }
        };
        if let Ok(mut guard) = gov_shared.lock() {
            guard.latest_snapshot = Some(warmup);
        }
        // Construct GovernorRuntime BEFORE signaling readiness so SCM never publishes RUNNING early (M14).
        let mut runtime = GovernorRuntime::new(cfg, &topo, 256);
        let _ = init_tx.send(Ok(()));
        while !gov_stop.load(Ordering::Acquire) {
            // Sleep in 50ms slices so service stop responds quickly.
            let mut slept = 0u64;
            while slept < interval_ms && !gov_stop.load(Ordering::Acquire) {
                let step = (interval_ms - slept).min(50);
                thread::sleep(Duration::from_millis(step));
                slept += step;
            }
            if gov_stop.load(Ordering::Acquire) {
                break;
            }

            if let Ok(mut guard) = gov_shared.lock() {
                if let Some(next_dry) = guard.pending_dry_run_change.take() {
                    runtime.set_dry_run(next_dry);
                    guard.dry_run = next_dry;
                }
            }

            let tick_opts = SampleOptions::governor_with_restraints(
                !opts.no_gpu,
                runtime.has_any_active_governance(),
            );
            if let Ok(snap) = collector.sample_with_options(tick_opts) {
                let summary = runtime.process_tick(&snap, &topo);
                let mut recent: Vec<GovernorDecision> =
                    runtime.decision_log().iter().cloned().collect();
                recent.reverse();
                recent.truncate(64);
                if let Ok(mut guard) = gov_shared.lock() {
                    guard.tick_count = guard.tick_count.saturating_add(1);
                    guard.dry_run = summary.dry_run;
                    guard.active_restraints = summary.active_restraints;
                    guard.enforced_restraints = summary.enforced_restraints;
                    guard.latest_snapshot = Some(snap);
                    guard.recent_decisions = recent;
                }
            }
        }
        let restored = runtime.restore_all(unix_now_ms());
        for d in restored {
            if !matches!(
                d.outcome,
                taskgov_policy::DecisionOutcome::Applied
                    | taskgov_policy::DecisionOutcome::DryRunLogged
                    | taskgov_policy::DecisionOutcome::IdentityMismatchSkipped
            ) {
                eprintln!(
                    "[taskgov-service] shutdown restore failed for {}: {:?}",
                    d.process_name, d.outcome
                );
            }
        }
    });

    // Wait for governor worker thread to confirm collector + runtime initialization before reporting RUNNING.
    match init_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => {
            if let Some(rep) = scm_reporter {
                if let Err(err) = rep.report_running() {
                    stop.store(true, Ordering::Release);
                    let _ = gov_thread.join();
                    return Err(format!("SCM SetServiceStatus(SERVICE_RUNNING) failed: {err}").into());
                }
            }
        }
        Ok(Err(err)) => {
            stop.store(true, Ordering::Release);
            let _ = gov_thread.join();
            return Err(format!("Governor worker initialization failed: {err}").into());
        }
        Err(err) => {
            stop.store(true, Ordering::Release);
            let _ = gov_thread.join();
            return Err(format!("Governor worker timed out during init: {err}").into());
        }
    }

    while !stop.load(Ordering::Acquire) {
        let allow_ipc_stop = opts.allow_ipc_stop;
        let stop_ref = Arc::clone(&stop);
        let shared_ref = Arc::clone(&shared);
        let res = pipe_server.accept_one(|req_bytes| {
            handle_ipc_payload(req_bytes, &shared_ref, &stop_ref, allow_ipc_stop)
        });
        if res.is_err() && stop.load(Ordering::Acquire) {
            break;
        }
    }

    let _ = gov_thread.join();
    Ok(())
}

fn handle_ipc_payload(
    req_bytes: &[u8],
    shared: &Arc<Mutex<DaemonSharedState>>,
    stop: &Arc<AtomicBool>,
    allow_ipc_stop: bool,
) -> Vec<u8> {
    let req: Value = match serde_json::from_slice(req_bytes) {
        Ok(v) => v,
        Err(err) => {
            return serde_json::to_vec(&json!({
                "ok": false,
                "error": format!("invalid JSON request: {err}")
            }))
            .unwrap_or_default();
        }
    };

    let cmd = req.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
    let resp = match cmd {
        "__wake_stop" => json!({"ok": true, "stopping": stop.load(Ordering::Acquire)}),
        "ping" => json!({"ok": true, "service": "taskgov-rs", "version": env!("CARGO_PKG_VERSION")}),
        "stop" => {
            if allow_ipc_stop {
                stop.store(true, Ordering::Release);
                json!({"ok": true, "stopping": true})
            } else {
                json!({"ok": false, "error": "IPC stop is disabled under SCM mode; use `sc stop`"})
            }
        }
        "status" => match shared.lock() {
            Ok(st) => {
                let sample = st.latest_snapshot.as_ref().map(|s| s.sample);
                json!({
                    "ok": true,
                    "uptime_secs": st.started_at.elapsed().as_secs(),
                    "tick_count": st.tick_count,
                    "dry_run": st.dry_run,
                    "active_restraints": st.active_restraints,
                    "enforced_restraints": st.enforced_restraints,
                    "partition": st.topology.partition,
                    "sample": sample,
                })
            }
            Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
        },
        "snapshot" => match shared.lock() {
            Ok(st) => {
                if let Some(snap) = &st.latest_snapshot {
                    let mut top = snap.processes.clone();
                    top.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
                    top.truncate(20);
                    json!({
                        "ok": true,
                        "sample": snap.sample,
                        "top_processes": top,
                    })
                } else {
                    json!({"ok": false, "error": "no snapshot available yet"})
                }
            }
            Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
        },
        "conformal" => match shared.lock() {
            Ok(st) => json!({
                "ok": true,
                "partition": st.topology.partition,
                "conformal_latency": st.latest_snapshot.as_ref().and_then(|s| s.sample.conformal_latency),
            }),
            Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
        },
        "wct" => match shared.lock() {
            Ok(st) => json!({
                "ok": true,
                "wct_dependency": st.latest_snapshot.as_ref().map(|s| &s.wct_dependency),
            }),
            Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
        },
        "decisions" => {
            let limit = req
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .min(64) as usize;
            match shared.lock() {
                Ok(st) => json!({
                    "ok": true,
                    "decisions": st.recent_decisions.iter().take(limit).collect::<Vec<_>>(),
                }),
                Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
            }
        }
        "set_dry_run" => match req.get("dry_run").and_then(|v| v.as_bool()) {
            Some(flag) => match shared.lock() {
                Ok(mut st) => {
                    st.pending_dry_run_change = Some(flag);
                    json!({"ok": true, "dry_run_requested": flag})
                }
                Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
            },
            None => json!({"ok": false, "error": "missing boolean `dry_run`"}),
        },
        other => json!({"ok": false, "error": format!("unknown daemon command `{other}`")}),
    };

    serde_json::to_vec(&resp).unwrap_or_default()
}
