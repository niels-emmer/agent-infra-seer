<!-- agent-infra:seer:start -->
# seer — when your agent should use it

seer is a read-only container log query service: tail, grep, search and pull errors from any container on the host through a GET-only Docker socket proxy. This block is the always-on usage contract — copy it into your agent's global instructions (see [INSTALL.md](INSTALL.md)).

## When to use

- A container is misbehaving, crash-looping, returning 5xx or "looks up": `errors(container)` first, then `tail(container)` for context — the log is the evidence, before guessing from source.
- You need what a service logged around a deploy or a request: `search(container, pattern, since_seconds)`.
- You do not know the container name: `list_sources()` lists every container (running and stopped).
- Read-only: seer never writes, restarts or mutates a container; it is not for exec or config.

## Tool flow

1. `list_sources(include_stopped?)` — find the container name (default includes stopped containers).
2. `errors(container, since_seconds?, limit?)` — preset search for error/fatal/panic/exception/traceback/failed (default last 900 s, limit 100).
3. `search(container, pattern, since_seconds?, limit?, ignore_case?)` — regex search (default last 3600 s, limit 200).
4. `tail(container, lines?, since_seconds?, grep?, ignore_case?)` — newest lines first (default 200, hard cap 2000); `grep` filters them.
5. `help` — the full guide.

## Rules

- Logs may contain secrets (tokens, passwords, PII): do not paste log content into public places, commits or a prompt that leaves the LAN.
- `lines` is capped at 2000 and returned text at `MAX_OUTPUT_BYTES`; `truncated: true` means older lines were dropped.
- `grep`/`pattern` are regexes (max 200 chars); an invalid pattern returns `invalid_pattern`.
- `since_seconds` is 0..=86400; 0 means no time filter. Container selector: a container name or a 12-64 char hex id.
- Output caps are deliberate: ask for a narrower window or a pattern rather than dumping a whole day of logs.

## If seer is not connected

Say seer is unavailable and do not pretend to have read logs. Fall back to reading logs another way (or ask the user) and report the gap; do not claim a log line you did not see.
<!-- agent-infra:seer:end -->
