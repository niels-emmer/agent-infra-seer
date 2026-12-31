# Decision log — seer

## 2026-12-31 — initial design

- **What it is.** A read-only container log query service for agents: `list_sources`, `tail`,
  `search`, `errors` over Docker's log API. The gap it fills: atlas knows *whether* something is
  up; nothing answered *what it is saying* without ssh + `docker logs`.
- **Stateless: no SQLite, no volume.** seer caches nothing and persists nothing — Docker is the
  source of truth, so a restart loses nothing and there is nothing to migrate or back up.
  This is a deliberate deviation from the golden SQLite template (documented in AGENTS.md and
  CONVENTIONS). Rejected: an events table or last-seen cache (no consumer, extra attack surface).
- **GET-only socket proxy sidecar** (`CONTAINERS=1`, `POST=0`, socket `ro`), same pattern as
  atlas. seer only calls `GET /containers/json` and `GET /containers/{sel}/logs`; no exec, no
  attach, no writes, no restart. Rejected: mounting the Docker socket into seer itself, or
  enabling POST (read-only is the whole contract).
- **Log body parsing.** Docker returns a multiplexed stream (8-byte frame headers) for non-TTY
  containers and raw text for TTY ones. `demux` tries to decode the entire body as frames (it
  must end exactly on a boundary); otherwise the body is treated as raw stdout text. Rejected:
  relying on the `Content-Type` header alone (the proxy/version variance is not worth trusting
  when a strict decode answers the question).
- **Caps are hard.** `lines` default 200 / `MAX_LINES_HARD` 2000; returned text cap
  `MAX_OUTPUT_BYTES` 256 KiB keeping the newest lines (`truncated: true`); `since_seconds`
  ≤ 86400; regex ≤ 200 chars using the linear-time `regex` crate (no backtracking DoS).
  When `grep` is given Docker is asked for `min(lines * 5, 2000)` lines so filtering has
  something to match — documented because `matched` can be larger than `returned`.
- **Container selector validation**: `^[A-Za-z0-9][A-Za-z0-9_.-]{0,100}$` or 12–64 char hex id.
  Validated before it enters the proxy URL path; anything else is rejected (no `/`, `?`, `.`).
- **Never log or cache log content.** Applies to tracing output as well as storage: request logs
  carry method/path/status/duration only. The proxy URL is a fixed env value (validated
  `http(s)://host[:port][/path]`, no redirects) — no SSRF surface from caller input.
- **`GET`/`DELETE /mcp` → 405 explicitly.** rmcp's streamable service answers 400 for those;
  the suite contract says 405 for a stateless server, so the handler rejects non-POST with 405
  before calling rmcp.
- **`errors` preset** `\b(error|fatal|panic|exception|traceback|failed)\b` case-insensitive,
  default window 900 s — a convenience over `search` so the common first question is one call.
- **CLI**: `list`, `tail`, `search` are thin HTTP clients over `/v1` using kit `simple_http`.
