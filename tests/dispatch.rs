//! MCP dispatch-layer integration tests against a mock Docker proxy on 127.0.0.1:0.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rmcp::model::CallToolResult;
use rmcp::ServerHandler;
use seer::server::{SeerServer, ERRORS_PATTERN, HELP};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

/// Mock Docker proxy: serves a fixed container list and a fixed log body.
#[derive(Clone)]
struct MockProxy {
    containers: Arc<String>,
    logs: Arc<Vec<u8>>,
    logs_status: Arc<u16>,
    list_status: Arc<u16>,
}

async fn mock_containers(State(p): State<MockProxy>) -> Response {
    if *p.list_status != 200 {
        return (StatusCode::from_u16(*p.list_status).unwrap(), "boom").into_response();
    }
    (
        [("content-type", "application/json")],
        (*p.containers).clone(),
    )
        .into_response()
}

async fn mock_logs(
    State(p): State<MockProxy>,
    Path(_selector): Path<String>,
    Query(_q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    if *p.logs_status != 200 {
        return (StatusCode::from_u16(*p.logs_status).unwrap(), "boom").into_response();
    }
    (StatusCode::OK, (*p.logs).clone()).into_response()
}

async fn spawn_proxy(proxy: MockProxy) -> String {
    let app = Router::new()
        .route("/containers/json", get(mock_containers))
        .route("/containers/{selector}/logs", get(mock_logs))
        .with_state(proxy);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock proxy");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn frame(stream_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![stream_type, 0, 0, 0];
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn sample_logs() -> Vec<u8> {
    let mut body = frame(1, b"2026-12-31T09:30:00.000000000Z INFO server started\n");
    body.extend(frame(
        2,
        b"2026-12-31T09:30:01.000000000Z ERROR database connection failed\n",
    ));
    body.extend(frame(
        1,
        b"2026-12-31T09:30:02.000000000Z INFO request handled\n",
    ));
    body.extend(frame(
        2,
        b"2026-12-31T09:30:03.000000000Z panic: index out of bounds\n",
    ));
    body
}

fn sample_containers() -> String {
    json!([
        {"Id": "aaaaaaaaaaaa", "Names": ["/agent-infra-seer"], "Image": "seer:latest", "State": "running", "Status": "Up 2 hours", "Created": 1700000000},
        {"Id": "bbbbbbbbbbbb", "Names": ["/agent-infra-claimd"], "Image": "claimd:latest", "State": "exited", "Status": "Exited (0) 1 hour ago", "Created": 1700000001}
    ])
    .to_string()
}

async fn server_with(proxy: MockProxy) -> SeerServer {
    let url = spawn_proxy(proxy).await;
    SeerServer::new(url, 2000, 262_144, Duration::from_secs(5))
}

async fn healthy_server() -> SeerServer {
    server_with(MockProxy {
        containers: Arc::new(sample_containers()),
        logs: Arc::new(sample_logs()),
        logs_status: Arc::new(200),
        list_status: Arc::new(200),
    })
    .await
}

fn as_args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn structured(result: CallToolResult) -> Value {
    result
        .structured_content
        .unwrap_or_else(|| json!({"error": "no structured content"}))
}

#[test]
fn tool_defs_cover_the_public_surface() {
    let names: BTreeSet<String> = SeerServer::tool_defs()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let expected: BTreeSet<String> = ["help", "list_sources", "tail", "search", "errors"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names, expected);
}

#[test]
fn usage_contract_triggers_are_present() {
    let server = SeerServer::new(
        "http://127.0.0.1:1".to_string(),
        2000,
        262_144,
        Duration::from_secs(1),
    );
    let instructions = server
        .get_info()
        .instructions
        .expect("server instructions set");
    for phrase in [
        "Read-only container log query",
        "crash-looping",
        "errors(container)",
        "tail",
        "search(container, pattern, since_seconds)",
        "list_sources()",
        "never writes or restarts",
        "may contain secrets",
    ] {
        assert!(
            instructions.contains(phrase),
            "instructions missing {phrase:?}: {instructions}"
        );
    }

    let defs = SeerServer::tool_defs();
    let desc = |name: &str| {
        defs.iter()
            .find(|t| t.name == name)
            .and_then(|t| t.description.as_deref())
            .unwrap_or("")
            .to_string()
    };
    assert!(desc("errors").contains("FIRST"));
    assert!(desc("tail").contains("newest log lines"));
    assert!(desc("search").contains("Regex-search"));
    assert!(desc("list_sources").contains("container name"));

    assert!(HELP.contains("## When to use"));
    assert!(HELP.contains("## Tool flow"));
    assert!(HELP.contains("## Rules"));
    assert!(HELP.contains("Read-only"));
    assert!(HELP.contains("may contain secrets"));
}

#[tokio::test]
async fn dispatch_help_and_list_sources() {
    let server = healthy_server().await;

    let help = structured(server.dispatch("help", &as_args(json!({}))).await);
    assert!(help["help"].as_str().unwrap_or("").contains("seer"));

    let all = structured(server.dispatch("list_sources", &as_args(json!({}))).await);
    assert_eq!(all["count"], 2);
    assert_eq!(all["sources"][0]["name"], "agent-infra-seer");
    assert_eq!(all["sources"][1]["state"], "exited");

    let running = structured(
        server
            .dispatch("list_sources", &as_args(json!({"include_stopped": false})))
            .await,
    );
    assert_eq!(running["count"], 1);
    assert_eq!(running["sources"][0]["name"], "agent-infra-seer");
}

#[tokio::test]
async fn dispatch_tail_returns_newest_lines() {
    let server = healthy_server().await;
    let result = structured(
        server
            .dispatch("tail", &as_args(json!({"container": "agent-infra-seer"})))
            .await,
    );
    assert_eq!(result["container"], "agent-infra-seer");
    assert_eq!(result["returned"], 4);
    assert_eq!(result["truncated"], false);
    let lines = result["lines"].as_array().expect("lines array");
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0], "INFO server started");
    assert_eq!(lines[3], "panic: index out of bounds");
    assert!(result.get("matched").is_none());
}

#[tokio::test]
async fn dispatch_tail_with_grep_filters_and_reports_matched() {
    let server = healthy_server().await;
    let result = structured(
        server
            .dispatch(
                "tail",
                &as_args(json!({"container": "agent-infra-seer", "grep": "error"})),
            )
            .await,
    );
    assert_eq!(result["matched"], 1);
    assert_eq!(result["returned"], 1);
    assert_eq!(result["lines"][0], "ERROR database connection failed");
}

#[tokio::test]
async fn dispatch_search_and_errors() {
    let server = healthy_server().await;

    let search = structured(
        server
            .dispatch(
                "search",
                &as_args(json!({"container": "agent-infra-seer", "pattern": "INFO"})),
            )
            .await,
    );
    assert_eq!(search["pattern"], "INFO");
    assert_eq!(search["matched"], 2);
    assert_eq!(search["returned"], 2);

    let errors = structured(
        server
            .dispatch("errors", &as_args(json!({"container": "agent-infra-seer"})))
            .await,
    );
    assert_eq!(errors["preset"], "errors");
    assert_eq!(errors["pattern"], ERRORS_PATTERN);
    assert_eq!(errors["matched"], 2);
    let lines = errors["lines"].as_array().expect("lines");
    assert!(lines[0].as_str().unwrap().contains("ERROR"));
    assert!(lines[1].as_str().unwrap().contains("panic"));
}

#[tokio::test]
async fn dispatch_invalid_pattern_and_selector_are_structured_errors() {
    let server = healthy_server().await;

    let bad_pattern = server
        .dispatch(
            "search",
            &as_args(json!({"container": "agent-infra-seer", "pattern": "("})),
        )
        .await;
    assert_eq!(bad_pattern.is_error, Some(true));
    let json = structured(bad_pattern);
    assert!(json["error"]
        .as_str()
        .unwrap_or("")
        .starts_with("invalid_pattern"));

    let bad_selector = server
        .dispatch("tail", &as_args(json!({"container": "../etc/passwd"})))
        .await;
    assert_eq!(bad_selector.is_error, Some(true));
    assert!(structured(bad_selector)["error"]
        .as_str()
        .unwrap_or("")
        .contains("invalid container selector"));

    let unknown = server.dispatch("nope", &as_args(json!({}))).await;
    assert_eq!(unknown.is_error, Some(true));
    assert!(structured(unknown)["error"]
        .as_str()
        .unwrap_or("")
        .contains("unknown tool"));
}

#[tokio::test]
async fn proxy_500_and_404_become_structured_errors() {
    let server_500 = server_with(MockProxy {
        containers: Arc::new(sample_containers()),
        logs: Arc::new(sample_logs()),
        logs_status: Arc::new(500),
        list_status: Arc::new(500),
    })
    .await;
    let list = server_500
        .dispatch("list_sources", &as_args(json!({})))
        .await;
    assert_eq!(list.is_error, Some(true));
    assert!(structured(list)["error"]
        .as_str()
        .unwrap_or("")
        .contains("HTTP 500"));

    let tail = server_500
        .dispatch("tail", &as_args(json!({"container": "agent-infra-seer"})))
        .await;
    assert_eq!(tail.is_error, Some(true));
    assert!(structured(tail)["error"]
        .as_str()
        .unwrap_or("")
        .contains("HTTP 500"));

    let server_404 = server_with(MockProxy {
        containers: Arc::new(sample_containers()),
        logs: Arc::new(sample_logs()),
        logs_status: Arc::new(404),
        list_status: Arc::new(200),
    })
    .await;
    let tail = server_404
        .dispatch("tail", &as_args(json!({"container": "agent-infra-seer"})))
        .await;
    assert_eq!(tail.is_error, Some(true));
    assert!(structured(tail)["error"]
        .as_str()
        .unwrap_or("")
        .contains("HTTP 404"));
}

#[tokio::test]
async fn byte_cap_truncates_and_keeps_newest() {
    let mut body = Vec::new();
    for i in 0..10 {
        body.extend(frame(
            1,
            format!("2026-12-31T09:30:00.000000000Z line-{i}\n").as_bytes(),
        ));
    }
    let url = spawn_proxy(MockProxy {
        containers: Arc::new(sample_containers()),
        logs: Arc::new(body),
        logs_status: Arc::new(200),
        list_status: Arc::new(200),
    })
    .await;
    // Each line costs 8 bytes ("line-N" + newline); 24 bytes keeps 3 lines.
    let server = SeerServer::new(url, 2000, 24, Duration::from_secs(5));
    let result = structured(
        server
            .dispatch("tail", &as_args(json!({"container": "agent-infra-seer"})))
            .await,
    );
    assert_eq!(result["truncated"], true);
    assert_eq!(result["returned"], 3);
    let lines = result["lines"].as_array().expect("lines");
    assert_eq!(lines[0], "line-7");
    assert_eq!(lines[2], "line-9");
}
