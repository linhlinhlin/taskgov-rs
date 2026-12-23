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
use taskgov_core::{
    query_cpu_topology_snapshot, CpuTopologySnapshot, SampleOptions, SystemCollector,
    SystemSnapshot, SystemTelemetrySample,
};
use taskgov_policy::{
    GovernorConfig, GovernorDecision, GovernorRuntime, ManualActionKind, ManualActionResult,
};
use taskgov_sys::{
    foreground_relay_pipe_for, install_ctrl_c_flag, install_service, pipe_request,
    query_process_creation_time, query_service_status, run_service_dispatcher,
    set_current_thread_above_normal, uninstall_service, ForegroundEventWatcher, NamedPipeServer,
    ServiceStatusReporter, DEFAULT_SERVICE_DISPLAY, SDDL_FG_RELAY_PIPE,
};

use crate::cli_args::ServiceCommands;
use crate::format::unix_now_ms;
use crate::service_ipc::{handle_fg_relay_payload, handle_ipc_payload, notify_wake};

const SERVICE_HISTORY_CAP: usize = 120;
const SERVICE_DECISION_CAP: usize = 256;

#[derive(Debug)]
pub(crate) struct PendingManualAction {
    pub(crate) req_id: u64,
    pub(crate) pid: u32,
    pub(crate) expected_creation_time_100ns: Option<i64>,
    pub(crate) action: ManualActionKind,
    pub(crate) affinity_mask: Option<u64>,
    pub(crate) reply_tx: std::sync::mpsc::SyncSender<ManualActionResult>,
}

#[derive(Debug)]
pub(crate) struct DaemonSharedState {
    pub(crate) started_at: Instant,
    pub(crate) tick_count: u64,
    pub(crate) state_rev: u64,
    pub(crate) dry_run: bool,
    pub(crate) pending_dry_run_change: Option<bool>,
    pub(crate) pending_restore_all: bool,
    pub(crate) next_manual_req_id: u64,
    pub(crate) pending_manual_action: Option<PendingManualAction>,
    /// Timestamp of the last thin-client (`tui_state`) poll so diagnostic NIC counters can be
    /// collected only when a UI is attached AND CPU is below saturation (shedding NSI stalls).
    pub(crate) last_ui_poll_at: Option<Instant>,
    /// `(pid, verified_creation_time_100ns, received_at)` pushed by Session-1 relay (`B06`).
    pub(crate) relayed_foreground: Option<(u32, Option<i64>, Instant)>,
    pub(crate) active_restraints: usize,
    pub(crate) enforced_restraints: usize,
    pub(crate) manual_restrained_pids: Vec<u32>,
    pub(crate) topology: CpuTopologySnapshot,
    pub(crate) config: GovernorConfig,
    pub(crate) latest_snapshot: Option<SystemSnapshot>,
    pub(crate) history: Vec<SystemTelemetrySample>,
    pub(crate) recent_decisions: Vec<GovernorDecision>,
    pub(crate) decision_capacity: usize,
    /// Cached serialized `"tui_state"` JSON frame keyed by `(state_rev, tick_count, dry_run)` so
    /// overlapping thin-client polls (`wtm gui`, `wtm tui`, `wtm web`) incur zero re-encoding while
    /// manual actions and `restore_all` invalidate deterministically with zero stale-cache races.
    pub(crate) cached_tui_frame: Option<(u64, u64, bool, Vec<u8>)>,
}

/// Dispatches `wtm service <run|status|query|relay|install|uninstall>`.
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
    let topo = query_cpu_topology_snapshot()?;
    let sample_opts = SampleOptions::governor_with_restraints(!opts.no_gpu, false);

    let shared = Arc::new(Mutex::new(DaemonSharedState {
        started_at: Instant::now(),
        tick_count: 0,
        state_rev: 0,
        dry_run: initial_dry,
        pending_dry_run_change: None,
        pending_restore_all: false,
        next_manual_req_id: 0,
        pending_manual_action: None,
        last_ui_poll_at: None,
        relayed_foreground: None,
        active_restraints: 0,
        enforced_restraints: 0,
        manual_restrained_pids: Vec::new(),
        topology: topo.clone(),
        config: cfg.clone(),
        latest_snapshot: None,
        history: Vec::with_capacity(SERVICE_HISTORY_CAP),
        recent_decisions: Vec::new(),
        decision_capacity: SERVICE_DECISION_CAP,
        cached_tui_frame: None,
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

        struct ClearPendingManualGuard(Arc<Mutex<DaemonSharedState>>);
        impl Drop for ClearPendingManualGuard {
            fn drop(&mut self) {
                if let Ok(mut guard) = self.0.lock() {
                    guard.pending_manual_action = None;
                }
            }
        }
        let _clear_pending_guard = ClearPendingManualGuard(Arc::clone(&gov_shared));

        let _ = set_current_thread_above_normal();
        let mut collector = match SystemCollector::new(SERVICE_HISTORY_CAP) {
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
        let initial_history = tail_history(collector.history(), SERVICE_HISTORY_CAP);
        if let Ok(mut guard) = gov_shared.lock() {
            guard.latest_snapshot = Some(warmup);
            guard.history = initial_history;
            guard.state_rev = guard.state_rev.wrapping_add(1);
            guard.cached_tui_frame = None;
        }
        // Construct RAII-guarded GovernorRuntime BEFORE signaling readiness (`M14`, `B7`).
        let mut runtime_guard =
            ServiceRestoreGuard(GovernorRuntime::new(cfg, &topo, SERVICE_DECISION_CAP));
        let runtime = &mut runtime_guard.0;
        let _ = init_tx.send(Ok(()));
        let mut last_wake_seq = 0u64;
        let mut last_sys_cpu = 0.0f32;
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
            let mut ui_attached = false;
            let mut do_restore_all = false;
            let mut manual_req = None;
            let mut snap_for_manual = None;
            if let Ok(mut guard) = gov_shared.lock() {
                if let Some(next_dry) = guard.pending_dry_run_change.take() {
                    runtime.set_dry_run(next_dry);
                    guard.dry_run = next_dry;
                    guard.config.dry_run = next_dry;
                    guard.state_rev = guard.state_rev.wrapping_add(1);
                    guard.cached_tui_frame = None;
                }
                if guard.pending_restore_all {
                    guard.pending_restore_all = false;
                    do_restore_all = true;
                }
                if let Some(req) = guard.pending_manual_action.take() {
                    manual_req = Some(req);
                    snap_for_manual = guard.latest_snapshot.clone();
                }
                if let Some(ts) = guard.last_ui_poll_at {
                    ui_attached = ts.elapsed() <= Duration::from_secs(5);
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

            if do_restore_all {
                let _ = runtime.restore_all(unix_now_ms());
                let mut recent: Vec<GovernorDecision> =
                    runtime.decision_log().iter().cloned().collect();
                recent.reverse();
                recent.truncate(64);
                if let Ok(mut guard) = gov_shared.lock() {
                    guard.active_restraints = runtime.active_restraint_count();
                    guard.enforced_restraints = runtime.enforced_restraint_count();
                    guard.manual_restrained_pids = runtime.manual_restrained_pids();
                    guard.recent_decisions = recent;
                    guard.state_rev = guard.state_rev.wrapping_add(1);
                    guard.cached_tui_frame = None;
                }
            }
            if let Some(req) = manual_req {
                let result = if let Some(mask) = req.affinity_mask {
                    runtime.execute_manual_set_affinity_verified(
                        req.pid,
                        req.expected_creation_time_100ns,
                        mask,
                        snap_for_manual.as_ref(),
                        unix_now_ms(),
                    )
                } else {
                    runtime.execute_manual_action_verified(
                        req.pid,
                        req.expected_creation_time_100ns,
                        req.action,
                        snap_for_manual.as_ref(),
                        unix_now_ms(),
                    )
                };
                let mut recent: Vec<GovernorDecision> =
                    runtime.decision_log().iter().cloned().collect();
                recent.reverse();
                recent.truncate(64);
                if let Ok(mut guard) = gov_shared.lock() {
                    guard.active_restraints = runtime.active_restraint_count();
                    guard.enforced_restraints = runtime.enforced_restraint_count();
                    guard.manual_restrained_pids = runtime.manual_restrained_pids();
                    guard.recent_decisions = recent;
                    guard.state_rev = guard.state_rev.wrapping_add(1);
                    guard.cached_tui_frame = None;
                }
                let _ = req.reply_tx.send(result);
            }

            let mut tick_opts = SampleOptions::governor_with_restraints(
                !opts.no_gpu,
                runtime.has_any_active_governance(),
            );
            // Adaptive diagnostic NIC polling: expose live Network RX/TX sparklines to attached
            // thin UI clients (`wtm tui` / `wtm gui`) during normal load, while load-shedding
            // `GetIfTable2` above 85% CPU so NSI can NEVER stall the governor control loop.
            tick_opts.include_network = ui_attached && last_sys_cpu < 85.0;
            tick_opts.foreground_pid_override = relayed_fg;
            if let Ok(snap) = collector.sample_with_options(tick_opts) {
                last_sys_cpu = snap.sample.total_cpu_percent;
                let summary = runtime.process_tick(&snap, &topo);
                let mut recent: Vec<GovernorDecision> =
                    runtime.decision_log().iter().cloned().collect();
                recent.reverse();
                recent.truncate(64);
                let hist = tail_history(collector.history(), SERVICE_HISTORY_CAP);
                if let Ok(mut guard) = gov_shared.lock() {
                    guard.tick_count = guard.tick_count.saturating_add(1);
                    guard.state_rev = guard.state_rev.wrapping_add(1);
                    guard.dry_run = summary.dry_run;
                    guard.config.dry_run = summary.dry_run;
                    guard.active_restraints = summary.active_restraints;
                    guard.enforced_restraints = summary.enforced_restraints;
                    guard.manual_restrained_pids = runtime.manual_restrained_pids();
                    guard.latest_snapshot = Some(snap);
                    guard.history = hist;
                    guard.recent_decisions = recent;
                    guard.cached_tui_frame = None;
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

fn tail_history(
    ring: &taskgov_core::RingBuffer<SystemTelemetrySample>,
    limit: usize,
) -> Vec<SystemTelemetrySample> {
    let total = ring.len();
    let skip = total.saturating_sub(limit);
    ring.iter().skip(skip).copied().collect()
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
