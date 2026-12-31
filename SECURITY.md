# Security

## Reporting

Report suspected vulnerabilities privately via GitHub's "Report a vulnerability" (Security → Advisories) rather than a public issue.

## Model

seer is a **LAN-only** service, bearer-token protected, with no user accounts or data store of its own. The token grants **read access to the logs of every container** the Docker socket proxy can see — logs may contain secrets or personal data. Threat model: [docs/threat-models/seer.md](docs/threat-models/seer.md).

- Do not expose the service to the public internet.
- The Docker access is a **GET-only** socket proxy (`CONTAINERS=1`, `POST=0`) on a private network — seer never writes, restarts, execs or mutates a container.
- seer never caches or logs log content; request logs carry method/path/status/duration only.
- Output is capped (lines and bytes) and regexes are length-capped, linear-time `regex` patterns.
- Never commit `.env` or tokens. Tokens in the repo are only ever test fixtures.
- Container: non-root uid 10001, read-only rootfs, `cap_drop: ALL`, `no-new-privileges`, own Docker network.
