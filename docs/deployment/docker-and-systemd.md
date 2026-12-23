# Deploying `downdeck-daemon`: Docker / Compose and systemd

Two supported ways to run the headless daemon with its remote API and embedded Web UI. Both keep the
secure defaults of Phase 6: **TLS only** (or a TLS-terminating proxy), **API keys stored as Argon2id
verifiers**, **no secret in an environment variable, a unit file, an image layer or a command line**.

| | Docker / Compose | systemd |
| :--- | :--- | :--- |
| Runs as | `65532:65532` (distroless `nonroot`) | dedicated `downdeck` user |
| State | `/data` (volume; the database is `/data/data/db`) | `/var/lib/downdeck` (the database is `/var/lib/downdeck/data/db`) |
| Downloads | `/downloads` (volume) | `/srv/downdeck-downloads` |
| Sandbox | read-only rootfs, `--cap-drop=ALL`, `no-new-privileges`, tmpfs `/tmp` | `ProtectSystem=strict`, empty capability set, seccomp `@system-service` |

> Portable mode (`--portable <root>`) keeps everything under `<root>/data/{db,config,logs,run}`; that
> is why the container path is `/data/data/db`.

## 1. Docker Compose quick start

The image (`ghcr.io/mfayize/downdeck:<version>`) contains `downdeck-daemon` (remote API + Web UI) and
the thin `downdeck` CLI, on a **distroless** base: no shell, no package manager, no `curl`, and no OpenSSL.
The base is `distroless/base-nossl-debian13`, plus two libraries copied from a pinned Debian 13
distroless image: `libgcc_s.so.1` and `libz.so.1`, with their package status and license files, so
scanners still report both packages. There is no `libssl`, `libcrypto` or `libstdc++`.

```sh
mkdir -p downdeck/{data,downloads,certs} && cd downdeck
cp /path/to/repo/docker/docker-compose.yml .        # edit --public-origin and the volumes

# TLS: use a CA-signed pair (Let's Encrypt, your CA) or a self-signed one:
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 397 \
  -keyout certs/server.key -out certs/server.crt -subj "/CN=downdeck.example.com" \
  -addext "subjectAltName=DNS:downdeck.example.com"

# The container user (65532) owns its state; the private key must be owner-only.
sudo chown -R 65532:65532 data downloads certs
sudo chmod 0700 data && sudo chmod 0600 certs/server.key

# Bootstrap the first API key BEFORE the first start (the remote listener refuses to start without
# one). The secret is printed once and only its Argon2id verifier is stored.
export DOWNDECK_VERSION=0.1.0           # a released tag, or a digest: sha256:...
docker compose run --rm --no-deps --entrypoint /usr/local/bin/downdeck-daemon downdeck \
  --portable /data remote-key create --label web --scope control

docker compose up -d
docker compose ps          # (healthy): the HEALTHCHECK runs `downdeck daemon status` over the local socket
```

Open `https://downdeck.example.com:8443/`, paste the key once; the page exchanges it for an `HttpOnly`
cookie session and never stores it. Command-line use from another machine:

```sh
export DOWNDECK_REMOTE_TOKEN=ddk_xxxxxxxx_...        # never an argument
downdeck --remote https://downdeck.example.com:8443 status
downdeck --remote https://downdeck.example.com:8443 --pin-sha256 "$(openssl x509 -in certs/server.crt -noout -fingerprint -sha256 | cut -d= -f2)" tui   # self-signed
```

Day-to-day inside the container (the CLI is `docker exec`-able because it is a plain binary):

```sh
docker compose exec downdeck /usr/local/bin/downdeck --portable /data --no-autostart status
docker compose exec downdeck /usr/local/bin/downdeck --portable /data --no-autostart list
```

Manage keys while the daemon runs through the **local** IPC socket inside the container (key
management is never reachable over the network):

```sh
docker compose exec downdeck /usr/local/bin/downdeck --portable /data --no-autostart remote key list
docker compose exec downdeck /usr/local/bin/downdeck --portable /data --no-autostart remote key create --label phone --scope read
docker compose exec downdeck /usr/local/bin/downdeck --portable /data --no-autostart remote key revoke <id8>   # sessions die immediately
```

### Hardening that is already on

`read_only: true`, `cap_drop: [ALL]`, `no-new-privileges`, `tmpfs /tmp (noexec)`, `pids_limit: 256`,
`mem_limit: 512m`, `stop_grace_period: 15s`, exec-form `ENTRYPOINT` (the daemon is PID 1 and receives
`SIGTERM` directly; graceful stop in well under a second), no published port other than `8443`.
Do **not** pass `--privileged`, mount the Docker socket, or add capabilities: nothing needs them.

### Adding `yt-dlp` to the container

The image ships no sidecar tools. The official standalone `yt-dlp` build unpacks itself into the
temporary folder and loads libraries from there, which the `noexec` `/tmp` above forbids. It then stops
with `Failed to extract libcrypto.so.3`.

**The daemon handles this itself:** it starts every helper program with a private temporary folder on the
data volume. Keep `/tmp` as it is. The data volume must allow programs to run; if it is mounted `noexec`,
the download fails with a message that says so.

Only when you start `yt-dlp` by hand in the container do you need a temporary folder of your own:

```sh
sudo install -d -m 0700 -o 65532 -g 65532 data/tmp
```

```yaml
services:
  downdeck:
    environment:
      TMPDIR: /data/tmp
```

Deno needs no setting. Results of programs started by hand with `/tmp` mounted `noexec` (`yt-dlp` 2026.12.12, Deno 2.9.9, the same
on `linux/amd64` and `linux/arm64`), repeated by CI on both architectures:

| Command | `TMPDIR` unset | `TMPDIR` on the data volume |
| :--- | :--- | :--- |
| `yt-dlp --version` | fails | works |
| `deno --version` | works | works |

### Backup and restore

State lives in the `/data` volume: the SQLite database (`data/db`, with its `-wal`/`-shm` files), config
and logs. Stop the daemon (`docker compose stop`) and copy the volume directory (`./data`), or snapshot
the volume with your storage tool; restore by putting the directory back (owner `65532:65532`, mode
`0700`) and starting again. `./downloads` is plain files. API keys are inside the database (verifiers
only) - restoring the database restores them; TLS keys are outside it (`./certs`).

### Behind a reverse proxy (Caddy / nginx)

Let the proxy terminate TLS and run the daemon on loopback / an internal network over plain HTTP.
Three flags matter and are all required: `--trust-proxy` (honour `X-Forwarded-*` **only** from
`--trusted-proxy-cidrs`), `--public-origin https://downdeck.example.com` (exactly what browsers type) and
`--listen-remote` on the internal address. Browser login is enabled only when the proxy vouches for
HTTPS (`X-Forwarded-Proto: https`). Without `--trusted-proxy-cidrs` the loopback defaults apply, so a
proxy on another host needs its CIDR listed explicitly.

```caddyfile
downdeck.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

```nginx
server {
    listen 443 ssl http2;
    server_name downdeck.example.com;
    # ssl_certificate / ssl_certificate_key ...
    client_max_body_size 2m;
    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $remote_addr;   # overwrite, never append client-supplied values
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;          # WebSocket /v1/events
        proxy_set_header Connection "upgrade";
    }
}
```

Daemon flags for that setup: `--listen-remote 127.0.0.1:8080 --trust-proxy --public-origin https://downdeck.example.com --remote-dest-root /downloads`.

### Pinned images and re-pinning

Every `FROM` in `docker/Dockerfile` carries a content digest. To refresh one:
`docker buildx imagetools inspect <image>:<tag>` prints the multi-arch index digest; paste it after
`@sha256:`. CI (`container-ci`) fails on any `FROM` without a digest and on any runtime image that has a
shell, runs as root or exceeds the size budget. The build stage refuses a binary that needs a newer glibc
than the distroless runtime (2.41) or any shared library the runtime lacks.

Two Debian 13 images are pinned for the runtime: `base-nossl-debian13` (the base) and `cc-debian13` (only
the source of `libgcc_s` and `libz`). Re-pin both together, then run
`bash docker/check-runtime-image.sh <image> <amd64|arm64>`.

## 2. systemd

Units live in `packaging/systemd/`:

* `downdeck-daemon.service` - system service, user `downdeck`, `StateDirectory=downdeck` (`0700`), no capabilities.
* `downdeck-daemon-user.service` - `systemd --user` variant (standard per-user directories, local IPC).
* `daemon.env.example` - the **non-secret** flag template (`DOWNDECK_ARGS`).

```sh
sudo useradd --system --home-dir /var/lib/downdeck --shell /usr/sbin/nologin downdeck
sudo install -m 0755 downdeck-daemon /usr/local/bin/downdeck-daemon          # built with --features remote,web-ui
sudo install -d -o downdeck -g downdeck -m 0755 /srv/downdeck-downloads
sudo install -d -o downdeck -g downdeck -m 0700 /etc/downdeck/tls                # server.crt (0644) + server.key (0600), owner downdeck
sudo install -m 0644 packaging/systemd/downdeck-daemon.service /etc/systemd/system/
sudo install -D -m 0640 -g downdeck packaging/systemd/daemon.env.example /etc/downdeck/daemon.env   # then edit DOWNDECK_ARGS
sudo -u downdeck /usr/local/bin/downdeck-daemon --portable /var/lib/downdeck remote-key create --label web --scope control
sudo systemctl daemon-reload && sudo systemctl enable --now downdeck-daemon
systemd-analyze security downdeck-daemon.service        # exposure review of the sandbox
journalctl -u downdeck-daemon -f
```

`ProtectSystem=strict` makes the whole filesystem read-only except `/var/lib/downdeck` and
`/srv/downdeck-downloads`; point `--dest-dir`/`--remote-dest-root` at the latter (or add your path to
`ReadWritePaths=` through a drop-in).

### `CAP_NET_RAW` (only if you bind downloads to a network interface)

The unit drops **every** capability. Binding a download to a specific NIC uses `SO_BINDTODEVICE`,
which needs `CAP_NET_RAW` only on kernels older than 5.7. If you are on such a kernel and use the
interface-binding / VPN kill-switch settings, add a drop-in (never edit the shipped unit):

```ini
# sudo systemctl edit downdeck-daemon
[Service]
CapabilityBoundingSet=CAP_NET_RAW
AmbientCapabilities=CAP_NET_RAW
```

### Upgrades and backups

Stop the service, replace `/usr/local/bin/downdeck-daemon`, start it; schema migrations run at start. Back up
`/var/lib/downdeck` (database in `data/db`) while the service is stopped.
