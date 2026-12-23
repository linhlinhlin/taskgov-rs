//! Strict loopback-only HTTP/1.1 request parser, security headers, CSRF Origin/Host verifier,
//! and response encoder for `wtm web` (`#![forbid(unsafe_code)]`, zero external HTTP crates).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub(super) const MAX_HTTP_REQUEST_BYTES: usize = 8_192;
const REQUEST_DEADLINE: Duration = Duration::from_secs(2);

const UNIQUE_SECURITY_HEADERS: &[&str] = &[
    "host",
    "origin",
    "sec-fetch-site",
    "content-type",
    "content-length",
];

#[derive(Debug, Clone)]
pub(super) struct HttpRequest {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) query: HashMap<String, String>,
    pub(super) headers: HashMap<String, String>,
    pub(super) body: Vec<u8>,
}

/// Validates that `bind` resolves to a strict loopback IP (`127.0.0.1` or `::1`) so local process
/// telemetry and governor controls are never accidentally exposed on a LAN interface.
pub(super) fn parse_loopback_bind(bind: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = bind
        .parse()
        .map_err(|e| format!("invalid --bind socket address `{bind}`: {e}"))?;
    if !addr.ip().is_loopback() {
        return Err(format!(
            "refusing non-loopback bind `{bind}`: `wtm web` only binds to 127.0.0.1 or [::1]"
        ));
    }
    Ok(addr)
}

/// Verifies `Host` and CSRF headers (`Origin`, `Sec-Fetch-Site`, `Content-Type`) against the
/// bound loopback address to defeat DNS-rebinding, cross-site subresource triggers, and CSRF.
pub(super) fn verify_loopback_request(
    req: &HttpRequest,
    bound_addr: SocketAddr,
) -> Result<(), String> {
    let port = bound_addr.port();
    let host = req
        .headers
        .get("host")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let mut allowed_hosts = vec![
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
        bound_addr.to_string().to_ascii_lowercase(),
    ];
    if port == 80 {
        allowed_hosts.push("127.0.0.1".into());
        allowed_hosts.push("localhost".into());
        allowed_hosts.push("[::1]".into());
        allowed_hosts.push(bound_addr.ip().to_string().to_ascii_lowercase());
    }
    if !allowed_hosts.iter().any(|h| h == &host) {
        return Err(format!("rejected untrusted Host header `{host}`"));
    }

    // Block cross-site subresource triggers (e.g. `<img src="http://127.0.0.1:7842/api/inspect">`)
    // against expensive kernel diagnostic endpoints.
    if req.path.starts_with("/api/") {
        if let Some(sfs) = req.headers.get("sec-fetch-site") {
            let v = sfs.trim().to_ascii_lowercase();
            if v != "same-origin" && v != "none" {
                return Err(format!("rejected cross-site API Sec-Fetch-Site `{v}`"));
            }
        }
    }

    if req.method == "POST" {
        // Strict MIME essence match (rejects CORS-safelisted `text/plain; x=application/json`).
        let ct_essence = req
            .headers
            .get("content-type")
            .and_then(|s| s.split(';').next())
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if ct_essence != "application/json" {
            return Err("POST requests require exact Content-Type: application/json".into());
        }

        let mut allowed_origins = vec![
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
            format!("http://[::1]:{port}"),
            format!("http://{bound_addr}").to_ascii_lowercase(),
        ];
        if port == 80 {
            allowed_origins.push("http://127.0.0.1".into());
            allowed_origins.push("http://localhost".into());
            allowed_origins.push("http://[::1]".into());
        }

        // Fail-closed CSRF proof: at least one positive same-origin header (`Origin` or
        // `Sec-Fetch-Site: same-origin`) MUST be present, and if both are present BOTH must pass.
        let mut has_positive_proof = false;
        if let Some(sfs) = req.headers.get("sec-fetch-site") {
            let v = sfs.trim().to_ascii_lowercase();
            if v != "same-origin" {
                return Err(format!(
                    "rejected non-same-origin POST Sec-Fetch-Site `{v}`"
                ));
            }
            has_positive_proof = true;
        }
        if let Some(origin) = req.headers.get("origin") {
            let o = origin.trim().to_ascii_lowercase();
            if !allowed_origins.iter().any(|a| a == &o) {
                return Err(format!("rejected cross-origin POST Origin `{o}`"));
            }
            has_positive_proof = true;
        }
        if !has_positive_proof {
            return Err(
                "POST requests require a verified same-origin Origin or Sec-Fetch-Site header"
                    .into(),
            );
        }
    }
    Ok(())
}

/// Reads one bounded HTTP/1.1 request (`<= 8 KiB`) under a strict total-request deadline
/// so single-threaded slowloris trickles or integer-overflow `Content-Length` frames fail cleanly.
pub(super) fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, String> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    let _ = stream.set_write_timeout(Some(REQUEST_DEADLINE));

    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let mut header_end: Option<usize> = None;
    let mut total_len: Option<usize> = None;

    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err("HTTP request timed out".into());
        };
        if remaining.is_zero() {
            return Err("HTTP request timed out".into());
        }
        let _ = stream.set_read_timeout(Some(remaining));

        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("read error: {e}"))?;
        if n == 0 {
            break;
        }
        let next_len = buf
            .len()
            .checked_add(n)
            .ok_or_else(|| "HTTP request length overflow".to_string())?;
        if next_len > MAX_HTTP_REQUEST_BYTES {
            return Err("HTTP request exceeded 8 KiB TigerStyle bound".into());
        }
        buf.extend_from_slice(&chunk[..n]);

        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let end = pos + 4;
                let content_len = parse_content_length(&buf[..pos])?;
                let expected = end
                    .checked_add(content_len)
                    .ok_or_else(|| "Content-Length integer overflow".to_string())?;
                if expected > MAX_HTTP_REQUEST_BYTES {
                    return Err("HTTP body exceeded 8 KiB bound".into());
                }
                header_end = Some(end);
                total_len = Some(expected);
            }
        }
        if let Some(expected) = total_len {
            if buf.len() >= expected {
                break;
            }
        }
    }

    let end = header_end.ok_or_else(|| "incomplete HTTP request headers".to_string())?;
    let expected = total_len.ok_or_else(|| "missing HTTP framing state".to_string())?;
    if buf.len() < expected {
        return Err("truncated HTTP request body".into());
    }

    let head_str = std::str::from_utf8(&buf[..end - 4])
        .map_err(|_| "HTTP headers contain invalid UTF-8".to_string())?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines
        .next()
        .ok_or_else(|| "empty HTTP request".to_string())?;
    let mut parts = req_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing HTTP method".to_string())?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or_else(|| "missing HTTP target".to_string())?;

    let (raw_path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), parse_query(q)),
        None => (target.to_string(), HashMap::new()),
    };

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err("malformed HTTP header line".into());
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_string();
        if UNIQUE_SECURITY_HEADERS.contains(&key.as_str()) && headers.contains_key(&key) {
            return Err(format!("duplicate HTTP header `{key}` rejected"));
        }
        headers.insert(key, val);
    }

    let body = buf[end..expected].to_vec();

    Ok(HttpRequest {
        method,
        path: raw_path,
        query,
        headers,
        body,
    })
}

fn parse_content_length(header_bytes: &[u8]) -> Result<usize, String> {
    let s = std::str::from_utf8(header_bytes)
        .map_err(|_| "HTTP headers contain invalid UTF-8".to_string())?;
    let mut parsed: Option<usize> = None;
    for line in s.split("\r\n").skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if parsed.is_some() {
                    return Err("duplicate Content-Length header rejected".into());
                }
                let raw = v.trim();
                if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("invalid Content-Length `{raw}`"));
                }
                let n = raw
                    .parse::<usize>()
                    .map_err(|_| format!("Content-Length overflow `{raw}`"))?;
                if n > MAX_HTTP_REQUEST_BYTES {
                    return Err("Content-Length exceeded 8 KiB bound".into());
                }
                parsed = Some(n);
            }
        }
    }
    Ok(parsed.unwrap_or(0))
}

fn parse_query(q: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    map
}

pub(super) fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) {
    write_http_response_cached(stream, status, reason, content_type, "no-store", body);
}

pub(super) fn write_http_response_cached(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    cache_control: &str,
    body: &[u8],
) {
    let csp = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; require-trusted-types-for 'script'";
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: {cache_control}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\n\
         Referrer-Policy: no-referrer\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\n\
         Cross-Origin-Resource-Policy: same-origin\r\n\
         Permissions-Policy: camera=(), geolocation=(), microphone=()\r\n\
         Content-Security-Policy: {csp}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound() -> SocketAddr {
        "127.0.0.1:7842".parse().unwrap()
    }

    fn sample_post(
        host: &str,
        origin: Option<&str>,
        sfs: Option<&str>,
        content_type: &str,
    ) -> HttpRequest {
        let mut headers = HashMap::new();
        headers.insert("host".into(), host.into());
        headers.insert("content-type".into(), content_type.into());
        if let Some(o) = origin {
            headers.insert("origin".into(), o.into());
        }
        if let Some(s) = sfs {
            headers.insert("sec-fetch-site".into(), s.into());
        }
        HttpRequest {
            method: "POST".into(),
            path: "/api/dry-run".into(),
            query: HashMap::new(),
            headers,
            body: br#"{"dry_run":true}"#.to_vec(),
        }
    }

    #[test]
    fn loopback_bind_rejects_wildcard_and_lan_addresses() {
        assert!(parse_loopback_bind("127.0.0.1:7842").is_ok());
        assert!(parse_loopback_bind("[::1]:7842").is_ok());
        assert!(parse_loopback_bind("0.0.0.0:7842").is_err());
        assert!(parse_loopback_bind("192.168.1.50:7842").is_err());
    }

    #[test]
    fn csrf_and_dns_rebinding_guards_block_bypasses_and_missing_proofs() {
        let ok_req = sample_post(
            "127.0.0.1:7842",
            Some("http://127.0.0.1:7842"),
            Some("same-origin"),
            "application/json; charset=utf-8",
        );
        assert!(verify_loopback_request(&ok_req, bound()).is_ok());

        let bad_host = sample_post(
            "evil.local:7842",
            Some("http://127.0.0.1:7842"),
            Some("same-origin"),
            "application/json",
        );
        assert!(verify_loopback_request(&bad_host, bound()).is_err());

        let bad_origin = sample_post(
            "127.0.0.1:7842",
            Some("https://attacker.example"),
            Some("same-origin"),
            "application/json",
        );
        assert!(verify_loopback_request(&bad_origin, bound()).is_err());

        // B2: CORS-safelisted `text/plain; x=application/json` MUST be rejected.
        let safelisted_ct = sample_post(
            "127.0.0.1:7842",
            Some("http://127.0.0.1:7842"),
            Some("same-origin"),
            "text/plain; x=application/json",
        );
        assert!(verify_loopback_request(&safelisted_ct, bound()).is_err());

        // B2: Missing BOTH Origin and Sec-Fetch-Site MUST fail closed.
        let missing_both = sample_post("127.0.0.1:7842", None, None, "application/json");
        assert!(verify_loopback_request(&missing_both, bound()).is_err());

        // B2: `Sec-Fetch-Site: none` on POST MUST be rejected.
        let sfs_none = sample_post("127.0.0.1:7842", None, Some("none"), "application/json");
        assert!(verify_loopback_request(&sfs_none, bound()).is_err());

        // Cross-site GET against /api/* MUST be rejected.
        let mut cross_get_headers = HashMap::new();
        cross_get_headers.insert("host".into(), "127.0.0.1:7842".into());
        cross_get_headers.insert("sec-fetch-site".into(), "cross-site".into());
        let cross_get = HttpRequest {
            method: "GET".into(),
            path: "/api/inspect".into(),
            query: HashMap::new(),
            headers: cross_get_headers,
            body: Vec::new(),
        };
        assert!(verify_loopback_request(&cross_get, bound()).is_err());
    }

    #[test]
    fn content_length_parser_rejects_overflow_malformed_and_duplicates() {
        assert_eq!(
            parse_content_length(b"POST / HTTP/1.1\r\nContent-Length: 16").unwrap(),
            16
        );
        assert!(
            parse_content_length(b"POST / HTTP/1.1\r\nContent-Length: 18446744073709551615")
                .is_err()
        );
        assert!(parse_content_length(b"POST / HTTP/1.1\r\nContent-Length: -5").is_err());
        assert!(parse_content_length(b"POST / HTTP/1.1\r\nContent-Length: abc").is_err());
        assert!(parse_content_length(
            b"POST / HTTP/1.1\r\nContent-Length: 10\r\nContent-Length: 20"
        )
        .is_err());
    }
}
