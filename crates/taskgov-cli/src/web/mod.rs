//! Zero-dependency local loopback Web Dashboard server (`wtm web`, `#![forbid(unsafe_code)]`).
//!
//! Attaches cleanly as a thin client to a running `wtm service` over Named Pipe IPC (or falls
//! back to a bounded local standalone collector/governor) and serves a single-file offline-capable
//! matte-obsidian dot-matrix dashboard built on `googlechrome/modern-web-guidance` & `taste-skill`.

mod api_ext;
mod assets;
mod http;
mod png;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use taskgov_core::{SampleOptions, SystemCollector, SystemSnapshot};
use taskgov_policy::{GovernorConfig, GovernorRuntime, ManualActionKind};
use taskgov_sys::{
    extract_exe_icon_rgba, install_ctrl_c_flag, open_file_location, query_exe_file_description,
    query_process_image_path, query_self_metrics,
};

use self::assets::resolve_asset;
use self::http::{
    parse_loopback_bind, read_http_request, verify_loopback_request, write_http_response,
    write_http_response_cached, HttpRequest,
};
use self::png::{encode_fallback_icon_png, encode_rgba_png};
use crate::format::unix_now_ms;
use crate::service_ipc::{
    fetch_inspect_handles, fetch_ports, fetch_tui_state, probe_service_pipe,
    request_process_action, request_restore_all, request_set_dry_run,
};

/// Startup options for `wtm web`.
#[derive(Debug, Clone)]
pub struct WebOptions {
    pub bind: String,
    pub pipe: String,
    pub config: Option<PathBuf>,
    pub enforce: bool,
    pub no_gpu: bool,
    pub standalone: bool,
    pub max_requests: usize,
    pub welcome: bool,
}

/// Bounded FIFO PNG cache (`<= 64` entries) for `GET /api/icon?pid=<pid>`.
struct WebIconCache {
    pngs: HashMap<String, Option<Vec<u8>>>,
    order: Vec<String>,
    fallback: Vec<u8>,
}

impl Default for WebIconCache {
    fn default() -> Self {
        Self {
            pngs: HashMap::new(),
            order: Vec::new(),
            fallback: encode_fallback_icon_png(),
        }
    }
}

impl WebIconCache {
    fn icon_or_fallback_for_pid(&mut self, pid: u32) -> Vec<u8> {
        let Some(path) = query_process_image_path(pid) else {
            return self.fallback.clone();
        };
        let key = path.to_ascii_lowercase();
        if let Some(cached) = self.pngs.get(&key) {
            return cached.clone().unwrap_or_else(|| self.fallback.clone());
        }
        if self.order.len() >= 64 {
            let old = self.order.remove(0);
            self.pngs.remove(&old);
        }
        let png = extract_exe_icon_rgba(&path, 20).and_then(|px| encode_rgba_png(20, &px));
        self.order.push(key.clone());
        self.pngs.insert(key, png.clone());
        png.unwrap_or_else(|| self.fallback.clone())
    }
}

enum WebBackend {
    ServiceClient {
        pipe: String,
    },
    Standalone {
        collector: Box<SystemCollector>,
        runtime: Box<GovernorRuntime>,
        sample_opts: SampleOptions,
        last_snap: Box<SystemSnapshot>,
        last_sample_at: Instant,
        active_restraints: usize,
        enforced_restraints: usize,
        started_at: Instant,
        tick_count: u64,
    },
}

fn creation_time_strings(snap: &SystemSnapshot) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::with_capacity(snap.processes.len());
    for p in &snap.processes {
        map.insert(
            p.identity.pid.to_string(),
            Value::String(p.identity.creation_time_100ns.to_string()),
        );
    }
    map
}

impl WebBackend {
    fn new(opts: &WebOptions) -> Result<Self, Box<dyn std::error::Error>> {
        if !opts.standalone && opts.config.is_none() && probe_service_pipe(&opts.pipe) {
            if opts.enforce {
                let _ = request_set_dry_run(&opts.pipe, false);
            }
            return Ok(Self::ServiceClient {
                pipe: opts.pipe.clone(),
            });
        }

        let mut cfg = match &opts.config {
            Some(p) => GovernorConfig::load_from_file(p)?,
            None => GovernorConfig::default_recommended(),
        };
        if opts.enforce {
            cfg.dry_run = false;
        }
        let mut collector = SystemCollector::new(120)?;
        collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
        let topo = collector.cpu_topology().clone();
        let runtime = GovernorRuntime::new(cfg, &topo, 128);
        let sample_opts = SampleOptions::governor_diagnostic(!opts.no_gpu, false);
        let _ = collector.sample_with_options(sample_opts)?;
        std::thread::sleep(Duration::from_millis(120));
        let last_snap = collector.sample_with_options(sample_opts)?;

        Ok(Self::Standalone {
            collector: Box::new(collector),
            runtime: Box::new(runtime),
            sample_opts,
            last_snap: Box::new(last_snap),
            last_sample_at: Instant::now(),
            active_restraints: 0,
            enforced_restraints: 0,
            started_at: Instant::now(),
            tick_count: 1,
        })
    }

    fn mode_label(&self) -> &'static str {
        match self {
            Self::ServiceClient { .. } => "service_ipc",
            Self::Standalone { .. } => "standalone",
        }
    }

    fn state_json(&mut self) -> Value {
        let web_rss = query_self_metrics()
            .map(|m| m.working_set_bytes)
            .unwrap_or(0);
        match self {
            Self::ServiceClient { pipe } => match fetch_tui_state(pipe) {
                Ok(st) => {
                    let creation_times = creation_time_strings(&st.snapshot);
                    json!({
                        "ok": true,
                        "mode": "service_ipc",
                        "connected": true,
                        "web_rss_bytes": web_rss,
                        "uptime_secs": st.uptime_secs,
                        "tick_count": st.tick_count,
                        "dry_run": st.dry_run,
                        "active_restraints": st.active_restraints,
                        "enforced_restraints": st.enforced_restraints,
                        "manual_restrained_pids": st.manual_restrained_pids,
                        "topology": st.topology,
                        "snapshot": st.snapshot,
                        "creation_times": creation_times,
                        "history": st.history,
                        "decisions": st.decisions,
                    })
                }
                Err(err) => json!({
                    "ok": false,
                    "mode": "service_ipc",
                    "connected": false,
                    "error": err,
                }),
            },
            Self::Standalone {
                collector,
                runtime,
                sample_opts,
                last_snap,
                last_sample_at,
                active_restraints,
                enforced_restraints,
                started_at,
                tick_count,
            } => {
                if last_sample_at.elapsed() >= Duration::from_millis(450) {
                    let opts = SampleOptions::governor_diagnostic(
                        sample_opts.include_gpu,
                        runtime.has_any_active_governance(),
                    );
                    if let Ok(snap) = collector.sample_with_options(opts) {
                        let topo = collector.cpu_topology().clone();
                        let sum = runtime.process_tick(&snap, &topo);
                        *active_restraints = sum.active_restraints;
                        *enforced_restraints = sum.enforced_restraints;
                        **last_snap = snap;
                        *last_sample_at = Instant::now();
                        *tick_count += 1;
                    }
                }
                let hist: Vec<_> = collector.history().iter().copied().collect();
                let mut decs: Vec<_> = runtime.decision_log().iter().cloned().collect();
                decs.reverse();
                let creation_times = creation_time_strings(last_snap);
                json!({
                    "ok": true,
                    "mode": "standalone",
                    "connected": true,
                    "web_rss_bytes": web_rss,
                    "uptime_secs": started_at.elapsed().as_secs(),
                    "tick_count": *tick_count,
                    "dry_run": runtime.config().dry_run,
                    "active_restraints": *active_restraints,
                    "enforced_restraints": *enforced_restraints,
                    "manual_restrained_pids": runtime.manual_restrained_pids(),
                    "topology": collector.cpu_topology(),
                    "snapshot": last_snap,
                    "creation_times": creation_times,
                    "history": hist,
                    "decisions": decs,
                })
            }
        }
    }

    fn ports_json(&mut self) -> Value {
        match self {
            Self::ServiceClient { pipe } => match fetch_ports(pipe) {
                Ok(ports) => json!({"ok": true, "ports": ports}),
                Err(err) => json!({"ok": false, "error": err}),
            },
            Self::Standalone {
                collector,
                last_snap,
                ..
            } => match collector.snapshot_ports(&last_snap.processes) {
                Ok(mut ports) => {
                    ports.truncate(1500);
                    json!({"ok": true, "ports": ports})
                }
                Err(err) => json!({"ok": false, "error": err.to_string()}),
            },
        }
    }

    fn inspect_json(&mut self, pid: u32) -> Value {
        match self {
            Self::ServiceClient { pipe } => {
                let state = fetch_tui_state(pipe).ok();
                let is_manually_restrained = state
                    .as_ref()
                    .is_some_and(|st| st.manual_restrained_pids.contains(&pid));
                let mut proc_info = state.and_then(|st| {
                    st.snapshot
                        .processes
                        .into_iter()
                        .find(|p| p.identity.pid == pid)
                });
                if let Some(ref mut p) = proc_info {
                    if p.image_path.is_none() {
                        p.image_path = query_process_image_path(pid);
                    }
                }
                let file_description = proc_info
                    .as_ref()
                    .and_then(|p| p.image_path.as_deref())
                    .and_then(query_exe_file_description);
                let creation_time_str = proc_info
                    .as_ref()
                    .map(|p| p.identity.creation_time_100ns.to_string());
                let handles = fetch_inspect_handles(pipe, pid).ok();
                json!({
                    "ok": proc_info.is_some() || handles.is_some(),
                    "pid": pid,
                    "creation_time_str": creation_time_str,
                    "is_manually_restrained": is_manually_restrained,
                    "file_description": file_description,
                    "process": proc_info,
                    "handles": handles,
                })
            }
            Self::Standalone {
                collector,
                runtime,
                last_snap,
                ..
            } => {
                let mut proc_info = last_snap
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .cloned();
                if let Some(ref mut p) = proc_info {
                    if p.image_path.is_none() {
                        p.image_path = query_process_image_path(pid);
                    }
                }
                let file_description = proc_info
                    .as_ref()
                    .and_then(|p| p.image_path.as_deref())
                    .and_then(query_exe_file_description);
                let creation_time_str = proc_info
                    .as_ref()
                    .map(|p| p.identity.creation_time_100ns.to_string());
                let handles = collector.inspect_process_handles(pid, 12).ok();
                json!({
                    "ok": proc_info.is_some() || handles.is_some(),
                    "pid": pid,
                    "creation_time_str": creation_time_str,
                    "is_manually_restrained": runtime.is_manually_restrained_pid(pid),
                    "file_description": file_description,
                    "process": proc_info,
                    "handles": handles,
                })
            }
        }
    }

    fn set_dry_run(&mut self, dry_run: bool) -> Value {
        match self {
            Self::ServiceClient { pipe } => match request_set_dry_run(pipe, dry_run) {
                Ok(()) => json!({"ok": true, "dry_run": dry_run}),
                Err(err) => json!({"ok": false, "error": err}),
            },
            Self::Standalone { runtime, .. } => {
                runtime.set_dry_run(dry_run);
                json!({"ok": true, "dry_run": dry_run})
            }
        }
    }

    fn restore_all(&mut self) -> Value {
        match self {
            Self::ServiceClient { pipe } => match request_restore_all(pipe) {
                Ok(()) => json!({"ok": true, "restored": true}),
                Err(err) => json!({"ok": false, "error": err}),
            },
            Self::Standalone {
                runtime,
                active_restraints,
                enforced_restraints,
                ..
            } => {
                let res = runtime.restore_all(unix_now_ms());
                *active_restraints = runtime.active_restraint_count();
                *enforced_restraints = runtime.enforced_restraint_count();
                json!({"ok": true, "restored_count": res.len()})
            }
        }
    }

    fn process_action(
        &mut self,
        pid: u32,
        expected_ct: Option<i64>,
        action: ManualActionKind,
    ) -> Value {
        match self {
            Self::ServiceClient { pipe } => {
                match request_process_action(pipe, pid, expected_ct, action) {
                    Ok(res) => serde_json::to_value(res)
                        .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()})),
                    Err(err) => json!({"ok": false, "error": err}),
                }
            }
            Self::Standalone {
                runtime,
                last_snap,
                last_sample_at,
                active_restraints,
                enforced_restraints,
                ..
            } => {
                let res = runtime.execute_manual_action_verified(
                    pid,
                    expected_ct,
                    action,
                    Some(last_snap),
                    unix_now_ms(),
                );
                *active_restraints = runtime.active_restraint_count();
                *enforced_restraints = runtime.enforced_restraint_count();
                if res.ok {
                    // Invalidate the 450 ms resample throttle so the immediate follow-up
                    // `/api/state` and `/api/inspect` observe post-Terminate / post-Trim reality.
                    if let Some(stale) = last_sample_at.checked_sub(Duration::from_secs(5)) {
                        *last_sample_at = stale;
                    }
                }
                serde_json::to_value(res)
                    .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}))
            }
        }
    }
}

impl Drop for WebBackend {
    fn drop(&mut self) {
        if let Self::Standalone { runtime, .. } = self {
            if runtime.has_any_enforced_os_state() {
                let _ = runtime.restore_all(unix_now_ms());
            }
        }
    }
}

/// Runs the local loopback web dashboard (`wtm web`), honoring Ctrl-C cleanly so
/// `Drop for WebBackend` deterministically restores every enforced OS restraint on exit.
pub fn run_web(opts: WebOptions) -> Result<(), Box<dyn std::error::Error>> {
    let bind_addr = parse_loopback_bind(&opts.bind)?;
    let listener = TcpListener::bind(bind_addr)?;
    let local_addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let ctrl_c = install_ctrl_c_flag();

    let mut backend = WebBackend::new(&opts)?;
    let mut icon_cache = WebIconCache::default();
    let mode = backend.mode_label();

    let suffix = if opts.welcome { "?welcome=1" } else { "" };
    println!(
        "TaskGov Web Console listening at http://{local_addr}/{suffix} (mode={mode}, loopback-only)"
    );
    let mut handled: usize = 0;

    while !ctrl_c.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                handle_connection(&mut stream, local_addr, &mut backend, &mut icon_cache);
                handled += 1;
                if opts.max_requests > 0 && handled >= opts.max_requests {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
    Ok(())
}

fn handle_connection(
    stream: &mut TcpStream,
    bound_addr: std::net::SocketAddr,
    backend: &mut WebBackend,
    icon_cache: &mut WebIconCache,
) {
    let req = match read_http_request(stream) {
        Ok(r) => r,
        Err(err) => {
            let body = serde_json::to_vec(&json!({"ok": false, "error": err})).unwrap_or_default();
            write_http_response(stream, 400, "Bad Request", "application/json", &body);
            return;
        }
    };

    if let Err(err) = verify_loopback_request(&req, bound_addr) {
        let body = serde_json::to_vec(&json!({"ok": false, "error": err})).unwrap_or_default();
        write_http_response(stream, 403, "Forbidden", "application/json", &body);
        return;
    }

    route_request(stream, &req, backend, icon_cache);
}

fn route_request(
    stream: &mut TcpStream,
    req: &HttpRequest,
    backend: &mut WebBackend,
    icon_cache: &mut WebIconCache,
) {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            if let Some(asset) = resolve_asset("index.html") {
                write_http_response_cached(
                    stream,
                    200,
                    "OK",
                    asset.content_type,
                    asset.cache_control,
                    &asset.body,
                );
            } else {
                write_http_response(stream, 404, "Not Found", "text/plain", b"not found");
            }
        }
        ("GET", p) if p.starts_with("/assets/") => {
            let name = &p["/assets/".len()..];
            if let Some(asset) = resolve_asset(name) {
                write_http_response_cached(
                    stream,
                    200,
                    "OK",
                    asset.content_type,
                    asset.cache_control,
                    &asset.body,
                );
            } else {
                write_http_response(stream, 404, "Not Found", "text/plain", b"asset not found");
            }
        }
        ("GET", "/api/state") => {
            let val = backend.state_json();
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        ("GET", "/api/ports") => {
            let val = backend.ports_json();
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        ("GET", "/api/inspect") => {
            let Some(pid) = req.query.get("pid").and_then(|s| s.parse::<u32>().ok()) else {
                let bytes = serde_json::to_vec(&json!({"ok": false, "error": "invalid pid"}))
                    .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &bytes);
                return;
            };
            let val = backend.inspect_json(pid);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        ("POST", "/api/dry-run") => {
            let dry_run = serde_json::from_slice::<Value>(&req.body)
                .ok()
                .and_then(|v| v.get("dry_run").and_then(|b| b.as_bool()));
            let Some(flag) = dry_run else {
                let bytes =
                    serde_json::to_vec(&json!({"ok": false, "error": "missing boolean dry_run"}))
                        .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &bytes);
                return;
            };
            let val = backend.set_dry_run(flag);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        ("POST", "/api/restore-all") => {
            let val = backend.restore_all();
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        ("GET", "/api/icon") => {
            let Some(pid) = req.query.get("pid").and_then(|s| s.parse::<u32>().ok()) else {
                write_http_response(stream, 400, "Bad Request", "text/plain", b"invalid pid");
                return;
            };
            let bytes = icon_cache.icon_or_fallback_for_pid(pid);
            write_http_response_cached(
                stream,
                200,
                "OK",
                "image/png",
                "private, max-age=1800",
                &bytes,
            );
        }
        ("POST", "/api/open-location") => {
            let pid = serde_json::from_slice::<Value>(&req.body)
                .ok()
                .and_then(|v| v.get("pid").and_then(|p| p.as_u64()))
                .and_then(|p| u32::try_from(p).ok());
            let Some(pid) = pid else {
                let bytes = serde_json::to_vec(&json!({"ok": false, "error": "missing valid pid"}))
                    .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &bytes);
                return;
            };
            let val = match query_process_image_path(pid) {
                Some(path) => match open_file_location(&path) {
                    Ok(()) => json!({"ok": true, "path": path}),
                    Err(e) => json!({"ok": false, "error": e}),
                },
                None => {
                    json!({"ok": false, "code": "no_path", "error": "executable path unavailable"})
                }
            };
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        ("POST", "/api/process-action") => {
            let parsed = serde_json::from_slice::<Value>(&req.body).ok();
            let pid = parsed
                .as_ref()
                .and_then(|v| v.get("pid").and_then(|p| p.as_u64()))
                .and_then(|p| u32::try_from(p).ok());
            let action = parsed
                .as_ref()
                .and_then(|v| v.get("action"))
                .and_then(|a| serde_json::from_value::<ManualActionKind>(a.clone()).ok());
            let (Some(pid), Some(action)) = (pid, action) else {
                let bytes = serde_json::to_vec(
                    &json!({"ok": false, "error": "missing valid pid and action (`restrain`|`restore`|`trim`|`terminate`|`terminate_tree`|`create_dump`)"}),
                )
                .unwrap_or_default();
                write_http_response(stream, 400, "Bad Request", "application/json", &bytes);
                return;
            };
            let expected_ct = match parsed.as_ref().and_then(|v| v.get("creation_time_str")) {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => match s.trim().parse::<i64>() {
                    Ok(ct) => Some(ct),
                    Err(_) => {
                        let bytes = serde_json::to_vec(
                            &json!({"ok": false, "code": "identity_mismatch", "error": "invalid creation_time_str"}),
                        )
                        .unwrap_or_default();
                        write_http_response(stream, 400, "Bad Request", "application/json", &bytes);
                        return;
                    }
                },
                Some(_) => {
                    let bytes = serde_json::to_vec(
                        &json!({"ok": false, "code": "identity_mismatch", "error": "creation_time_str must be a non-empty integer string"}),
                    )
                    .unwrap_or_default();
                    write_http_response(stream, 400, "Bad Request", "application/json", &bytes);
                    return;
                }
            };
            let val = backend.process_action(pid, expected_ct, action);
            let bytes = serde_json::to_vec(&val).unwrap_or_default();
            write_http_response(stream, 200, "OK", "application/json", &bytes);
        }
        _ => {
            if api_ext::try_route_extended(stream, req, backend) {
                return;
            }
            let bytes =
                serde_json::to_vec(&json!({"ok": false, "error": "not found"})).unwrap_or_default();
            write_http_response(stream, 404, "Not Found", "application/json", &bytes);
        }
    }
}
