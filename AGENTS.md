# seer — working contract

Read-only container log query for agents: tail, grep-search and error-preset search over the containers on the host, through a GET-only Docker socket proxy. **Stateless — no SQLite, no volume** (documented deviation; Docker is the source of truth). **MCP over Streamable HTTP + HTTP API, LAN-only, bearer-token protected.** No UI, no user accounts.

Suite context: `agent-infra` (https://github.com/niels-emmer/agent-infra) — shared conventions in its `docs/CONVENTIONS.md`; shared crate `agent-infra-kit` pinned in `Cargo.toml`.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
cargo run -- serve          # needs MCP_TOKEN (>=16 chars), PORT (default 8797), DOCKER_PROXY_URL
```

## Architecture map

- `src/docker.rs` — Docker API over the GET-only proxy: `list_containers`, `fetch_logs`, selector validation (name or hex id), multiplexed-stream demux (8-byte frames) with raw-text fallback, timestamp stripping, container-list mapping.
- `src/logs.rs` — pure log logic: line filtering by regex, order, byte cap (newest kept) and truncation flags, the `errors` preset, `since` computation.
- `src/server.rs` — `SeerServer` (rmcp `ServerHandler`), `tool_defs()` (shared with OpenAPI), `HELP`, dispatch.
- `src/app.rs` — axum router: `/healthz` (open), `/openapi.json` + `/mcp` + `/` (bearer), `/v1/sources`, `/v1/logs`, `/v1/search`; `GET`/`DELETE /mcp` → 405.
- `src/config.rs` — env config (`PORT`, `BIND_HOST`, `PUBLIC_BASE_URL`, `DOCKER_PROXY_URL`, `MAX_LINES_HARD`, `MAX_OUTPUT_BYTES`, `PROXY_TIMEOUT_SECONDS`, `MCP_TOKEN`/`MCP_TOKEN_FILE`).
- `src/main.rs` — clap CLI: `serve`, `healthcheck`, `version`, HTTP client subcommands (`list`, `tail`, `search`).
- `tests/dispatch.rs` — MCP dispatch against a mock Docker proxy (axum on 127.0.0.1:0); `tests/auth.rs` — 401/405/REST route checks.

## Invariants / traps

- **Bearer on everything except `GET /healthz`**. `MCP_TOKEN_FILE` wins over `MCP_TOKEN`; fail-closed; constant-time compare. `GET`/`DELETE /mcp` are explicitly 405 (stateless).
- **Read-only**: the sidecar proxy is `CONTAINERS=1`, `POST=0`, socket mounted `ro`. seer never writes, restarts, execs or mutates anything.
- **Never log or cache log content.** Request logs carry method/path/status/duration only. No database, no files written.
- **Container selector**: `^[A-Za-z0-9][A-Za-z0-9_.-]{0,100}$` or 12–64 char hex id — validated before it is put in the proxy URL path (no path smuggling).
- **`DOCKER_PROXY_URL`** must be `http://` or `https://` with a host (validated at config load); the proxy URL is fixed from env, never caller-controlled. No redirects.
- **Log body parsing**: multiplexed frames (`[stream_type 1|2,0,0,0,size_be_u32] + bytes`) are demuxed when the whole body decodes cleanly to frames; otherwise the body is raw text. Timestamp prefixes are stripped.
- **Caps**: `lines` default 200 / hard cap `MAX_LINES_HARD` (2000); returned text capped at `MAX_OUTPUT_BYTES` (256 KiB) keeping the newest lines (`truncated: true`); with `grep` Docker is asked for `min(lines*5, 2000)` lines. `since_seconds` 0..=86400. Regex ≤200 chars (linear-time `regex` crate). Proxy timeout 10 s.
- **Agent usage contract stays in sync:** MCP `instructions`, `HELP`, tool descriptions and `AGENT-USAGE.md` carry the same when-to-use triggers; change them together.
- `API.md`/`README.md`/`CHANGELOG.md` stay true in the same change that alters a tool, arg or endpoint.
- Commit messages: `[ai]` + lifecycle report for non-trivial changes. Do not commit `.env`.

## Deploy (summary — full runbook in `docs/DEPLOYMENT.md`)

Host `office-pc` (`ssh office-pc`, `192.168.101.251`, user `niels`); deploy dir `/home/niels/docker/agent-infra-seer/`. The compose stack has **two** containers: `agent-infra-seer` and `agent-infra-seer-dockerproxy` (`ghcr.io/tecnativa/docker-socket-proxy:0.3.0`, `CONTAINERS=1`, `POST=0`, `/var/run/docker.sock:ro`, no published ports) on `agent-infra-seer-net`. Build the image on the Mac for `linux/amd64`, ship + load, `docker compose up -d --no-build`. Host `.env` (600): `MCP_TOKEN`, `LAN_IP`, `PORT=8797`, `PUBLIC_BASE_URL`. LAN-only bind `${LAN_IP}:8797:8797`.

## Pointers

- API contract: `API.md` · Install prompt: `INSTALL.md` · Agent usage: `AGENT-USAGE.md` · Decisions: `docs/decision-log.md`
- Threat model: `docs/threat-models/seer.md`
- Suite conventions: https://github.com/niels-emmer/agent-infra/blob/main/docs/CONVENTIONS.md
