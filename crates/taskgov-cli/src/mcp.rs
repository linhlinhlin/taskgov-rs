//! Local Model Context Protocol (MCP) Server over `stdio` (JSON-RPC 2.0).
//!
//! Exposes 9 read-only diagnostic tools (including Adaptive Conformal Latency and live
//! foreground WCT Dependency Graph) + 1 opt-in Zero-TOCTOU control tool (`--allow-control`).
//! Enforces TigerStyle bounded line reads (`MAX_MCP_LINE_BYTES = 1 MiB`) against OOM DoS.

use std::cmp::Reverse;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use taskgov_core::{
    build_app_groups, build_process_tree, CoreTierDto, SampleOptions, SystemCollector,
};
use taskgov_policy::{wildcard_match_ci, GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    apply_verified_controls, trim_verified_working_set, EcoQosState, PriorityClass,
    ProcessControlPatch,
};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// TigerStyle hard upper bound on any incoming JSON-RPC stdin line (1 MiB).
pub const MAX_MCP_LINE_BYTES: usize = 1024 * 1024;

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
        let mut collector = SystemCollector::new(64)?;
        collector.set_conformal_budget_ms(config.probalance.latency_budget_ms);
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
            thread::sleep(Duration::from_millis(120));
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
                "description": "Capture a real-time Windows system telemetry snapshot (CPU%, RAM%, Disk I/O, Network RX/TX, GPU%, Foreground PID, topology partition, and self KPI).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "include_gpu": { "type": "boolean", "description": "Include Windows PDH GPU utilization and memory (default: false)" }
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
                        "sort": { "type": "string", "enum": ["cpu", "mem", "handles", "threads"] },
                        "grouped": { "type": "boolean" }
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
                "description": "Deep-inspect a specific Windows PID: full executable path, threads, decoded kernel handle types, and Wait Chain Traversal diagnostics.",
                "inputSchema": {
                    "type": "object",
                    "required": ["pid"],
                    "properties": {
                        "pid": { "type": "integer" },
                        "handles": { "type": "boolean" },
                        "wait_chain": { "type": "boolean" }
                    }
                }
            }),
            json!({
                "name": "get_listening_ports",
                "description": "Enumerate TCP/UDP network endpoints mapped to owning PIDs and process names.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "listening_only": { "type": "boolean" },
                        "port": { "type": "integer" },
                        "pid": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "get_cpu_topology",
                "description": "Inspect logical processors, hybrid P/E tiers, and Unified Topology Partition (HybridPE vs UniformSmtReserve).",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "get_conformal_latency_status",
                "description": "Run a calibrated 1ms high-resolution OS dispatch-jitter probe and return the Conformal PID upper latency bound, trend scorecast, and exact betting e-CUSUM alarm state.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "get_wct_dependency_graph",
                "description": "Resolve the live foreground Wait-Chain Dependency Graph separating acyclic blocking PIDs (uPIP-WCT priority inheritance targets) from deadlock cycles.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "get_governor_preview",
                "description": "Evaluate current system load against the Resource Governor policy in safe Dry-Run mode without modifying any process.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
        ];

        if self.allow_control {
            tools.push(json!({
                "name": "apply_process_control",
                "description": "Apply Zero-TOCTOU identity-verified priority, CPU Set tier (e-cores/p-cores/background-pool/all), EcoQoS, or working-set trim to a non-denylisted PID (requires --allow-control).",
                "inputSchema": {
                    "type": "object",
                    "required": ["pid"],
                    "properties": {
                        "pid": { "type": "integer" },
                        "priority": { "type": "string", "enum": ["idle", "below-normal", "normal", "above-normal", "high"] },
                        "core_tier": { "type": "string", "enum": ["e-cores", "p-cores", "background-pool", "all"] },
                        "eco_qos": { "type": "string", "enum": ["on", "off", "default"] },
                        "trim": { "type": "boolean" }
                    }
                }
            }));
        }

        json!({ "tools": tools })
    }
}

enum McpToolError {
    InvalidParams(String),
    Execution(String),
}

fn opt_bool(args: &Value, key: &str, default: bool) -> Result<bool, McpToolError> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| {
            McpToolError::InvalidParams(format!("Argument `{key}` must be a boolean"))
        }),
    }
}

fn opt_u64(args: &Value, key: &str, default: u64) -> Result<u64, McpToolError> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v.as_u64().ok_or_else(|| {
            McpToolError::InvalidParams(format!("Argument `{key}` must be a non-negative integer"))
        }),
    }
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, McpToolError> {
    match args.get(key) {
        None => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or_else(|| {
            McpToolError::InvalidParams(format!("Argument `{key}` must be a string"))
        }),
    }
}

fn req_pid_u32(args: &Value, key: &str) -> Result<u32, McpToolError> {
    let raw = args.get(key).and_then(|v| v.as_u64()).ok_or_else(|| {
        McpToolError::InvalidParams(format!("Missing or invalid integer argument `{key}`"))
    })?;
    u32::try_from(raw).map_err(|_| {
        McpToolError::InvalidParams(format!("Argument `{key}`={raw} exceeds u32 PID range"))
    })
}

fn opt_pid_u32(args: &Value, key: &str) -> Result<Option<u32>, McpToolError> {
    match args.get(key) {
        None => Ok(None),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                McpToolError::InvalidParams(format!(
                    "Argument `{key}` must be a non-negative integer"
                ))
            })?;
            let pid = u32::try_from(raw).map_err(|_| {
                McpToolError::InvalidParams(format!("Argument `{key}`={raw} exceeds u32 PID range"))
            })?;
            Ok(Some(pid))
        }
    }
}

fn opt_port_u16(args: &Value, key: &str) -> Result<Option<u16>, McpToolError> {
    match args.get(key) {
        None => Ok(None),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                McpToolError::InvalidParams(format!(
                    "Argument `{key}` must be a non-negative integer"
                ))
            })?;
            let port = u16::try_from(raw).map_err(|_| {
                McpToolError::InvalidParams(format!(
                    "Argument `{key}`={raw} exceeds TCP/UDP port range 0..=65535"
                ))
            })?;
            Ok(Some(port))
        }
    }
}

impl McpServerState {
    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value, McpToolError> {
        if !args.is_object() {
            return Err(McpToolError::InvalidParams(
                "Tool `arguments` must be a JSON object".into(),
            ));
        }
        match name {
            "get_system_snapshot" => {
                let include_gpu = opt_bool(args, "include_gpu", false)?;
                let snap = self
                    .take_fresh_snapshot(SampleOptions::lightweight(include_gpu))
                    .map_err(McpToolError::Execution)?;
                let topo = self.collector.cpu_topology();
                Ok(json!({
                    "sample": snap.sample,
                    "logical_cpu_count": snap.logical_cpu_count,
                    "topology_summary": {
                        "is_hybrid": topo.is_hybrid,
                        "p_cores": topo.performance_core_count,
                        "e_cores": topo.efficiency_core_count,
                        "partition": topo.partition,
                    },
                    "debug_privilege_enabled": self.collector.debug_privilege_enabled(),
                }))
            }
            "get_top_processes" => {
                let top = opt_u64(args, "top", 15)?.min(500) as usize;
                let sort = opt_str(args, "sort")?.unwrap_or("cpu");
                if !matches!(sort, "cpu" | "mem" | "handles" | "threads") {
                    return Err(McpToolError::InvalidParams(format!(
                        "Invalid `sort` value `{sort}` (expected cpu|mem|handles|threads)"
                    )));
                }
                let grouped = opt_bool(args, "grouped", false)?;

                let mut snap = self
                    .take_fresh_snapshot(SampleOptions::lightweight(false))
                    .map_err(McpToolError::Execution)?;
                if grouped {
                    let mut groups = build_app_groups(&snap.processes);
                    match sort {
                        "mem" => groups.sort_by_key(|g| Reverse(g.total_working_set_bytes)),
                        "handles" => groups.sort_by_key(|g| Reverse(g.total_handles)),
                        "threads" => groups.sort_by_key(|g| Reverse(g.total_threads)),
                        _ => {}
                    }
                    groups.truncate(top);
                    Ok(json!({ "sample": snap.sample, "groups": groups }))
                } else {
                    match sort {
                        "mem" => snap.processes.sort_by_key(|p| Reverse(p.working_set_bytes)),
                        "handles" => snap.processes.sort_by_key(|p| Reverse(p.handle_count)),
                        "threads" => snap.processes.sort_by_key(|p| Reverse(p.thread_count)),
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
                let top = opt_u64(args, "top", 10)?.min(200) as usize;
                let snap = self
                    .take_fresh_snapshot(SampleOptions::lightweight(false))
                    .map_err(McpToolError::Execution)?;
                let mut forest = build_process_tree(&snap.processes);
                forest.truncate(top);
                Ok(json!({ "sample": snap.sample, "tree": forest }))
            }
            "inspect_process" => {
                let pid = req_pid_u32(args, "pid")?;
                let include_handles = opt_bool(args, "handles", true)?;
                let include_wc = opt_bool(args, "wait_chain", true)?;

                let snap = self
                    .take_fresh_snapshot(SampleOptions::detailed())
                    .map_err(McpToolError::Execution)?;
                let proc = snap
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .cloned()
                    .ok_or_else(|| {
                        McpToolError::Execution(format!("Process with PID {pid} not found"))
                    })?;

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
                let listening_only = opt_bool(args, "listening_only", true)?;
                let port_filter = opt_port_u16(args, "port")?;
                let pid_filter = opt_pid_u32(args, "pid")?;

                let snap = self
                    .take_fresh_snapshot(SampleOptions::lightweight(false))
                    .map_err(McpToolError::Execution)?;
                let mut ports = self
                    .collector
                    .snapshot_ports(&snap.processes)
                    .map_err(|e| McpToolError::Execution(e.to_string()))?;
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
                .map_err(|e| McpToolError::Execution(e.to_string())),
            "get_conformal_latency_status" => {
                let snap = self
                    .take_fresh_snapshot(SampleOptions::governor(false))
                    .map_err(McpToolError::Execution)?;
                Ok(json!({
                    "conformal_latency": snap.sample.conformal_latency.unwrap_or_else(|| self.collector.conformal_snapshot()),
                    "partition": self.collector.cpu_topology().partition,
                    "conformal_gating_enabled": self.config.probalance.enable_conformal_gating,
                }))
            }
            "get_wct_dependency_graph" => {
                let snap = self
                    .take_fresh_snapshot(SampleOptions::governor(false))
                    .map_err(McpToolError::Execution)?;
                Ok(json!({
                    "foreground_pid": snap.sample.foreground_pid,
                    "upip_enabled": self.config.probalance.enable_wct_priority_inheritance,
                    "wct_dependency": snap.wct_dependency,
                }))
            }
            "get_governor_preview" => {
                let snap = self
                    .take_fresh_snapshot(SampleOptions::governor(false))
                    .map_err(McpToolError::Execution)?;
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
                    "conformal_latency": snap.sample.conformal_latency,
                    "wct_dependency": snap.wct_dependency,
                    "planned_decisions": summary.decisions,
                }))
            }
            "apply_process_control" => self.call_apply_control(args),
            other => Err(McpToolError::InvalidParams(format!(
                "Unknown MCP tool `{other}`"
            ))),
        }
    }

    fn call_apply_control(&mut self, args: &Value) -> Result<Value, McpToolError> {
        let pid = req_pid_u32(args, "pid")?;
        let priority = match opt_str(args, "priority")? {
            Some("idle") => Some(PriorityClass::Idle),
            Some("below-normal") => Some(PriorityClass::BelowNormal),
            Some("normal") => Some(PriorityClass::Normal),
            Some("above-normal") => Some(PriorityClass::AboveNormal),
            Some("high") => Some(PriorityClass::High),
            Some(other) => {
                return Err(McpToolError::InvalidParams(format!(
                    "Unknown priority `{other}`"
                )))
            }
            None => None,
        };
        let core_tier_str = opt_str(args, "core_tier")?;
        if let Some(other) = core_tier_str {
            if !matches!(other, "all" | "background-pool" | "e-cores" | "p-cores") {
                return Err(McpToolError::InvalidParams(format!(
                    "Unknown core_tier `{other}`"
                )));
            }
        }
        let eco_qos = match opt_str(args, "eco_qos")? {
            Some("on") => Some(EcoQosState::Enabled),
            Some("off") => Some(EcoQosState::Disabled),
            Some("default") => Some(EcoQosState::Default),
            Some(other) => {
                return Err(McpToolError::InvalidParams(format!(
                    "Unknown eco_qos `{other}`"
                )))
            }
            None => None,
        };
        let do_trim = opt_bool(args, "trim", false)?;

        if !self.allow_control {
            return Err(McpToolError::Execution(
                "Process control disabled (start `wtm mcp --allow-control` to enable)".into(),
            ));
        }

        let snap = self
            .take_fresh_snapshot(SampleOptions::lightweight(false))
            .map_err(McpToolError::Execution)?;
        let proc = snap
            .processes
            .iter()
            .find(|p| p.identity.pid == pid)
            .cloned()
            .ok_or_else(|| McpToolError::Execution(format!("PID {pid} not found")))?;

        if self
            .config
            .denylist
            .iter()
            .any(|pat| wildcard_match_ci(pat, &proc.name))
        {
            return Err(McpToolError::Execution(format!(
                "Refused: `{}` (PID {pid}) is protected by Safe Denylist",
                proc.name
            )));
        }

        let topo = self.collector.cpu_topology();
        let cpu_sets_owned: Option<Vec<u32>> = match core_tier_str {
            Some("all") => Some(Vec::new()),
            Some("background-pool") => {
                let ids = topo.partition.background_pool_ids.clone();
                if ids.is_empty() {
                    return Err(McpToolError::Execution(
                        "Host has no background CPU pool".into(),
                    ));
                }
                Some(ids)
            }
            Some("e-cores") => {
                let ids: Vec<u32> = topo
                    .cores
                    .iter()
                    .filter(|c| c.tier == CoreTierDto::Efficiency)
                    .map(|c| c.cpu_set_id)
                    .collect();
                if ids.is_empty() {
                    return Err(McpToolError::Execution(
                        "CPU has no Efficiency cores (use `background-pool`)".into(),
                    ));
                }
                Some(ids)
            }
            Some("p-cores") => {
                let ids: Vec<u32> = topo
                    .cores
                    .iter()
                    .filter(|c| c.tier == CoreTierDto::Performance)
                    .map(|c| c.cpu_set_id)
                    .collect();
                let chosen = if ids.is_empty() {
                    topo.partition.interactive_core_ids.clone()
                } else {
                    ids
                };
                if chosen.is_empty() {
                    return Err(McpToolError::Execution(
                        "No interactive/P-core CPU Sets available".into(),
                    ));
                }
                Some(chosen)
            }
            _ => None,
        };

        let mut applied = Vec::new();
        if priority.is_some() || cpu_sets_owned.is_some() || eco_qos.is_some() {
            let patch = ProcessControlPatch {
                priority,
                cpu_sets: cpu_sets_owned.as_deref(),
                affinity_mask: None,
                eco_qos,
                memory_priority: None,
                io_priority: None,
            };
            apply_verified_controls(pid, proc.identity.creation_time_100ns, &patch)
                .map_err(|e| McpToolError::Execution(e.to_string()))?;
            if let Some(p) = priority {
                applied.push(format!("priority={p:?}"));
            }
            if let Some(cs) = &cpu_sets_owned {
                applied.push(format!("cpu_sets_len={}", cs.len()));
            }
            if let Some(eco) = eco_qos {
                applied.push(format!("eco_qos={eco:?}"));
            }
        }
        if do_trim {
            trim_verified_working_set(pid, proc.identity.creation_time_100ns)
                .map_err(|e| McpToolError::Execution(e.to_string()))?;
            applied.push("trim=true".into());
        }

        Ok(json!({
            "pid": pid,
            "creation_time_100ns": proc.identity.creation_time_100ns,
            "process_name": proc.name,
            "applied": applied,
        }))
    }
}

/// Processes a single JSON-RPC 2.0 request line and returns an optional JSON response.
pub fn handle_jsonrpc_line(state: &mut McpServerState, line: &str) -> Option<Value> {
    if line.len() > MAX_MCP_LINE_BYTES {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": {
                "code": -32600,
                "message": format!("Request line exceeds {MAX_MCP_LINE_BYTES} byte limit")
            }
        }));
    }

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

    if req.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": req.get("id").cloned().unwrap_or(Value::Null),
            "error": { "code": -32600, "message": "Invalid Request: missing `jsonrpc: \"2.0\"`" }
        }));
    }

    let req_id = req.get("id").cloned()?;
    let Some(method) = req.get("method").and_then(|v| v.as_str()) else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32600, "message": "Invalid Request: missing string `method`" }
        }));
    };

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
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
            let Some(tool_name) = params.get("name").and_then(|v| v.as_str()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32602, "message": "Invalid params: missing tool `name`" }
                }));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let known = matches!(
                tool_name,
                "get_system_snapshot"
                    | "get_top_processes"
                    | "get_process_tree"
                    | "inspect_process"
                    | "get_listening_ports"
                    | "get_cpu_topology"
                    | "get_conformal_latency_status"
                    | "get_wct_dependency_graph"
                    | "get_governor_preview"
                    | "apply_process_control"
            );
            if !known {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32602, "message": format!("Unknown MCP tool `{tool_name}`") }
                }));
            }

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
                Err(McpToolError::InvalidParams(err_msg)) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32602, "message": err_msg }
                }),
                Err(McpToolError::Execution(err_msg)) => json!({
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

/// Reads at most `max_bytes` until `\n` or EOF; drains oversized lines without OOMing.
pub fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<Result<String, usize>>> {
    let mut buf = Vec::with_capacity(1024);
    let mut total_len = 0usize;
    let mut oversized = false;

    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            if total_len == 0 {
                return Ok(None);
            }
            break;
        }
        let nl_pos = avail.iter().position(|&b| b == b'\n');
        let consume = nl_pos.map(|p| p + 1).unwrap_or(avail.len());
        total_len = total_len.saturating_add(consume);
        if total_len > max_bytes {
            oversized = true;
            buf.clear();
        } else if !oversized {
            buf.extend_from_slice(&avail[..consume]);
        }
        reader.consume(consume);
        if nl_pos.is_some() {
            break;
        }
    }

    if oversized {
        return Ok(Some(Err(total_len)));
    }
    Ok(Some(Ok(String::from_utf8_lossy(&buf).into_owned())))
}

/// Runs the blocking `stdio` MCP JSON-RPC 2.0 server loop until EOF on stdin.
pub fn run_mcp_server(
    config_path: Option<PathBuf>,
    allow_control: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut state = McpServerState::new(config_path, allow_control)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = BufWriter::new(stdout.lock());

    while let Some(line_res) = read_bounded_line(&mut reader, MAX_MCP_LINE_BYTES)? {
        let resp_opt = match line_res {
            Ok(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                handle_jsonrpc_line(&mut state, trimmed)
            }
            Err(len) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32600,
                    "message": format!("Request line ({len} bytes) exceeds {MAX_MCP_LINE_BYTES} byte limit")
                }
            })),
        };
        if let Some(resp) = resp_opt {
            writeln!(writer, "{}", serde_json::to_string(&resp)?)?;
            writer.flush()?;
        }
    }
    Ok(())
}
