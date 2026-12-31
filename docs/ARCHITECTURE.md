# Architecture

```
agent client ──POST /mcp (bearer)──┐
CLI / script ──/v1 (bearer)────────┤  axum app (src/app.rs)
                                   ├─ /healthz  (open)
                                   ├─ /openapi.json, /  (bearer)
                                   ├─ /v1/sources, /v1/logs, /v1/search  (bearer)
                                   └─ /mcp  →  StreamableHttpService<SeerServer>  (rmcp)
                                                    │
                                              SeerServer::dispatch  (src/server.rs)
                                                    │
                                          docker (src/docker.rs) + logs (src/logs.rs)
                                                    │
                              GET-only docker-socket-proxy sidecar  (agent-infra-seer-net)
                                                    │
                                            Docker Engine API  (containers/json, containers/{id}/logs)
```

- **Stateless.** seer holds no database and writes no files; Docker is the source of truth.
  Every request performs its own proxy reads.
- **Docker access.** `DOCKER_PROXY_URL` points at the `docker-socket-proxy` sidecar
  (`CONTAINERS=1`, `POST=0`, host socket mounted `ro`) on the service's own network. Only
  `GET /containers/json?all=1` and `GET /containers/{selector}/logs?...` are called.
- **Log parsing.** Docker returns either a multiplexed stream (8-byte frame header: stream type
  1|2, 3 zero bytes, big-endian length) or raw text for TTY containers. `docker::demux` tries
  to decode the whole body as frames; on success lines are tagged by stream, otherwise the body
  is treated as stdout text. Each line's RFC3339 timestamp prefix (from `timestamps=1`) is
  stripped.
- **Filtering and caps (`src/logs.rs`, pure functions).** Order, optional regex filter
  (`ignore_case`, default true), `lines`/`limit` clamp, and a byte cap that keeps the newest
  lines and sets `truncated: true`. When `grep` is given, Docker is asked for
  `min(lines * 5, MAX_LINES_HARD)` lines so filtering has material to match.
- **MCP.** The stateless rmcp `StreamableHttpService` gets a fresh `SeerServer` per request
  (sharing the proxy URL + caps); the bearer check runs in the axum handler; `GET`/`DELETE /mcp`
  are rejected with 405 before reaching rmcp. `tool_defs()` is the single source for
  `tools/list` and `x-mcp-tools`.
- **CLI.** `serve`/`healthcheck`/`version` are local; `list`/`tail`/`search` are thin HTTP
  clients over `/v1`.
