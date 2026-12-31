//! Docker access through a GET-only socket-proxy sidecar.
//!
//! Only two endpoints are ever called: `GET /containers/json?all=1` and
//! `GET /containers/{selector}/logs?...`. The proxy is configured with `POST: "0"`,
//! so seer cannot mutate anything even if it tried.

use crate::logs::{self, LogLine};
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::OnceLock;
use std::time::Duration;

/// A container as reported by `GET /containers/json?all=1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub created: i64,
}

/// Raw HTTP response from the proxy (status + body bytes, no JSON parsing).
#[derive(Debug, Clone)]
pub struct RawResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Blocking GET against the Docker proxy. Returns status + body bytes for any
/// completed exchange; `Err` is a transport failure.
pub fn raw_get(proxy_url: &str, path: &str, timeout: Duration) -> Result<RawResponse> {
    let (host, port, base_path) = parse_http_url(proxy_url)?;
    let target = format!("{base_path}{path}");
    let mut stream = TcpStream::connect((host.as_str(), port))
        .map_err(|e| anyhow!("connect {host}:{port}: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = format!(
        "GET {target} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("malformed HTTP response (no header/body separator)"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = raw[split + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| anyhow!("malformed HTTP status line"))?;
    let chunked = head.lines().any(|l| {
        l.to_ascii_lowercase().starts_with("transfer-encoding:")
            && l.to_ascii_lowercase().contains("chunked")
    });
    let body = if chunked { dechunk(&body) } else { body };
    Ok(RawResponse { status, body })
}

/// Split an `http://host:port/base` URL into its parts. `https://` is accepted by
/// config validation but this blocking helper is plain HTTP only.
fn parse_http_url(url: &str) -> Result<(String, u16, String)> {
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        anyhow!("only plain http:// proxy URLs are supported by the blocking client: {url}")
    })?;
    let (authority, base_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/').to_string()),
        None => (rest, String::new()),
    };
    let (host, port) = match authority.rfind(':') {
        Some(idx) => (
            authority[..idx].to_string(),
            authority[idx + 1..]
                .parse::<u16>()
                .map_err(|_| anyhow!("invalid port in {url}"))?,
        ),
        None => (authority.to_string(), 80u16),
    };
    if host.is_empty() {
        bail!("proxy URL has no host: {url}");
    }
    Ok((host, port, base_path))
}

fn dechunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.windows(2).position(|w| w == b"\r\n") {
        let size_line = String::from_utf8_lossy(&rest[..pos]);
        let Ok(size) = usize::from_str_radix(size_line.trim(), 16) else {
            return body.to_vec();
        };
        if size == 0 {
            break;
        }
        let after = &rest[pos + 2..];
        if after.len() < size {
            return body.to_vec();
        }
        out.extend_from_slice(&after[..size]);
        rest = after[size..]
            .strip_prefix(b"\r\n")
            .unwrap_or(&after[size..]);
    }
    out
}

/// Validate a container selector: a container name (`^[A-Za-z0-9][A-Za-z0-9_.-]{0,100}$`)
/// or a 12–64 character hex id. Anything else is rejected before it reaches the proxy.
pub fn validate_selector(selector: &str) -> Result<String, String> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    let name_re = NAME.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,100}$").unwrap());
    if name_re.is_match(selector) {
        return Ok(selector.to_string());
    }
    let is_hex_id =
        (12..=64).contains(&selector.len()) && selector.chars().all(|c| c.is_ascii_hexdigit());
    if is_hex_id {
        return Ok(selector.to_string());
    }
    Err(format!(
        "invalid container selector: {selector:?} (use a container name or a 12-64 char hex id)"
    ))
}

/// Parse `GET /containers/json?all=1` into containers (name has the leading `/` stripped).
pub fn parse_containers(body: &[u8]) -> Result<Vec<Container>> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|e| anyhow!("docker proxy returned invalid JSON: {e}"))?;
    let arr = value
        .as_array()
        .ok_or_else(|| anyhow!("docker proxy returned a non-array container list"))?;
    let mut out = Vec::with_capacity(arr.len());
    for c in arr {
        let id = c
            .get("Id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let name = c
            .get("Names")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(|s| s.trim_start_matches('/').to_string())
            .unwrap_or_else(|| id.chars().take(12).collect());
        let image = c
            .get("Image")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = c
            .get("State")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let status = c
            .get("Status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let created = c.get("Created").and_then(Value::as_i64).unwrap_or(0);
        out.push(Container {
            id,
            name,
            image,
            state,
            status,
            created,
        });
    }
    Ok(out)
}

/// Build the logs path for a selector.
pub fn logs_path(selector: &str, tail: u64, since: Option<i64>) -> String {
    let mut path =
        format!("/containers/{selector}/logs?stdout=1&stderr=1&timestamps=1&tail={tail}");
    if let Some(since) = since {
        path.push_str(&format!("&since={since}"));
    }
    path
}

/// Decode a logs body into timestamp-stripped lines.
pub fn parse_log_body(body: &[u8]) -> Vec<LogLine> {
    logs::decode_body(body)
        .into_iter()
        .map(|mut line| {
            line.text = logs::strip_timestamp(&line.text).to_string();
            line
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_accepts_names_and_hex_ids() {
        assert!(validate_selector("agent-infra-claimd").is_ok());
        assert!(validate_selector("a").is_ok());
        assert!(validate_selector("web_1.2-3").is_ok());
        assert!(validate_selector("0123456789ab").is_ok());
        assert!(validate_selector(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn selector_rejects_traversal_and_short_ids() {
        assert!(validate_selector("../etc/passwd").is_err());
        assert!(validate_selector("name/with/slash").is_err());
        assert!(validate_selector("name?x=1").is_err());
        assert!(validate_selector("").is_err());
        assert!(validate_selector("-leading-dash").is_err());
        assert!(validate_selector("0123456789a").is_ok()); // 11 chars: valid as a name
        assert!(validate_selector(&"z".repeat(65)).is_ok()); // 65 chars: still a valid name
        assert!(validate_selector(&"z".repeat(102)).is_err()); // >101 chars, not a name
        assert!(validate_selector("g".repeat(12).as_str()).is_ok()); // 12 chars: valid as a name
        assert!(validate_selector("bad name with spaces").is_err());
        assert!(validate_selector(&"a".repeat(102)).is_err()); // 102 chars: too long for a name
    }

    #[test]
    fn logs_path_includes_tail_and_optional_since() {
        assert_eq!(
            logs_path("web", 200, None),
            "/containers/web/logs?stdout=1&stderr=1&timestamps=1&tail=200"
        );
        assert_eq!(
            logs_path("web", 50, Some(1_000)),
            "/containers/web/logs?stdout=1&stderr=1&timestamps=1&tail=50&since=1000"
        );
    }

    #[test]
    fn parses_container_list_and_strips_leading_slash() {
        let body = br#"[{"Id":"abc123","Names":["/agent-infra-seer"],"Image":"seer:latest","State":"running","Status":"Up 2 hours","Created":1700000000}]"#;
        let containers = parse_containers(body).unwrap();
        assert_eq!(containers.len(), 1);
        assert_eq!(containers[0].name, "agent-infra-seer");
        assert_eq!(containers[0].state, "running");
        assert_eq!(containers[0].created, 1_700_000_000);
    }

    #[test]
    fn parse_log_body_strips_timestamps() {
        let body = b"2026-12-31T09:30:00.123456789Z hello\n2026-12-31T09:30:01.000000000Z world\n";
        let lines = parse_log_body(body);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "hello");
        assert_eq!(lines[1].text, "world");
    }
}
