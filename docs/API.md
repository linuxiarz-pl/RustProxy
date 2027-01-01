# Administration API and configuration automation

RustProxy exposes an authenticated administration API on the **separate administration listener** (normally `127.0.0.1:9090`). Open **`/docs -> API`** after signing in to view the bundled OpenAPI/Swagger schema, including request bodies and available actions. That schema is the endpoint reference; server validation remains authoritative.

## Selected API endpoints

The current bundled `src/admin/openapi.json` declares these operations (among others):

| Method and path | Purpose |
| --- | --- |
| `GET /healthz` | Minimal health response, without privileged state. |
| `GET /api/auth/status` | Whether first-time administrator setup is required. |
| `POST /api/auth/login`; `POST /api/auth/logout` | Start/end a browser admin session. |
| `GET /api/auth/session` | Validate current admin session. |
| `GET /api/config`; `PUT /api/config` | Read or replace validated, revisioned configuration. GET also returns read-only `storage` metadata (SQLite/JSON source and paths). |
| `POST /api/config/reload` | Revalidate and hot-reload manually changed `--config` JSON; revision-aware. |
| `GET/POST /api/api-tokens`; `DELETE /api/api-tokens/{id}` | List/generate/revoke general RO/RW API tokens (browser-admin-only). |
| `GET/POST/DELETE /api/prometheus-token` | Inspect/generate/rotate/revoke a standalone Prometheus scrape token (browser-admin-only). |
| `GET /api/config/{section}`; `PUT /api/config/{section}` | Read or atomically replace a supported configuration section, including `policy` since 0.42.0. |
| `POST /api/config/geoip/update` | Run a GeoIP download/check/reload immediately using already-saved GeoIP settings; does not change revision. |
| `GET /api/config/history`; `POST /api/config/history/restore` | Review/restore retained configuration snapshots. |
| `GET /api/status`; `GET /api/backends` | Operational status and backend observations. |
| `GET /api/acl/dns-status` | Read-only status for configured DNS/DDNS ACL names: currently allowed A/AAAA addresses, lookup time, TTL and last error. Protected by admin session or RO/RW API token. |
| `GET /api/cache`; `POST /api/cache/purge`; `POST /api/cache/invalidate` | Cache observations and authenticated invalidation. `GET` supports the lightweight `view=live` polling view. |
| `GET /api/cache/rules/stats`; `GET /api/cache/rules/targets`; `POST /api/cache/rules/test`; `POST /api/cache/rules/import-vcl`; `POST /api/cache/rules/export-vcl` | Cache rule match counters, the vhosts a rule can target (ordinary and generated Docker vhosts), simulation of saved or draft rules for a test request/response (also for Docker vhosts), and conversion of a VCL subset into rules (nothing is saved). See [Cache rules](CACHE.md#cache-rules-vcl-style) and the [supported VCL import matrix](VCL.md). |
| `POST /api/policy/import-haproxy`; `POST /api/policy/test` | Convert a strictly supported HAProxy snippet into a policy draft, or evaluate policy rules against a supplied fixture with a trace. Neither endpoint saves configuration. See [HTTP policy rules](POLICY.md). |
| `GET /api/policy/stats` | Match/action-error counters for active policy rules by scope; reset on configuration recompilation. Draft tests do not affect the counters. |
| `GET /api/transform` | Transform observations and resource usage. Supports the lightweight `view=live` polling view. |
| `GET /api/logs`; `GET /api/live-logs` | Recent and streaming request logs. |
| `GET /api/file-logs`; `GET /api/file-logs/query` | Stored-log exploration. Source metadata includes `domains` (current configured hostnames/aliases, empty when not applicable); source and group IDs remain stable. |
| `GET /api/traffic`; `GET /api/system-info` | Traffic and system observations. Traffic supports the lightweight `view=live` polling view. |
| `GET /api/pages/preview?kind=&status=&host=` | Panel session only. Renders a local page (`welcome`, `builtin`, `cloudflare`, `cloudflare_welcome`, `cloudflare_placeholder`, `empty`, or `html`, which shows saved custom HTML: `host=<404 host ID>`, or `slot=direct_ip | unknown_host | response | fallback | error-<code>` with optional `vhost=<ID>` for per-vhost pages) with a `sandbox` Content-Security-Policy: no scripts, opaque origin, framing only by the panel. |
| `GET /api/metrics/json`; `GET /api/metrics/summary` | Full JSON snapshot (includes all Prometheus samples and `summary`) or compact computed `summary` only, both pull-only. [Monitoring](MONITORING.md). |
| `GET /api/metrics/local/history`; `GET /api/metrics/local/storage` | Browser-admin-only read access to bounded local history (optional `after` cursor; `view=overview` compact chart projection or legacy `view=full`; negotiated HTTP compression) and current SQLite/WAL/SHM disk usage with 24-hour size trend. The storage endpoint also works when collection is disabled. See [Local metrics](LOCAL_METRICS.md). |
| `GET /api/docker`; `POST /api/docker/refresh` | Docker-agent observation and refresh. |
| `GET /api/certificates`; `POST /api/certificates/upload` | Certificate inventory/import. |
| `POST /api/certificates/inspect` | Read DNS SAN coverage from a managed/external public PEM path for the editor; admin browser session only. |
| `GET /api/acme`; `POST /api/acme/issue`; `POST /api/acme/renew` | Managed certificate jobs. |
| `GET/PUT /api/preferences` | Personal UI settings, including theme/layout, optional `interface_icons` and `logo_animation` (both default `false`), `stable_dialog_position` and `switch_controls` (both default `true`), optional `chart_tooltips` (default `false`). |
| `GET /api/dashboard-presets` and named preset operations | Saved Overview presets. |
| `GET /docs/openapi.json` | Protected machine-readable API specification. |

The page kind `cloudflare` selects offline, pre-generated HTML/CSS templates in 0.42.3 for global pages, Vhost error pages and 404 hosts; see [Error pages](ERROR_PAGES.md). Existing JSON types and HTTP semantics are unchanged.

Some paths have additional DELETE/PATCH operations, job-status resources, query parameters or restricted actions. Use OpenAPI for the **actual fields/methods**, not guesses based on a table. `GET /metrics` here is not a replacement for the separate Prometheus exporter.

The full and live status responses include `metrics.cache_request_outcomes` (`hits`, `misses`, `bypasses`, `other`) and `metrics.completed_success`. Full and live `GET /api/cache` include `request_outcomes`, using the same process counters. These are final client-request classifications; existing `cache` / Cache `metrics` fields remain technical operation counters. Domain outcomes count final requests, while diagnostic reasons can include separate refresh and collapse events.

For browser polling, `GET /api/cache?view=live`, `GET /api/transform?view=live` and `GET /api/traffic?view=live` omit static response members that do not need to be retransmitted on every interval. Their `revision` identifies the active configuration; Cache and Traffic additionally return `catalog_version` (a fingerprint of the effective Vhost list, including Docker publications). If either revision or this fingerprint changes, clients should fetch the corresponding endpoint without `view=live` and refresh their cached static fields. Requests without `view=live` remain the complete compatibility form. Cache live responses contain metrics/dashboard/bans, Transform live responses contain resources/metrics, and Traffic live responses retain current settings/GeoIP/analytics while omitting the static Vhost list. Full Cache and Traffic responses provide readable `vhosts[].label` and `vhosts[].docker` together with the stable `id`; Docker-generated IDs are valid cache purge/invalidation and analytics scopes. Unknown `view` values are rejected.

Certificate inspection accepts `{ "cert_file": "filename.pem" }` for a managed file or an absolute external path and returns `{ "cert_file": "...", "covered_hosts": ["example.com"] }`. It applies the existing certificate-file trust and size checks and reads no private key. It makes no configuration or permission changes. This POST requires the signed-in administrator's normal Origin, request-marker and CSRF checks; general RO/RW API tokens and certificate-only credentials cannot call it.

## Access and authentication

The administration listener is HTTP on loopback (`127.0.0.1:9090`) by default and is separate from the public Vhost listeners. No administrator password is bundled: complete first-time setup with the local CLI (`admin setup-token` or `admin init`). For remote access prefer an SSH tunnel; for direct access enable administration HTTPS with a trusted certificate and restrict the network before binding outside loopback.

| Credential | Scope |
| --- | --- |
| Browser session | Full administration. HttpOnly, SameSite=Strict cookie (Secure on HTTPS), absolute lifetime 7-30 days. Writes require matching Origin, `X-CSRF-Token` and `X-RustProxy-Request: 1`. |
| General API token (`ro` / `rw`) | Created in **Settings / Security / API tokens** (see [API tokens in the panel](#api-tokens-in-the-panel)). Displayed once, stored as a hash, bound to a mandatory IP/CIDR allowlist. Sent as `Authorization: Bearer <token>`. `ro` reads resources and sections, with secrets shown as `[redacted]` (since 0.56.2); `rw` also writes configuration sections and selected operations. Cannot manage authentication, backups, tokens or certificate credentials. |
| Certificate API key | Key ID + Bearer token limited to specific certificate IDs and actions (reload by default, deploy opt-in). |
| Prometheus token | Scrape-only credential for the separate exporter; see [Monitoring](MONITORING.md). |

IP checks use the transport peer, never forwarded headers. Outside loopback, Bearer credentials require administration HTTPS.

### API tokens in the panel

**Settings / Security / API tokens** lists the tokens first (ID, RO/RW badge, description, allowed addresses, created / last used, **Revoke token**). **New token** opens an editor with a description, the permission as two choices (*Read only* / *Read and write*) and **Allowed source addresses** entered as chips: type an IP or CIDR and press Enter; a single address becomes `/32` or `/128`, invalid entries are rejected before saving (at most 32). The token is shown once in a highlighted box with **Copy**; RustProxy stores only its hash. Tokens cannot be edited: revoke and create a new one to change the permission or addresses.

### `/docs` Reader and Swagger

The authenticated `/docs` page has two tabs: **Reader** with the guides embedded at build time, and **API** with the bundled OpenAPI schema rendered by Swagger UI. All assets are served locally; no CDN is used. Swagger uses the current session, executes read calls directly and asks for confirmation before any write.

### Publishing the panel behind a reverse proxy

This is a special-risk topology. Configure a fixed HTTPS public origin, an allowed hostname and a trusted forwarding boundary. Ordinary public Vhosts never forward administration cookies to an upstream. Re-test CSRF/Origin validation and cookie security after any topology change. If the browser origin does not match the administration origin, RustProxy returns a branded **Could not open the panel** page; verify the public URL plus the forwarded Host and protocol before retrying.

## Authentication and safe writes

- Ordinary API calls require an administrator browser/session cookie on the admin listener, or a scoped general API Bearer token for explicitly allowlisted API methods/paths. Browser-session writes require the matching Origin, `X-CSRF-Token` and `X-RustProxy-Request: 1`, in addition to Host validation. Scoped Bearer-token requests are exempt from browser CSRF requirements; the server enforces the token permission, source IP allowlist and HTTPS for non-loopback access instead.
- The Swagger **API** tab uses the signed-in session. Read calls can be executed; mutations require explicit confirmation. It cannot bypass server-side authorization.
- The serialized configuration limit is 2 MiB across all sections; JSON request bodies allow a bounded 64 KiB formatting overhead. Saves over the limit are rejected without applying partial changes.
- Configuration writes are revisioned (`expected_revision`) and rejected if based on a stale save. `GET /api/config` returns `{revision, config, storage}`; `storage` is runtime metadata and must not be copied inside the editable `config` object or included as a write parameter. PUT and history-restore responses remain `{revision, config}`. Prefer section updates over replacing the entire document when practical.
- Each supported section has the same **GET** and **PUT** value shape. `GET /api/config/cache` returns `{revision, section: "cache", value: {…}}`. `PUT /api/config/cache` accepts `{"expected_revision": 12, "value": {…}}`, using the **entire** section value from a fresh GET after modification. The response is the full updated `{revision, config}` envelope (not a section view). Even changes to different sections must use the latest global revision: concurrent stale writes return 409. This is replacement, not JSON Merge Patch.
- Logging supports optional format overrides in `logging.file.format`, `logging.logstash.format` and `logging.loki.format` (each with `fields` / `static_fields`). Missing/null overrides inherit the shared `logging.format`; empty `{}` chooses the native JSON format for that sink.
- Section boundaries: `logging` uses `{"logging": {…}, "error_log": {…}, "backend_log": {…}}` (`backend_log` is optional since 0.51.1; omitting it keeps the current value); `response` uses `{"server_header": {…}, "diagnostic_headers": {…}, "compression": {…}}`; `global-security` uses a **single** `GlobalSecurity` object including `user_agent_blocking`. For this section, omitting `user_agent_blocking` is an invalid PUT rather than silently clearing the denylist. Independent `user-agent-blocking` and `error_log` section endpoints do not exist. The prior logging-only `PUT /api/config/logging` payload is no longer accepted: read the full logging section and send the paired value.
- The section names use kebab-case (e.g. `not-found-hosts`, `docker-agents`, `global-security`) even when the matching configuration JSON key is snake_case (`not_found_hosts`, `docker_agents`, `global_security`). GeoIP configuration lives at `GET/PUT /api/config/geoip` (serialized from `config.geoip_updates`). After saving, `POST /api/config/geoip/update` triggers a source refresh. The old standalone `/api/geoip/update` no longer exists. This action changes loaded database files, **not** the config revision. A read-only API token cannot execute it; a read/write token can.
- Full-document config imports remain backward compatible with older root-level `user_agent_blocking`; it is migrated into `global_security.user_agent_blocking` when validated. If both positions contain conflicting policies, the import is rejected. Canonical GET and saved config use the nested field. Per-vhost `user_agent_blocking` is unchanged. RO General API tokens may GET sections, RW tokens may PUT sections; the same existing authentication, Host/Origin, revision and audit checks apply.
- `/docs`, API schemas, configuration, logs, certificates and most observations are **not anonymous**. Keep the listener restricted and use HTTPS or a tunnel for remote access.

### Available configuration sections

The section name in the URL and its corresponding JSON member in a full configuration are:

| Section path (`/api/config/…`) | JSON member(s) in `config` |
| --- | --- |
| `listeners` | `listeners` |
| `docker-agents` | `docker_agents` |
| `http2` | `http2` |
| `pages` | `pages` |
| `cache` | `cache` |
| `transform` | `transform` |
| `forwarding` | `forwarding` |
| `headers` | `headers` |
| `policy` | `policy` |
| `prometheus` | `prometheus` |
| `geoip` | `geoip_updates` |
| `administration` | `administration` |
| `tls` | `tls` |
| `vhosts` | `vhosts` |
| `web-services` | `web_services` |
| `php-fpm-profiles` | `php_fpm_profiles` |
| `redirects` | `redirects` |
| `not-found-hosts` | `not_found_hosts` |
| `streams` | `streams` |
| `acl-profiles` | `acl_profiles` |
| `host-policies` | `host_policies` |
| `response` | `server_header`, `diagnostic_headers`, `compression` |
| `logging` | `logging`, `error_log`, optional `backend_log` |
| `global-security` | `global_security`, including `user_agent_blocking` |

Every GET returns a `value` object or array whose shape can be sent unchanged to the matching PUT. For the three grouped sections the `value` contains exactly the named members; for the other sections it is the serialized value of the matching configuration member. Saving does not alter unrelated sections. An ordinary Vhost may configure mutually exclusive `oidc`, `authelia` and `authentik` objects alongside existing `tinyauth`/`basic_auth` settings; every optional provider defaults to disabled. OIDC uses `/_rustproxy/oidc/callback` on an exact Vhost HTTPS hostname and requires issuer/client/session secrets. See [Access](ACCESS.md).

### Complete section-update example

```http
GET /api/config/global-security
```

```json
{
  "revision": 7,
  "section": "global-security",
  "value": {
    "user_agent_blocking": {"enabled": true, "patterns": ["bad-bot"]},
    "country_access": {"mode": "off", "countries": []},
    "acl": null,
    "method_policy": {"mode": "off", "methods": []},
    "content_type_policy": {"enabled": false, "blocked": []},
    "rate_limit": {"enabled": false, "requests": 100, "window_seconds": 60, "burst": 20},
    "security_headers": {"hsts": {"enabled": false, "max_age_seconds": 31536000, "include_subdomains": false, "preload": false}, "nosniff": false, "frame_options": "preserve", "referrer_policy": null, "content_security_policy": null, "permissions_policy": null}
  }
}
```

Vhost `security_headers.hsts` inherits a global HSTS policy unless locally enabled or `security_headers.hsts_override` is true. Set `hsts_override: true` and `hsts.enabled: false` to suppress the global header on HTTPS responses from that Vhost; set `hsts.enabled: true` and configure `max_age_seconds`, `include_subdomains`, `preload` to override globally. `include_subdomains` is an all-subdomains directive, not a hostname list. Global `security_headers.hsts_override` has no effect; the OpenAPI schema shares the same structure.

Use the actual **complete** `value` returned from GET as the PUT `value` after editing it; the example is illustrative, not a substitute for fetching the active defaults. Then send `PUT /api/config/global-security` with `{"expected_revision":7,"value":{...}}`. A successful PUT returns the complete new configuration envelope; HTTP **409** requires re-reading the section and applying the intended changes to the newer revision. GET never writes. The UI and API use the same validation and transaction path.

## Local CLI alternatives

The included `rust-proxy` program supports configuration and backup operations without turning browser sessions into automation tokens:

```bash
rust-proxy --data-dir /var/lib/rustproxy config get
rust-proxy --data-dir /var/lib/rustproxy config validate config.json
rust-proxy --data-dir /var/lib/rustproxy config apply config.json
rust-proxy --data-dir /var/lib/rustproxy config reload
rust-proxy --data-dir /var/lib/rustproxy backup create --output /private/site.rpb
```

Run CLI commands as an authorized local operator with the correct private data directory. The `admin` subcommands provide first setup, password recovery, session revocation and status; `tls` supports certificate generate/import/deploy/reload. Run `rust-proxy --help` for exact options.

## Restricted Certificate API credentials

For the panel workflow (permissions, certificate picker, legacy `*` keys) see [Certificates / Restricted certificate API](CERTIFICATES.md#restricted-certificate-api); for an OPNsense example see the [OPNsense ACME client integration](../integrations/opnsense-acme/README.md).

**Settings / Certificate API** can create credentials containing a **Key ID + Bearer token** with explicit certificate-ID grants. New keys default to reload-only; deploy permission is separate. The clear token is displayed at creation/rotation and is not a general admin API token. In the panel, **New key** opens an editor with *Reload only* or *Deploy and reload* and a searchable certificate picker; for deploy keys a not yet stored certificate ID can be typed in, and the first deploy creates it. `*` (all certificates) cannot be saved; keys migrated with `*` keep working until edited, and the editor then asks for explicit certificates.

An authorized client sends:

```text
Authorization: Bearer <secret>
X-RustProxy-Certificate-Key: <key-id>
```

The credential can be used only for allowed certificate reload/deploy operations, not configuration, users, metrics or secret management. Non-loopback use requires the appropriate administration HTTPS security boundary. Rotate broad or legacy credentials. See [Certificates](CERTIFICATES.md).

## Static cache Vary controls

The global `cache.static_ignore_vary_cookie` boolean defaults to `true` and can be overridden per Vhost by `cache.static_ignore_vary_cookie` (`null` inherits). This option works only with `static_ignore_cookies` and configured static extensions. For otherwise cacheable, explicitly `public` responses, RustProxy removes `Cookie` from `Vary`, preserving all other Vary dimensions; Set-Cookie, private and no-store responses are not eligible. Use only for responses independent of Cookie. Details are in [Cache](CACHE.md#cache-controls-in-settings).
