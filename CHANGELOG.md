# Changelog

## [0.1.0] — 2026-12-31

- Initial release: read-only container log query (stateless, no database) — Docker log reading
  through a GET-only `docker-socket-proxy` sidecar with multiplexed-stream demux, timestamp
  stripping, regex grep/search, an `errors` preset, line + byte caps; five MCP tools (`help`,
  `list_sources`, `tail`, `search`, `errors`); REST `/v1/sources`, `/v1/logs`, `/v1/search`;
  CLI; hardened container + proxy sidecar.
