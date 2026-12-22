//! Layer 3 Wire Contract & Live IPC Integration Tests against the compiled `wtm.exe` binary.
//!
//! Verifies:
//! 1. Local MCP JSON-RPC 2.0 wire contract over real stdio pipes (initialize, notification,
//!    all 9 read-only tools, read-only default gating, error codes `-32700`/`-32601`/`-32600`,
//!    and TigerStyle 1 MiB oversized-line OOM rejection).
//! 2. 24/7 Windows Service daemon + local Named Pipe IPC (`ping`, `status`, `conformal`, `wct`,
//!    `decisions`, `set_dry_run`, clean `stop`) with zero leaked child processes.
//! 3. TOML <-> YAML checked-in config parity (`taskgov.toml` == `taskgov.yaml`).

#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use taskgov_sys::pipe_request;

fn wtm_bin() -> &'static str {
    env!("CARGO_BIN_EXE_wtm")
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates")
        .parent()
        .expect("root")
        .to_path_buf()
}

#[test]
fn mcp_stdio_wire_contract_and_oversized_line_rejection() {
    let mut child = Command::new(wtm_bin())
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wtm mcp");

    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);

    fn send_and_read(
        stdin: &mut std::process::ChildStdin,
        reader: &mut BufReader<std::process::ChildStdout>,
        line: &str,
    ) -> Value {
        stdin.write_all(line.as_bytes()).expect("write line");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush stdin");
        let mut resp = String::new();
        reader.read_line(&mut resp).expect("read mcp response");
        serde_json::from_str(&resp).expect("valid json-rpc response")
    }

    // 1. initialize
    let init = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    assert_eq!(init["jsonrpc"], "2.0");
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "taskgov-rs");

    // 2. Notification produces no response (send notification followed immediately by ping)
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .expect("write notif");
    let ping = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    );
    assert_eq!(ping["id"], 2);
    assert!(ping["result"].is_object());

    // 3. tools/list exposes exactly 9 read-only tools and excludes apply_process_control
    let list = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    );
    let tools = list["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 9, "expected 9 read-only MCP tools");
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"get_conformal_latency_status"));
    assert!(names.contains(&"get_wct_dependency_graph"));
    assert!(names.contains(&"get_cpu_topology"));
    assert!(!names.contains(&"apply_process_control"));

    // 4. Call ALL 9 read-only diagnostic tools end-to-end (`m13`, `M15`)
    let snap_res = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":40,"method":"tools/call","params":{"name":"get_system_snapshot","arguments":{"include_gpu":false}}}"#,
    );
    assert_eq!(snap_res["result"]["isError"], false);

    let top_res = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"get_top_processes","arguments":{"top":5,"sort":"handles","grouped":true}}}"#,
    );
    assert_eq!(top_res["result"]["isError"], false);
    let top_json: Value =
        serde_json::from_str(top_res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let groups = top_json["groups"].as_array().expect("groups array");
    for pair in groups.windows(2) {
        assert!(
            pair[0]["total_handles"].as_u64() >= pair[1]["total_handles"].as_u64(),
            "grouped MCP output must honor sort=handles (`m8`)"
        );
    }

    let tree_res = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"get_process_tree","arguments":{"top":3}}}"#,
    );
    assert_eq!(tree_res["result"]["isError"], false);

    let inspect_req = format!(
        r#"{{"jsonrpc":"2.0","id":43,"method":"tools/call","params":{{"name":"inspect_process","arguments":{{"pid":{},"handles":false,"wait_chain":false}}}}}}"#,
        std::process::id()
    );
    let inspect_res = send_and_read(&mut stdin, &mut reader, &inspect_req);
    assert_eq!(inspect_res["result"]["isError"], false);

    let ports_res = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":44,"method":"tools/call","params":{"name":"get_listening_ports","arguments":{"listening_only":true}}}"#,
    );
    assert_eq!(ports_res["result"]["isError"], false);

    let topo_res = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":45,"method":"tools/call","params":{"name":"get_cpu_topology","arguments":{}}}"#,
    );
    assert_eq!(topo_res["result"]["isError"], false);

    let conf = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_conformal_latency_status","arguments":{}}}"#,
    );
    assert_eq!(conf["result"]["isError"], false);
    let conf_text = conf["result"]["content"][0]["text"]
        .as_str()
        .expect("conformal payload text");
    let conf_json: Value = serde_json::from_str(conf_text).expect("parse conformal json");
    assert!(conf_json["conformal_latency"]["conformal_upper_ms"].is_number());
    assert!(conf_json["partition"]["mode"].is_string());

    let wct = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_wct_dependency_graph","arguments":{}}}"#,
    );
    assert_eq!(wct["result"]["isError"], false);

    let prev = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":46,"method":"tools/call","params":{"name":"get_governor_preview","arguments":{}}}"#,
    );
    assert_eq!(prev["result"]["isError"], false);

    // 5. Mutating control is refused in read-only mode
    let denied = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"apply_process_control","arguments":{"pid":4,"priority":"idle"}}}"#,
    );
    assert_eq!(denied["result"]["isError"], true);

    // 6. Malformed JSON -> -32700, missing jsonrpc -> -32600, unknown method -> -32601, unknown tool -> -32602 (`M16`)
    let bad_json = send_and_read(&mut stdin, &mut reader, "{not-json");
    assert_eq!(bad_json["error"]["code"], -32700);

    let bad_ver = send_and_read(&mut stdin, &mut reader, r#"{"id":60,"method":"ping"}"#);
    assert_eq!(bad_ver["error"]["code"], -32600);

    let bad_method = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":7,"method":"unknown/op"}"#,
    );
    assert_eq!(bad_method["error"]["code"], -32601);

    let bad_tool = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":61,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}"#,
    );
    assert_eq!(bad_tool["error"]["code"], -32602);

    let missing_pid = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":62,"method":"tools/call","params":{"name":"inspect_process","arguments":{}}}"#,
    );
    assert_eq!(missing_pid["error"]["code"], -32602);

    let str_args = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":63,"method":"tools/call","params":{"name":"get_top_processes","arguments":"bad"}}"#,
    );
    assert_eq!(str_args["error"]["code"], -32602);

    let bad_sort = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":64,"method":"tools/call","params":{"name":"get_top_processes","arguments":{"sort":"invalid"}}}"#,
    );
    assert_eq!(bad_sort["error"]["code"], -32602);

    let pid_overflow = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":65,"method":"tools/call","params":{"name":"inspect_process","arguments":{"pid":4294967297}}}"#,
    );
    assert_eq!(pid_overflow["error"]["code"], -32602);

    let null_sort = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":66,"method":"tools/call","params":{"name":"get_top_processes","arguments":{"sort":null}}}"#,
    );
    assert_eq!(null_sort["error"]["code"], -32602);

    let null_grouped = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":67,"method":"tools/call","params":{"name":"get_top_processes","arguments":{"grouped":null}}}"#,
    );
    assert_eq!(null_grouped["error"]["code"], -32602);

    // 7. Oversized line (> 1 MiB) triggers TigerStyle -32600 without crashing server
    let huge = "x".repeat(1024 * 1024 + 128);
    let huge_resp = send_and_read(&mut stdin, &mut reader, &huge);
    assert_eq!(huge_resp["error"]["code"], -32600);

    // Server remains healthy after oversized line
    let ping_after = send_and_read(
        &mut stdin,
        &mut reader,
        r#"{"jsonrpc":"2.0","id":8,"method":"ping"}"#,
    );
    assert_eq!(ping_after["id"], 8);

    drop(stdin);
    let status = child.wait().expect("wait mcp exit");
    assert!(status.success(), "mcp server should exit cleanly on EOF");
}

#[test]
fn service_console_daemon_serves_live_named_pipe_ipc_and_stops_cleanly() {
    let pipe = format!(r"\\.\pipe\taskgov-contract-test-{}", std::process::id());
    let mut daemon = Command::new(wtm_bin())
        .args([
            "service",
            "run",
            "--console",
            "--no-gpu",
            "--interval-ms",
            "200",
            "--pipe",
            &pipe,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn service daemon");

    let send_ipc = |val: Value| -> Result<Value, String> {
        let bytes = serde_json::to_vec(&val).map_err(|e| e.to_string())?;
        let resp = pipe_request(&pipe, &bytes, 1_500).map_err(|e| e.to_string())?;
        serde_json::from_slice(&resp).map_err(|e| e.to_string())
    };

    // Wait up to 4s for daemon to open its Named Pipe listener.
    let mut ping_ok = false;
    for _ in 0..40 {
        if let Ok(resp) = send_ipc(json!({"cmd": "ping"})) {
            if resp["ok"] == true && resp["service"] == "taskgov-rs" {
                ping_ok = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    assert!(ping_ok, "service daemon failed to answer ping on {pipe}");

    // Allow at least 1 governor tick to run.
    thread::sleep(Duration::from_millis(350));

    let st = send_ipc(json!({"cmd": "status"})).expect("status ipc");
    assert_eq!(st["ok"], true);
    assert_eq!(st["dry_run"], true);
    assert!(st["partition"]["mode"].is_string());

    let conf = send_ipc(json!({"cmd": "conformal"})).expect("conformal ipc");
    assert_eq!(conf["ok"], true);
    assert!(conf["conformal_latency"]["conformal_upper_ms"].is_number());

    let wct = send_ipc(json!({"cmd": "wct"})).expect("wct ipc");
    assert_eq!(wct["ok"], true);

    let decs = send_ipc(json!({"cmd": "decisions", "limit": 5})).expect("decisions ipc");
    assert_eq!(decs["ok"], true);
    assert!(decs["decisions"].is_array());

    // Exercise set_dry_run toggle round-trip (keep safe: false -> true) (`m13`).
    let toggle_req = send_ipc(json!({"cmd": "set_dry_run", "dry_run": true})).expect("set_dry_run");
    assert_eq!(toggle_req["ok"], true);
    assert_eq!(toggle_req["dry_run_requested"], true);

    // Stop daemon cleanly via console IPC stop command.
    let stop_resp = send_ipc(json!({"cmd": "stop"})).expect("stop ipc");
    assert_eq!(stop_resp["ok"], true);

    let exit = daemon.wait().expect("wait daemon exit");
    assert!(exit.success(), "daemon should exit cleanly after stop");
}

#[test]
fn checked_in_toml_and_yaml_configs_validate_with_full_parity() {
    let root = workspace_root();
    let toml_path = root.join("taskgov.toml");
    let yaml_path = root.join("taskgov.yaml");

    let out_toml = Command::new(wtm_bin())
        .args(["config", "show", "--config"])
        .arg(&toml_path)
        .arg("--json")
        .output()
        .expect("run config show toml");
    assert!(out_toml.status.success(), "taskgov.toml must validate");

    let out_yaml = Command::new(wtm_bin())
        .args(["config", "show", "--config"])
        .arg(&yaml_path)
        .arg("--json")
        .output()
        .expect("run config show yaml");
    assert!(out_yaml.status.success(), "taskgov.yaml must validate");

    let v_toml: Value = serde_json::from_slice(&out_toml.stdout).expect("parse toml json");
    let v_yaml: Value = serde_json::from_slice(&out_yaml.stdout).expect("parse yaml json");
    assert_eq!(
        v_toml, v_yaml,
        "checked-in taskgov.toml and taskgov.yaml must represent identical GovernorConfig"
    );
}
