//! MCP server implementation for seer (rmcp `ServerHandler` + tool dispatch).

use crate::docker;
use crate::logs;
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::mcp::{err_json, ok_json, schema, tool};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

pub const HELP: &str = r#"# seer — read-only container log query

Read the logs of any Docker container on this host through a GET-only socket proxy.
Stateless: Docker is the source of truth, nothing is stored or cached.

## When to use
- A container is misbehaving, crash-looping or returning 500s: `errors(container)` first, then `tail` for context.
- You need to know what a service logged around a deploy or a request: `search(container, pattern, since_seconds)`.
- You do not know the container name: `list_sources()` lists every container (running and stopped).
- Use it BEFORE guessing at a cause from source code alone — the log is the evidence.

## Tool flow
1. `list_sources(include_stopped?)` — find the container name (default includes stopped containers).
2. `errors(container, since_seconds?, limit?)` — preset search for error/fatal/panic/exception/traceback/failed (default last 900 s).
3. `search(container, pattern, since_seconds?, limit?, ignore_case?)` — regex search (default last 3600 s, limit 200).
4. `tail(container, lines?, since_seconds?, grep?, ignore_case?)` — the newest lines (default 200, max 2000); `grep` filters them.
5. `help` — this guide.

## Rules
- Read-only: seer never writes, restarts or mutates a container.
- Logs may contain secrets (tokens, passwords, PII). Do not paste log content into public places or commit it.
- `lines` is capped at 2000 and the returned text at MAX_OUTPUT_BYTES; `truncated: true` means older lines were dropped.
- `grep`/`pattern` are regexes (max 200 chars); an invalid pattern returns `invalid_pattern`.
- `since_seconds` is 0..=86400; 0 means no time filter.
- Container selector: a container name or a 12-64 char hex id.

## REST (same bearer token)
- `GET /v1/sources` · `GET /v1/logs?container=&lines=&since_seconds=&grep=&ignore_case=`
- `GET /v1/search?container=&pattern=&since_seconds=&limit=&ignore_case=`
- `GET /healthz` (open) · `GET /openapi.json`
"#;

/// Preset used by the `errors` tool.
pub const ERRORS_PATTERN: &str = r"\b(error|fatal|panic|exception|traceback|failed)\b";

#[derive(Clone)]
pub struct SeerServer {
    pub proxy_url: Arc<String>,
    pub max_lines_hard: u64,
    pub max_output_bytes: usize,
    pub proxy_timeout: Duration,
}

impl SeerServer {
    pub fn new(
        proxy_url: String,
        max_lines_hard: u64,
        max_output_bytes: usize,
        proxy_timeout: Duration,
    ) -> Self {
        Self {
            proxy_url: Arc::new(proxy_url),
            max_lines_hard,
            max_output_bytes,
            proxy_timeout,
        }
    }

    /// Tool definitions — shared by `tools/list` and `/openapi.json`.
    pub fn tool_defs() -> Vec<Tool> {
        vec![
            tool(
                "help",
                "Return the onboarding and usage guide for seer.",
                schema(json!({}), &[]),
            ),
            tool(
                "list_sources",
                "List the Docker containers whose logs seer can read (name, image, state, status). Call this first when you do not know the container name.",
                schema(
                    json!({
                        "include_stopped": {"type": "boolean", "description": "Include stopped containers (default true)"}
                    }),
                    &[],
                ),
            ),
            tool(
                "tail",
                "Read the newest log lines of a container. Use when a container is misbehaving and you need recent output; pass grep to filter. Default 200 lines, max 2000; truncated:true means older lines were dropped.",
                schema(
                    json!({
                        "container": {"type": "string", "description": "Container name or 12-64 char hex id"},
                        "lines": {"type": "integer", "description": "Number of lines, default 200, max 2000"},
                        "since_seconds": {"type": "integer", "description": "Only logs from the last N seconds, 0-86400 (0 = no time filter)"},
                        "grep": {"type": "string", "description": "Optional regex filter (max 200 chars)"},
                        "ignore_case": {"type": "boolean", "description": "Case-insensitive grep (default true)"}
                    }),
                    &["container"],
                ),
            ),
            tool(
                "search",
                "Regex-search a container's logs over a time window. Use to find a specific message, request id or error around a deploy. Default last 3600 s, limit 200.",
                schema(
                    json!({
                        "container": {"type": "string", "description": "Container name or 12-64 char hex id"},
                        "pattern": {"type": "string", "description": "Regex pattern (max 200 chars)"},
                        "since_seconds": {"type": "integer", "description": "Window in seconds, 0-86400 (default 3600)"},
                        "limit": {"type": "integer", "description": "Max matching lines, default 200, max 2000"},
                        "ignore_case": {"type": "boolean", "description": "Case-insensitive match (default true)"}
                    }),
                    &["container", "pattern"],
                ),
            ),
            tool(
                "errors",
                "Preset search for error/fatal/panic/exception/traceback/failed in a container's logs. Use FIRST when a container is crash-looping or returning 500s. Default last 900 s, limit 100.",
                schema(
                    json!({
                        "container": {"type": "string", "description": "Container name or 12-64 char hex id"},
                        "since_seconds": {"type": "integer", "description": "Window in seconds, 0-86400 (default 900)"},
                        "limit": {"type": "integer", "description": "Max matching lines, default 100, max 2000"}
                    }),
                    &["container"],
                ),
            ),
        ]
    }

    fn arg_err(e: String) -> anyhow::Error {
        anyhow::anyhow!(e)
    }

    /// Dispatch a tool call. Public so integration tests can exercise it directly.
    pub async fn dispatch(&self, name: &str, args: &Args) -> CallToolResult {
        match self.dispatch_inner(name, args).await {
            Ok(value) => ok_json(value),
            Err(err) => err_json(err.to_string()),
        }
    }

    async fn dispatch_inner(&self, name: &str, args: &Args) -> anyhow::Result<Value> {
        match name {
            "help" => Ok(json!({ "help": HELP })),
            "list_sources" => {
                let include_stopped = args::opt_bool(args, "include_stopped")
                    .map_err(Self::arg_err)?
                    .unwrap_or(true);
                self.list_sources(include_stopped).await
            }
            "tail" => {
                let container = args::require_str(args, "container").map_err(Self::arg_err)?;
                let lines = args::opt_u64(args, "lines").map_err(Self::arg_err)?;
                let since_seconds = args::opt_u64(args, "since_seconds").map_err(Self::arg_err)?;
                let grep = args::opt_str(args, "grep").map_err(Self::arg_err)?;
                let ignore_case = args::opt_bool(args, "ignore_case")
                    .map_err(Self::arg_err)?
                    .unwrap_or(true);
                self.tail(
                    &container,
                    lines,
                    since_seconds,
                    grep.as_deref(),
                    ignore_case,
                )
                .await
            }
            "search" => {
                let container = args::require_str(args, "container").map_err(Self::arg_err)?;
                let pattern = args::require_str(args, "pattern").map_err(Self::arg_err)?;
                let since_seconds = args::opt_u64(args, "since_seconds").map_err(Self::arg_err)?;
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                let ignore_case = args::opt_bool(args, "ignore_case")
                    .map_err(Self::arg_err)?
                    .unwrap_or(true);
                self.search(
                    &container,
                    &pattern,
                    since_seconds,
                    limit,
                    ignore_case,
                    None,
                )
                .await
            }
            "errors" => {
                let container = args::require_str(args, "container").map_err(Self::arg_err)?;
                let since_seconds = args::opt_u64(args, "since_seconds").map_err(Self::arg_err)?;
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.search(
                    &container,
                    ERRORS_PATTERN,
                    since_seconds,
                    limit,
                    true,
                    Some("errors"),
                )
                .await
            }
            other => Err(anyhow::anyhow!("unknown tool: {other}")),
        }
    }

    pub async fn list_sources(&self, include_stopped: bool) -> anyhow::Result<Value> {
        let proxy_url = self.proxy_url.clone();
        let timeout = self.proxy_timeout;
        let containers =
            tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<docker::Container>> {
                let resp = docker::raw_get(&proxy_url, "/containers/json?all=1", timeout)?;
                if resp.status != 200 {
                    anyhow::bail!("docker proxy returned HTTP {}", resp.status);
                }
                docker::parse_containers(&resp.body)
            })
            .await
            .map_err(|e| anyhow::anyhow!("docker proxy task failed: {e}"))??;

        let filtered: Vec<&docker::Container> = containers
            .iter()
            .filter(|c| include_stopped || c.state == "running")
            .collect();
        let sources: Vec<Value> = filtered
            .iter()
            .map(|c| {
                json!({
                    "name": c.name,
                    "id": c.id,
                    "image": c.image,
                    "state": c.state,
                    "status": c.status,
                    "created": c.created
                })
            })
            .collect();
        Ok(json!({
            "sources": sources,
            "count": sources.len(),
            "include_stopped": include_stopped
        }))
    }

    /// Fetch and decode the log lines for a selector.
    async fn fetch_lines(
        &self,
        container: &str,
        tail: u64,
        since_seconds: u64,
    ) -> anyhow::Result<Vec<logs::LogLine>> {
        let selector = docker::validate_selector(container).map_err(Self::arg_err)?;
        let since = logs::since_unix(agent_infra_kit::cli::now_epoch(), since_seconds);
        let path = docker::logs_path(&selector, tail, since);
        let proxy_url = self.proxy_url.clone();
        let timeout = self.proxy_timeout;
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<logs::LogLine>> {
            let resp = docker::raw_get(&proxy_url, &path, timeout)?;
            if resp.status != 200 {
                anyhow::bail!("docker proxy returned HTTP {}", resp.status);
            }
            Ok(docker::parse_log_body(&resp.body))
        })
        .await
        .map_err(|e| anyhow::anyhow!("docker proxy task failed: {e}"))?
    }

    /// `tail`: newest lines, optional grep filter.
    pub async fn tail(
        &self,
        container: &str,
        lines: Option<u64>,
        since_seconds: Option<u64>,
        grep: Option<&str>,
        ignore_case: bool,
    ) -> anyhow::Result<Value> {
        let requested = logs::clamp_lines(lines, 200, self.max_lines_hard);
        let since = logs::clamp_since(since_seconds, 0);
        let matcher = match grep {
            Some(pattern) => {
                Some(logs::build_matcher(pattern, ignore_case).map_err(Self::arg_err)?)
            }
            None => None,
        };
        // With a grep we ask for a wider window, then filter and take the newest `lines`.
        let fetch_tail = if matcher.is_some() {
            (requested.saturating_mul(5)).min(self.max_lines_hard)
        } else {
            requested
        };
        let all = self.fetch_lines(container, fetch_tail, since).await?;
        let matched = match &matcher {
            Some(m) => {
                let hits = logs::filter_lines(&all, m);
                let count = hits.len();
                let newest = logs::take_newest(&hits, requested as usize);
                Some((count, newest))
            }
            None => None,
        };
        let (matched_count, selected) = match matched {
            Some((count, newest)) => (Some(count), newest),
            None => (None, logs::take_newest(&all, requested as usize)),
        };
        let (kept, truncated) = logs::cap_bytes(&selected, self.max_output_bytes);
        let mut out = json!({
            "container": container,
            "lines": kept.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
            "returned": kept.len(),
            "truncated": truncated
        });
        if let Some(count) = matched_count {
            out["matched"] = json!(count);
        }
        Ok(out)
    }

    /// `search`: regex over a time window, newest `limit` matches.
    pub async fn search(
        &self,
        container: &str,
        pattern: &str,
        since_seconds: Option<u64>,
        limit: Option<u64>,
        ignore_case: bool,
        preset: Option<&str>,
    ) -> anyhow::Result<Value> {
        let matcher = logs::build_matcher(pattern, ignore_case).map_err(Self::arg_err)?;
        let requested = logs::clamp_lines(limit, 200, self.max_lines_hard);
        let since = logs::clamp_since(since_seconds, 3600);
        let fetch_tail = (requested.saturating_mul(5)).min(self.max_lines_hard);
        let all = self.fetch_lines(container, fetch_tail, since).await?;
        let hits = logs::filter_lines(&all, &matcher);
        let matched = hits.len();
        let newest = logs::take_newest(&hits, requested as usize);
        let (kept, truncated) = logs::cap_bytes(&newest, self.max_output_bytes);
        let mut out = json!({
            "container": container,
            "pattern": pattern,
            "lines": kept.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
            "returned": kept.len(),
            "matched": matched,
            "truncated": truncated
        });
        if let Some(preset) = preset {
            out["preset"] = json!(preset);
        }
        Ok(out)
    }
}

impl ServerHandler for SeerServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("seer", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Read-only container log query for agents. Call `help` first. Use when a container is misbehaving, crash-looping or returning 500s: `errors(container)` first, then `tail` for context; `search(container, pattern, since_seconds)` to find a specific message; `list_sources()` when you do not know the container name. Read-only: seer never writes or restarts a container. Logs may contain secrets — do not paste them into public places.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(Self::tool_defs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = self.dispatch(&request.name, &args).await;
        Ok(result.into())
    }
}
