# Deployment — office-pc

Target: `office-pc` (`ssh office-pc`, `192.168.101.251`, user `niels`, Linux amd64).

Placeholders in public docs: `server` = host alias, `deploy` = deploy user, `192.0.2.10` = host
LAN IP. Compose dir: `/home/niels/docker/agent-infra-seer/`.
URL: `http://192.168.101.251:8797` — LAN only, never behind nginx-proxy-manager.

## Build

```sh
docker buildx build --platform linux/amd64 -t agent-infra-seer:latest --load .
docker save agent-infra-seer:latest | gzip > /tmp/agent-infra-seer.tar.gz
rsync -a --exclude '.env' --exclude '.env.*' ./ server:/home/niels/docker/agent-infra-seer/
rsync -a /tmp/agent-infra-seer.tar.gz server:/tmp/
ssh server 'docker load -i /tmp/agent-infra-seer.tar.gz && cd /home/niels/docker/agent-infra-seer && docker compose up -d --no-build'
```

The sidecar image `ghcr.io/tecnativa/docker-socket-proxy:0.3.0` must be present on the host
(`docker image inspect ghcr.io/tecnativa/docker-socket-proxy:0.3.0`; the atlas stack already
uses it).

## What runs

- **`agent-infra-seer`** (image `agent-infra-seer:latest`): port
  `${LAN_IP:-192.168.101.251}:${PORT:-8797}:8797` (LAN IP only), own bridge
  `agent-infra-seer-net`, no data volume (stateless), non-root uid 10001,
  `read_only: true`, tmpfs `/tmp` 64 MB, `cap_drop: ALL`, `no-new-privileges`,
  `mem_limit: 256m`, `pids_limit: 128`, `cpus: 1.0`, healthcheck `seer healthcheck`.
- **`agent-infra-seer-dockerproxy`** (`ghcr.io/tecnativa/docker-socket-proxy:0.3.0`):
  `CONTAINERS=1`, `POST=0`, `/var/run/docker.sock:/var/run/docker.sock:ro`, no published
  ports, `mem_limit: 128m`, `pids_limit: 64`, same network. It cannot run with a read-only
  rootfs (its entrypoint writes its own config).

## Host `.env`

`/home/niels/docker/agent-infra-seer/.env` (mode 600, gitignored, created once, never rsynced):

```
MCP_TOKEN=<64 hex from `openssl rand -hex 32`>
LAN_IP=192.168.101.251
PORT=8797
PUBLIC_BASE_URL=http://192.168.101.251:8797
```

## Verification checklist

```sh
ssh server 'docker ps --filter name=agent-infra-seer --format "{{.Names}} {{.Status}} {{.Ports}}"'
ssh server 'docker inspect agent-infra-seer --format "user={{.Config.User}} read_only={{.HostConfig.ReadonlyRootfs}} cap_drop={{.HostConfig.CapDrop}} sec={{.HostConfig.SecurityOpt}}"'
ssh server 'ss -tlnp | grep 8797'                    # LAN IP only
curl -fsS http://192.168.101.251:8797/healthz
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.168.101.251:8797/mcp -H 'Content-Type: application/json' -d '{}'   # 401
curl -s -o /dev/null -w '%{http_code}\n' http://192.168.101.251:8797/openapi.json                                              # 401
```

With the token: `initialize` + `tools/list` (5 tools), `list_sources` returns the host's
containers, `tail` on a known container returns lines, `/openapi.json` → 200.

## Rollback

`docker tag <prev-image-id> agent-infra-seer:latest && cd /home/niels/docker/agent-infra-seer && docker compose up -d --no-build`.
No database, so nothing to migrate.
