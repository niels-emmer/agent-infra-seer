//! HTTP + MCP router for seer: /healthz, /openapi.json, /mcp and the /v1 REST API.

use crate::server::SeerServer;
use agent_infra_kit::http;
use agent_infra_kit::mcp::RequestAuth;
use agent_infra_kit::openapi::build_openapi;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get};
use axum::{middleware, Router};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower::Service;
use tower_http::limit::RequestBodyLimitLayer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct AppState {
    pub server: SeerServer,
    pub token: Arc<String>,
    pub started: Instant,
    pub openapi: Arc<Value>,
    pub mcp: StreamableHttpService<SeerServer, LocalSessionManager>,
}

/// Build the state (openapi document, MCP service) from the server config and token.
pub fn build_state(
    proxy_url: String,
    token: String,
    public_base_url: &str,
    max_lines_hard: u64,
    max_output_bytes: usize,
    proxy_timeout: Duration,
) -> AppState {
    let server = SeerServer::new(proxy_url, max_lines_hard, max_output_bytes, proxy_timeout);
    let mcp_server = server.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(mcp_server.clone()),
        Arc::new(LocalSessionManager::default()),
        http::streamable_config(&[]),
    );
    let openapi = build_openapi(
        "seer",
        VERSION,
        "Read-only container log query for agents. MCP (Streamable HTTP, JSON-RPC 2.0) at POST /mcp; everything except GET /healthz requires a bearer token. The x-mcp-tools extension lists the MCP tools and their JSON Schemas.",
        public_base_url,
        &SeerServer::tool_defs(),
        api_paths(),
    );
    AppState {
        server,
        token: Arc::new(token),
        started: Instant::now(),
        openapi: Arc::new(openapi),
        mcp,
    }
}

/// Build the axum application.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/openapi.json", get(openapi_handler))
        .route("/", get(root))
        .route("/mcp", any(mcp_handler))
        .route("/v1/sources", get(list_sources))
        .route("/v1/logs", get(logs))
        .route("/v1/search", get(search))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(middleware::from_fn(http::security_headers))
        .with_state(state)
}

fn api_paths() -> Value {
    json!({
        "/v1/sources": {
            "get": {
                "summary": "List containers whose logs seer can read (query: include_stopped, default true)",
                "responses": {"200": {"description": "Container list"}, "401": {"description": "Unauthorized"}}
            }
        },
        "/v1/logs": {
            "get": {
                "summary": "Tail a container's logs (query: container, lines, since_seconds, grep, ignore_case)",
                "responses": {"200": {"description": "Log lines"}, "400": {"description": "Invalid request"}, "401": {"description": "Unauthorized"}}
            }
        },
        "/v1/search": {
            "get": {
                "summary": "Regex-search a container's logs (query: container, pattern, since_seconds, limit, ignore_case)",
                "responses": {"200": {"description": "Matching log lines"}, "400": {"description": "Invalid request"}, "401": {"description": "Unauthorized"}}
            }
        }
    })
}

async fn healthz(State(st): State<AppState>) -> Json<Value> {
    Json(http::health_json(VERSION, st.started.elapsed()))
}

async fn openapi_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json((*st.openapi).clone()).into_response()
}

async fn root(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json(json!({
        "service": "seer",
        "version": VERSION,
        "description": "Read-only container log query for agents",
        "docs": "https://github.com/niels-emmer/agent-infra-seer/blob/main/API.md",
        "mcp": "/mcp",
        "openapi": "/openapi.json",
        "health": "/healthz"
    }))
    .into_response()
}

async fn mcp_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    mut req: axum::extract::Request,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    // The server is stateless: only POST /mcp exists; GET/DELETE are 405.
    if req.method() != axum::http::Method::POST {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({"error": "method_not_allowed", "message": "POST /mcp only (stateless, no SSE or sessions)"})),
        )
            .into_response();
    }
    req.extensions_mut()
        .insert(RequestAuth("default".to_string()));
    let mut service = st.mcp.clone();
    match service.call(req).await {
        Ok(resp) => resp.into_response(),
        Err(err) => {
            tracing::error!(%err, "mcp service error");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

fn json_or_error(result: anyhow::Result<Value>) -> Response {
    match result {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SourcesQuery {
    include_stopped: Option<bool>,
}

async fn list_sources(
    State(st): State<AppState>,
    Query(q): Query<SourcesQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let include_stopped = q.include_stopped.unwrap_or(true);
    json_or_error(st.server.list_sources(include_stopped).await)
}

#[derive(Deserialize)]
struct LogsQuery {
    container: String,
    lines: Option<u64>,
    since_seconds: Option<u64>,
    grep: Option<String>,
    ignore_case: Option<bool>,
}

async fn logs(
    State(st): State<AppState>,
    Query(q): Query<LogsQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let ignore_case = q.ignore_case.unwrap_or(true);
    let result = st
        .server
        .tail(
            &q.container,
            q.lines,
            q.since_seconds,
            q.grep.as_deref(),
            ignore_case,
        )
        .await;
    json_or_error(result)
}

#[derive(Deserialize)]
struct SearchQuery {
    container: String,
    pattern: String,
    since_seconds: Option<u64>,
    limit: Option<u64>,
    ignore_case: Option<bool>,
}

async fn search(
    State(st): State<AppState>,
    Query(q): Query<SearchQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let ignore_case = q.ignore_case.unwrap_or(true);
    let result = st
        .server
        .search(
            &q.container,
            &q.pattern,
            q.since_seconds,
            q.limit,
            ignore_case,
            None,
        )
        .await;
    json_or_error(result)
}
