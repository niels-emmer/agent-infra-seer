# seer

Read-only container log query for AI agents. atlas tells you a service is up; nothing tells you what it is saying. seer lists the containers on the host, tails their recent output, greps it with a regex or pulls errors from the last few minutes — through a GET-only Docker socket proxy, with hard caps on lines and bytes. Stateless: nothing is stored or cached.

One small Rust service. MCP server over Streamable HTTP (`POST /mcp`) plus an HTTP API. LAN-only, bearer-token protected, no UI, no user accounts.

Part of the [agent-infra](https://github.com/niels-emmer/agent-infra) suite.

Examples use `192.0.2.10` as a placeholder for your server's LAN address.

## Why

Debugging a failing deploy, a 5xx or a crash loop today means ssh'ing into the host and running `docker logs` by hand. seer answers "what is it logging?" as one tool call — before you start guessing from source code.

Logs may contain secrets or personal data: never paste sensitive log lines into a prompt or a commit. seer never stores or logs log content, and every response is capped.

## Tools (MCP)

| Tool | What it does |
| --- | --- |
| `help` | Onboarding and usage guide. |
| `list_sources(include_stopped?)` | Containers the proxy can see: `{sources: [{name, id, image, state, status, created}], count, include_stopped}` (strips the leading `/` from names). |
| `tail(container, lines?, since_seconds?, grep?, ignore_case?)` | Newest `lines` (default 200, cap 2000) from the container's log; `grep` filters with a regex. Returns `{container, lines, returned, matched?, truncated}`. |
| `search(container, pattern, since_seconds?, limit?, ignore_case?)` | Regex search over the last `since_seconds` (default 3600), up to `limit` lines (default 200). |
| `errors(container, since_seconds?, limit?)` | Preset search for `\b(error\|fatal\|panic\|exception\|traceback\|failed)\b` (default last 900 s, limit 100). |

**When to use:** when a container is misbehaving, crash-looping or returning 5xx — `errors` first, then `tail` for context; `search` for a specific message; `list_sources` to find the name. The always-on contract is [AGENT-USAGE.md](AGENT-USAGE.md) (mirrored in the MCP `instructions` and tool descriptions).

## HTTP endpoints

| Method & path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | none (the only open path) | `{"status":"ok","version":"0.1.0","uptime_s":N}` |
| `POST /mcp` | `Authorization: Bearer <token>` | MCP Streamable HTTP (JSON-RPC 2.0, stateless) |
| `GET /openapi.json` | Bearer | OpenAPI 3.1 + `x-mcp-tools` |
| `GET /` | Bearer | Service info JSON |
| `GET /v1/sources` | Bearer | Containers (`?include_stopped=false`) |
| `GET /v1/logs` | Bearer | `?container=&lines=&since_seconds=&grep=&ignore_case=` |
| `GET /v1/search` | Bearer | `?container=&pattern=&since_seconds=&limit=&ignore_case=` |

The full agent-facing contract is in [API.md](API.md).

## Stack

Rust 1.91 · axum 0.8 · rmcp 3.17 (MCP Streamable HTTP) · regex · shared [`agent-infra-kit`](https://github.com/niels-emmer/agent-infra/tree/main/kit). One container, **no database** (stateless), plus a GET-only `docker-socket-proxy` sidecar on its own network.

## Quick start (local)

```sh
cp .env.example .env           # set MCP_TOKEN=$(openssl rand -hex 32)
set -a; . ./.env; set +a
DOCKER_PROXY_URL=http://127.0.0.1:2375 cargo run -- serve   # http://127.0.0.1:8797
curl -fsS http://127.0.0.1:8797/healthz
```

Fails closed: no `MCP_TOKEN` / `MCP_TOKEN_FILE` (≥ 16 chars) → exits.

## Configuration

| Variable | Default | Notes |
| --- | --- | --- |
| `MCP_TOKEN` / `MCP_TOKEN_FILE` | — (required) | Bearer token; `MCP_TOKEN_FILE` wins; fail-closed. |
| `LAN_IP` | `192.0.2.10` | Host LAN address the compose port binding publishes on; override in `.env`. |
| `PORT` | `8797` | Container listen port; compose maps `${PORT:-8797}` on `LAN_IP`. |
| `BIND_HOST` | `0.0.0.0` | Keep `0.0.0.0` in the container; LAN-only is enforced by compose `ports:`. |
| `PUBLIC_BASE_URL` | `http://192.0.2.10:8797` | Advertised in `/openapi.json`. |
| `DOCKER_PROXY_URL` | `http://dockerproxy:2375` | Docker API via the GET-only proxy sidecar; must be `http://` or `https://` with a host. |
| `MAX_LINES_HARD` | `2000` | Hard cap on requested lines per call. |
| `MAX_OUTPUT_BYTES` | `262144` | Hard cap on returned text per call (keeps the newest lines). |
| `PROXY_TIMEOUT_SECONDS` | `10` | Timeout for a Docker proxy request. |

## Install into your agent

See [INSTALL.md](INSTALL.md) — it has the copy-paste prompt to give your agent. Or:

```json
{
  "mcp": { "servers": { "seer": {
    "type": "remote",
    "url": "http://192.0.2.10:8797/mcp",
    "headers": { "Authorization": "Bearer {env:SEER_MCP_TOKEN}" },
    "disabled": false
  } } }
}
```

## CLI

```sh
seer serve | healthcheck | version
seer list [--include-stopped]
seer tail <container> [--lines N] [--since N] [--grep REGEX] [--no-ignore-case]
seer search <container> <pattern> [--since N] [--limit N] [--no-ignore-case]
```

The HTTP commands use `SEER_BASE_URL` (default `http://127.0.0.1:$PORT`) and the token from `MCP_TOKEN`/`MCP_TOKEN_FILE`.

## Testing

`cargo test` — 32 tests: unit tests for the Docker log demux parser (stdout/stderr frames, raw-text detection, partial frames), timestamp stripping, regex filtering, byte caps and truncation, selector validation, path building, container-list mapping, URL scheme validation and the `errors` preset; route/auth tests (401s, 405 on `GET`/`DELETE /mcp`, openapi); MCP dispatch tests against a mock Docker proxy (all five tools, proxy errors, usage-contract trigger phrases).

## Deploy

Server LAN-only on `192.0.2.10:8797`; the compose stack runs seer plus a GET-only `ghcr.io/tecnativa/docker-socket-proxy:0.3.0` sidecar (`CONTAINERS=1`, `POST=0`, socket mounted `ro`) on `agent-infra-seer-net`. Build the `linux/amd64` image on the Mac and ship it (`docs/DEPLOYMENT.md`).

## Licence

MIT — see [LICENSE](LICENSE).
