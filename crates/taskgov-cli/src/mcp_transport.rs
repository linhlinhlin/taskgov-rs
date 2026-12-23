//! Bounded JSON-RPC 2.0 `stdio` transport for the local TaskGov MCP Server (`wtm mcp`).

use std::io::{self, BufRead, BufWriter, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::mcp::{McpServerState, McpToolError, MAX_MCP_LINE_BYTES, MCP_PROTOCOL_VERSION};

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
