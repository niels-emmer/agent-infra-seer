# Threat model — seer

Scope: a LAN-only, single-bearer-token, read-only container log query service. No data store,
no user accounts.

## Assets
- The bearer token (grants read access to the logs of every container the proxy can see).
- Container log content — which may itself contain secrets, tokens or personal data.
- Availability of the Docker daemon proxy sidecar and the host's containers.
- The host Docker socket (held only by the sidecar).

## Trust boundaries
- Internet ↔ LAN: not exposed; compose binds only the host LAN IP, no NPM/public.
- Any LAN host ↔ seer: bearer token required on every path except `/healthz`.
- seer ↔ Docker API: through a GET-only `docker-socket-proxy` sidecar on a private network;
  the socket is mounted `ro` into the sidecar only; `POST=0` denies every write.
- Container ↔ host: non-root uid 10001, read-only rootfs, cap_drop ALL, no-new-privileges, own
  bridge network, no volumes.

## STRIDE

| Threat | Vector | Mitigation |
| --- | --- | --- |
| Spoofing | Stolen/leaked bearer token | Random 256-bit token (`openssl rand -hex 32`); never logged; constant-time compare; token in host `.env` + client env file (0600). Single shared token — AR-1. |
| Tampering | Any write to containers | Impossible by construction: the proxy is `POST=0` (GET-only) and only exposes the containers read endpoints; seer has no write code path. |
| Repudiation | Who read which logs? | Not tracked (stateless; request logs carry time/method/path/status only, never query strings — see AR-3). |
| Information disclosure | Log content may contain secrets (tokens, passwords, PII) | Returned only to the bearer-token holder; seer never caches, persists or logs content; request logs omit query strings and bodies. Callers are told not to paste log content into public places (AGENT-USAGE.md). |
| Information disclosure | Probing container names/IDs | `list_sources` is available to any token holder; selector validation (name or 12–64 hex) prevents URL/path smuggling into the proxy request. |
| Denial of service | Huge logs / huge `lines` / giant `since` / ReDoS | `lines` hard cap 2000; output byte cap 256 KiB; `since_seconds` ≤ 86400; pattern ≤ 200 chars and the linear-time `regex` crate (no catastrophic backtracking); proxy timeout 10 s; `mem_limit`/`pids_limit`/`cpus` on both containers; proxy `mem_limit` 128m. |
| Denial of service | Proxy unavailable → slow requests | Bounded 10 s timeout per proxy call; structured error returned. |
| Elevation of privilege | Container breakout via Docker socket | seer never holds the socket; the sidecar is GET-only and read-only-mounted, with no published ports and its own network. seer itself runs hardened non-root. |
| SSRF | Caller-controlled URL | None: the proxy URL comes only from `DOCKER_PROXY_URL` (validated `http(s)://` with a host, no redirects); the caller only supplies a validated container selector. |

## Accepted risks

- **AR-1 — One shared bearer token:** any token holder can read any container's logs. Accepted
  for v1 because the token is only given to trusted local agents; per-agent tokens (Keyward)
  and per-principal capabilities are the escalation path.
- **AR-2 — Log content is returned as-is to a token holder.** seer cannot redact what it does
  not know is secret; the caller is responsible (documented in the usage contract).
- **AR-3 — No audit trail of who read what.** Request logs carry no query strings (no
  `container`/`grep`), by design so log queries are not recorded; access auditing is deferred
  to a future per-agent-token layer.
- **AR-4 — The sidecar can read the Docker socket (read-only HTTP).** The socket is a
  root-equivalent surface if the sidecar itself were compromised; the proxy is pinned to
  `0.3.0` and exposes only read endpoints on a private network with no published ports.

## Residual
No log redaction or secret masking; no per-agent authorisation; no rate limiting (bounded by
LAN + bearer + caps); log history is whatever the Docker json-file rotation keeps.
