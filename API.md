# seer — Agent API

Machine-readable spec: `GET /openapi.json` (bearer token required; includes `x-mcp-tools` with JSON Schemas for every tool).

- **Base URL (LAN):** `http://192.0.2.10:8797`
- **MCP endpoint:** `POST http://192.0.2.10:8797/mcp` (MCP Streamable HTTP, stateless, JSON-RPC 2.0, JSON responses)
- **Auth:** `Authorization: Bearer $SEER_MCP_TOKEN` on every path except `GET /healthz`
- **Liveness:** `GET /healthz` → `{"status":"ok","version":"0.1.0","uptime_s":123}` (no auth)

## Connect

OpenCode (`opencode.json`, under `mcp.servers`):

```json
{
  "mcp": {
    "servers": {
      "seer": {
        "type": "remote",
        "url": "http://192.0.2.10:8797/mcp",
        "headers": { "Authorization": "Bearer {env:SEER_MCP_TOKEN}" },
        "disabled": false
      }
    }
  }
}
```

Token file: `~/.config/opencode/agent-infra.env` (`SEER_MCP_TOKEN=...`, mode 600, sourced from `~/.zshenv`).

Generic MCP Streamable HTTP client: URL `http://192.0.2.10:8797/mcp`, header `Authorization: Bearer <token>`, protocol `2025-06-18`, transport `streamable-http`, no session handling needed.

### Raw JSON-RPC examples

The Streamable HTTP transport needs `Accept: application/json, text/event-stream`; a request without it is answered `406`.

```sh
TOKEN="$SEER_MCP_TOKEN"
BASE="http://192.0.2.10:8797"
ACCEPT='Accept: application/json, text/event-stream'

# initialize
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}'

# tools/list
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'

# tools/call — errors on a container
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"errors","arguments":{"container":"agent-infra-seer","since_seconds":900}}}'

# tools/call — tail with a grep
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tail","arguments":{"container":"agent-infra-seer","lines":100,"grep":"mcp"}}}'
```

## Tools

When to call these (the usage contract): [AGENT-USAGE.md](AGENT-USAGE.md) — also mirrored in the MCP server `instructions` and each tool description.

Every tool returns `structuredContent` plus the same JSON in `content[0].text`.

### `help`
No arguments. Returns the usage guide (`{"help":"..."}`).

### `list_sources`
`include_stopped` (boolean, default true). Returns `{"sources":[{"name","id","image","state","status","created"}], "count": N, "include_stopped": bool}` — `name` has the leading `/` stripped; `id` is the full container id.

### `tail`
| Arg | Type | Notes |
| --- | --- | --- |
| `container` | string | required; container name (`[A-Za-z0-9][A-Za-z0-9_.-]{0,100}`) or 12–64 char hex id |
| `lines` | integer | default 200, hard cap `MAX_LINES_HARD` (2000) |
| `since_seconds` | integer | 0..=86400; 0 = no time filter |
| `grep` | string | optional regex (≤200 chars) |
| `ignore_case` | boolean | default true |

Returns `{"container", "lines": [string], "returned": N, "matched": N, "truncated": bool}`. When `grep` is set, Docker is asked for `min(lines * 5, 2000)` lines so filtering has something to match. Returned text is capped at `MAX_OUTPUT_BYTES` (newest lines kept, `truncated: true` when older lines were dropped). Timestamp prefixes are stripped.

### `search`
`container` (required), `pattern` (required regex, ≤200 chars), `since_seconds` (default 3600), `limit` (default 200, max 2000), `ignore_case` (default true). Same result shape plus `"pattern"`.

### `errors`
`container` (required), `since_seconds` (default 900), `limit` (default 100, max 2000). Preset search for `\b(error|fatal|panic|exception|traceback|failed)\b` (case-insensitive). Same result shape plus `"preset": "errors"`.

## REST API (bearer)

```sh
curl -fsS "$BASE/v1/sources" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/logs?container=agent-infra-seer&lines=100&since_seconds=600&grep=error" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/search?container=agent-infra-seer&pattern=panic&since_seconds=3600&limit=50" -H "Authorization: Bearer $TOKEN"
```

`/v1/sources` also accepts `?include_stopped=false`. Errors are `{"error":"…"}` (400 validation / invalid pattern, upstream proxy failures as a structured error, 401 unauthorized).

## Limits / errors

- `lines` inherited from `MAX_LINES_HARD` (2000); output text capped at `MAX_OUTPUT_BYTES` (256 KiB).
- `since_seconds` capped at 86400; pattern length ≤ 200.
- Invalid regex → `{"error":"invalid_pattern: …"}`. Invalid selector → `{"error":"invalid container selector: …"}`.
- Unknown tool → `isError: true` with `{"error":"unknown tool: …"}`.
