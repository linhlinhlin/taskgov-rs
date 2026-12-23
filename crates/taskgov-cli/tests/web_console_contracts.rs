//! Integration tests for `wtm web` loopback-only binding, CSRF/Host/Content-Type gates,
//! CSP headers, modular offline asset serving, and live REST API endpoints.

#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn wtm_bin() -> &'static str {
    env!("CARGO_BIN_EXE_wtm")
}

#[test]
fn web_console_enforces_loopback_csrf_and_serves_modern_dashboard_contract() {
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

    // 2. Pick a free loopback port and launch `wtm web --max-requests 14`.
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
            "17",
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

    // Req 1: GET / returns offline modern dashboard + strict script-src/style-src 'self' CSP
    let html_resp = send_raw(&format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(html_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(html_resp.contains("Content-Security-Policy:"));
    assert!(html_resp.contains("script-src 'self'"));
    assert!(html_resp.contains("style-src 'self'"));
    assert!(html_resp.contains("require-trusted-types-for 'script'"));
    assert!(!html_resp.contains("'unsafe-inline'"));
    assert!(html_resp.contains(r#"id="cmd-dialog""#));
    assert!(html_resp.contains(r#"closedby="any""#));
    assert!(html_resp.contains(r#"commandfor="proc-table""#));

    // Req 1b-1d: Modular offline assets + traversal guard
    let app_js = send_raw(&format!(
        "GET /assets/app.js HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(app_js.starts_with("HTTP/1.1 200 OK"));
    assert!(app_js.contains("Content-Type: application/javascript; charset=utf-8"));

    let tokens_css = send_raw(&format!(
        "GET /assets/tokens.css HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(tokens_css.starts_with("HTTP/1.1 200 OK"));
    assert!(tokens_css.contains("Content-Type: text/css; charset=utf-8"));

    let traversal = send_raw(&format!(
        "GET /assets/../mod.rs HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    assert!(traversal.starts_with("HTTP/1.1 404 Not Found"));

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
