# Deploying the public relay

The relay in this folder runs on the personal VPS as a small container behind Dokploy's Traefik
(`web`/`websecure`, `letsencrypt`) and a Cloudflare-proxied hostname:

- WebSocket: `wss://ryubound.imkaleb.dpdns.org/ws`
- Teams page: `https://ryubound.imkaleb.dpdns.org/?room=<code>`

No ports are published on the host: Traefik reaches the container on `dokploy-network` through the
labels in `compose.yml`, and an `ipallowlist` middleware only admits Cloudflare's edge ranges.
`RYU_RELAY_TRUST_PROXY=1` makes the relay's per-IP limit count `CF-Connecting-IP` (falling back to
the first `X-Forwarded-For` address) instead of Traefik's socket address.

## Files

| file | what it is |
| --- | --- |
| `Dockerfile` | multi-stage build of `ryu-relay`; build context is `rust/`, runtime is `debian:bookworm-slim` with a non-root user, port 7878 and a `/dev/tcp` healthcheck |
| `compose.yml` | the `ryubound-relay` service, `unless-stopped`, external `dokploy-network`, Traefik labels (`Host(\`ryubound.imkaleb.dpdns.org\`)`, `websecure`, `letsencrypt`, Cloudflare `ipallowlist`, HTTP→HTTPS redirect) and the relay env vars |
| `README.md` | these notes |

## Deploy

From the repository root on this laptop, copy `rust/` to the VPS and rebuild there (the relay
listens on `0.0.0.0:7878` inside the container; the VPS needs no sudo):

```sh
rsync -az --delete --exclude target --exclude '*.tmp' -e ssh rust/ personal-vps:~/ryubound/rust/
ssh personal-vps 'cd ~/ryubound/rust && docker compose -f ryu-relay/deploy/compose.yml up -d --build'
```

`personal-vps` is the SSH config alias for the VPS (user `imkaleb21`, port 2222). A git checkout of
the branch on the VPS works the same way:

```sh
git clone --branch feat/online <repo> ~/ryubound
cd ~/ryubound && git pull
cd rust && docker compose -f ryu-relay/deploy/compose.yml up -d --build
```

Update after a change with the same `rsync`/`git pull` plus `docker compose ... up -d --build`.
Logs: `docker logs -f ryubound-relay`. Status: `docker compose -f ryu-relay/deploy/compose.yml ps`
(the service should become `healthy`).

## Check it from outside

```sh
curl -sS -o /dev/null -w '%{http_code}\n' https://ryubound.imkaleb.dpdns.org/
# 200 from the embedded teams page; a direct request to the origin IP without Cloudflare should be 403.
```

The DNS record for `ryubound.imkaleb.dpdns.org` must stay Cloudflare-proxied (orange cloud) so the
real client address is the `CF-Connecting-IP` header and the ipallowlist admits the request.

## Limits and environment variables

The compose file sets the defaults explicitly; change them there if needed.

| variable | default | meaning |
| --- | --- | --- |
| `RYU_RELAY_MAX_PLAYERS` | `8` | named players online in one room |
| `RYU_RELAY_MAX_ROOMS` | `64` | active rooms at once (a room counts while someone is joined) |
| `RYU_RELAY_MAX_CONNECTIONS` | `128` | concurrent WebSocket connections overall |
| `RYU_RELAY_MAX_CONNECTIONS_PER_IP` | `16` | concurrent connections from one client IP |
| `RYU_RELAY_HELLO_TIMEOUT_SECS` | `10` | seconds a new socket has to send `hello` |
| `RYU_RELAY_IDLE_TIMEOUT_SECS` | `120` | seconds a joined connection may stay silent |
| `RYU_RELAY_TRUST_PROXY` | `false` | trust `CF-Connecting-IP` / `X-Forwarded-For` for the client IP (set to `1` in compose) |
| `RYU_RELAY_BIND` | `0.0.0.0:7878` | listen address when `--bind` is not passed |

Connections over a limit get a plain `{"type":"error","message":"..."}` envelope and are closed; the
desktop Binder shows that message in its error line. Rooms are never listed by the relay: the page
is one static HTML file and the room comes only from `?room=<code>` plus the `hello` message.

## How players join

1. One player generates a room code in the launcher (or types a shared one) and picks **Create
   room** for LAN play, or either player picks **Join a room**.
2. To play over the internet, both players choose **Join a room**, enter
   `wss://ryubound.imkaleb.dpdns.org` as the address and the same room code, then **Play**.
3. Anyone can follow the teams page in a browser at
   `https://ryubound.imkaleb.dpdns.org/?room=<code>`. Without the room code nobody can see or join
   the room.
