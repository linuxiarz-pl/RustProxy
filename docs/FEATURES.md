# Feature list

RustProxy is a single service that combines a reverse proxy, a static/PHP web server, certificate management, an HTTP cache and traffic monitoring, all managed from a browser panel or an API. Optional features are disabled by default; enable only what you need.

## Local Overview metric retention

- **Optional (off by default)** persistent main-dashboard metrics in a dedicated `metrics.sqlite3` database in the application data directory, with Zstandard compression and automatic cleanup.
- **24 h default, 30 days maximum**, with independent 1/5/10/30-second disk sampling, a constant per-chart point budget (Light/Standard/Detailed) for every range or a fixed step, minimum, mean and maximum per step for CPU, memory, RSS, network, connection and cache gauges that survive on-disk thinning, with a Mean / Max / Min switch and a legend table on every chart, chart-only compressed history responses, timestamped charts, append-only incremental refreshes of closed buckets, capped historical responses and uninterrupted higher-resolution live charts. Settings shows database + WAL/SHM disk usage, 1 h / 24 h changes and a persistent 24-hour size graph. Optional per-object history for vhosts (including cache hit ratio, saved bytes and transformations), cache domains inside a vhost, backend pools, Web Services and Docker hosts, written only while objects change and shown next to the live views. See [Local metrics](LOCAL_METRICS.md).

## Reverse proxy

| Feature | Details |
|---|---|
| Vhosts | Exact and wildcard hostnames, aliases, several listeners per Vhost, per-Vhost HTTP/2 and HTTP/3 switches; visual editors with scoped JSON drawers for locations, inline IP ACLs and headers |
| Backends | HTTP and HTTPS origins, HTTP/1.1, automatic ALPN (H2/H1), strict HTTP/2 and H2C, optional upstream certificate verification with custom CA and server name |
| Load balancing | Least connections (default), round robin, least traffic, adaptive, random (two choices), consistent hash of path / URI / host / header / cookie / query parameter / client IP with optional bounded load, and IP hash; member weights, backup and draining members, sticky cookie or IP affinity; per-location backend groups with their own algorithm (HAProxy `use_backend` style); in-panel distribution simulator. Conditional routing: locations and whole-host rules selected by header, cookie, query parameter, method, client IP/CIDR, host or country (AND of conditions, negation, regex), with an in-panel routing tester. Header rules accept HAProxy-style variables (`%[srv_id]`, `%[location]`, `%[hash_key]`, `%[cache_status]`, …) with one-click diagnostic header presets. See [Load balancing](LOAD_BALANCING.md) |
| Health checks | Active TCP or HTTP probes with thresholds, optional separate probe port, expected response text and live health status per member |
| Connection reuse | Bounded keep-alive pools with idle and age limits, pool recycling and protocol telemetry |
| Short request path | Simple HTTP/1.1 and HTTP/2 `GET`/`HEAD` requests to HTTP/1 backends, for files of a Web Service and for objects in the memory cache, and HTTP/1.1 uploads up to 64 KiB, are handled by one task with the same routing, access, rate limit, header, balancing and logging code; anything else uses the general path automatically (since 0.54.0, extended in 0.54.1 and, for cache rules, in 0.55.0, see [Performance](PERFORMANCE.md#the-short-request-path)) |
| Custom locations | Prefix, exact and regex paths, path rewriting, per-location backends, Web Services, local responses, redirects, internal error fallbacks and per-location rate limits |
| WebSockets | HTTP/1.1 Upgrade, RFC 8441 (HTTP/2) and RFC 9220 (HTTP/3) Extended CONNECT |
| PROXY protocol | Versions 1 and 2, received on HTTP(S) listeners and TCP Streams from trusted senders and sent to HTTP backends and Stream backends (since 0.54.1, see [Transport](TRANSPORT.md#proxy-protocol-since-0541)) |
| Forwarding headers | `X-Forwarded-*`, `Forwarded`, `X-Real-IP`, trusted proxy ranges, Cloudflare client IP and country |
| HTTP policies | Optional global, Vhost, Docker-assignment and location policies: named ACLs, nested AND/OR/NOT, typed samples, maps, transaction variables, header/list operations and explicit request/response stages. Shared editor with 40 searchable scenarios built from 54 rules (39 scenarios at location scope), condition builder, JSON view, strict HAProxy subset importer and draft tester. Application/CORS/cache/security/routing presets show their defaults; recipes requiring setup are added disabled. [VCL cooperation](POLICY.md) preserves legacy precedence. |
| Redirects and pages | Redirect hosts, canonical host and HTTPS redirects, 404 hosts, custom error pages, offline Cloudflare-style status, welcome and placeholder templates with one-click per-scope selection and direct-IP pages |
| TCP/UDP Streams | Layer-4 forwarding with backend pools, health checks, session limits and idle timeouts; named stream-mode listeners and optional TLS termination and PROXY protocol for TCP |

## Frontends and TLS

- HTTP/1.1, HTTPS with HTTP/2, optional HTTP/3 (QUIC) with `Alt-Svc` management, configurable UDP buffers and QUIC keep-alive for long requests (only while a request is in progress, or always).
- Named listeners with per-listener protocols; Vhosts bind to listener IDs.
- TLS 1.2/1.3 policy with selectable cipher suites and classical key exchange groups (P-384/X25519/P-256), per-Vhost narrowing, Security (safe AEAD and PQC, without 0-RTT), Maximum Score (P-384/PQC with 256-bit AEAD), separate 256-bit-only and compatibility presets, and an SSL Labs-style preview.
- Optional hybrid post-quantum key exchange (X25519MLKEM768).
- SNI certificate selection, hot certificate reload without restart.

## Web Server

- Static sites and downloads served from reusable **Web Services** shared by several Vhosts.
- Index files, optional directory listing, MIME mapping and attachment extensions.
- `try_files`, regex rewrites and a safe subset of Apache `.htaccess` rules, including status-only `RedirectMatch 404` / `410`, active `RewriteBase`, PHP script `AcceptPathInfo` overrides and local `ErrorDocument` responses (GET/HEAD).
- Conditional requests (`ETag`, `Last-Modified`), byte ranges, precompressed `.br`/`.gz` sidecars and optional Linux `sendfile`.
- Finished answers for small files kept in memory, checked against the file on every request (since 0.54.1).
- Symlink policy, attack-probe blocking and header hardening presets.
- Protected downloads: internal locations (URL prefix, optional alias directory) reachable only through `X-Accel-Redirect` from the service's PHP/FastCGI backend, with Range, conditionals and sendfile.
- External FastCGI: PHP-FPM pools, CGI scripts via fcgiwrap, and generic FastCGI responders; Unix or loopback TCP endpoints, script allowlists, SCRIPT_NAME mount prefixes, PATH_INFO, bounded request/resource limits, Vhost location routing and shared profiles.
- Presets for single-page apps, WordPress and Roundcube.

## Certificates

- Self-signed certificates, PEM import and externally managed certificate paths (for example Certbot).
- Managed ACME with HTTP-01 and DNS-01 (Cloudflare, OVH, RFC 2136), ECDSA P-256/P-384 and RSA 2048 (SHA-256-compatible) options on issuance, per-certificate algorithm migration (panel/API), automatic renewal preserving the chosen key type, on-demand check, force-renewal with a new private key (panel, API, `tls renew --force`) and job history.
- Certificate inventory with expiry, coverage check and bulk assignment to Vhosts; live, collision-free certificate ID suggestions for ACME issuance and PEM import, with manual ID override.
- Restricted certificate API keys for deploy/reload from external systems such as OPNsense.
- Prometheus metrics for the expiry date and remaining days of every installed certificate, ready for alerting.

## Access and security

- IP/CIDR and DNS/DDNS allow-only names with periodic A/AAAA refresh, a fail-closed resolver, diagnostics in ACL profiles and a read-only status API; reusable ACL profiles (up to eight per Vhost).
- Country allow/deny lists with automatic GeoIP database updates and a searchable country picker in global and Vhost security settings.
- Request rate limiting per Vhost and globally, with burst and `Retry-After`.
- Per-Vhost trusted client IP/CIDR list that bypasses that Vhost's rate limits, ACL/country, method, Content-Type, User-Agent and location rules (global policy and authentication still apply).
- HTTP method policy, request Content-Type denylist and User-Agent blocking.
- Security headers: global HSTS with optional advanced `includeSubDomains`/preload, inheritable or explicitly overridden (including disabled) per Vhost; CSP, X-Frame-Options, Referrer-Policy, Permissions-Policy, `nosniff`.
- HTTP Basic authentication with Argon2 hashes and brute-force limits.
- Forward Auth with Tinyauth, Authelia and authentik; OIDC (Authorization Code + PKCE) with Authelia, authentik, Pocket ID and compatible providers.
- Fail-closed authentication errors, identity header stripping and private/no-store responses for authenticated content.
- Protection against private/loopback/control-plane upstream destinations unless explicitly allowed.

## Cache and delivery

- Shared HTTP cache with a memory tier (HOT) and an optional disk tier (COLD).
- RFC 9111 freshness, validators and `Vary` with conservative header-aware normalization (known comma-list fields, language/encoding/charset qualities and media types), while preserving opaque values and quoted strings; stale-while-revalidate, stale-if-error and request coalescing. Configurable static-extension exception for cookie-independent assets: omit `Vary: Cookie` only for explicitly public cacheable responses, preserving all other Vary dimensions. A central [cache decision](CACHE.md#cache-decision-precedence-explicit-pass-and-public-static-assets) separates security bypasses, explicit VCL `pass`, Cookie/session guards (`cookie_pass`) and backend properties, so public static assets can be HIT for logged-in users without weakening explicit pass rules; Cookie-bearing static fills are stored only when the backend reply is explicitly public.
- Varnish-compatible policy option, forced caching rules and per-location cache switches. Forced caching partitions Cookie/Authorization before HOT/COLD lookup, including absent and empty effective values; explicit VCL lookup partitions Cookie while retaining the Authorization bypass.
- Structured VCL imports retain `if`/`elsif`/`else` selection through header mutations and nested actions. The editor preserves whole control-flow groups; older flat conversions can be replaced by re-importing their original VCL source.
- Graphical [cache rules](CACHE.md#cache-rules-vcl-style) with global and per-Vhost precedence, terminal VCL pass/hash behavior, ordered safe request-header/cookie/query rewrites, vcl_hash variants, reversible rule-only no-store decisions, backend-response header edits before cache policy, and delivery header overrides; includes a shared, responsive two-section tester in global, ordinary vhost and Docker vhost editors, a scope-aware in-panel VCL guide, and a warning-reporting VCL subset importer. The exact VCL syntax, backend vs deliver `Vary`/header mutations and safety restrictions are listed in [VCL compatibility](VCL.md); the [traffic cookbook](VCL_TRAFFIC_COOKBOOK.md) includes ready-to-import examples and expected live request outcomes.
- Pictograms for every cache rule and a **Traffic flow** window that shows the simulated way of a request through rules, cache and backend, with the result of every condition.
- All cache rules, one rule or one imported block can be edited as VCL, and all rules as JSON, with a check and a list of changes before the draft is replaced.
- RFC 9211 `Cache-Status` and optional `X-Cache` diagnostics.
- Purge and ban from the panel, the API or HTTP PURGE/BAN from allowlisted addresses, with an optional per-Vhost allowlist that replaces the global one.
- Tag invalidation: objects keep tags from `Cache-Tag`, `Cache-Tags`, `Surrogate-Key` and `xkey`; HTTP PURGE/BAN with `xkey-purge` or `Surrogate-Key` clears every tagged object of the Vhost.
- Optional caching of selected non-200 statuses (301, 308, 404, 410 and others) with explicit freshness; in Varnish-compatible mode 203, 204, 300, 301, 404, 410 and 414 also use the default TTL and grace.
- Bounded BAN/PURGE queue: configurable parallel maintenance slots (default 8); bursts wait up to a configurable timeout (default 5 s) before `429` with `Retry-After`.
- Live compression with gzip, Brotli, Zstandard and deflate.
- Stored compression in the cache (Varnish `beresp.do_gzip` / `do_gunzip`): bodies are compressed once with gzip, Brotli or Zstandard before HOT/COLD storage, one object serves every `Accept-Encoding`, compressed HITs are sent without CPU work and clients without support get a decoded copy. Global, per-Vhost and per-rule (see [Stored compression](CACHE.md#stored-compression-do_gzip-since-0510)).
- Optional minification of JavaScript, CSS, HTML, SVG and JSON with memory budgets; JavaScript files with template literals are left unchanged.

- Searchable **quick-rule template gallery** in global/Vhost/Docker cache editors: grouped ready-made session/privacy, CMS/framework, CDN/parent-cookie, API/GraphQL, public TTL, static assets and response-header scenarios. Risky cache-acceleration templates are disabled until reviewed; examples are documented in [Quick rules library](CACHE_TEMPLATE_LIBRARY.md).
- Separate disabled-by-default per-Vhost template for exact-name or single trailing-prefix (`SESS*`) removal of verified unrelated parent-domain cookies; unrelated/session cookies survive and the unchanged CDN template can independently strip CDN-only cookies or bypass remaining sessions. No automatic cookie Domain detection.
- Google Analytics and AdSense template: removes only their browser cookies and click parameters before the cache lookup, so anonymous visitors share cached pages; session cookies still bypass the cache.
- CDN security-cookie template (Cloudflare and Akamai) that strips whole Cookie headers only when every cookie is allowlisted, with session/Authorization/path bypass; opt-in for verified public content. The [VCL support matrix](VCL_SUPPORT_MATRIX.md) documents supported and deliberately excluded constructs.
- **VCL subset only:** graphical rules are the canonical configuration. Partial imports require review; the VCL export reads back into exactly the same rules, with `rustproxy.*` calls where VCL has no exact form. Cache storage is restricted to HTTP 200 (non-200 responses can still receive deliver-header rules). See [VCL import](VCL.md).

## Monitoring and logs

- Overview dashboard with requests per second, bandwidth, status codes, completed-exchange error share, final-request cache hit ratio and outcomes, protocol mix, system load, backend health, requests rejected by limits and nearest certificate expiry.
- Optional **Memory breakdown** card: process RSS split into cache data, cache bookkeeping, cache buffers, allocator-held free memory, mapped files and the rest of the process, with glibc heap statistics and an "outside cache" trend for spotting leaks.
- Optional responsive Requests, Latency and Traffic mini charts in the Backends table, saved per administrator.
- Customizable dashboard layouts (drag-and-drop with a live drop placeholder, keyboard moves, per-block width, explicit gap filling), 18 built-in layouts and up to 16 saved presets per administrator.
- Per-Vhost, per-backend, per-Web-Service and per-Stream statistics.
- Live request log in the browser and in the terminal (`--livelogs`).
- Stored JSON access logs with search syntax, per-Vhost log files and an error log; source labels include configured domains and aliases (also Docker-generated sites, redirects and local 404 hosts).
- Prometheus exporter with token/CIDR protection, JSON metrics and a compact summary endpoint.
- Cache and Traffic scope selectors include Docker-generated Vhosts with readable container/domain/agent labels and a Docker-inventory fingerprint, even when the saved configuration revision is unchanged.
- Lightweight revision-aware polling views for Cache, Traffic and Transform keep the administration panel responsive without repeatedly transferring static configuration.
- Opt-in SQLite metrics history for Overview, on-demand global Cache and Transform graphs and host/process/network trends in System information with shared axes/hover tooltips and field-limited responses; Explorer with up to 64 selectable metrics, saved views and a collapsible selection panel; a retention-size projection based on measured database growth in Settings / Local metrics.
- Grafana dashboards for both Prometheus metrics and Loki access logs (HTTP status, latency, cache, top hosts/paths, errors); Nagios checks included.
- Optional stable `logging.server_id` in every access-log JSON line and in Loki stream labels, useful for multiple panel/headless RustProxy instances. The shared `logging.format` mapping can be overridden independently with `logging.file.format`, `logging.logstash.format` and `logging.loki.format` in both panel and headless JSON.

## Operations

- Configuration stored in SQLite or in a JSON file, with validation before activation and hot reload.
- Headless mode without the panel: the same global/per-Vhost TLS policies, security headers, GeoIP/ACL, cache and routing configuration as the panel, loaded from a read-only JSON file; reload by `SIGHUP`/`systemctl reload` and a `/healthz` endpoint. An [example](../examples/headless-tls-security.json) covers TLS policy and Vhost security ([Headless mode](HEADLESS.md)).
- Headless HTTPS and Traefik-style operation: certificate files or directories (Certbot/acme.sh layouts) and automatic DV certificates with renewal (HTTP-01 or DNS-01 with Cloudflare, OVH, RFC 2136, wildcards), `acme.auto` for every vhost host, configured in a `"headless"` JSON section or on the command line; `--route HOST=URL` without a configuration file, `--force-https`, automatic reload on file changes (`watch`), forced re-issue of ACME certificates on demand (`rust-proxy --headless tls renew --force`) and a `/certificates` status endpoint ([Headless mode](HEADLESS.md#https-certificate-files-and-automatic-certificates)).
- Revision history with diff and one-click restore.
- Encrypted full backups and validated offline restore; encrypted Secret Store for credentials.
- Docker and Podman discovery through a separate agent: publish containers as Vhosts with one switch, one-time agent provisioning codes, publishing from container labels, multiple domains and certificate lists per agent, per-app HTTP Basic Auth, method policy, rate limit, country access, security and diagnostic headers, a searchable list of published apps, host and container diagnostics with history, authenticated agent process diagnostics and bounded inventory polling, Docker alerts, Prometheus host metrics and optional Docker Overview cards; the Grafana dashboard covers several RustProxy servers.
- Nginx Proxy Manager import with a dry-run plan.
- Managed install/update scripts with rollback, DEB/RPM packages, Docker image and an OPNsense plugin.
- Panel in English and Polish, light and dark themes, adjustable density and corner style, plus a default-on stable dialog position option for tabbed editors.
- Optional account-scoped semantic SVG icons for navigation, actions, tabs and dialogs; off by default.

## Administration and API

- **Response pages:** HTTP(S) 301/302/308 redirects for direct-IP, unknown-host and per-status pages; explicit Vhost error-page override, with legacy inheritance compatibility.
- Panel served on a separate, loopback-only listener by default; optional HTTPS for remote administration.
- Single administrator with Argon2 password, session revocation and CSRF/Origin protection.
- Complete REST API described by a bundled OpenAPI schema with Swagger UI at `/docs`.
- Scoped `ro`/`rw` API tokens bound to IP allowlists, and certificate-only API keys for ACME automation (for example the [OPNsense ACME client](../integrations/opnsense-acme/README.md)).
- Command-line tools for setup, configuration, certificates, backups and live logs.

See the [panel tour](SCREENSHOTS.md) for a page-by-page overview and the [documentation index](README.md) for detailed guides.
