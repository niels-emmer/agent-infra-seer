# Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

Local server (needs a Docker API to read; point `DOCKER_PROXY_URL` at your own socket proxy or
a mock):

```sh
cp .env.example .env
sed -i '' 's/^MCP_TOKEN=.*/MCP_TOKEN='"$(openssl rand -hex 32)"'/' .env
set -a; . ./.env; set +a
DOCKER_PROXY_URL=http://127.0.0.1:2375 cargo run -- serve     # 127.0.0.1:8797
```

Tests: unit tests live next to the code (`src/docker.rs` demux/selector/parse, `src/logs.rs`
filtering/caps); `tests/dispatch.rs` runs the MCP tools against a mock Docker proxy
(axum on `127.0.0.1:0`); `tests/auth.rs` covers 401s, `GET`/`DELETE /mcp` → 405 and the REST
routes. No network, no real Docker needed.

Add a tool in three places: `tool_defs()` (schema), `dispatch_inner()` (handler), `API.md` +
`README.md`. Keep `tool_defs()` as the only tool list so `/openapi.json` stays in sync.

Dependency updates: `cargo update`, rerun tests + `cargo audit`; Dependabot opens weekly PRs.

Conventions: see the suite `docs/CONVENTIONS.md`. No secrets in repo or tests.
