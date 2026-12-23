//! Bounded local Named Pipe IPC protocol, handlers, and thin-client helpers for `wtm service`.
//!
//! Splits admin control (`\\.\pipe\taskgov-rs-v1`) from least-privilege Session-1 foreground
//! reporting (`\\.\pipe\taskgov-rs-v1-fg`) and provides typed DTOs so `wtm tui` and `wtm gui`
//! attach as zero-duplication thin clients to the running 24/7 Service.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use taskgov_core::model::{format_protocol, format_tcp_state};
use taskgov_core::{
    CpuTopologySnapshot, HandleEntry, HandleSummary, HandleTypeCount, PortEntry, ProcessSnapshot,
    SystemSnapshot, SystemTelemetrySample,
};
use taskgov_policy::{GovernorConfig, GovernorDecision, ManualActionKind, ManualActionResult};
use taskgov_sys::{
    enumerate_handles, enumerate_network_ports, pipe_request, query_object_type_names,
    query_process_creation_time, MAX_IPC_FRAME_BYTES,
};

use crate::service_host::{query_daemon_pipe, DaemonSharedState, PendingManualAction};

/// Typed snapshot payload returned by the Service `"tui_state"` IPC command for thin UI clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceTuiState {
    pub ok: bool,
    pub uptime_secs: u64,
    pub tick_count: u64,
    pub dry_run: bool,
    pub active_restraints: usize,
    pub enforced_restraints: usize,
    #[serde(default)]
    pub manual_restrained_pids: Vec<u32>,
    pub topology: CpuTopologySnapshot,
    pub config: GovernorConfig,
    pub snapshot: SystemSnapshot,
    pub history: Vec<SystemTelemetrySample>,
    pub decisions: Vec<GovernorDecision>,
    pub decision_capacity: usize,
}

pub(crate) fn notify_wake(wake_signal: &Arc<(Mutex<u64>, Condvar)>) {
    let (lock, cv) = &**wake_signal;
    if let Ok(mut seq) = lock.lock() {
        *seq = seq.wrapping_add(1);
        cv.notify_all();
    }
}

pub(crate) fn apply_foreground_update(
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
                // receipt so elevated foreground windows stay protected AND recycled PIDs fail.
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
pub(crate) fn handle_fg_relay_payload(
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

/// Administrative control & thin-client telemetry IPC handler on the primary service pipe.
pub(crate) fn handle_ipc_payload(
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
    if cmd == "tui_state" {
        return build_bounded_tui_state_frame(shared);
    }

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
        "ports" => handle_ports_query(shared),
        "inspect_handles" => handle_inspect_handles_query(&req),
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
        "restore_all" => match shared.lock() {
            Ok(mut st) => {
                st.pending_restore_all = true;
                notify_wake(wake_signal);
                json!({"ok": true, "restore_requested": true})
            }
            Err(_) => json!({"ok": false, "error": "daemon state poisoned"}),
        },
        "process_action" => handle_process_action_request(&req, shared, stop, wake_signal),
        other => {
            if let Some(ext) = crate::service_ipc_ext::handle_extended_ipc_command(
                other,
                &req,
                shared,
                stop,
                wake_signal,
            ) {
                ext
            } else {
                json!({"ok": false, "error": format!("unknown daemon command `{other}`")})
            }
        }
    };

    serde_json::to_vec(&resp).unwrap_or_default()
}

/// Zero-clone borrowing view matching [`ServiceTuiState`] wire schema exactly for fast serialization.
#[derive(Serialize)]
struct ServiceTuiStateRef<'a> {
    ok: bool,
    uptime_secs: u64,
    tick_count: u64,
    dry_run: bool,
    active_restraints: usize,
    enforced_restraints: usize,
    manual_restrained_pids: &'a [u32],
    topology: &'a CpuTopologySnapshot,
    config: &'a GovernorConfig,
    snapshot: &'a SystemSnapshot,
    history: &'a [SystemTelemetrySample],
    decisions: &'a [GovernorDecision],
    decision_capacity: usize,
}

fn build_bounded_tui_state_frame(shared: &Arc<Mutex<DaemonSharedState>>) -> Vec<u8> {
    let budget = MAX_IPC_FRAME_BYTES.saturating_sub(4_096);
    let (snap_rev, mut fallback_state) = match shared.lock() {
        Ok(mut st) => {
            st.last_ui_poll_at = Some(Instant::now());
            if let Some((cached_rev, cached_tick, cached_dry, ref bytes)) = st.cached_tui_frame {
                if cached_rev == st.state_rev
                    && cached_tick == st.tick_count
                    && cached_dry == st.dry_run
                {
                    return bytes.clone();
                }
            }
            let Some(ref snap) = st.latest_snapshot else {
                return serde_json::to_vec(
                    &json!({"ok": false, "error": "no snapshot available yet"}),
                )
                .unwrap_or_default();
            };

            debug_assert_eq!(
                st.config.dry_run, st.dry_run,
                "DaemonSharedState invariant: config.dry_run must mirror dry_run"
            );
            // Fast zero-clone serialization path: borrow directly under lock (typically < 0.2 ms)
            // and cache the resulting bytes for all thin clients polling this state revision.
            let borrowed = ServiceTuiStateRef {
                ok: true,
                uptime_secs: st.started_at.elapsed().as_secs(),
                tick_count: st.tick_count,
                dry_run: st.dry_run,
                active_restraints: st.active_restraints,
                enforced_restraints: st.enforced_restraints,
                manual_restrained_pids: &st.manual_restrained_pids,
                topology: &st.topology,
                config: &st.config,
                snapshot: snap,
                history: &st.history,
                decisions: &st.recent_decisions,
                decision_capacity: st.decision_capacity,
            };
            if let Ok(bytes) = serde_json::to_vec(&borrowed) {
                if bytes.len() <= budget {
                    st.cached_tui_frame =
                        Some((st.state_rev, st.tick_count, st.dry_run, bytes.clone()));
                    return bytes;
                }
            }

            // TigerStyle oversized-server fallback: clone only when frame exceeds IPC bound so we
            // can sort & trim outside the lock without mutating daemon state.
            let mut cfg = st.config.clone();
            cfg.dry_run = st.dry_run;
            (
                st.state_rev,
                ServiceTuiState {
                    ok: true,
                    uptime_secs: st.started_at.elapsed().as_secs(),
                    tick_count: st.tick_count,
                    dry_run: st.dry_run,
                    active_restraints: st.active_restraints,
                    enforced_restraints: st.enforced_restraints,
                    manual_restrained_pids: st.manual_restrained_pids.clone(),
                    topology: st.topology.clone(),
                    config: cfg,
                    snapshot: snap.clone(),
                    history: st.history.clone(),
                    decisions: st.recent_decisions.clone(),
                    decision_capacity: st.decision_capacity,
                },
            )
        }
        Err(_) => {
            return serde_json::to_vec(&json!({"ok": false, "error": "daemon state poisoned"}))
                .unwrap_or_default();
        }
    };

    fallback_state.snapshot.processes.sort_by(|a, b| {
        b.is_foreground
            .cmp(&a.is_foreground)
            .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
            .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
    });
    fallback_state.snapshot.processes.truncate(350);
    if fallback_state.history.len() > 60 {
        let drop_n = fallback_state.history.len() - 60;
        fallback_state.history.drain(0..drop_n);
    }
    fallback_state.decisions.truncate(32);

    let trimmed = match serde_json::to_vec(&fallback_state) {
        Ok(bytes) if bytes.len() <= budget => Ok(bytes),
        _ => {
            fallback_state.snapshot.processes.truncate(150);
            if fallback_state.history.len() > 30 {
                let drop_n = fallback_state.history.len() - 30;
                fallback_state.history.drain(0..drop_n);
            }
            match serde_json::to_vec(&fallback_state) {
                Ok(bytes) if bytes.len() <= budget => Ok(bytes),
                _ => Err(()),
            }
        }
    };

    match trimmed {
        Ok(bytes) => {
            if let Ok(mut st) = shared.lock() {
                if st.state_rev == snap_rev
                    && st.tick_count == fallback_state.tick_count
                    && st.dry_run == fallback_state.dry_run
                {
                    st.cached_tui_frame =
                        Some((st.state_rev, st.tick_count, st.dry_run, bytes.clone()));
                }
            }
            bytes
        }
        Err(()) => serde_json::to_vec(&json!({
            "ok": false,
            "error": "tui_state response exceeded MAX_IPC_FRAME_BYTES bound"
        }))
        .unwrap_or_default(),
    }
}

fn handle_ports_query(shared: &Arc<Mutex<DaemonSharedState>>) -> Value {
    let procs: Vec<ProcessSnapshot> = match shared.lock() {
        Ok(st) => st
            .latest_snapshot
            .as_ref()
            .map(|s| s.processes.clone())
            .unwrap_or_default(),
        Err(_) => return json!({"ok": false, "error": "daemon state poisoned"}),
    };
    let pid_names: HashMap<u32, &str> = procs
        .iter()
        .map(|p| (p.identity.pid, p.name.as_str()))
        .collect();

    match enumerate_network_ports() {
        Ok(raw) => {
            let mut ports: Vec<PortEntry> = raw
                .into_iter()
                .map(|r| PortEntry {
                    protocol: format_protocol(r.protocol).to_string(),
                    local_addr: r.local_addr.to_string(),
                    local_port: r.local_port,
                    remote_addr: r.remote_addr.map(|ip| ip.to_string()),
                    remote_port: r.remote_port,
                    state: r.tcp_state.map(|s| format_tcp_state(s).to_string()),
                    pid: r.pid,
                    process_name: pid_names
                        .get(&r.pid)
                        .copied()
                        .unwrap_or("<unknown>")
                        .to_string(),
                })
                .collect();
            ports.sort_by(|a, b| {
                a.local_port
                    .cmp(&b.local_port)
                    .then_with(|| a.protocol.cmp(&b.protocol))
            });
            // Keep response comfortably bounded inside `MAX_IPC_FRAME_BYTES`.
            ports.truncate(1500);
            json!({"ok": true, "ports": ports})
        }
        Err(err) => json!({"ok": false, "error": err.to_string()}),
    }
}

fn handle_inspect_handles_query(req: &Value) -> Value {
    let Some(pid) = req
        .get("pid")
        .and_then(|v| v.as_u64())
        .and_then(|p| u32::try_from(p).ok())
    else {
        return json!({"ok": false, "error": "missing valid u32 `pid`"});
    };
    let max_sample = req
        .get("sample_limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(10)
        .min(64) as usize;

    let raw = match enumerate_handles(Some(pid)) {
        Ok(r) => r,
        Err(err) => return json!({"ok": false, "error": err.to_string()}),
    };
    let type_names = query_object_type_names().unwrap_or_default();
    let total_handles = raw.len();
    let mut counts: HashMap<u16, usize> = HashMap::new();
    for entry in &raw {
        *counts.entry(entry.object_type_index).or_insert(0) += 1;
    }
    let mut by_type: Vec<HandleTypeCount> = counts
        .into_iter()
        .map(|(type_index, count)| HandleTypeCount {
            type_index,
            type_name: type_names
                .get(&type_index)
                .cloned()
                .unwrap_or_else(|| format!("Type#{type_index}")),
            count,
        })
        .collect();
    by_type.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.type_name.cmp(&b.type_name))
    });
    let sample_entries = raw
        .into_iter()
        .take(max_sample)
        .map(|h| HandleEntry {
            handle_value: h.handle_value,
            object_type_index: h.object_type_index,
            granted_access: h.granted_access,
            handle_attributes: h.handle_attributes,
        })
        .collect();
    let summary = HandleSummary {
        pid,
        total_handles,
        by_type,
        sample_entries,
    };
    json!({"ok": true, "handles": summary})
}

fn handle_process_action_request(
    req: &Value,
    shared: &Arc<Mutex<DaemonSharedState>>,
    stop: &Arc<AtomicBool>,
    wake_signal: &Arc<(Mutex<u64>, Condvar)>,
) -> Value {
    if stop.load(Ordering::Acquire) {
        return json!({"ok": false, "error": "daemon is shutting down"});
    }
    let Some(pid) = req
        .get("pid")
        .and_then(|v| v.as_u64())
        .and_then(|p| u32::try_from(p).ok())
    else {
        return json!({"ok": false, "error": "missing valid u32 `pid`"});
    };
    let Some(action) = req
        .get("action")
        .and_then(|v| serde_json::from_value::<ManualActionKind>(v.clone()).ok())
    else {
        return json!({"ok": false, "error": "missing valid `action` (`restrain`|`restore`|`trim`|`terminate`|`terminate_tree`|`create_dump`)"});
    };
    let expected_ct = match req.get("expected_creation_time_100ns") {
        None | Some(Value::Null) => match req.get("creation_time_str") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => match s.trim().parse::<i64>() {
                Ok(ct) => Some(ct),
                Err(_) => {
                    return json!({"ok": false, "error": "invalid `creation_time_str` (expected i64 string)"});
                }
            },
            Some(_) => {
                return json!({"ok": false, "error": "invalid `creation_time_str` (expected non-empty string)"});
            }
        },
        Some(v) => match v.as_i64() {
            Some(ct) => Some(ct),
            None => {
                return json!({"ok": false, "error": "invalid `expected_creation_time_100ns` (expected i64)"});
            }
        },
    };
    let (tx, rx) = std::sync::mpsc::sync_channel::<ManualActionResult>(1);
    let req_id = {
        let Ok(mut st) = shared.lock() else {
            return json!({"ok": false, "error": "daemon state poisoned"});
        };
        if stop.load(Ordering::Acquire) {
            return json!({"ok": false, "error": "daemon is shutting down"});
        }
        if st.pending_manual_action.is_some() {
            return json!({"ok": false, "error": "another manual process action is already running"});
        }
        st.next_manual_req_id = st.next_manual_req_id.wrapping_add(1);
        let id = st.next_manual_req_id;
        st.pending_manual_action = Some(PendingManualAction {
            req_id: id,
            pid,
            expected_creation_time_100ns: expected_ct,
            action,
            affinity_mask: None,
            reply_tx: tx,
        });
        id
    };
    notify_wake(wake_signal);
    match rx.recv_timeout(Duration::from_millis(1_800)) {
        Ok(res) => serde_json::to_value(res)
            .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()})),
        Err(_) => {
            if let Ok(mut st) = shared.lock() {
                if st
                    .pending_manual_action
                    .as_ref()
                    .is_some_and(|pending| pending.req_id == req_id)
                {
                    st.pending_manual_action = None;
                }
            }
            json!({"ok": false, "error": "daemon timed out executing manual process action"})
        }
    }
}

/// Fast non-blocking check whether a TaskGov-RS Service pipe is reachable.
pub fn probe_service_pipe(pipe_name: &str) -> bool {
    let Ok(resp) = pipe_request(pipe_name, br#"{"cmd":"ping"}"#, 250) else {
        return false;
    };
    serde_json::from_slice::<Value>(&resp)
        .ok()
        .map(|v| v.get("ok").and_then(|o| o.as_bool()) == Some(true))
        .unwrap_or(false)
}

/// Fetches the complete thin-client UI state from a running `wtm service` daemon.
pub fn fetch_tui_state(pipe_name: &str) -> Result<ServiceTuiState, String> {
    let resp_bytes =
        pipe_request(pipe_name, br#"{"cmd":"tui_state"}"#, 1_500).map_err(|e| e.to_string())?;
    if let Ok(state) = serde_json::from_slice::<ServiceTuiState>(&resp_bytes) {
        if state.ok {
            return Ok(state);
        }
    }
    let val: Value = serde_json::from_slice(&resp_bytes).map_err(|e| e.to_string())?;
    let err = val
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("service returned error for tui_state");
    Err(err.to_string())
}

/// Fetches live TCP/UDP endpoints enriched with process names from the Service.
pub fn fetch_ports(pipe_name: &str) -> Result<Vec<PortEntry>, String> {
    let val = query_daemon_pipe(pipe_name, json!({"cmd": "ports"})).map_err(|e| e.to_string())?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("service ports query failed")
            .to_string());
    }
    serde_json::from_value(val["ports"].clone()).map_err(|e| e.to_string())
}

/// Queries decoded kernel handle statistics for `pid` via the Service context.
pub fn fetch_inspect_handles(pipe_name: &str, pid: u32) -> Result<HandleSummary, String> {
    let val = query_daemon_pipe(
        pipe_name,
        json!({"cmd": "inspect_handles", "pid": pid, "sample_limit": 10}),
    )
    .map_err(|e| e.to_string())?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("service inspect_handles failed")
            .to_string());
    }
    serde_json::from_value(val["handles"].clone()).map_err(|e| e.to_string())
}

/// Requests a Dry-Run / Enforce mode toggle on the running 24/7 Service.
pub fn request_set_dry_run(pipe_name: &str, dry_run: bool) -> Result<(), String> {
    let val = query_daemon_pipe(pipe_name, json!({"cmd": "set_dry_run", "dry_run": dry_run}))
        .map_err(|e| e.to_string())?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("set_dry_run rejected")
            .to_string())
    }
}

/// Requests immediate `restore_all` of all enforced restraints on the running 24/7 Service.
pub fn request_restore_all(pipe_name: &str) -> Result<(), String> {
    let val =
        query_daemon_pipe(pipe_name, json!({"cmd": "restore_all"})).map_err(|e| e.to_string())?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("restore_all rejected")
            .to_string())
    }
}

/// Requests an explicit Zero-TOCTOU manual process action (`restrain`, `restore`, `trim`,
/// `terminate`) on the Service, optionally anchored to `expected_creation_time_100ns`.
pub fn request_process_action(
    pipe_name: &str,
    pid: u32,
    expected_creation_time_100ns: Option<i64>,
    action: ManualActionKind,
) -> Result<ManualActionResult, String> {
    let mut payload = json!({"cmd": "process_action", "pid": pid, "action": action});
    if let Some(ct) = expected_creation_time_100ns {
        payload["expected_creation_time_100ns"] = json!(ct);
    }
    let val = query_daemon_pipe(pipe_name, payload).map_err(|e| e.to_string())?;
    if let Ok(parsed) = serde_json::from_value::<ManualActionResult>(val.clone()) {
        return Ok(parsed);
    }
    Err(val
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("process_action rejected")
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use taskgov_core::{SampleOptions, SystemCollector};

    #[test]
    fn tui_state_frame_cache_reuses_exact_bytes_and_invalidates_on_tick_or_mode() {
        let mut collector = SystemCollector::new(8).expect("collector");
        let snap = collector
            .sample_with_options(SampleOptions::lightweight(false))
            .expect("snapshot");
        let shared = Arc::new(Mutex::new(DaemonSharedState {
            started_at: Instant::now(),
            tick_count: 7,
            state_rev: 1,
            dry_run: true,
            pending_dry_run_change: None,
            pending_restore_all: false,
            next_manual_req_id: 0,
            pending_manual_action: None,
            last_ui_poll_at: None,
            relayed_foreground: None,
            active_restraints: 0,
            enforced_restraints: 0,
            manual_restrained_pids: Vec::new(),
            topology: collector.cpu_topology().clone(),
            config: GovernorConfig::default_recommended(),
            latest_snapshot: Some(snap),
            history: collector.history().iter().copied().collect(),
            recent_decisions: Vec::new(),
            decision_capacity: 64,
            cached_tui_frame: None,
        }));

        let f1 = build_bounded_tui_state_frame(&shared);
        let parsed: ServiceTuiState = serde_json::from_slice(&f1).expect("parse cached frame");
        assert!(parsed.ok);
        assert_eq!(parsed.tick_count, 7);
        assert!(parsed.dry_run);

        let f2 = build_bounded_tui_state_frame(&shared);
        assert_eq!(f1, f2, "second poll on same tick must hit byte-exact cache");

        // Mutate key (`tick_count`) WITHOUT manually clearing `cached_tui_frame` so the cache-key
        // guard (`cached_tick == st.tick_count && cached_dry == st.dry_run`) is exercised directly.
        {
            let mut st = shared.lock().expect("lock");
            st.tick_count = 8;
        }
        let f3 = build_bounded_tui_state_frame(&shared);
        let parsed3: ServiceTuiState = serde_json::from_slice(&f3).expect("parse tick invalidated");
        assert_eq!(parsed3.tick_count, 8);
        assert!(parsed3.dry_run);
        assert_ne!(f1, f3);

        // Mutate `dry_run` WITHOUT manually clearing `cached_tui_frame` -> must invalidate again.
        {
            let mut st = shared.lock().expect("lock");
            st.dry_run = false;
            st.config.dry_run = false;
        }
        let f4 = build_bounded_tui_state_frame(&shared);
        let parsed4: ServiceTuiState = serde_json::from_slice(&f4).expect("parse mode invalidated");
        assert_eq!(parsed4.tick_count, 8);
        assert!(!parsed4.dry_run);
        assert_ne!(f3, f4);

        // Mutate `state_rev` + `manual_restrained_pids` WITHOUT changing tick_count or dry_run -> must invalidate!
        {
            let mut st = shared.lock().expect("lock");
            st.manual_restrained_pids.push(4242);
            st.state_rev = st.state_rev.wrapping_add(1);
        }
        let f5 = build_bounded_tui_state_frame(&shared);
        let parsed5: ServiceTuiState = serde_json::from_slice(&f5).expect("parse rev invalidated");
        assert_eq!(parsed5.manual_restrained_pids, vec![4242]);
        assert_ne!(f4, f5);
    }
}
