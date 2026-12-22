//! Local Model Context Protocol (MCP) Server over `stdio` (JSON-RPC 2.0).
//!
//! Exposes structured Windows diagnostic JSON snapshots to AI coding agents with zero
//! async runtime bloat. Runs **read-only by default**; mutating process controls require
//! explicit `--allow-control` and still strictly enforce the Windows Safe Denylist.

use std::io::{self, BufRead, BufWriter, Write};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use taskgov_core::{
    build_app_groups, build_process_tree, CoreTierDto, SampleOptions, SystemCollector,
};
use taskgov_policy::{GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    set_process_default_cpu_sets, set_process_eco_qos, set_process_priority,
    trim_process_working_set, EcoQosState, PriorityClass,
};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

pub struct McpServerState {
    collector: SystemCollector,
    config: GovernorConfig,
    allow_control: bool,
    warmed_up: bool,
}

impl McpServerState {
    pub fn new(
        config_path: Option<PathBuf>,
        allow_control: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let config = match config_path {
            Some(p) => GovernorConfig::load_from_file(&p)?,
            None => GovernorConfig::default_recommended(),
        };
        let collector = SystemCollector::new(64)?;
        Ok(Self {
            collector,
            config,
            allow_control,
            warmed_up: false,
        })
    }

    fn take_fresh_snapshot(
        &mut self,
        opts: SampleOptions,
    ) -> Result<taskgov_core::SystemSnapshot, String> {
        if !self.warmed_up {
            let _ = self
                .collector
                .sample_with_options(SampleOptions::lightweight(false))
                .map_err(|e| e.to_string())?;
            thread::sleep(Duration::from_millis(200));
            self.warmed_up = true;
        }
        self.collector
            .sample_with_options(opts)
            .map_err(|e| e.to_string())
    }

    fn tools_list(&self) -> Value {
        let mut tools = vec![
            json!({
                "name": "get_system_snapshot",
                "description": "Capture a real-time Windows system telemetry snapshot (CPU%, RAM%, Disk I/O, Network RX/TX, GPU%, Foreground PID, hybrid topology, and TaskGov-RS self KPI).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "include_gpu": { "type": "boolean", "description": "Include Windows PDH GPU utilization and memory (default: false for lowest latency)" }
                    }
                }
            }),
            json!({
                "name": "get_top_processes",
                "description": "Return top N running Windows processes (or app-grouped summary) sorted by CPU, memory, handles, or threads.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "top": { "type": "integer", "description": "Max entries to return (default: 15)" },
                        "sort": { "type": "string", "enum": ["cpu", "mem", "handles", "threads"], "description": "Sort criterion (default: cpu)" },
                        "grouped": { "type": "boolean", "description": "Group processes by executable name (default: false)" }
                    }
                }
            }),
            json!({
                "name": "get_process_tree",
                "description": "Build the PID-reuse-safe parent-child process tree sorted by aggregated subtree CPU% and memory.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "top": { "type": "integer", "description": "Max top-level roots to return (default: 10)" }
                    }
                }
            }),
            json!({
                "name": "inspect_process",
                "description": "Deep-inspect a specific Windows PID: full executable path, threads, decoded kernel handle types (File, Event, Mutant, Key, etc.), and Wait Chain Traversal deadlock/blocking diagnostics.",
                "inputSchema": {
                    "type": "object",
                    "required": ["pid"],
                    "properties": {
                        "pid": { "type": "integer", "description": "Target Windows Process ID" },
                        "handles": { "type": "boolean", "description": "Include decoded kernel handle type counts (default: true)" },
                        "wait_chain": { "type": "boolean", "description": "Include Wait Chain Traversal diagnostics (default: true)" }
                    }
                }
            }),
            json!({
                "name": "get_listening_ports",
                "description": "Enumerate TCP/UDP network endpoints mapped to owning PIDs and process names.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "listening_only": { "type": "boolean", "description": "Show only LISTENING TCP and bound UDP sockets (default: true)" },
                        "port": { "type": "integer", "description": "Optional local port filter" },
                        "pid": { "type": "integer", "description": "Optional owning PID filter" }
                    }
                }
            }),
            json!({
                "name": "get_cpu_topology",
                "description": "Inspect logical processors and hybrid P-core / E-core CPU Set IDs.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "get_governor_preview",
                "description": "Evaluate current system load against the Resource Governor policy in safe Dry-Run mode and return planned interventions without modifying any process.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
        ];

        if self.allow_control {
            tools.push(json!({
                "name": "apply_process_control",
                "description": "Apply priority, hybrid CPU Set core placement (e-cores/p-cores/all), EcoQoS, or working-set trim to a non-denylisted PID (requires --allow-control).",
                "inputSchema": {
                    "type": "object",
                    "required": ["pid"],
                    "properties": {
                        "pid": { "type": "integer" },
                        "priority": { "type": "string", "enum": ["idle", "below-normal", "normal", "above-normal", "high"] },
                        "core_tier": { "type": "string", "enum": ["e-cores", "p-cores", "all"] },
                        "eco_qos": { "type": "string", "enum": ["on", "off", "default"] },
                        "trim": { "type": "boolean" }
                    }
                }
            }));
        }

        json!({ "tools": tools })
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "get_system_snapshot" => {
                let include_gpu = args
                    .get("include_gpu")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let snap = self.take_fresh_snapshot(SampleOptions::lightweight(include_gpu))?;
                Ok(json!({
                    "sample": snap.sample,
                    "logical_cpu_count": snap.logical_cpu_count,
                    "topology_summary": {
                        "is_hybrid": self.collector.cpu_topology().is_hybrid,
                        "p_cores": self.collector.cpu_topology().performance_core_count,
                        "e_cores": self.collector.cpu_topology().efficiency_core_count,
                    },
                    "debug_privilege_enabled": self.collector.debug_privilege_enabled(),
                }))
            }
            "get_top_processes" => {
                let top = args.get("top").and_then(|v| v.as_u64()).unwrap_or(15) as usize;
                let sort = args.get("sort").and_then(|v| v.as_str()).unwrap_or("cpu");
                let grouped = args
                    .get("grouped")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let mut snap = self.take_fresh_snapshot(SampleOptions::lightweight(false))?;
                if grouped {
                    let mut groups = build_app_groups(&snap.processes);
                    groups.truncate(top);
                    Ok(json!({ "sample": snap.sample, "groups": groups }))
                } else {
                    match sort {
                        "mem" => snap
                            .processes
                            .sort_by(|a, b| b.working_set_bytes.cmp(&a.working_set_bytes)),
                        "handles" => snap
                            .processes
                            .sort_by(|a, b| b.handle_count.cmp(&a.handle_count)),
                        "threads" => snap
                            .processes
                            .sort_by(|a, b| b.thread_count.cmp(&a.thread_count)),
                        _ => snap.processes.sort_by(|a, b| {
                            b.cpu_percent
                                .total_cmp(&a.cpu_percent)
                                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
                        }),
                    }
                    snap.processes.truncate(top);
                    Ok(json!({ "sample": snap.sample, "processes": snap.processes }))
                }
            }
            "get_process_tree" => {
                let top = args.get("top").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
                let snap = self.take_fresh_snapshot(SampleOptions::lightweight(false))?;
                let mut forest = build_process_tree(&snap.processes);
                forest.truncate(top);
                Ok(json!({ "sample": snap.sample, "tree": forest }))
            }
            "inspect_process" => {
                let pid = args
                    .get("pid")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| "Missing required integer argument `pid`".to_string())?
                    as u32;
                let include_handles = args
                    .get("handles")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let include_wc = args
                    .get("wait_chain")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);

                let snap = self.take_fresh_snapshot(SampleOptions::detailed())?;
                let proc = snap
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .cloned()
                    .ok_or_else(|| format!("Process with PID {pid} not found"))?;

                let handles = if include_handles {
                    self.collector.inspect_process_handles(pid, 20).ok()
                } else {
                    None
                };
                let wait_chains = if include_wc {
                    self.collector.inspect_wait_chains(&proc.threads, 24).ok()
                } else {
                    None
                };
                Ok(json!({
                    "process": proc,
                    "handles": handles,
                    "wait_chains": wait_chains,
                }))
            }
            "get_listening_ports" => {
                let listening_only = args
                    .get("listening_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let port_filter = args.get("port").and_then(|v| v.as_u64()).map(|p| p as u16);
                let pid_filter = args.get("pid").and_then(|v| v.as_u64()).map(|p| p as u32);

                let snap = self.take_fresh_snapshot(SampleOptions::lightweight(false))?;
                let mut ports = self
                    .collector
                    .snapshot_ports(&snap.processes)
                    .map_err(|e| e.to_string())?;
                ports.retain(|p| {
                    if let Some(target_port) = port_filter {
                        if p.local_port != target_port {
                            return false;
                        }
                    }
                    if let Some(target_pid) = pid_filter {
                        if p.pid != target_pid {
                            return false;
                        }
                    }
                    if listening_only && p.protocol.starts_with("TCP") {
                        return p.state.as_deref() == Some("LISTEN");
                    }
                    true
                });
                Ok(json!({ "count": ports.len(), "ports": ports }))
            }
            "get_cpu_topology" => serde_json::to_value(self.collector.cpu_topology())
                .map_err(|e| e.to_string()),
            "get_governor_preview" => {
                let snap = self.take_fresh_snapshot(SampleOptions::lightweight(false))?;
                let topo = self.collector.cpu_topology().clone();
                let mut preview_cfg = self.config.clone();
                preview_cfg.dry_run = true;
                preview_cfg.probalance.sustain_ticks = 1;
                let mut runtime = GovernorRuntime::new(preview_cfg, &topo, 128);
                let summary = runtime.process_tick(&snap, &topo);
                Ok(json!({
                    "dry_run": true,
                    "system_cpu_percent": snap.sample.total_cpu_percent,
                    "memory_load_percent": snap.sample.memory_load_percent,
                    "foreground_pid": snap.sample.foreground_pid,
                    "planned_decisions": summary.decisions,
                }))
            }
            "apply_process_control" => {
                if !self.allow_control {
                    return Err("Process control disabled (start `wtm mcp --allow-control` to enable)".into());
                }
                let pid = args
                    .get("pid")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| "Missing required integer argument `pid`".to_string())?
                    as u32;
                let snap = self.take_fresh_snapshot(SampleOptions::lightweight(false))?;
                let proc = snap
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .ok_or_else(|| format!("PID {pid} not found"))?;

                if self
                    .config
                    .denylist
                    .iter()
                    .any(|pat| taskgov_policy::config::wildcard_match_ci(pat, &proc.name))
                {
                    return Err(format!(
                        "Refused: `{}` (PID {pid}) is protected by Safe Denylist",
                        proc.name
                    ));
                }

                let mut applied = Vec::new();
                if let Some(p_str) = args.get("priority").and_then(|v| v.as_str()) {
                    let prio = match p_str {
                        "idle" => PriorityClass::Idle,
                        "below-normal" => PriorityClass::BelowNormal,
                        "normal" => PriorityClass::Normal,
                        "above-normal" => PriorityClass::AboveNormal,
                        "high" => PriorityClass::High,
                        other => return Err(format!("Unknown priority `{other}`")),
                    };
                    set_process_priority(pid, prio).map_err(|e| e.to_string())?;
                    applied.push(format!("priority={p_str}"));
                }
                if let Some(tier_str) = args.get("core_tier").and_then(|v| v.as_str()) {
                    let topo = self.collector.cpu_topology();
                    match tier_str {
                        "all" => set_process_default_cpu_sets(pid, &[]).map_err(|e| e.to_string())?,
                        "e-cores" => {
                            let ids: Vec<u32> = topo
                                .cores
                                .iter()
                                .filter(|c| c.tier == CoreTierDto::Efficiency)
                                .map(|c| c.cpu_set_id)
                                .collect();
                            set_process_default_cpu_sets(pid, &ids).map_err(|e| e.to_string())?;
                        }
                        "p-cores" => {
                            let ids: Vec<u32> = topo
                                .cores
                                .iter()
                                .filter(|c| c.tier == CoreTierDto::Performance)
                                .map(|c| c.cpu_set_id)
                                .collect();
                            set_process_default_cpu_sets(pid, &ids).map_err(|e| e.to_string())?;
                        }
                        other => return Err(format!("Unknown core_tier `{other}`")),
                    }
                    applied.push(format!("core_tier={tier_str}"));
                }
                if let Some(eco_str) = args.get("eco_qos").and_then(|v| v.as_str()) {
                    let state = match eco_str {
                        "on" => EcoQosState::Enabled,
                        "off" => EcoQosState::Disabled,
                        "default" => EcoQosState::Default,
                        other => return Err(format!("Unknown eco_qos `{other}`")),
                    };
                    set_process_eco_qos(pid, state).map_err(|e| e.to_string())?;
                    applied.push(format!("eco_qos={eco_str}"));
                }
                if args.get("trim").and_then(|v| v.as_bool()).unwrap_or(false) {
                    trim_process_working_set(pid).map_err(|e| e.to_string())?;
                    applied.push("trim=true".into());
                }

                Ok(json!({
                    "pid": pid,
                    "process_name": proc.name,
                    "applied": applied,
                }))
            }
            other => Err(format!("Unknown MCP tool `{other}`")),
        }
    }
}

/// Processes a single JSON-RPC 2.0 request line and returns an optional JSON response
/// (`None` for JSON-RPC notifications that carry no `id`).
pub fn handle_jsonrpc_line(state: &mut McpServerState, line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {err}") }
            }));
        }
    };

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

    // Notifications (no id) do not receive a JSON-RPC response.
    let Some(req_id) = id else {
        return None;
    };

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "taskgov-rs",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": state.tools_list()
        }),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match state.call_tool(tool_name, &args) {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload)
                        .unwrap_or_else(|_| payload.to_string());
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "isError": false
                        }
                    })
                }
                Err(err_msg) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{ "type": "text", "text": err_msg }],
                        "isError": true
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: `{method}`")
            }
        }),
    };

    Some(response)
}

/// Runs the blocking `stdio` MCP JSON-RPC 2.0 server loop until EOF on stdin.
pub fn run_mcp_server(
    config_path: Option<PathBuf>,
    allow_control: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut state = McpServerState::new(config_path, allow_control)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(&mut state, trimmed) {
            writeln!(writer, "{}", serde_json::to_string(&resp)?)?;
            writer.flush()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{handle_jsonrpc_line, McpServerState};

    #[test]
    fn mcp_initialize_list_and_read_only_tools_work_end_to_end() {
        let mut state = McpServerState::new(None, false).expect("mcp init");

        // 1. initialize
        let init_resp = handle_jsonrpc_line(
            &mut state,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        )
        .expect("init response");
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "taskgov-rs");

        // 2. notification returns None
        let notif = handle_jsonrpc_line(
            &mut state,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(notif.is_none());

        // 3. tools/list excludes apply_process_control in default read-only mode
        let list_resp = handle_jsonrpc_line(
            &mut state,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )
        .expect("tools/list response");
        let tools = list_resp["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 7);
        assert!(!tools.iter().any(|t| t["name"] == "apply_process_control"));

        // 4. tools/call get_cpu_topology succeeds with real CPU info
        let topo_resp = handle_jsonrpc_line(
            &mut state,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_cpu_topology","arguments":{}}}"#,
        )
        .expect("topology call");
        assert_eq!(topo_resp["result"]["isError"], false);
        let text = topo_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("json text");
        assert!(text.contains("logical_count"));

        // 5. mutating tool rejected in read-only mode
        let denied_resp = handle_jsonrpc_line(
            &mut state,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"apply_process_control","arguments":{"pid":1}}}"#,
        )
        .expect("denied call");
        assert_eq!(denied_resp["result"]["isError"], true);
    }
}
