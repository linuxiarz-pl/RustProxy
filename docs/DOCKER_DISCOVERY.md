# Docker discovery and generated Vhosts

RustProxy discovers published Docker services through a **separate read-only Docker agent** on each Docker host. The RustProxy core does not need Docker-socket access. The agent observes Docker containers; RustProxy turns enabled assignments into dynamic, ordinary HTTP Vhosts.

Since 0.42.0, a configured Docker assignment can persist an optional
[HTTP policy](POLICY.md) alongside its other Vhost settings. The generated Vhost
inherits that policy, including its location policies. Edit the assignment
through the Docker Vhost configuration; changing a transient discovered Vhost
does not replace the assignment as the source of configuration.

## Set up a Docker host

Install the **optional Docker agent on each Linux Docker host**, not on the RustProxy server. It is distributed as a separate `rustproxy-docker-agent` DEB/RPM package and is **not built as FreeBSD `pkg`**. Docker Engine **or Podman**, systemd and access to the container API socket (`/var/run/docker.sock`, `/run/podman/podman.sock` or a rootless `$XDG_RUNTIME_DIR/podman/podman.sock`) are required at runtime. The agent detects the socket automatically (`RUSTPROXY_DOCKER_SOCKET=auto`); see [docker-agent/README.md](../docker-agent/README.md#podman) for Podman socket permissions.

### Option A: prebuilt DEB/RPM (recommended)

After configuring the signed APT/DNF RustProxy repository (see [Installation](INSTALL.md)):

```bash
# Debian / Ubuntu
sudo apt update && sudo apt install rustproxy-docker-agent

# Or on RHEL / Rocky / Alma / Fedora
sudo dnf install rustproxy-docker-agent
```

For offline/local installation use `sudo apt install ./rustproxy-docker-agent_<version>-<release>_amd64.deb` or `sudo dnf install ./rustproxy-docker-agent-<version>-<release>.x86_64.rpm`. The post-install script generates a random token and self-signed TLS certificate on first install, creates a systemd service, and preserves credentials across upgrades. It does not print the token to unattended installation logs.

```bash
sudo rustproxy-docker-agent info                # endpoint, TLS fingerprint, validity, token status
sudo rustproxy-docker-agent info --show-token   # full secret token: run locally as root
sudo systemctl status rustproxy-docker-agent
```

### Option B: build and install manually (optional)

```bash
cd docker-agent
go test ./...
sudo ./install.sh
```

Go 1.22+ is required only for the manual build, not for a DEB/RPM installation. The manual installer uses the same Go CLI to create credentials and TLS identity and displays the token interactively. Detailed custom systemd setup and migration between manual/package-managed services are in [docker-agent/README.md](../docker-agent/README.md).

### Connect to RustProxy

1. Allow port `9876` **only from the RustProxy server** in the Docker-host firewall. The default example listens on `0.0.0.0:9876`.
2. On the Docker host run `sudo rustproxy-docker-agent provision-code` (agent 0.37.0+). It prints one `RPDA1-…` code with the HTTPS endpoint, the Bearer token and the certificate SHA-256 fingerprint. The code **contains the secret token**; paste it only into the panel. Use `--endpoint-host` to put a different host/IP in the code.
3. In **Settings → Docker agents** press **Paste provisioning code** (or open **Provisioning code** in an existing agent to update a rotated token) and paste it. The panel fills in the name, the agent ID (generated from the name like Vhost IDs, editable until saved), endpoint, token and fingerprint. Older agents: enter endpoint, token and fingerprint manually. Each agent is a collapsible row (state, name and ID, endpoint, transport security, connection status, Enabled); expanded it holds the provisioning code, diagnostics and the sections **Connection**, **Authentication & TLS**, **Domains & certificates** and **Default publishing**, plus **Test connection** and **Remove**.
4. Assign **Domains** (at least one; the first, marked ★, is the master domain for new Docker vhosts — click ★ on another domain to make it the master), choose **Certificates** (*Automatic* or a list of certificates), the listener IDs and optional ACL profiles and **Default backend IP**, then save.
5. Use **Docker vhosts → Refresh agents** and check that discovery succeeds before publishing.

### Domains

An agent has a list of DNS suffixes (`domains`, up to 16), picked in the same searchable multi-select as ACL profiles; type a new domain in the search box and press Enter to add it. Suggestions come from other agents and from wildcard certificates. Every published Docker vhost selects its **master domain** from this list (default: the first domain), so a newly published service is reachable immediately as `<container-name>.<master domain>`. The ★ button on a domain in the picker makes it the master domain. **Aliases** may be short labels (expanded below the master domain, or below another agent domain chosen next to the alias input, which lists the master domain only once) or full names, which the panel only accepts inside one of the agent domains. Configurations from before 0.37.0 with a single `base_domain` are migrated to `domains: [base_domain]` on the next save; nothing else changes.

The same domain may be assigned to **several agents** (for example two Docker hosts serving `apps.example.com`); the picker then lists every agent that uses it. Only the final names must stay unique: two services on different agents cannot publish the same hostname or alias.

### Certificates

- **Automatic** (no certificate selected, the default): generated vhosts behave like a Vhost left on *Global SNI / default certificate* — every requested name gets the stored certificate whose SNI/SAN names cover it.
- **Selected certificates**: each generated vhost uses the selected certificate covering **all** its names (exact names beat wildcards, then the narrowest certificate). If none covers them, it falls back to the generic SNI/default certificate, so each name can still be served by the matching stored certificate. The per-service editor shows which certificate will be used. *Accept certificate/domain mismatch* forces the first selected certificate when none covers the names.

In the certificate list every name is labelled with what it covers — *main domain*, *www*, *wildcard* or *subdomain* — for example `example.com (main domain), *.example.com (wildcard)`. Wildcard certificates suggested as agent domains show the certificate ID and *(wildcard)*.

A previously selected single `certificate_id` is migrated to `certificate_ids: [certificate_id]`.

### Default backend IP

The agent default backend IP is chosen from the **addresses the agent detected** or entered as **Custom address…**. The list is grouped into *Recommended* (primary route, public address or `RUSTPROXY_DOCKER_ADVERTISE_IP` override, the primary one marked ★), *Other host interfaces* and, from agent 0.37.1, *Container bridges* (`docker0`, `br-*`, `podman*`, `cni-*`, `virbr*`), which are reachable only when RustProxy runs on the same host. *Automatic* keeps the per-service choice (bind address, primary IP, detected addresses). The list fills after the first successful poll.

Agent 0.37.2 lists every active host interface again on systemd installations: the unit now allows `AF_NETLINK`, which the interface enumeration needs, and when netlink is still blocked (older unit, hardened container) the agent falls back to `/proc/net/if_inet6`, `/proc/net/fib_trie` and `/proc/net/route`. After upgrading, reinstall the unit (`install -m 0644 rustproxy-docker-agent.service /etc/systemd/system/`, `systemctl daemon-reload`, restart) so all addresses — not only the routed and public ones — appear. The agent default IP option is no longer listed a second time under the detected addresses, because *Auto / agent default* already shows it.

### Host diagnostics

Agents 0.37.0+ report host data when RustProxy 0.37.0+ asks for it: OS and kernel, architecture, Docker/Podman runtime and version, uptime, load average, CPU usage, memory, swap, disk usage of the container data directory, host network totals and current rates (container/virtual interfaces excluded) and running/total container and image counts. They are shown in **Docker vhosts → Agent details → Host system** and in a compact strip in **Settings → Docker agents**. Values an agent does not send are not shown; older agents show none. Disable reporting on the agent with `RUSTPROXY_DOCKER_SYSTEM_INFO=false`.

### Agent resource limits and diagnostics

The Docker host agent limits active inventory requests to two (extra authenticated requests get HTTP 503 with `Retry-After: 1`) and uses eight workers with a shared 15-second container-statistics cache (maximum 64 containers per refresh). Docker container discovery and port bindings are still fetched for each inventory request. Enrollment is limited to a global burst of six requests, replenished at one per second (HTTP 429 with `Retry-After: 1` when exhausted); protect the agent port with a firewall allowlist.

To investigate OOMKilled or steadily increasing open file descriptors, query authenticated `GET /v1/diagnostics` directly on the agent. The response includes current `rss_bytes`, `go_heap_alloc_bytes`, `goroutines` and, on Linux, `open_fds`. It does **not** expose the permanent token or enable unauthenticated process metrics. Compare successive snapshots with host/container memory limits; it does not collect historical samples. Full details are in [docker-agent/README.md](../docker-agent/README.md#api-and-troubleshooting).

### Alerts

RustProxy turns agent and host problems into ordinary alerts, using only the latest agent poll (nothing is kept over time): an **agent that could not be reached at the last check** (severity error), **disk** or **memory** use at or above the threshold (default 90% / 95%), **load per CPU** (the host's own 5-minute load average divided by logical CPUs) at or above the threshold (default 2.0), a **published service that disappeared from the inventory**, a published **container that is unhealthy, restarting, exited or dead**, and **container labels** that could not be published. Alerts appear as a **Docker** entry in the application status in the sidebar (amber for warnings, red for errors), as a notification when a new alert appears, as a list at the top of **Docker vhosts**, as `Docker alert raised` / `Docker alert cleared` log lines and as Prometheus `rust_proxy_docker_alert{agent,kind,severity,service}`. Configure them under **Settings → Docker agents → Alerts**; switching alerts off removes them everywhere. For alerts over longer periods use Prometheus/Grafana with the `rust_proxy_docker_*` metrics.

### Publishing from container labels

Enable **Publish from container labels** on an agent to publish containers that carry `rustproxy.enable=true` without opening the panel:

```yaml
services:
  shop:
    image: nginx
    ports: ["18080:80"]
    labels:
      rustproxy.enable: "true"
      rustproxy.host: shop              # label or full name inside the agent domains
      rustproxy.domain: example.org     # master domain, one of the agent domains
      rustproxy.aliases: www,shop.lab.example.com
      rustproxy.scheme: http            # or https
      rustproxy.port: "80"              # container port to publish when several are exposed
      rustproxy.force_ssl: "true"
```

Also supported: `rustproxy.websockets`, `rustproxy.cache`, `rustproxy.compression` and `rustproxy.preserve_host` (`true`/`false`). Labels never leave the agent domains, never take a name already used by a vhost, redirect, 404 host or another Docker service and never override a manual setting for the same service. Invalid labels produce a **LABEL ERROR** badge and an alert instead of a vhost. Label publications use the agent defaults (listeners, certificates, ACL profiles, default backend IP). To customise one, open it and press **Apply changes** (it becomes a manual setting); switching **Publish** off stores a disabled manual override. Labels are read only from agents 0.37.0+. The **?** button next to the option opens the label reference with a `docker compose` example. The option is off by default because anyone who can start containers on that host can then publish names inside the agent domains.

### Container state and history

Agents 0.37.0+ report per published container its state and health check, CPU usage, memory (without page cache) with its limit and restart count; the service row shows them as separate chips — state with uptime (green when running), health check, CPU and RAM with a fill bar against the memory limit (amber from 75 %, red from 90 %) and restarts (amber above zero) — and Prometheus exports `rust_proxy_docker_container_*`. Containers whose image defines no `HEALTHCHECK` are shown as *no health check* (`health: "none"`) and are judged only by their state (running is fine; restarting, exited or dead raise an alert). The small CPU, memory, load and network charts in **Agent details** are sampled in the browser from the agent polls while the page is open, like the other panel charts; RustProxy does not store history.

### Test connection and one-time codes

**Test connection** (next to *Remove* in each agent) runs one inventory request with the values in the form, before saving, and shows the result in a bubble below the button. `sudo rustproxy-docker-agent provision-code` prints a **one-time code** by default: it holds the endpoint, the certificate pin and a single-use enrollment secret valid for 15 minutes (`--ttl 1h` to change), not the token. When you paste it, RustProxy connects to the agent over the pinned HTTPS connection, redeems the secret and fills in the permanent token; the code cannot be used again. The agent service must be running. `provision-code --static` prints the previous reusable code that contains the token (also needed for plain-HTTP agents).

### Overview cards

Six optional Overview cards (hidden by default; enable them in the Overview layout editor or **Settings → Appearance → Dashboard layout**): **Docker agents** (connected/enabled), **Docker apps** (published vhosts with a healthy backend, down, checking, missing and discovered services), **Docker app requests** (request rate across all Docker vhosts with a chart), **Docker hosts network** (combined host RX/TX rate with a chart), **Docker hosts load** (CPU/memory bars and load per host) and **Containers** (running/total, images, Docker/Podman host count). They read the compact `docker` object in `/api/status` and the live view. Every card type can be added up to four times, so you can place the same card once per agent next to each other. The hidden-cards lists (layout editors and **Settings → Appearance**) show each type once: with two or more agents choose **All agents** or one agent next to it and add it; the next free copy is used. A visible card keeps its agent selector, and its title shows the selected agent instead of *#2–#4*. The choice is stored per administrator (`docker_widget_agents` in `/api/preferences`); a card whose agent was removed falls back to all agents.

The self-signed certificate is persistent. RustProxy pins its exact fingerprint; if replaced, update the pin. A trusted CA-issued certificate can use normal CA and hostname verification instead. Plain HTTP is available only by explicit opt-out and exposes the token in transit.

To inspect or rotate credentials after installation:

```bash
sudo rustproxy-docker-agent info --json
sudo rustproxy-docker-agent print-fingerprint
sudo rustproxy-docker-agent rotate-token
sudo systemctl restart rustproxy-docker-agent
sudo rustproxy-docker-agent show-token  # secret: update it in RustProxy settings
```

A token change invalidates the previous token after service restart. The agent logs certificate details and **redacted** token status at startup. The Docker socket is root-equivalent access; isolate the service account and host even though the HTTP inventory endpoint is read-only.

## What discovery reports

- Running containers with **Docker-published, non-loopback TCP ports**; it does not turn an internal-only container port into a directly reachable service.
- Usable Docker-host interface/IP addresses and each published host binding, allowing an explicit backend address selection when the host has multiple networks.
- Default technical hostname from the Docker container name (including a Compose `container_name` or its generated container name), without image name or port suffix. Existing publications using the previous auto-generated port-suffixed name switch to the container name during reconciliation; manually selected hostnames and aliases are preserved. The agent does not install applications, change Docker network rules or deploy TLS on their behalf.

Agent inventory polling is separate from the panel's live status refresh. Since 0.37.3 a poll only rebuilds the runtime configuration when the generated Docker vhosts or the configured certificate files changed; an unchanged inventory costs no recompilation, TLS rebuild or certificate read. A new agent may initially show **WAITING** until the first poll, not a failure. **Refresh agents** requests an immediate agent update. Actual failures report a reason; a temporary agent outage can preserve the last successful inventory while a successful missing-service observation can lead to a generated route returning `503` until the service returns.

## Publish a discovered application

Endpoints that belong together are **grouped**: every published port of one Docker Compose / Podman Compose project (all its services and replicas), or of one plain container with several ports, appears under a collapsible group header showing the project or container name, the number of endpoints, how many are published and their hostnames. Single endpoints stay ungrouped. Sorting and search work inside groups; the collapsed state is remembered in the browser. Grouping is display only — each port is still published and configured on its own.

In **Docker vhosts**, select the service and set:

| Option | Guidance |
| --- | --- |
| **Hostname / master domain / aliases** | By default, the sanitized Docker container name expands under the selected master domain (one of the agent domains), without an image or port suffix. A custom short name or a full name inside the agent domains overrides it; aliases may use any agent domain. Containers exposing multiple published TCP ports require distinct manually assigned hostnames to publish both ports. Configure public DNS separately. |
| **Backend IP/port** | Pick a detected, reachable Docker-host address or the configured automatic option. Docker host/firewall binding must permit RustProxy to connect. |
| **HTTP / HTTPS upstream** | Match the container's actual service protocol; review origin TLS verification and Host behavior. |
| **Frontend listeners / certificate** | Selected through the agent defaults: automatic SNI or the agent's certificate list (see [Certificates](#certificates)); the editor shows the certificate that will be used. |
| **Frontend protocols** | HTTP/1.1 is always available. Enable/disable HTTP/2 and HTTP/3 independently per Docker vhost (both enabled by default). H2/H3 require corresponding frontend listener support; switching them does not change the selected HTTP/HTTPS backend scheme. H3 disabled also removes its advertisement. |
| **Force HTTPS / WebSockets** | Enable only when needed and when the right frontend listeners exist. |
| **Cache / compression / transforms** | Optional; obey the global limits and privacy policy of the application. With **Cache** enabled, **Cache for this vhost** sets a default TTL (empty = global default) and the same cache rules editor as an ordinary vhost (templates, VCL import/preview, compact two-section tester, *Ignore global cache rules*). **Cache & VCL guide** opens the shared modal and inserts examples into this Docker vhost's importer, never the global editor. Tests use unsaved service rules plus saved applicable global rules, unless ignored; a path-only test uses the current service hostname as `Host` when no explicit Host is provided. Unpublished service tests may lack saved vhost settings; see [Cache rules](CACHE.md#cache-rules-vcl-style). Stored as `cache_default_ttl_seconds`, `cache_rules` and `cache_ignore_global_rules` on the assignment.
| **Security and access** | Everything an internet-facing app usually needs, without creating an ordinary vhost: **HTTP Basic Auth** (see below), **HTTP methods** (allow only / block listed, the same method picker as vhosts), **per-client IP rate limit** (requests per window and burst; exceeded requests get `429`), **country access** (block or allow only listed countries via GeoIP; country rules of ACL profiles also apply), **security headers** (HSTS with max-age and includeSubDomains, `X-Content-Type-Options: nosniff`, `X-Frame-Options`, `Referrer-Policy`) and **Use verified Cloudflare client IP** when the app is behind Cloudflare. The summary line of the section shows what is active. Stored as `method_policy`, `rate_limit`, `security_headers` and `cloudflare_client_ip`; unused options are not stored. Docker apps have no login of their own; to require one, publish the app through an ordinary vhost with HTTP Basic Auth, forward auth or OIDC. |
| **Diagnostic headers** | `Server-Timing`, the selected backend (`X-RustProxy-Backend`) and the backend time (`X-RustProxy-Backend-Time`), for testing; keep them off in production. For Docker publications the backend header uses `<agent-id>/<12-character-service-hash>` (for example `node1/012345abcdef`), rather than the internal `docker-node1-012345abcdef/docker` identifier. Ordinary Vhosts retain their usual backend IDs; the change affects only header presentation, not routing, logs or metrics. Stored as `timing_headers`, `backend_header`, `backend_timing_header`. |
| **HTTP policies** | The assignment's ordered policy rules (see [HTTP policies](POLICY.md)); the summary shows the rule count. |
| **Health / ACL / timeouts** | **Access control** shows the agent default ACL profiles pre-selected (*Agent default in use: …*). Unchecking or changing them overrides the default for this service only; leaving them as they are keeps following the agent default. **Public vhost (no agent default ACL)** publishes the service without the agent default profiles (`inherit_acl_profiles: false`) and disables the per-app ACL; global block/allow rules still apply. Up to eight reusable ACL profiles per app; selected profiles appear as removable badges and the summary line shows the effective state. Optional inline ACL remains independently enforced. Explicit denies and country blocks beat merged allows. Test allowed and blocked clients. |

### HTTP Basic Auth for Docker apps

**Require login (HTTP Basic Auth)** in **Security and access** protects one Docker app with its own users, exactly like Basic Auth on an ordinary vhost: realm, *Require HTTPS for Basic Auth*, *Forward verified Authorization to the backend* and up to 64 users. Passwords are hashed with Argon2id when you press **Apply changes**; only the hashes are stored (`basic_auth` on the assignment), an empty password field keeps the stored one. Wrong passwords are rate-limited per client like on vhosts.

- Over plain HTTP (no TLS listener) switch off *Require HTTPS for Basic Auth*, otherwise every login is refused.
- Switching the login off keeps the users, so it can be switched on again without new passwords.
- Forward auth (Authelia, authentik, Tinyauth) and OIDC are not available for Docker apps: OIDC needs a redirect URL registered per hostname at the identity provider. Publish such an app as an ordinary vhost when it needs them.

### Published apps and long lists

**Published apps** in the toolbar opens one list of every published Docker app on all agents: address with aliases (the address opens the app), container and image, agent, backend address and live status (up, down, checking, missing). The search filters by address, container, image or agent; **Configure** closes the list, expands the right agent and Compose group, opens the service editor and scrolls to it.

**Collapse services** in each agent heading hides that agent's service list and leaves a one-line summary (*N services hidden, M published*). The choice is remembered in the browser. Searching shows the matching services of collapsed agents too, and **Configure** in Published apps expands the agent.

To deliberately assign a domain not covered by any of the agent's **selected certificates**, enable **Accept certificate/domain mismatch** immediately below **Backend host IP** in the per-service editor and confirm the risk. This records `allow_certificate_mismatch: true` on that publication only. Without consent, the server rejects the incompatible mapping. The client browser may still reject the TLS handshake; a matching SAN certificate is strongly preferred. The agent's own outbound TLS fingerprint validation is unaffected.

Use the per-service **Publish** on/off switch to expose or remove the generated Vhost; toggling it saves immediately. Test the resulting hostname with **Open app**. Edits to an already published service use its own **Apply changes** action; switching Publish off removes the proxy publication but does not stop the Docker container. Hidden rows in the page are only a browser view preference, not a security policy.

### Live HTTP request logs

For each published Docker Vhost, **Live logs** appears directly beside **Open app**. It opens RustProxy's authenticated **Live access logs** dialog with this publication's generated Vhost ID already selected. Logs for every hostname alias of the same publication are shown together. The filter stays selected even when no requests have yet been recorded; you can switch back to **All vhosts** inside the dialog. The action waits until an agent status refresh has provided the server-generated Vhost ID, so it may be disabled briefly immediately after publishing.

These are **HTTP requests processed by RustProxy**, not the application's Docker container stdout/stderr. The viewer uses RustProxy's bounded in-memory live request history; requests appear when completed, not as a container terminal stream. Stored Docker stdout/stderr are not retrieved from the agent. The dialog is administrator-only, and no Docker log-reading endpoint is exposed.

### Cache and Traffic scopes for generated Docker Vhosts

The **Cache** and **Traffic** pages list **all effectively compiled reverse-proxy vhosts**, including active Docker publications; they do not limit the selector to Vhosts saved in the ordinary-Vhosts configuration. Selectors display **container name — hostname (Docker: agent name)** when observed, and retain the stable generated Vhost ID as the underlying API value and tooltip. A temporarily missing container falls back to its saved hostname; it is not shown as an opaque Docker hash in the normal selector. Cache scope counters, per-service effective cache settings, object lists, purge and invalidation use the same generated ID. The full API responses include `vhosts[].label`, `vhosts[].docker` and `catalog_version`; the last changes when Docker publication inventory changes even if the persisted configuration `revision` does not. Polling clients use `catalog_version` to reload the full scope list. If a label-only publication disappears while selected, the Cache/Traffic panel resets the invalid scope to **All Vhosts** instead of repeatedly polling a now-unknown ID.

### If a Docker container temporarily disappears

- **Manually published service**: its assignment (`service_key`, hostname, cache/VCL rules, security options, certificate/listener selection and other per-app settings) is stored in RustProxy configuration; the absence of a Docker inventory entry **does not delete it**. A newly compiled generated Vhost can have no usable backend and return **503** during the gap. Once the same service key and network binding reappear and the agent reports them, the assignment is used again automatically.
- **Publish-from-labels only**: the generated publication is derived from the *current* agent inventory and container labels; when the service disappears from a successful inventory it is absent from the effective configuration. It will be generated again if the service reappears with a matching, valid label configuration and no hostname conflict. There is no saved per-service manual state unless **Apply changes** was used (which converts it to a persisted manual assignment).
- **Agent temporarily unreachable**: the Docker polling layer can retain its last successful inventory; a failed poll is not proof that a container disappeared. Do not use missing status alone to delete an assignment.
- **Identity changes**: changing a Compose/service name, key, or selected publication labels can yield a *different* service key, so automatic recovery of a manually saved mapping is not guaranteed until you select the correct service again. Stable service names and persistent manual assignments are preferable when keeping settings matters.

These guarantees concern **configuration**, not persistence of in-memory Traffic history, cache HIT counters or old cached objects across unrelated process restarts. Back up RustProxy's persistent configuration separately.

### Per-vhost traffic statistics

Every published vhost on an enabled Docker agent has a **Traffic statistics** disclosure directly below **Configure vhost**. It starts collapsed, uses the same six status/requests/active/errors/latency/traffic-per-second tiles and **Lifetime request rate** chart as an ordinary Vhost, and can be opened individually. The **Expand all statistics / Collapse all statistics** toolbar button toggles every published Docker vhost at once (including rows hidden by search or the local Hide action). The chosen disclosure state survives live list refreshes during the current panel session; it resets on sign-out.

Counters come from RustProxy's generated Vhost metrics, not the Docker agent or just the upstream backend: they include requests handled at the proxy frontend, even those rejected before reaching a backend. The request-rate graph is sampled in the browser from cumulative counters **since the panel session started observing this host**; its history is not stored on disk. Traffic/s is the observed delta of ingress plus egress bytes. Missing metrics show `-`. Live updates follow the administration status stream/polling settings; expanding the statistics does not prevent Docker inventory refreshes.

The Docker request-rate chart uses the **same adaptive Y range as ordinary Vhosts**. It tracks the recent typical request rate instead of retaining the largest ever plotted value as its scale. Exceptional peaks above that range are visually capped at the top; the numeric **max/peak** label retains the actual sampled maximum. Hover it for the plotted scale and clipping indication. No agent update or configuration change is needed. See [Vhosts](VHOSTS.md) for the exact scaling policy.

## Troubleshooting

- **WAITING:** first poll not yet observed; refresh and inspect the agent endpoint.
- **Agent error:** verify firewall, TLS fingerprint/CA, bearer token, service state, advertised host and TCP route.
- **503 generated Vhost:** verify running container, published TCP port, selected IP/bind address, backend protocol and health check.
- **Wrong application hostname:** check the master domain, alias expansion, DNS and conflicting ordinary Vhosts.
- **Invalid provisioning code:** copy the whole `RPDA1-…` line; codes from agents older than 0.37.0 do not exist — enter the values manually.
- **No host diagnostics:** the agent is older than 0.37.0, `RUSTPROXY_DOCKER_SYSTEM_INFO=false` is set, or the value cannot be read on that host.
- **Docker service not listed:** agent reports only eligible running containers with published non-loopback TCP bindings.

For agent operations and its security model see `docker-agent/README.md`. For normal routing, health and cache controls see [Vhosts](VHOSTS.md) and [Cache](CACHE.md).
