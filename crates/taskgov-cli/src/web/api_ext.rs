//! Extended loopback REST API routes (`#![forbid(unsafe_code)]`) for Wait-Chain / All-Thread
//! States inspection, Startup Apps, Windows Services, and CPU Affinity control.

use std::net::TcpStream;

use serde_json::{json, Value};
use taskgov_core::{
    control_service, inspect_process_wait_detail, snapshot_startup_apps, snapshot_windows_services,
    toggle_startup_app,
};

use super::http::{write_http_response, HttpRequest};
use super::WebBackend;
use crate::service_ipc_ext::{
    fetch_startup_apps, fetch_wait_detail_coded, fetch_windows_services, parse_affinity_mask_value,
    request_service_action_coded, request_set_affinity, request_toggle_startup_coded,
};

pub(super) fn try_route_extended(
    stream: &mut TcpStream,
    req: &HttpRequest,
    backend: &mut WebBackend,
) -> bool {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/wait-chain") => {
            let Some(pid) = req.query.get("pid").and_then(|s| s.parse::<u32>().ok()) else {
                let b = serde_json::to_vec(&json!({"ok": false, "error": "invalid pid"}))
                    .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &b);
                return true;
            };
            let expected_ct = match req.query.get("ct") {
                None => None,
                Some(s) if s.trim().is_empty() => {
                    let b = serde_json::to_vec(
                        &json!({"ok": false, "code": "identity_mismatch", "error": "empty ct"}),
                    )
                    .unwrap_or_default();
                    write_http_response(stream, 400, "Bad Request", "application/json", &b);
                    return true;
                }
                Some(s) => match s.trim().parse::<i64>() {
                    Ok(ct) => Some(ct),
                    Err(_) => {
                        let b = serde_json::to_vec(
                            &json!({"ok": false, "code": "identity_mismatch", "error": "invalid ct"}),
                        )
                        .unwrap_or_default();
                        write_http_response(stream, 400, "Bad Request", "application/json", &b);
                        return true;
                    }
                },
            };
            let include_com = req.query.get("com").map(|s| s == "1").unwrap_or(false);
            let val = backend.wait_chain_json(pid, expected_ct, include_com);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
            true
        }
        ("GET", "/api/startup") => {
            let val = backend.startup_json();
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
            true
        }
        ("POST", "/api/startup") => {
            let parsed = serde_json::from_slice::<Value>(&req.body).ok();
            let scope = parsed
                .as_ref()
                .and_then(|v| v.get("scope").and_then(|s| s.as_str()));
            let name = parsed
                .as_ref()
                .and_then(|v| v.get("name").and_then(|s| s.as_str()));
            let enabled = parsed
                .as_ref()
                .and_then(|v| v.get("enabled").and_then(|b| b.as_bool()));
            let (Some(scope), Some(name), Some(enabled)) = (scope, name, enabled) else {
                let b = serde_json::to_vec(
                    &json!({"ok": false, "error": "missing scope, name, or boolean enabled"}),
                )
                .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &b);
                return true;
            };
            let val = backend.toggle_startup_json(scope, name, enabled);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
            true
        }
        ("GET", "/api/services") => {
            let val = backend.services_json();
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
            true
        }
        ("POST", "/api/service-action") => {
            let parsed = serde_json::from_slice::<Value>(&req.body).ok();
            let svc = parsed
                .as_ref()
                .and_then(|v| v.get("service_name").and_then(|s| s.as_str()));
            let act = parsed
                .as_ref()
                .and_then(|v| v.get("action").and_then(|s| s.as_str()));
            let (Some(svc), Some(act)) = (svc, act) else {
                let b = serde_json::to_vec(
                    &json!({"ok": false, "error": "missing service_name or action"}),
                )
                .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &b);
                return true;
            };
            let val = backend.service_action_json(svc, act);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
            true
        }
        ("POST", "/api/set-affinity") => {
            let parsed = serde_json::from_slice::<Value>(&req.body).ok();
            let pid = parsed
                .as_ref()
                .and_then(|v| v.get("pid").and_then(|p| p.as_u64()))
                .and_then(|p| u32::try_from(p).ok());
            let mask = parsed.as_ref().and_then(parse_affinity_mask_value);
            let (Some(pid), Some(mask)) = (pid, mask) else {
                let b = serde_json::to_vec(
                    &json!({"ok": false, "error": "missing valid pid or non-zero mask/mask_hex"}),
                )
                .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &b);
                return true;
            };
            let expected_ct = match parsed.as_ref().and_then(|v| v.get("creation_time_str")) {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => match s.trim().parse::<i64>() {
                    Ok(ct) => Some(ct),
                    Err(_) => {
                        let b = serde_json::to_vec(
                            &json!({"ok": false, "code": "identity_mismatch", "error": "invalid creation_time_str"}),
                        )
                        .unwrap_or_default();
                        write_http_response(stream, 400, "Bad Request", "application/json", &b);
                        return true;
                    }
                },
                Some(_) => {
                    let b = serde_json::to_vec(
                        &json!({"ok": false, "code": "identity_mismatch", "error": "creation_time_str must be non-empty string"}),
                    )
                    .unwrap_or_default();
                    write_http_response(stream, 400, "Bad Request", "application/json", &b);
                    return true;
                }
            };
            let val = backend.set_affinity_json(pid, expected_ct, mask);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
            true
        }
        _ => false,
    }
}

impl WebBackend {
    pub(super) fn wait_chain_json(
        &self,
        pid: u32,
        expected_ct: Option<i64>,
        include_com: bool,
    ) -> Value {
        match self {
            Self::ServiceClient { pipe } => {
                match fetch_wait_detail_coded(pipe, pid, expected_ct, include_com) {
                    Ok(detail) => json!({"ok": true, "wait_detail": detail}),
                    Err((code, err)) => json!({
                        "ok": false,
                        "code": code.unwrap_or_else(|| "os_error".to_string()),
                        "error": err,
                    }),
                }
            }
            Self::Standalone { last_snap, .. } => {
                let proc_name = last_snap
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .map(|p| p.name.as_str())
                    .unwrap_or("Process");
                match inspect_process_wait_detail(pid, expected_ct, proc_name, include_com) {
                    Ok(detail) => json!({"ok": true, "wait_detail": detail}),
                    Err(e) => json!({
                        "ok": false,
                        "code": if e.is_identity_mismatch() { "identity_mismatch" } else if e.is_access_denied() { "access_denied" } else { "os_error" },
                        "error": e.to_string(),
                    }),
                }
            }
        }
    }

    pub(super) fn startup_json(&self) -> Value {
        match self {
            Self::ServiceClient { pipe } => match fetch_startup_apps(pipe) {
                Ok(list) => json!({"ok": true, "startup": list}),
                Err(_) => json!({"ok": true, "startup": snapshot_startup_apps()}),
            },
            Self::Standalone { .. } => json!({"ok": true, "startup": snapshot_startup_apps()}),
        }
    }

    pub(super) fn toggle_startup_json(&self, scope: &str, name: &str, enabled: bool) -> Value {
        match self {
            Self::ServiceClient { pipe } => {
                match request_toggle_startup_coded(pipe, scope, name, enabled) {
                    Ok(()) => json!({"ok": true, "scope": scope, "name": name, "enabled": enabled}),
                    Err((code, err)) => json!({
                        "ok": false,
                        "code": code.unwrap_or_else(|| "os_error".to_string()),
                        "error": err,
                    }),
                }
            }
            Self::Standalone { .. } => match toggle_startup_app(scope, name, enabled) {
                Ok(()) => json!({"ok": true, "scope": scope, "name": name, "enabled": enabled}),
                Err(e) => json!({
                    "ok": false,
                    "code": if e.is_access_denied() { "access_denied" } else { "os_error" },
                    "error": e.to_string(),
                }),
            },
        }
    }

    pub(super) fn services_json(&self) -> Value {
        match self {
            Self::ServiceClient { pipe } => match fetch_windows_services(pipe) {
                Ok(list) => json!({"ok": true, "services": list}),
                Err(err) => json!({"ok": false, "error": err}),
            },
            Self::Standalone { .. } => match snapshot_windows_services() {
                Ok(list) => json!({"ok": true, "services": list}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
        }
    }

    pub(super) fn service_action_json(&self, service_name: &str, action: &str) -> Value {
        match self {
            Self::ServiceClient { pipe } => {
                match request_service_action_coded(pipe, service_name, action) {
                    Ok(state) => {
                        json!({"ok": true, "service_name": service_name, "action": action, "state": state})
                    }
                    Err((code, err)) => json!({
                        "ok": false,
                        "code": code.unwrap_or_else(|| "os_error".to_string()),
                        "error": err,
                    }),
                }
            }
            Self::Standalone { .. } => match control_service(service_name, action) {
                Ok(state) => {
                    json!({"ok": true, "service_name": service_name, "action": action, "state": state})
                }
                Err(e) => json!({
                    "ok": false,
                    "code": if e.is_access_denied() { "access_denied" } else { "os_error" },
                    "error": e.to_string(),
                }),
            },
        }
    }

    pub(super) fn set_affinity_json(
        &mut self,
        pid: u32,
        expected_ct: Option<i64>,
        mask: u64,
    ) -> Value {
        match self {
            Self::ServiceClient { pipe } => {
                match request_set_affinity(pipe, pid, expected_ct, mask) {
                    Ok(res) => serde_json::to_value(res)
                        .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()})),
                    Err(err) => json!({"ok": false, "error": err}),
                }
            }
            Self::Standalone {
                runtime,
                last_snap,
                active_restraints,
                enforced_restraints,
                ..
            } => {
                let res = runtime.execute_manual_set_affinity_verified(
                    pid,
                    expected_ct,
                    mask,
                    Some(last_snap),
                    crate::format::unix_now_ms(),
                );
                *active_restraints = runtime.active_restraint_count();
                *enforced_restraints = runtime.enforced_restraint_count();
                serde_json::to_value(res)
                    .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}))
            }
        }
    }
}
