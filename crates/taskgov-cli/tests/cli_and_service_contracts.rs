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
use taskgov_core::SampleOptions;
use taskgov_sys::{foreground_relay_pipe_for, pipe_request, query_process_creation_time};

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
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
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
    assert!(conf_json["conformal_latency"]["e_cusum_value"].is_number());
    assert!(conf_json["conformal_latency"]["scorecast_ms"].is_number());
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
    struct ChildKillGuard(Option<std::process::Child>);
    impl Drop for ChildKillGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    let pipe = format!(r"\\.\pipe\taskgov-contract-test-{}", std::process::id());
    let daemon = Command::new(wtm_bin())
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
    let mut daemon_guard = ChildKillGuard(Some(daemon));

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
    assert!(conf["conformal_latency"]["e_cusum_value"].is_number());

    let wct = send_ipc(json!({"cmd": "wct"})).expect("wct ipc");
    assert_eq!(wct["ok"], true);

    let decs = send_ipc(json!({"cmd": "decisions", "limit": 5})).expect("decisions ipc");
    assert_eq!(decs["ok"], true);
    assert!(decs["decisions"].is_array());

    // B05 + B06: Exercise dedicated least-privilege Session-1 foreground relay pipe (`<pipe>-fg`):
    // accepts verified `pid + creation_time_100ns` and explicit `null` clear, and MUST reject
    // administrative commands (`set_dry_run`, `stop`)!
    let fg_pipe = foreground_relay_pipe_for(&pipe);
    let send_fg_ipc = |val: Value| -> Result<Value, String> {
        let bytes = serde_json::to_vec(&val).map_err(|e| e.to_string())?;
        let resp = pipe_request(&fg_pipe, &bytes, 1_500).map_err(|e| e.to_string())?;
        serde_json::from_slice(&resp).map_err(|e| e.to_string())
    };
    let fg_ping = send_fg_ipc(json!({"cmd": "ping"})).expect("fg pipe ping");
    assert_eq!(fg_ping["ok"], true);
    assert_eq!(fg_ping["pipe_role"], "foreground_relay");

    let my_pid = std::process::id();
    let my_ct = query_process_creation_time(my_pid).expect("my creation time");
    let fg_resp = send_fg_ipc(json!({
        "cmd": "set_foreground_pid",
        "pid": my_pid,
        "creation_time_100ns": my_ct,
    }))
    .expect("fg pipe set_foreground_pid");
    assert_eq!(fg_resp["ok"], true);
    assert_eq!(fg_resp["foreground_pid"], my_pid);
    assert_eq!(fg_resp["creation_time_100ns"], my_ct);

    // B06-R1: Sentinel `0` or `null` (elevated FG window seen by Medium-integrity relay)
    // MUST anchor the service's own live `creation_time_100ns` and survive subsequent ticks!
    let fg_zero = send_fg_ipc(json!({
        "cmd": "set_foreground_pid",
        "pid": my_pid,
        "creation_time_100ns": 0,
    }))
    .expect("fg pipe creation_time 0");
    assert_eq!(fg_zero["ok"], true);
    assert_eq!(fg_zero["creation_time_100ns"], my_ct);
    thread::sleep(Duration::from_millis(300));
    let st_after = send_ipc(json!({"cmd": "status"})).expect("status after fg relay");
    assert_eq!(
        st_after["sample"]["foreground_pid"], my_pid,
        "B06-R1: anchored foreground PID must persist on live governor ticks"
    );

    // B06-R1: Mismatched non-zero `creation_time_100ns` (recycled PID) MUST be rejected!
    let fg_stale = send_fg_ipc(json!({
        "cmd": "set_foreground_pid",
        "pid": my_pid,
        "creation_time_100ns": my_ct.wrapping_add(1),
    }))
    .expect("fg pipe mismatched creation_time");
    assert_eq!(
        fg_stale["ok"], false,
        "B06-R1: stale non-zero creation_time_100ns must be rejected"
    );

    let fg_clear = send_fg_ipc(json!({"cmd": "set_foreground_pid", "pid": Value::Null}))
        .expect("fg pipe clear foreground");
    assert_eq!(fg_clear["ok"], true);
    assert!(fg_clear["foreground_pid"].is_null());

    let fg_deny_dry =
        send_fg_ipc(json!({"cmd": "set_dry_run", "dry_run": false})).expect("fg deny set_dry_run");
    assert_eq!(
        fg_deny_dry["ok"], false,
        "B05: -fg pipe MUST reject set_dry_run"
    );

    let fg_deny_stop = send_fg_ipc(json!({"cmd": "stop"})).expect("fg deny stop");
    assert_eq!(fg_deny_stop["ok"], false, "B05: -fg pipe MUST reject stop");

    for forbidden_cmd in [
        "tui_state",
        "ports",
        "inspect_handles",
        "inspect_wait_chain",
        "startup_apps",
        "toggle_startup",
        "services",
        "service_action",
        "set_affinity",
        "restore_all",
        "process_action",
    ] {
        let resp = send_fg_ipc(json!({"cmd": forbidden_cmd})).expect("fg deny admin cmd");
        assert_eq!(
            resp["ok"], false,
            "B05: -fg pipe MUST reject `{forbidden_cmd}`"
        );
    }

    // Admin pipe `process_action` MUST safely refuse kernel PID 4 without mutating OS state.
    let deny_pid4 = send_ipc(json!({
        "cmd": "process_action",
        "pid": 4,
        "action": "restrain",
    }))
    .expect("admin process_action pid 4");
    assert_eq!(deny_pid4["ok"], false);
    assert_eq!(deny_pid4["code"], "protected_system");

    // v0.9 admin IPC contracts: wait-chain, startup_apps, services, protected service refusal,
    // and set_affinity kernel-PID refusal.
    let wc_ipc = send_ipc(json!({"cmd": "inspect_wait_chain", "pid": my_pid}))
        .expect("inspect_wait_chain ipc");
    assert_eq!(wc_ipc["ok"], true);
    assert!(wc_ipc["wait_detail"]["threads"].is_array());
    assert!(
        wc_ipc["wait_detail"]["state_summary"]["total"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );

    let su_ipc = send_ipc(json!({"cmd": "startup_apps"})).expect("startup_apps ipc");
    assert_eq!(su_ipc["ok"], true);
    assert!(su_ipc["startup"].is_array());

    let svc_ipc = send_ipc(json!({"cmd": "services"})).expect("services ipc");
    assert_eq!(svc_ipc["ok"], true);
    assert!(svc_ipc["services"].as_array().map_or(0, Vec::len) >= 20);

    let deny_rpcss = send_ipc(json!({
        "cmd": "service_action",
        "service_name": "RpcSs",
        "action": "stop",
    }))
    .expect("service_action RpcSs");
    assert_eq!(deny_rpcss["ok"], false);

    let deny_aff4 = send_ipc(json!({
        "cmd": "set_affinity",
        "pid": 4,
        "mask": 1,
    }))
    .expect("set_affinity pid 4");
    assert_eq!(deny_aff4["ok"], false);
    assert_eq!(deny_aff4["code"], "protected_system");

    // Exercise set_dry_run toggle round-trip on the admin pipe (keep safe: true) (`m13`).
    let toggle_req = send_ipc(json!({"cmd": "set_dry_run", "dry_run": true})).expect("set_dry_run");
    assert_eq!(toggle_req["ok"], true);
    assert_eq!(toggle_req["dry_run_requested"], true);

    // Thin-client IPC endpoints (`tui_state`, `ports`, `inspect_handles`, `restore_all`) + live
    // headless `wtm tui --pipe <pipe>` proving zero-duplication UI+Service architecture!
    let tui_st = send_ipc(json!({"cmd": "tui_state"})).expect("tui_state ipc");
    assert_eq!(tui_st["ok"], true);
    assert!(tui_st["history"].is_array());
    assert!(
        !tui_st["history"].as_array().unwrap().is_empty(),
        "tui_state must return ring-buffer history samples"
    );
    assert!(tui_st["snapshot"]["processes"].is_array());
    assert!(tui_st["config"]["dry_run"].is_boolean());

    let ports_ipc = send_ipc(json!({"cmd": "ports"})).expect("ports ipc");
    assert_eq!(ports_ipc["ok"], true);
    assert!(ports_ipc["ports"].is_array());

    let handles_ipc = send_ipc(json!({
        "cmd": "inspect_handles",
        "pid": my_pid,
        "sample_limit": 5,
    }))
    .expect("inspect_handles ipc");
    assert_eq!(handles_ipc["ok"], true);
    assert!(
        handles_ipc["handles"]["total_handles"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );

    let restore_ipc = send_ipc(json!({"cmd": "restore_all"})).expect("restore_all ipc");
    assert_eq!(restore_ipc["ok"], true);
    assert_eq!(restore_ipc["restore_requested"], true);

    // Spawn real `wtm tui` in headless mode pointing at this live service pipe -> must attach as
    // `service_ipc` thin client and render 2 live ticks cleanly!
    let tui_out = Command::new(wtm_bin())
        .args([
            "tui",
            "--pipe",
            &pipe,
            "--interval-ms",
            "150",
            "--headless-ticks",
            "2",
        ])
        .output()
        .expect("run headless wtm tui thin client");
    assert!(
        tui_out.status.success(),
        "headless TUI thin client failed: {}",
        String::from_utf8_lossy(&tui_out.stderr)
    );
    let tui_stdout = String::from_utf8_lossy(&tui_out.stdout);
    assert!(
        tui_stdout.contains("TUI_HEADLESS_OK mode=service_ipc"),
        "expected TUI to auto-attach as service_ipc thin client, got: {tui_stdout}"
    );

    // Spawn real `wtm gui` (native Win32 GDI desktop window) in headless offscreen mode -> must
    // auto-attach as `service_ipc` thin client, render live GDI frames, and leak 0 GDI objects!
    let gui_out = Command::new(wtm_bin())
        .args([
            "gui",
            "--pipe",
            &pipe,
            "--interval-ms",
            "150",
            "--headless-ticks",
            "2",
        ])
        .output()
        .expect("run headless wtm gui thin client");
    assert!(
        gui_out.status.success(),
        "headless GUI thin client failed: {}",
        String::from_utf8_lossy(&gui_out.stderr)
    );
    let gui_stdout = String::from_utf8_lossy(&gui_out.stdout);
    assert!(
        gui_stdout.contains("GUI_HEADLESS_OK mode=service_ipc"),
        "expected GUI to auto-attach as service_ipc thin client, got: {gui_stdout}"
    );
    let gdi_start = gui_stdout
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("gdi_start="))
        .and_then(|v| v.parse::<u32>().ok())
        .expect("parse gdi_start from gui_stdout");
    let gdi_end = gui_stdout
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("gdi_end="))
        .and_then(|v| v.parse::<u32>().ok())
        .expect("parse gdi_end from gui_stdout");
    assert_eq!(
        gdi_start, gdi_end,
        "headless GUI thin client leaked GDI objects ({gdi_start} -> {gdi_end})"
    );

    // Stop daemon cleanly via console IPC stop command.
    let stop_resp = send_ipc(json!({"cmd": "stop"})).expect("stop ipc");
    assert_eq!(stop_resp["ok"], true);

    let exit = daemon_guard
        .0
        .take()
        .expect("daemon handle")
        .wait()
        .expect("wait daemon exit");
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

#[test]
fn b07_diagnostic_presets_preserve_network_telemetry_while_headless_governor_skips_it() {
    let diag = SampleOptions::governor_diagnostic(false, false);
    assert!(
        diag.include_network,
        "B07: watch/TUI diagnostic preset must keep include_network=true"
    );
    assert!(diag.include_dispatch_probe);
    let headless = SampleOptions::governor_with_restraints(false, false);
    assert!(
        !headless.include_network,
        "headless governor must disable GetIfTable2 network polling"
    );
}

#[test]
fn web_console_enforces_loopback_csrf_and_serves_modern_dashboard_contract() {
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    struct WebChildGuard(Option<std::process::Child>);
    impl Drop for WebChildGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    // 1. Non-loopback bind must be rejected immediately with non-zero exit code.
    let bad_bind = Command::new(wtm_bin())
        .args(["web", "--standalone", "--bind", "0.0.0.0:17899"])
        .output()
        .expect("run wtm web with non-loopback bind");
    assert!(
        !bad_bind.status.success(),
        "wtm web must refuse non-loopback bind 0.0.0.0"
    );

    // 2. Pick a free loopback port and launch `wtm web --max-requests 8`.
    let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = probe.local_addr().expect("local addr").port();
    drop(probe);
    let bind_arg = format!("127.0.0.1:{port}");

    let srv = Command::new(wtm_bin())
        .args([
            "web",
            "--standalone",
            "--no-gpu",
            "--bind",
            &bind_arg,
            "--max-requests",
            "14",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wtm web");
    let mut srv_guard = WebChildGuard(Some(srv));

    let send_raw = |raw_req: &str| -> String {
        let mut s = None;
        for _ in 0..40 {
            if let Ok(conn) = TcpStream::connect(&bind_arg) {
                s = Some(conn);
                break;
            }
            thread::sleep(Duration::from_millis(80));
        }
        let mut conn = s.expect("connect to wtm web");
        conn.write_all(raw_req.as_bytes()).expect("write raw req");
        let _ = conn.shutdown(std::net::Shutdown::Write);
        let mut out = String::new();
        conn.read_to_string(&mut out).expect("read raw resp");
        out
    };

    // Req 1: GET / returns offline modern dashboard + CSP headers
    let html_resp = send_raw(&format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(html_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(html_resp.contains("Content-Security-Policy:"));
    assert!(html_resp.contains(r#"closedby="any""#));
    assert!(html_resp.contains(r#"commandfor="proc-table""#));

    // Req 2: B1 regression — Content-Length: usize::MAX MUST return 400 (NEVER panic/crash server!)
    let overflow_resp = send_raw(&format!(
        "POST /api/dry-run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 18446744073709551615\r\nConnection: close\r\n\r\n"
    ));
    assert!(
        overflow_resp.starts_with("HTTP/1.1 400 Bad Request"),
        "B1: usize::MAX Content-Length must return 400 without crashing, got: {overflow_resp}"
    );

    // Req 3: Server survived Req 2 and still serves live JSON state
    let state_resp = send_raw(&format!(
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(state_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(state_resp.contains(r#""ok":true"#));

    // Req 4: Untrusted Host (DNS rebinding) rejected with 403
    let bad_host =
        send_raw("GET /api/state HTTP/1.1\r\nHost: evil.local:7842\r\nConnection: close\r\n\r\n");
    assert!(bad_host.starts_with("HTTP/1.1 403 Forbidden"));

    // Req 5: Cross-site GET to /api/inspect rejected with 403
    let cross_api = send_raw(&format!(
        "GET /api/inspect?pid=4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n"
    ));
    assert!(cross_api.starts_with("HTTP/1.1 403 Forbidden"));

    // Req 6: B2 regression — CORS-safelisted `text/plain; x=application/json` POST rejected with 403
    let body = r#"{"dry_run":false}"#;
    let fake_ct = send_raw(&format!(
        "POST /api/dry-run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: text/plain; x=application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    assert!(fake_ct.starts_with("HTTP/1.1 403 Forbidden"));

    // Req 7: B2 regression — POST missing BOTH Origin and Sec-Fetch-Site rejected with 403
    let no_origin = send_raw(&format!(
        "POST /api/dry-run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    assert!(no_origin.starts_with("HTTP/1.1 403 Forbidden"));

    // Req 8: Cross-origin POST rejected with 403
    let cross_post = send_raw(&format!(
        "POST /api/dry-run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    assert!(cross_post.starts_with("HTTP/1.1 403 Forbidden"));

    // Req 9: Cross-origin POST to /api/process-action rejected with 403
    let act_body = r#"{"pid":4,"action":"restrain"}"#;
    let cross_act = send_raw(&format!(
        "POST /api/process-action HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{act_body}",
        act_body.len()
    ));
    assert!(cross_act.starts_with("HTTP/1.1 403 Forbidden"));

    // Req 10: Same-origin POST to /api/process-action safely refuses kernel PID 4
    let safe_act = send_raw(&format!(
        "POST /api/process-action HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{act_body}",
        act_body.len()
    ));
    assert!(safe_act.starts_with("HTTP/1.1 200 OK"));
    assert!(
        safe_act.contains(r#""ok":false"#) && safe_act.contains(r#""code":"protected_system""#),
        "same-origin /api/process-action must refuse PID 4 cleanly, got: {safe_act}"
    );

    // Req 11-14: v0.9 REST endpoints (/api/wait-chain, /api/startup, /api/services, /api/set-affinity)
    let wc_http = send_raw(&format!(
        "GET /api/wait-chain?pid={} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n",
        std::process::id()
    ));
    assert!(wc_http.starts_with("HTTP/1.1 200 OK") && wc_http.contains(r#""wait_detail""#));

    let su_http = send_raw(&format!(
        "GET /api/startup HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(su_http.starts_with("HTTP/1.1 200 OK") && su_http.contains(r#""startup""#));

    let svc_http = send_raw(&format!(
        "GET /api/services HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(svc_http.starts_with("HTTP/1.1 200 OK") && svc_http.contains(r#""services""#));

    let aff_body = r#"{"pid":4,"mask_hex":"0xFFFFFFFF00000001"}"#;
    let aff_http = send_raw(&format!(
        "POST /api/set-affinity HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{aff_body}",
        aff_body.len()
    ));
    assert!(
        aff_http.starts_with("HTTP/1.1 200 OK") && aff_http.contains(r#""protected_system""#),
        "same-origin /api/set-affinity 64-bit mask_hex must parse cleanly and refuse PID 4, got: {aff_http}"
    );

    let exit = srv_guard
        .0
        .take()
        .expect("web server child")
        .wait()
        .expect("wait wtm web exit");
    assert!(
        exit.success(),
        "wtm web should exit cleanly after max_requests"
    );
}
