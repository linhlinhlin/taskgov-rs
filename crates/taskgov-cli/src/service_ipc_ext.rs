//! Extended administrative IPC handlers & thin-client helpers (`#![forbid(unsafe_code)]`)
//! for Wait-Chain / All-Thread States inspection, Startup Apps, Windows Services, and CPU Affinity.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use taskgov_core::{
    control_service, inspect_process_wait_detail, snapshot_startup_apps, snapshot_windows_services,
    toggle_startup_app, ProcessWaitDetail, StartupAppEntry, WindowsServiceEntry,
};
use taskgov_policy::{ManualActionKind, ManualActionResult};

use crate::service_host::{query_daemon_pipe, DaemonSharedState, PendingManualAction};
use crate::service_ipc::notify_wake;

pub(crate) fn parse_optional_ct(req: &Value) -> Result<Option<i64>, &'static str> {
    match req.get("expected_creation_time_100ns") {
        None | Some(Value::Null) => match req.get("creation_time_str") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => s
                .trim()
                .parse::<i64>()
                .map(Some)
                .map_err(|_| "invalid `creation_time_str` (expected i64 string)"),
            Some(_) => Err("invalid `creation_time_str` (expected non-empty string)"),
        },
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or("invalid `expected_creation_time_100ns` (expected i64)"),
    }
}

pub(crate) fn handle_extended_ipc_command(
    cmd: &str,
    req: &Value,
    shared: &Arc<Mutex<DaemonSharedState>>,
    stop: &Arc<AtomicBool>,
    wake_signal: &Arc<(Mutex<u64>, Condvar)>,
) -> Option<Value> {
    match cmd {
        "inspect_wait_chain" => Some(handle_inspect_wait_chain(req, shared)),
        "startup_apps" => Some(json!({"ok": true, "startup": snapshot_startup_apps()})),
        "toggle_startup" => Some(handle_toggle_startup(req)),
        "services" => Some(match snapshot_windows_services() {
            Ok(list) => json!({"ok": true, "services": list}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }),
        "service_action" => Some(handle_service_action(req)),
        "set_affinity" => Some(handle_set_affinity_request(req, shared, stop, wake_signal)),
        _ => None,
    }
}

fn handle_inspect_wait_chain(req: &Value, shared: &Arc<Mutex<DaemonSharedState>>) -> Value {
    let Some(pid) = req
        .get("pid")
        .and_then(|v| v.as_u64())
        .and_then(|p| u32::try_from(p).ok())
    else {
        return json!({"ok": false, "error": "missing valid u32 `pid`"});
    };
    let expected_ct = match parse_optional_ct(req) {
        Ok(ct) => ct,
        Err(msg) => return json!({"ok": false, "error": msg}),
    };
    let include_com = req
        .get("include_com")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let proc_name = shared
        .lock()
        .ok()
        .and_then(|st| {
            st.latest_snapshot.as_ref().and_then(|s| {
                s.processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .map(|p| p.name.clone())
            })
        })
        .unwrap_or_else(|| format!("PID {pid}"));
    match inspect_process_wait_detail(pid, expected_ct, &proc_name, include_com) {
        Ok(detail) => json!({"ok": true, "wait_detail": detail}),
        Err(e) => json!({
            "ok": false,
            "code": if e.is_identity_mismatch() { "identity_mismatch" } else if e.is_access_denied() { "access_denied" } else { "os_error" },
            "error": e.to_string(),
        }),
    }
}

fn handle_toggle_startup(req: &Value) -> Value {
    let Some(scope) = req.get("scope").and_then(|v| v.as_str()) else {
        return json!({"ok": false, "error": "missing `scope`"});
    };
    let Some(name) = req.get("name").and_then(|v| v.as_str()) else {
        return json!({"ok": false, "error": "missing `name`"});
    };
    let Some(enabled) = req.get("enabled").and_then(|v| v.as_bool()) else {
        return json!({"ok": false, "error": "missing boolean `enabled`"});
    };
    match toggle_startup_app(scope, name, enabled) {
        Ok(()) => json!({"ok": true, "scope": scope, "name": name, "enabled": enabled}),
        Err(e) => json!({
            "ok": false,
            "code": if e.is_access_denied() { "access_denied" } else { "os_error" },
            "error": e.to_string(),
        }),
    }
}

fn handle_service_action(req: &Value) -> Value {
    let Some(service_name) = req.get("service_name").and_then(|v| v.as_str()) else {
        return json!({"ok": false, "error": "missing `service_name`"});
    };
    let Some(action) = req.get("action").and_then(|v| v.as_str()) else {
        return json!({"ok": false, "error": "missing `action` (`start`|`stop`|`restart`)"});
    };
    match control_service(service_name, action) {
        Ok(state) => {
            json!({"ok": true, "service_name": service_name, "action": action, "state": state})
        }
        Err(e) => json!({
            "ok": false,
            "code": if e.is_access_denied() { "access_denied" } else { "os_error" },
            "error": e.to_string(),
        }),
    }
}

/// Parses a non-zero 64-bit CPU affinity mask from `mask_hex` (`"0x..."`), `mask_str`, or numeric `mask`.
pub(crate) fn parse_affinity_mask_value(req: &Value) -> Option<u64> {
    if let Some(s) = req.get("mask_hex").and_then(|v| v.as_str()) {
        let trimmed = s.trim();
        let hex = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        return u64::from_str_radix(hex, 16).ok().filter(|&m| m > 0);
    }
    if let Some(s) = req.get("mask_str").and_then(|v| v.as_str()) {
        let trimmed = s.trim();
        let parsed = if let Some(hex) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            u64::from_str_radix(hex, 16).ok()
        } else {
            trimmed.parse::<u64>().ok()
        };
        return parsed.filter(|&m| m > 0);
    }
    req.get("mask").and_then(|v| v.as_u64()).filter(|&m| m > 0)
}

fn handle_set_affinity_request(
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
    let Some(mask) = parse_affinity_mask_value(req) else {
        return json!({"ok": false, "error": "missing non-zero u64 `mask` or `mask_hex`"});
    };
    let expected_ct = match parse_optional_ct(req) {
        Ok(ct) => ct,
        Err(msg) => return json!({"ok": false, "error": msg}),
    };
    let (tx, rx) = std::sync::mpsc::sync_channel::<ManualActionResult>(1);
    let req_id = {
        let Ok(mut st) = shared.lock() else {
            return json!({"ok": false, "error": "daemon state poisoned"});
        };
        if st.pending_manual_action.is_some() {
            return json!({"ok": false, "error": "another manual process action is already running"});
        }
        st.next_manual_req_id = st.next_manual_req_id.wrapping_add(1);
        let id = st.next_manual_req_id;
        st.pending_manual_action = Some(PendingManualAction {
            req_id: id,
            pid,
            expected_creation_time_100ns: expected_ct,
            action: ManualActionKind::Restrain,
            affinity_mask: Some(mask),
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
            json!({"ok": false, "error": "daemon timed out setting CPU affinity"})
        }
    }
}

pub fn fetch_wait_detail(
    pipe_name: &str,
    pid: u32,
    expected_ct: Option<i64>,
    include_com: bool,
) -> Result<ProcessWaitDetail, String> {
    fetch_wait_detail_coded(pipe_name, pid, expected_ct, include_com).map_err(|(_, msg)| msg)
}

pub fn fetch_wait_detail_coded(
    pipe_name: &str,
    pid: u32,
    expected_ct: Option<i64>,
    include_com: bool,
) -> Result<ProcessWaitDetail, (Option<String>, String)> {
    let mut payload = json!({"cmd": "inspect_wait_chain", "pid": pid, "include_com": include_com});
    if let Some(ct) = expected_ct {
        payload["expected_creation_time_100ns"] = json!(ct);
    }
    let val = query_daemon_pipe(pipe_name, payload).map_err(|e| (None, e.to_string()))?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let code = val
            .get("code")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("wait chain query failed")
            .to_string();
        return Err((code, msg));
    }
    serde_json::from_value(val["wait_detail"].clone()).map_err(|e| (None, e.to_string()))
}

pub fn fetch_startup_apps(pipe_name: &str) -> Result<Vec<StartupAppEntry>, String> {
    let val =
        query_daemon_pipe(pipe_name, json!({"cmd": "startup_apps"})).map_err(|e| e.to_string())?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err("startup_apps failed".into());
    }
    serde_json::from_value(val["startup"].clone()).map_err(|e| e.to_string())
}

pub fn request_toggle_startup(
    pipe_name: &str,
    scope: &str,
    name: &str,
    enabled: bool,
) -> Result<(), String> {
    request_toggle_startup_coded(pipe_name, scope, name, enabled).map_err(|(_, msg)| msg)
}

pub fn request_toggle_startup_coded(
    pipe_name: &str,
    scope: &str,
    name: &str,
    enabled: bool,
) -> Result<(), (Option<String>, String)> {
    let val = query_daemon_pipe(
        pipe_name,
        json!({"cmd": "toggle_startup", "scope": scope, "name": name, "enabled": enabled}),
    )
    .map_err(|e| (None, e.to_string()))?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        let code = val
            .get("code")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("toggle_startup rejected")
            .to_string();
        Err((code, msg))
    }
}

pub fn fetch_windows_services(pipe_name: &str) -> Result<Vec<WindowsServiceEntry>, String> {
    let val =
        query_daemon_pipe(pipe_name, json!({"cmd": "services"})).map_err(|e| e.to_string())?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err("services query failed".into());
    }
    serde_json::from_value(val["services"].clone()).map_err(|e| e.to_string())
}

pub fn request_service_action(
    pipe_name: &str,
    service_name: &str,
    action: &str,
) -> Result<String, String> {
    request_service_action_coded(pipe_name, service_name, action).map_err(|(_, msg)| msg)
}

pub fn request_service_action_coded(
    pipe_name: &str,
    service_name: &str,
    action: &str,
) -> Result<String, (Option<String>, String)> {
    let val = query_daemon_pipe(
        pipe_name,
        json!({"cmd": "service_action", "service_name": service_name, "action": action}),
    )
    .map_err(|e| (None, e.to_string()))?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(val
            .get("state")
            .and_then(|v| v.as_str())
            .unwrap_or("Updated")
            .to_string())
    } else {
        let code = val
            .get("code")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("service_action rejected")
            .to_string();
        Err((code, msg))
    }
}

pub fn request_set_affinity(
    pipe_name: &str,
    pid: u32,
    expected_ct: Option<i64>,
    mask: u64,
) -> Result<ManualActionResult, String> {
    let mut payload =
        json!({"cmd": "set_affinity", "pid": pid, "mask": mask, "mask_hex": format!("0x{mask:X}")});
    if let Some(ct) = expected_ct {
        payload["expected_creation_time_100ns"] = json!(ct);
    }
    let val = query_daemon_pipe(pipe_name, payload).map_err(|e| e.to_string())?;
    if let Ok(parsed) = serde_json::from_value::<ManualActionResult>(val.clone()) {
        return Ok(parsed);
    }
    Err(val
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("set_affinity rejected")
        .to_string())
}
