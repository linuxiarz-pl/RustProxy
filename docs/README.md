# RustProxy documentation

Guides for operating RustProxy: installation, publishing services, security, certificates, monitoring and automation. The same pages are available in the administration panel under **`/docs / Reader`**, next to the interactive **API** reference.

- Project website and packages: [rustproxy.linuxiarz.pl](https://rustproxy.linuxiarz.pl/)
- Source code: [git.linuxiarz.pl/gru/RustProxy](https://git.linuxiarz.pl/gru/RustProxy)
- License: [GNU AGPL v3.0 or later](../LICENSE)

## Overview

- [Feature list](FEATURES.md): everything RustProxy can do, grouped by area.
- [Panel screenshots](SCREENSHOTS.md): the complete 90%-scale gallery covering 13 themes, every top-level section, settings tabs and editors, rendered from mock API data.
- [Traffic flow](TRAFFIC_FLOW.md): diagrams of the way of a request in each variant: simple proxying, cache, Web Service, upload, login, WebSocket, backend failure and Streams.
- [Performance](PERFORMANCE.md): results against Nginx, HAProxy and other servers, benchmark method, the short request path and tuning.

## Getting started

- [Installation and updates](INSTALL.md): packages, source build, Docker image, first administrator, systemd and updates.
- [Configuration](CONFIGURATION.md): SQLite or JSON configuration source, configuration map and changes that need a restart.
- [HTTP policy rules](POLICY.md): 40 scenario presets with defaults and previews, condition builder, named ACLs, maps, variables, HAProxy subset import, header/list operations, stage order and cooperation with existing VCL.
- [Headless mode](HEADLESS.md): proxy and load balancer configured only from a JSON file, without the panel, including global and per-Vhost TLS, security headers and ACL examples.
- [Troubleshooting](TROUBLESHOOTING.md): symptom-based checks and a rollout checklist.

## Publishing services

- [Vhosts and backends](VHOSTS.md): domains, listeners, backends, balancing, health checks, redirects and scoped location/ACL/header JSON editors.
- [Custom locations](CUSTOM_LOCATIONS.md): path routing, request conditions (header, cookie, IP, method, country), whole-host rules, rewrites, local responses and error fallbacks.
- [Load balancing](LOAD_BALANCING.md): algorithms, consistent hashing by path/header/cookie/query/IP, location backend groups and the distribution simulator.
- [Web Server](WEB_SERVER.md): static sites, downloads, `try_files`, rewrites, `.htaccess` subset and error pages.
- [Error pages](ERROR_PAGES.md): built-in and offline Cloudflare-style status, welcome and placeholder templates, selection and HTTP semantics.
- [FastCGI and CGI](FASTCGI.md): generic PHP-FPM, fcgiwrap and FastCGI responder configuration; Vhost mounts, scripts, identity, tests.
- [PHP-FPM](PHP_FPM.md): PHP profiles, pool isolation and application examples.
- [HTTP transport and TLS](TRANSPORT.md): HTTPS, HTTP/2, HTTP/3, WebSockets, backend protocols and post-quantum key exchange.
- [TCP/UDP Streams](STREAMS.md): non-HTTP forwarding.

## Security and access

- [Access and authentication](ACCESS.md): ACLs, countries, rate limits, per-Vhost trusted-client bypass, Basic Auth, Forward Auth and OIDC.
- [Certificates](CERTIFICATES.md): PEM import, ACME HTTP-01/DNS-01, external Certbot files, automatic and forced renewal.
- [Security model](SECURITY.md): trust boundaries and deployment recommendations.

## Performance and delivery

- [Cache](CACHE.md): scope-aware Cache & VCL help modal from global/Vhost/Docker editors, a compact rule tester, HOT/COLD cache, RFC 9111 `Vary` matching/normalization, safe static-asset cookie exceptions, stored compression (`do_gzip`), freshness, `Cache-Status` and invalidation, including per-Vhost BAN/PURGE allowlists.
- [Quick rules template library](CACHE_TEMPLATE_LIBRARY.md). Searchable grouped scenarios for sessions, CDN/parent cookies, frameworks, public APIs, assets, no-store and security headers; defaults, risks and smoke tests.
- [VCL traffic cookbook](VCL_TRAFFIC_COOKBOOK.md): 12 cookbook recipes plus a Drupal 6 prefix-cookie example, separate parent-domain and CDN cookie rules, Cookie/`Vary` variants, `curl` verification and failure modes.
- [Complete VCL support matrix](VCL_SUPPORT_MATRIX.md): line-by-line supported, restricted, graphical-only, intentionally excluded and missing instructions, with test scenarios.
- [VCL compatibility and header overrides](VCL.md). Supported VCL import syntax, safe request-header edits, `beresp.uncacheable` precedence, `Vary`, cookies, approval of partial imports and storage limits.
- [Response delivery](RESPONSE_DELIVERY.md): compression, transformations and response headers.

## Operations

- [Dashboard](DASHBOARD.md): Overview cards, responsive backend mini charts, layouts, 18 built-in presets, saved layouts and configuration history.
- [Monitoring](MONITORING.md): Prometheus exporter, JSON metrics, Grafana and Nagios.
- [Local metrics history](LOCAL_METRICS.md): optional compressed SQLite Overview history, independent 1/5/10/30-second disk sampling, constant-detail Overview downsampling with bucket peaks, append-only refreshes, compact chart transfers, a 64-metric Explorer with saved views and a collapsible selection panel, and optional per-object history (vhosts, backend pools, Web Services, Docker hosts), 24-hour default, 30-day maximum, incremental refreshes and 24-hour disk-usage trend.
- [Logs](LOGS.md): live, stored and error logs, independent file/Logstash/Loki JSON mappings, per-site domain labels and rotation.
- [Backup and recovery](BACKUP.md): encrypted backups, restore and the Secret Store.
- [Migration](MIGRATION.md): upgrades and Nginx Proxy Manager import.
- [Docker discovery](DOCKER_DISCOVERY.md): Docker agent, generated Vhosts, agent resource limits and process diagnostics.
- [Administration API](API.md): authentication, tokens, endpoints, lightweight polling views and configuration sections.

## Integrations

| Integration | Purpose | Guide |
| --- | --- | --- |
| Docker agent | Discover containers on Docker hosts and publish them as Vhosts | [Docker discovery](DOCKER_DISCOVERY.md) |
| Tinyauth, Authelia, authentik | Forward Auth for selected Vhosts | [Access](ACCESS.md) |
| OIDC (Authelia, authentik, Pocket ID, others) | Central login across unrelated domains | [Access](ACCESS.md) |
| ACME / Certbot | Certificates via HTTP-01 or DNS-01 (Cloudflare, OVH, RFC 2136) | [Certificates](CERTIFICATES.md) |
| Prometheus and Grafana | Metrics scraping and a ready dashboard | [Monitoring](MONITORING.md) |
| Nagios | Service checks for API, backends, latency and queues | [Monitoring](MONITORING.md) |
| Nginx Proxy Manager | Import of existing proxy hosts | [Migration](MIGRATION.md) |
| OPNsense | Certificate deployment from the os-acme-client plugin | `integrations/opnsense-acme/README.md` |
| MikroTik RouterOS | OCI image build for RouterOS containers | `integrations/routeros-oci-build/README.md` |

## Release notes

See the [changelog](../CHANGELOG.md).
