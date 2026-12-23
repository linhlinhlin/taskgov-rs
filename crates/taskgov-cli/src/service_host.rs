//! 24/7 Windows Service + Local Named Pipe IPC (`\\.\pipe\taskgov-rs-v1`) host.
//!
//! Runs the closed-loop Resource Governor on a dedicated background thread while serving
//! bounded JSON telemetry/control requests over `PIPE_REJECT_REMOTE_CLIENTS` Named Pipes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use taskgov_core::{CpuTopologySnapshot, SampleOptions, SystemCollector, SystemSnapshot};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime};
use taskgov_sys::{
    foreground_relay_pipe_for, install_ctrl_c_flag, install_service, pipe_request,
    query_process_creation_time, query_service_status, run_service_dispatcher,
    set_current_thread_above_normal, uninstall_service, ForegroundEventWatcher, NamedPipeServer,
    ServiceStatusReporter, DEFAULT_SERVICE_DISPLAY, SDDL_FG_RELAY_PIPE,
};

use crate::cli_args::ServiceCommands;
use crate::format::unix_now_ms;

#[derive(Debug)]
struct DaemonSharedState {
    started_at: Instant,
    tick_count: u64,
    dry_run: bool,
    pending_dry_run_change: Option<bool>,
    /// `(pid, verified_creation_time_100ns, received_at)` pushed by Session-1 relay (`B06`).
    relayed_foreground: Option<(u32, Option<i64>, Instant)>,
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
                        let fg_wake = foreground_relay_pipe_for(&wake_pipe);
                        let _ = pipe_request(&fg_wake, br#"{"cmd":"__wake_stop"}"#, 500);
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
                            let fg_wake = foreground_relay_pipe_for(&wake_pipe);
                            let _ = pipe_request(&fg_wake, br#"{"cmd":"__wake_stop"}"#, 500);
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
        ServiceCommands::Relay { pipe } => {
            run_foreground_relay(&pipe)?;
        }
        ServiceCommands::Install {
            service_name,
            config,
            enforce,
            auto_start,
        } => {
            let exe = std::env::current_exe()?;
            let mut cmdline = format!(
                "\"{}\" service run --service-name \"{}\"",
                exe.display(),
                service_name
            );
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
        relayed_foreground: None,
        active_restraints: 0,
        enforced_restraints: 0,
        topology: topo.clone(),
        latest_snapshot: None,
        recent_decisions: Vec::new(),
    }));
    let wake_signal = Arc::new((Mutex::new(0u64), Condvar::new()));

    // Administrative control pipe (default LocalSystem/Administrator ACL) + dedicated
    // least-privilege Session-1 foreground relay pipe (`<pipe>-fg`, Authenticated Users GRGW,
    // strictly limited to `ping` and `set_foreground_pid`: closes `B05`).
    let pipe_server = NamedPipeServer::create(&opts.pipe)?;
    let fg_pipe_name = foreground_relay_pipe_for(&opts.pipe);
    let fg_pipe_server =
        NamedPipeServer::create_with_sddl(&fg_pipe_name, Some(SDDL_FG_RELAY_PIPE))?;
    let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    let gov_shared = Arc::clone(&shared);
    let gov_stop = Arc::clone(&stop);
    let gov_wake = Arc::clone(&wake_signal);
    let gov_thread = thread::spawn(move || {
        struct ServiceRestoreGuard(GovernorRuntime);
        impl Drop for ServiceRestoreGuard {
            fn drop(&mut self) {
                if self.0.has_any_enforced_os_state() {
                    let restored = self.0.restore_all(unix_now_ms());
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
                }
            }
        }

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
        // Construct RAII-guarded GovernorRuntime BEFORE signaling readiness (`M14`, `B7`).
        let mut runtime_guard = ServiceRestoreGuard(GovernorRuntime::new(cfg, &topo, 256));
        let runtime = &mut runtime_guard.0;
        let _ = init_tx.send(Ok(()));
        let mut last_wake_seq = 0u64;
        while !gov_stop.load(Ordering::Acquire) {
            // Event-driven wait: wakes promptly on Session-1 foreground relay IPC or service stop.
            let mut slept = 0u64;
            while slept < interval_ms && !gov_stop.load(Ordering::Acquire) {
                let step = (interval_ms - slept).min(50);
                let (lock, cv) = &*gov_wake;
                let woken = if let Ok(g) = lock.lock() {
                    if *g != last_wake_seq {
                        last_wake_seq = *g;
                        true
                    } else if let Ok((g2, _)) = cv.wait_timeout(g, Duration::from_millis(step)) {
                        if *g2 != last_wake_seq {
                            last_wake_seq = *g2;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    thread::sleep(Duration::from_millis(step));
                    false
                };
                if woken {
                    break;
                }
                slept += step;
            }
            if gov_stop.load(Ordering::Acquire) {
                break;
            }

            let mut relayed_fg = None;
            if let Ok(mut guard) = gov_shared.lock() {
                if let Some(next_dry) = guard.pending_dry_run_change.take() {
                    runtime.set_dry_run(next_dry);
                    guard.dry_run = next_dry;
                }
                if let Some((pid, expected_ct, ts)) = guard.relayed_foreground {
                    let identity_ok = ts.elapsed() <= Duration::from_secs(10)
                        && match expected_ct {
                            Some(ct) => query_process_creation_time(pid).ok() == Some(ct),
                            // Unprivileged console daemon observing an elevated FG process:
                            // `ACCESS_DENIED` confirms the PID still exists; any other error
                            // (e.g. `ERROR_INVALID_PARAMETER`) means it exited (`B06-R1`).
                            None => match query_process_creation_time(pid) {
                                Ok(_) => true,
                                Err(err) => err.is_access_denied(),
                            },
                        };
                    if identity_ok {
                        relayed_fg = Some(pid);
                    } else {
                        // B06: Immediately discard expired, exited, or PID-recycled foreground state!
                        guard.relayed_foreground = None;
                    }
                }
            }

            let mut tick_opts = SampleOptions::governor_with_restraints(
                !opts.no_gpu,
                runtime.has_any_active_governance(),
            );
            tick_opts.foreground_pid_override = relayed_fg;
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
        drop(runtime_guard);
    });

    // Wait for governor worker thread to confirm collector + runtime initialization before reporting RUNNING.
    match init_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => {
            if let Some(rep) = scm_reporter {
                if let Err(err) = rep.report_running() {
                    stop.store(true, Ordering::Release);
                    notify_wake(&wake_signal);
                    let _ = gov_thread.join();
                    return Err(
                        format!("SCM SetServiceStatus(SERVICE_RUNNING) failed: {err}").into(),
                    );
                }
            }
        }
        Ok(Err(err)) => {
            stop.store(true, Ordering::Release);
            notify_wake(&wake_signal);
            let _ = gov_thread.join();
            return Err(format!("Governor worker initialization failed: {err}").into());
        }
        Err(err) => {
            stop.store(true, Ordering::Release);
            notify_wake(&wake_signal);
            let _ = gov_thread.join();
            return Err(format!("Governor worker timed out during init: {err}").into());
        }
    }

    let fg_stop = Arc::clone(&stop);
    let fg_shared = Arc::clone(&shared);
    let fg_wake = Arc::clone(&wake_signal);
    let fg_thread = thread::spawn(move || {
        while !fg_stop.load(Ordering::Acquire) {
            let s_ref = Arc::clone(&fg_shared);
            let st_ref = Arc::clone(&fg_stop);
            let w_ref = Arc::clone(&fg_wake);
            let res = fg_pipe_server.accept_one(|req_bytes| {
                handle_fg_relay_payload(req_bytes, &s_ref, &st_ref, &w_ref)
            });
            if res.is_err() && fg_stop.load(Ordering::Acquire) {
                break;
            }
        }
    });

    while !stop.load(Ordering::Acquire) {
        let allow_ipc_stop = opts.allow_ipc_stop;
        let stop_ref = Arc::clone(&stop);
        let shared_ref = Arc::clone(&shared);
        let wake_ref = Arc::clone(&wake_signal);
        let res = pipe_server.accept_one(|req_bytes| {
            handle_ipc_payload(req_bytes, &shared_ref, &stop_ref, &wake_ref, allow_ipc_stop)
        });
        if res.is_err() && stop.load(Ordering::Acquire) {
            break;
        }
    }

    stop.store(true, Ordering::Release);
    notify_wake(&wake_signal);
    let _ = pipe_request(&fg_pipe_name, br#"{"cmd":"__wake_stop"}"#, 500);
    let _ = fg_thread.join();
    let _ = gov_thread.join();
    Ok(())
}

fn notify_wake(wake_signal: &Arc<(Mutex<u64>, Condvar)>) {
    let (lock, cv) = &**wake_signal;
    if let Ok(mut seq) = lock.lock() {
        *seq = seq.wrapping_add(1);
        cv.notify_all();
    }
}

fn apply_foreground_update(
    req: &Value,
    shared: &Arc<Mutex<DaemonSharedState>>,
    wake_signal: &Arc<(Mutex<u64>, Condvar)>,
) -> Value {
    match req.get("pid") {
        Some(Value::Null) | None => match shared.lock() {
            Ok(mut st) => {
                st.relayed_foreground = None;
                notify_wake(wake_signal);
                json!({"ok": true, "foreground_pid": Value::Null})
            }
            Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
        },
        Some(v) => match v.as_u64().and_then(|p| u32::try_from(p).ok()) {
            Some(0) => match shared.lock() {
                Ok(mut st) => {
                    st.relayed_foreground = None;
                    notify_wake(wake_signal);
                    json!({"ok": true, "foreground_pid": Value::Null})
                }
                Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
            },
            Some(pid) => {
                // B06-R1: Treat missing/zero/negative client `creation_time_100ns` as `None`
                // (never sentinel `0`), verify non-zero client timestamps against live kernel
                // state, and anchor the privileged service's own live `creation_time_100ns` on
                // receipt so elevated foreground windows stay protected AND recycled PIDs fail!
                let client_ct = req
                    .get("creation_time_100ns")
                    .and_then(|v| v.as_i64())
                    .filter(|&ct| ct > 0);
                let live_ct = query_process_creation_time(pid).ok().filter(|&ct| ct > 0);
                if let (Some(c), Some(l)) = (client_ct, live_ct) {
                    if c != l {
                        if let Ok(mut st) = shared.lock() {
                            st.relayed_foreground = None;
                        }
                        return json!({
                            "ok": false,
                            "error": "foreground process identity mismatch (PID exited or recycled)",
                        });
                    }
                }
                let verified_ct = client_ct.or(live_ct);
                match shared.lock() {
                    Ok(mut st) => {
                        st.relayed_foreground = Some((pid, verified_ct, Instant::now()));
                        notify_wake(wake_signal);
                        json!({"ok": true, "foreground_pid": pid, "creation_time_100ns": verified_ct})
                    }
                    Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
                }
            }
            None => json!({"ok": false, "error": "invalid `pid` (expected u32 or null)"}),
        },
    }
}

/// Strictly least-privilege IPC handler for the Session-1 foreground relay pipe (`<pipe>-fg`).
/// ONLY accepts `ping`, `__wake_stop`, and `set_foreground_pid` (`B05`).
fn handle_fg_relay_payload(
    req_bytes: &[u8],
    shared: &Arc<Mutex<DaemonSharedState>>,
    stop: &Arc<AtomicBool>,
    wake_signal: &Arc<(Mutex<u64>, Condvar)>,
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
        "ping" => {
            json!({"ok": true, "service": "taskgov-rs", "pipe_role": "foreground_relay", "version": env!("CARGO_PKG_VERSION")})
        }
        "set_foreground_pid" => apply_foreground_update(&req, shared, wake_signal),
        other => json!({
            "ok": false,
            "error": format!("command `{other}` is not permitted on the least-privilege foreground relay pipe")
        }),
    };
    serde_json::to_vec(&resp).unwrap_or_default()
}

fn handle_ipc_payload(
    req_bytes: &[u8],
    shared: &Arc<Mutex<DaemonSharedState>>,
    stop: &Arc<AtomicBool>,
    wake_signal: &Arc<(Mutex<u64>, Condvar)>,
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
        "ping" => {
            json!({"ok": true, "service": "taskgov-rs", "version": env!("CARGO_PKG_VERSION")})
        }
        "stop" => {
            if allow_ipc_stop {
                stop.store(true, Ordering::Release);
                notify_wake(wake_signal);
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
        "set_foreground_pid" => apply_foreground_update(&req, shared, wake_signal),
        "set_dry_run" => match req.get("dry_run").and_then(|v| v.as_bool()) {
            Some(flag) => match shared.lock() {
                Ok(mut st) => {
                    st.pending_dry_run_change = Some(flag);
                    notify_wake(wake_signal);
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

/// Runs an event-driven Session-1 interactive desktop relay that listens to Win32
/// `EVENT_SYSTEM_FOREGROUND` via `SetWinEventHook`, revalidates live foreground identity
/// (`pid + creation_time_100ns`) on every change and 4s heartbeat, supports explicit `null`
/// clearing, and requires IPC `ok == true` before recording delivery (`B05`, `B06`).
fn run_foreground_relay(pipe: &str) -> Result<(), Box<dyn std::error::Error>> {
    let watcher = ForegroundEventWatcher::start()?;
    let ctrl_c = install_ctrl_c_flag();
    println!("TaskGov-RS Session-1 Foreground Relay -> `{pipe}` (Ctrl+C to stop)");

    let mut last_seq = watcher.sequence();
    let mut last_acked: Option<Option<(u32, Option<i64>)>> = None;
    let mut last_heartbeat = Instant::now() - Duration::from_secs(10);
    let mut last_err_log = Instant::now() - Duration::from_secs(30);

    while !ctrl_c.load(Ordering::Acquire) {
        let current = watcher.query_verified_foreground();
        let needs_push = last_acked != Some(current)
            || (current.is_some() && last_heartbeat.elapsed() >= Duration::from_secs(4));
        if needs_push {
            let payload = match current {
                Some((pid, ct)) => json!({
                    "cmd": "set_foreground_pid",
                    "pid": pid,
                    "creation_time_100ns": ct,
                }),
                None => json!({
                    "cmd": "set_foreground_pid",
                    "pid": Value::Null,
                }),
            };
            match query_daemon_pipe(pipe, payload) {
                Ok(resp) if resp.get("ok").and_then(|v| v.as_bool()) == Some(true) => {
                    last_acked = Some(current);
                    last_heartbeat = Instant::now();
                }
                Ok(resp) => {
                    if last_err_log.elapsed() >= Duration::from_secs(5) {
                        eprintln!("[taskgov-relay] daemon rejected foreground update: {resp}");
                        last_err_log = Instant::now();
                    }
                }
                Err(err) => {
                    if last_err_log.elapsed() >= Duration::from_secs(5) {
                        eprintln!("[taskgov-relay] failed to reach `{pipe}`: {err}");
                        last_err_log = Instant::now();
                    }
                }
            }
        }
        let (next_seq, _changed) = watcher.wait_for_change(last_seq, Duration::from_millis(500));
        last_seq = next_seq;
    }
    Ok(())
}
