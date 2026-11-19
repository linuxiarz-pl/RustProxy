# RustProxy Docker Agent: Linux DEB/RPM or manual installation

The optional `rustproxy-docker-agent` runs **on a Docker host**, not on the RustProxy server. It exposes a read-only, Bearer-protected Docker discovery API over HTTPS. It reports containers with published TCP ports, host bindings, and usable host addresses. RustProxy itself never needs access to the Docker socket.

## Requirements and security

- Linux amd64/x86_64 with **systemd and Docker Engine or Podman** (a usable `/var/run/docker.sock` or Podman API socket, see [Podman](#podman)). No FreeBSD `pkg` is built for this agent.
- Restrict inbound port `9876` to the RustProxy server through a firewall. The example binds `0.0.0.0:9876`; this is reachable from other machines when the firewall permits it.
- Access to `docker.sock` grants substantial **host-level privilege**, regardless of the agent's read-only HTTP API. The service uses a dedicated unprivileged identity granted access to the `docker` group.
- Self-signed ECDSA P-256 HTTPS is enabled by default; the certificate and private key persist under `/var/lib/rustproxy-docker-agent/` and are **not** regenerated on upgrades/restarts. The key is `0600`.
- The Bearer token is generated using a cryptographically secure random source, saved to `/etc/rustproxy/docker-agent.env` with mode `0600`, and preserved on upgrade. Never include it in tickets, unattended logs, or screenshots.

## Recommended: install from DEB/RPM

The Linux package repository publishes **two independent packages** built from the same source commit: `rustproxy` (main server) and `rustproxy-docker-agent` (Docker host). Installing the latter does **not** install the main RustProxy server and does **not** require Go on the destination host.

On a Debian/Ubuntu Docker host, after configuring the RustProxy signed APT repository:

```bash
sudo apt update
sudo apt install rustproxy-docker-agent
# Or install a downloaded artifact directly:
sudo apt install ./rustproxy-docker-agent_<version>-<release>_amd64.deb
```

On a RHEL/Rocky/Alma/Fedora Docker host, after configuring the signed RPM repository:

```bash
sudo dnf install rustproxy-docker-agent
# Or install a downloaded artifact directly:
sudo dnf install ./rustproxy-docker-agent-<version>-<release>.x86_64.rpm
```

Find APT/DNF repository configuration in the Package Builder README or on the repository's index page. The package post-install script creates the system account/state directory, generates missing token and TLS identity, enables the service and starts it when Docker is available. It **does not print the secret token** into package manager logs. If Docker isn't installed/running, the package can be installed first, but the service cannot run until Docker/socket/group are available.

Show all connection details **locally, as root**:

```bash
sudo rustproxy-docker-agent info
sudo rustproxy-docker-agent info --show-token
sudo rustproxy-docker-agent info --json             # machine-readable, redacted by default
sudo rustproxy-docker-agent print-fingerprint
sudo systemctl status rustproxy-docker-agent
sudo journalctl -u rustproxy-docker-agent -n 100 --no-pager
```

The quickest way to connect RustProxy is the **provisioning code**:

```bash
sudo rustproxy-docker-agent provision-code
# RPDA1-eyJ2IjoxLCJuYW1lIjoiZG9ja2VyMSIsImVuZHBvaW50Ijoi...
```

Paste it into **RustProxy → Settings → Docker agents → Paste provisioning code**. The panel fills in the agent name and ID, the `https://IP:port` endpoint, the Bearer token and the pinned certificate SHA-256 fingerprint. By default the code is **one-time**: `RPDA1-` + base64url JSON with the endpoint, the certificate fingerprint and an enrollment secret valid for 15 minutes (`--ttl`). RustProxy redeems it at `POST /v1/enroll` over the pinned HTTPS connection and receives the permanent token; the secret is stored hashed in `enrollment.json` next to the TLS key and removed on use. `--static` prints the older reusable code, which **contains the secret token**. The endpoint host is `RUSTPROXY_DOCKER_ADVERTISE_IP`, a concrete listen address or the routed IP; override it with `--endpoint-host docker1.example.net` (or `RUSTPROXY_DOCKER_ENDPOINT_HOST`). `info --show-token` also prints the code.

Alternatively configure **RustProxy → Settings → Docker agents** manually with the host's `https://host:9876` URL, the full Bearer token, and the printed certificate SHA-256 fingerprint. The RustProxy server pins the certificate when a fingerprint is configured; a replaced certificate requires updating the fingerprint in the panel.

## CLI commands

| Command | Behavior |
|---|---|
| `rustproxy-docker-agent serve` (or no arguments) | Run the discovery API, auto-create a missing TLS certificate with the service account, log endpoint/cert details and **redacted** token status |
| `sudo rustproxy-docker-agent init` | Create missing token and self-signed TLS identity; keep existing valid values and certificate |
| `sudo rustproxy-docker-agent info` | Show listening endpoint, hostname, Docker socket, token status/length, TLS certificate paths, SHA-256, issuer, subject, SAN, serial, algorithms and validity |
| `sudo rustproxy-docker-agent info --show-token` | Explicitly reveal the full Bearer token in addition to metadata |
| `sudo rustproxy-docker-agent show-token` | Print **only** the full secret token (protect stdout) |
| `sudo rustproxy-docker-agent provision-code [--ttl 15m] [--endpoint-host HOST]` | Print a one-time `RPDA1-…` code (endpoint, certificate fingerprint, single-use enrollment secret) for the RustProxy panel; HTTPS only |
| `sudo rustproxy-docker-agent provision-code --static` | Print a reusable code that contains the Bearer token (**sensitive**) |
| `sudo rustproxy-docker-agent rotate-token` | Create a new token without replacing the certificate; **restart the service and update RustProxy** before continuing |
| `sudo rustproxy-docker-agent cert-init` | Create a missing certificate/key and print SHA-256; never overwrites existing valid certificate/key |
| `sudo rustproxy-docker-agent print-fingerprint` | Print current SHA-256 certificate fingerprint |
| `rustproxy-docker-agent version` | Print agent version |

All subcommands accept `--env-file /path/to/file` and relevant connection/TLS overrides such as `--cert-file`, `--key-file`, `--hostname` and `--listen`. Older `--init-cert` and `--print-fingerprint` flags still work. Use `--help` for options; it never includes the configured token in default values.

To rotate the token:

```bash
sudo rustproxy-docker-agent rotate-token
sudo systemctl restart rustproxy-docker-agent
sudo rustproxy-docker-agent info --show-token
```

**Important:** The previous token becomes invalid after restart. Update the token in RustProxy Settings. Do not paste the full token into public logs. At normal startup only nonsecret certificate details and token presence/length are written to the journal.

## Optional: compile and install manually

From `docker-agent/` in this source tree (Go 1.22+ required):

```bash
go test ./...
sudo ./install.sh
```

The installer builds Go, installs `/usr/local/bin/rustproxy-docker-agent`, creates the same service account/config/state layout, calls the Go CLI `init`, enables/starts systemd and prints the certificate and token for interactive setup. Subsequent manual installations preserve existing credentials.

For completely manual setup, create a system account with access to the `docker` group; install the binary; copy `docker-agent.env.example` into `/etc/rustproxy/docker-agent.env`; make the env file root-only; and place `rustproxy-docker-agent.service` under `/etc/systemd/system`. Create a writable `/var/lib/rustproxy-docker-agent` owned by the service account, then run `sudo rustproxy-docker-agent init`, `sudo systemctl daemon-reload` and `sudo systemctl enable --now rustproxy-docker-agent`.

### Switching from manual to package-managed

Both installation types use the **same** config and certificate paths, but different binary paths (`/usr/local/bin` versus `/usr/bin`). A manual unit in `/etc/systemd/system/` takes precedence over the package unit in `/usr/lib/systemd/system/`. To migrate, first back up `/etc/rustproxy/docker-agent.env` and `/var/lib/rustproxy-docker-agent/`, stop the service, and move the manual service unit outside systemd's unit directories. Run `systemctl daemon-reload`, install the DEB/RPM, and inspect `systemctl cat rustproxy-docker-agent`. Remove the obsolete `/usr/local/bin` binary only after verifying the packaged service. Do **not** delete or regenerate the existing token/key.

### Removing or upgrading the package

Upgrades do not reset credentials or private state. Since 0.37.2 the systemd unit allows `AF_NETLINK` in `RestrictAddressFamilies` so the agent can list all host interfaces (before, only the routed, public and override addresses appeared). A unit copied by hand to `/etc/systemd/system/` is not replaced by an upgrade: copy the new `rustproxy-docker-agent.service`, run `systemctl daemon-reload` and restart the agent. Without netlink the agent reads the addresses from `/proc/net` instead. The environment file is installed with `config|noreplace`; local edits remain in place according to package-manager conffile behavior. Removal does not delete `/etc/rustproxy/docker-agent.env` or `/var/lib/rustproxy-docker-agent` (back these up separately).

## Container labels and state

With **Publish from container labels** enabled in RustProxy, containers with `rustproxy.enable=true` are published automatically (see `docs/DOCKER_DISCOVERY.md`). The agent forwards only `rustproxy.*` labels. For every published container it also reports state, health check, restart count, CPU and memory (`GET /containers/{id}/json` and `/stats?stream=false&one-shot=true`, at most 64 containers per poll). Labels and container state are sent only to RustProxy 0.37.0+ (`?system=1`); `RUSTPROXY_DOCKER_SYSTEM_INFO=false` also disables container statistics.

## Podman

The agent speaks the Docker Engine API, which Podman also serves on its API socket. With `RUSTPROXY_DOCKER_SOCKET=auto` (the default) the agent uses `/var/run/docker.sock` when present, then `/run/podman/podman.sock`, then `$XDG_RUNTIME_DIR/podman/podman.sock` (rootless). Set an explicit path or `unix://` URL to choose one.

Rootful Podman:

```bash
sudo systemctl enable --now podman.socket
# Give the service group access to the socket (the installer creates a 'docker' group when Podman is found):
sudo systemctl edit podman.socket   # [Socket] SocketGroup=docker  SocketMode=0660
sudo systemctl restart podman.socket rustproxy-docker-agent
```

The DEB/RPM packages do this on install when Podman is present and Docker is not: they create the `docker` group if needed, add the drop-in `/etc/systemd/system/podman.socket.d/rustproxy-docker-agent.conf` (`SocketGroup=docker`, `SocketMode=0660`), restart an active `podman.socket` and start the agent when a Docker or Podman socket exists. Enable the socket yourself with `systemctl enable --now podman.socket` if it is not running; the drop-in is removed when the package is removed.

Containers started by `podman-compose` are grouped by their `com.docker.compose.*` or `io.podman.compose.*` labels exactly like Docker Compose services. Ports published by a Podman **pod** belong to the pod's infra container and are reported under that container name. The agent details in RustProxy show `podman` as the runtime.

## Host diagnostics

RustProxy 0.37.0 and newer request `GET /v1/inventory?system=1`; the agent then adds a `system` object with the OS name, kernel, architecture, uptime, load average, CPU count and usage, memory/swap, disk usage of the container data directory, host network totals and rates (container and virtual interfaces excluded), the runtime (`docker`/`podman`) with its version and running/total container and image counts. Older RustProxy versions never receive the block. Values the agent cannot read are omitted. Set `RUSTPROXY_DOCKER_SYSTEM_INFO=false` (or `--no-system-info`) to stop reporting it.

## API and troubleshooting

The API is `GET /v1/inventory` with `Authorization: Bearer <token>`; `GET /healthz` has no inventory and requires no token. Both use HTTPS by default. Up to **two authenticated inventory requests** are processed at once; additional polls immediately receive HTTP **503** and `Retry-After: 1`. Clients should retry with backoff. `POST /v1/enroll` allows a burst of six attempts, refilling at one attempt per second, across all clients. Excess attempts receive HTTP **429** and `Retry-After: 1`; one-time codes are not consumed on 429. Use firewall allowlists to prevent untrusted clients from exhausting the shared rate limit. Plain HTTP is possible with `RUSTPROXY_DOCKER_AGENT_TLS=false` but exposes credentials in transit; use it only in a secured network and never across the public Internet.

- **Agent process diagnostics:** authenticated `GET /v1/diagnostics` (same Bearer token) returns JSON with `rss_bytes` (resident memory), `go_heap_alloc_bytes`, `goroutines` and `open_fds` (RSS and FD counts use Linux `/proc` and are omitted where unavailable). This is an on-demand process snapshot, not Prometheus metrics and not stored over time. `GET /healthz` intentionally contains no sensitive diagnostics. Sample repeatedly to determine whether resident memory or descriptor counts grow after the cache warms up.
- **Busy inventory or provisioning:** HTTP 503 on `/v1/inventory` or HTTP 429 on `/v1/enroll` means the bounded work/rate limits are active; honor `Retry-After: 1` before retrying. The systemd agent accepts request headers for up to 3 seconds, request reads for up to 5 seconds and response writes for up to 12 seconds.
- `no valid token`: execute `sudo rustproxy-docker-agent init`; check env file permissions and `EnvironmentFile`.
- `container socket unavailable`: install/start Docker Engine (or `podman.socket`), check `/var/run/docker.sock` / `/run/podman/podman.sock`, the `docker` group and membership of `rustproxy-docker-agent`.
- `TLS certificate/key`: inspect ownership of `/var/lib/rustproxy-docker-agent/`, mode `0600` on the private key, and both certificate/key paths. Refuse partially missing pairs rather than overwriting them.
- `x509` or fingerprint mismatch in RustProxy: compare `sudo rustproxy-docker-agent print-fingerprint` with the pin configured in Settings.
- Cannot reach port `9876`: check `RUSTPROXY_DOCKER_AGENT_LISTEN`, listening socket, firewall, and that HTTPS is used.

`RUSTPROXY_DOCKER_ADVERTISE_IP` adds a preferred host address without suppressing automatic address discovery. Since 0.37.1 the agent also reports the addresses of container bridge interfaces (`docker0`, `br-*`, `podman*`, `cni-*`, `virbr*`) with source `bridge`, listed last; veth interfaces are never reported. `RUSTPROXY_DOCKER_PUBLIC_IP_URL` controls the optional externally observed public IP. The agent's Docker socket access remains privileged; isolate the Docker host and network accordingly.

Default `technical_name` uses the sanitized Docker container name (including Docker Compose container names), not the image or a port suffix. Each published TCP port still has an independent stable service key.
