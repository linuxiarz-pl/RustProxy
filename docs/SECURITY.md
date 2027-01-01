# Security model and deployment boundaries

RustProxy provides several security controls, but it is not a complete Web Application Firewall, PHP sandbox or network firewall. Safe deployment depends on frontend TLS, trusted origin connectivity, application updates, least-privilege operating-system access and release testing.

## Administration and private state

- Keep the separate admin listener on **loopback** unless explicitly configuring trusted administration HTTPS and restricted reachability. Use an SSH tunnel for simple remote management.
- Create the first administrator locally. There are **no default passwords**. Protect CLI recovery operations, sessions, session revocation and API token creation.
- Keep the SQLite database, Secret Store encryption material, certificate keys, `.env`, ACME profiles, external credentials and backups readable only by trusted operators. `.env` and service configuration may be trusted executable/input material.
- Authenticated administration responses (panel session or API token) carry `X-RustProxy-Version: <version>` since 0.51.1, so the running build can be checked, for example with `curl -s -o /dev/null -D - -H 'Authorization: Bearer <token>' http://127.0.0.1:9090/api/status | grep -i x-rustproxy-version` or in the browser's network tab. The login page, anonymous assets and `401` responses do not reveal the version, also when the panel is published through a Vhost. `Server` stays removed on the admin listener.
- Public responses carry no `Server` header by default (*Hide completely*), and generated directory listings then omit the RustProxy name and version. Installations with a previously saved *Custom* or *Preserve* policy keep it; change it in the **Client response** settings or per Vhost.
- Never expose stored logs, OpenAPI, detailed status, full config or backup files anonymously. Keep public Vhosts away from the administration listener except in a carefully reviewed explicit-risk topology.

- **API tokens:** a read-only (`ro`) token gets the configuration without secrets: they are replaced with `[redacted]`. A read-write (`rw`) token sees them and can change what RustProxy publishes, so treat it like the administrator password.
- **Login attempts** are limited to 10 per minute for each client address (IPv6: each /64), and 300 per minute in total. Behind a trusted proxy the client comes from `X-Forwarded-For`.
- The log viewer opens only `.log` and `.jsonl` files and their rotated copies. A Web Service cannot publish a directory that holds the RustProxy keys or certificates, and logs cannot be written there.

## Origin and request trust

- Header names with `_` that equal an identity or forwarding header, such as `Remote_User` or `X_Forwarded_For`, are removed from every request, because CGI, WSGI and PHP do not tell them from `Remote-User`. Other names with `_` pass. On a Vhost **without** authentication in RustProxy, a client can still send `Remote-User` itself.
- One client cannot take all connections, but many addresses together still can. Use a firewall or an upstream service against distributed attacks.

- Enforce IP/country/DDNS policies, rate limits, HTTP method rules and ordinary Vhost request **Content-Type** deny rules **before** connecting to backends. A Custom location cannot undo a Vhost-level denial. A Content-Type rule is based on the declared request header; a client can omit or mislabel it, so it does not substitute for application or PHP security patches.
- Private and local backend addresses require deliberate exceptions. Routing to the local administration listener can expose secrets or create routing loops.
- HTTPS to a backend is not proof of identity unless upstream certificate/hostname verification is enabled; current backend defaults do **not** enable verification automatically.
- Honor forwarding identity headers only from correctly configured trusted peers. A client can forge arbitrary `X-Forwarded-*` and User-Agent headers.
- Restrict Basic Auth to HTTPS and protect Tinyauth endpoints. Authentication traffic should never be stored in public shared cache.

### Global HTTP security policy

**Settings / Rules & headers / Global block / allow** is a shared first gate for public HTTP listeners. Countries, User-Agents, IP/CIDR (including allow-only DNS), methods, declared request Content-Types and an optional shared rate limit can be configured there. These rules run before vhost routing, redirects and cache invalidation and do not replace Basic Auth, Tinyauth, application controls or OS firewalling. The country and IP decisions are both required to permit a request; a country deny cannot be bypassed by an IP allow and vice versa. Country mode **allow** is fail-closed for an unknown country; **block** mode is fail-open for unknown GeoIP data. Resolve identity from a trusted source and keep GeoIP updates healthy.

The **Security headers** subtab controls an HTTPS HSTS policy and optional global nosniff, frame protection, referrer, CSP and permissions policies. They are a common baseline; per-vhost values can set matching headers, but an unset field does not remove a global value. Rejecting only declared Content-Type is not a WAF, and changing HSTS/CSP may break sites. Changes do not apply to TCP/UDP Streams or the private administration listener.

## Content and cache privacy

- Shared cache must refuse private/no-store content and unsafe authenticated representations. Test behavior with cookies, `Authorization`, `Set-Cookie`, `Vary` and conditional requests.
- HTTP BAN/PURGE is disabled by default and must use a narrow allowlist if enabled. Never grant untrusted clients cross-site invalidation rights.
- Rewrites/transforms and custom headers can change semantics; verify that CSP, HSTS, CORS, validators and `Cache-Control` remain appropriate.

## Web Server and PHP

- Put credentials, source secrets and backups **outside document roots**. Directory listing and symlink relaxation are disabled by default; change only when deliberate.
- Run PHP-FPM as a separate controlled service. Give unrelated PHP applications distinct FPM pools to prevent cross-application INI/worker leakage.
- Treat `.htaccess` support as a restricted compatibility feature, not arbitrary Apache configuration. RustProxy hardening rules supplement but do not replace application security updates.

## Integrations and transport

- Docker agents have read-only inventory endpoints but their local Docker socket permission is highly privileged. Restrict the host account, port, Bearer token and pinned certificate.
- Prometheus has its own endpoint/network credential policy and no admin browser session. Keep it private or behind a secure tunnel.
- TCP/UDP Streams do **not** inherit HTTP ACL/auth/cache/TLS termination. Protect protocol endpoints separately.
- HTTP/3 needs UDP and should be tested with firewall, NAT and TLS behavior on the actual deployment.
- Managed ACME and external certificate reload integrations require least-privilege DNS/file/token access.

## Release and operational validation

Before exposing a new version at an Internet edge, test it on the target OS with your own configuration: TLS/H2/H3/WebSocket handling, access rules and cache privacy, backup/restore, logging and failure recovery. Keep monitored off-host backups and a rollback plan.
