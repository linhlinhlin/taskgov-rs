//! Thin-client Named Pipe IPC request helpers for `wtm tui`, `wtm gui`, and `wtm web`
//! (`#![forbid(unsafe_code)]`).

use serde_json::{json, Value};
use taskgov_core::{HandleSummary, PortEntry};
use taskgov_policy::{ManualActionKind, ManualActionResult};
use taskgov_sys::pipe_request;

use crate::service_host::query_daemon_pipe;
use crate::service_ipc::ServiceTuiState;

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
