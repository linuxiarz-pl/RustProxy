# RustProxy

**RustProxy** is a reverse proxy, load balancer, web server, HTTP cache, certificate manager and traffic monitor in one service. It is managed from a built-in browser panel, a REST API or a single JSON file. Every setting is validated before it is applied and changes go live without a restart.

- Website: [rustproxy.linuxiarz.pl](https://rustproxy.linuxiarz.pl/)
- Source code: [git.linuxiarz.pl/gru/RustProxy](https://git.linuxiarz.pl/gru/RustProxy)
- Documentation: [docs/README.md](docs/README.md) (also built into the panel at `/docs`)
- License: [GNU AGPL v3.0 or later](LICENSE)

## Why RustProxy

- **One program instead of several.** Proxying, static and PHP sites, cache, ACME certificates, login protection, access rules, dashboards and logs work together without modules, exporters or a paid edition.
- **As fast as the specialists.** One CPU core proxies about 60,000 HTTP or 54,000 HTTPS requests per second: 98% of HAProxy and 109% of Nginx for HTTP, 114% and 128% for HTTPS with 64 connections. Since 0.54.1 it serves small static files 1.6 to 1.9 times as fast as Nginx with default settings ([measurements and conditions](#performance)).
- **Managed from a browser.** A complete panel in English and Polish, with configuration history, diff and one-click restore. The same settings are available in the API and in [headless mode](docs/HEADLESS.md).
- **Safe defaults.** Private administration listener, no default password, rejected invalid configuration, no unsafe upstream destinations unless allowed.

## How it works

![How RustProxy works: clients, listeners, request pipeline, sources and management](docs/images/architecture.svg)

### Two request paths

Since 0.54.0 an HTTP/1.1 connection starts on a short path. A request that needs a feature the short path does not have is answered by the general path; no feature is lost and nothing has to be configured. Since 0.54.1 the short path also serves small files, hits in the memory cache, small uploads and simple HTTP/2 requests, and since 0.55.0 also Vhosts with cache rules (VCL).

![Simple requests take the short path, everything else the general path](docs/images/request-paths.svg)

The exact conditions are listed in [Performance](docs/PERFORMANCE.md#the-short-request-path). Diagrams for every variant (cache, static files and PHP, uploads, login, WebSocket, backend failures, TCP/UDP) are in [Traffic flow](docs/TRAFFIC_FLOW.md).

## Features

| Area | Capabilities |
| --- | --- |
| Reverse proxy | HTTP/1.1, HTTP/2 and H2C backends over HTTP or HTTPS, WebSocket over HTTP/1.1, HTTP/2 and HTTP/3, custom locations, path rewriting, retries, error fallbacks, TCP/UDP Streams |
| Load balancing | Least connections, round robin, least traffic, adaptive, random, consistent hash and IP hash; weights, backup and draining members, sticky sessions, active and passive health checks, slow start |
| Frontends and TLS | HTTPS with HTTP/2, HTTP/3 (QUIC), named listeners, exact and wildcard domains, TLS 1.2/1.3 policy per Vhost, optional post-quantum key exchange |
| Certificates | ACME HTTP-01 and DNS-01 (Cloudflare, OVH, RFC 2136), automatic renewal, PEM import, external Certbot files, hot reload |
| Web Server | Static sites and downloads, `try_files`, rewrites, `.htaccess` subset, byte ranges, precompressed files, PHP-FPM, CGI and FastCGI |
| Access | IP/CIDR, DNS and country rules, ACL profiles, rate limits, Basic Auth, Tinyauth, Authelia, authentik, OIDC login |
| Cache and delivery | Memory and disk cache, purge, ban and tag invalidation, VCL subset import, stale-while-revalidate, gzip/Brotli/Zstandard, minification |
| HTTP policies | Named ACLs, nested conditions, maps, variables, 40 ready scenarios, HAProxy subset import, draft tester |
| Monitoring | Live dashboard, 30-day metrics history, per-Vhost and per-backend statistics, live and stored logs, Prometheus, Loki, Logstash, Grafana, Nagios |
| Operations | Configuration history and restore, encrypted backups, Docker and Podman discovery, Nginx Proxy Manager import, REST API with OpenAPI, headless mode |

The complete list is in [Feature list](docs/FEATURES.md); the panel is shown in [Screenshots](docs/SCREENSHOTS.md).

## Installation

| Platform | Method |
| --- | --- |
| Debian, Ubuntu, RHEL, Rocky, Alma, Fedora | DEB/RPM packages from [repo.linuxiarz.pl](https://repo.linuxiarz.pl/): `rustproxy` (default) or `rustproxy-mimalloc`, see [Package variants](docs/INSTALL.md#package-variants-rustproxy-and-rustproxy-mimalloc) |
| OPNsense | Plugin from [repo.linuxiarz.pl](https://repo.linuxiarz.pl/) |
| Debian 13+ from source | `install-debian13.sh` bootstrap script |
| Any Linux with systemd | `cargo build --release`, then `install.sh` |
| Docker / OCI | Included `Dockerfile` |

Quick start from source on Debian 13+:

```bash
wget -qO- https://git.linuxiarz.pl/gru/RustProxy/raw/branch/master/install-debian13.sh | bash
sudo -u rustproxy /opt/rustproxy/current/rust-proxy --data-dir /var/lib/rustproxy admin setup-token
ssh -L 9090:127.0.0.1:9090 operator@server   # then open http://127.0.0.1:9090
```

Default managed installation: HTTP on `:80`, HTTPS on `:443` with a self-signed certificate, administration on `http://127.0.0.1:9090`, data in `/var/lib/rustproxy`. There is **no default administrator password**; the first account is created with a one-time setup token. Details: [Installation and updates](docs/INSTALL.md).

## First steps

1. Create the administrator and sign in.
2. Review **Settings / Listeners** and assign a trusted certificate (**Certificates**).
3. Add a **Vhost** with your domain and a backend URL, or a **Web Service** for static files.
4. Check health, access rules and routing on **Overview** and **Logs**.
5. Enable cache, compression, authentication or monitoring when needed.

## Building

```bash
./dev.sh check     # cargo check for all targets
./dev.sh test      # complete test suite
./dev.sh release   # optimized binary in target/release/rust-proxy
./dev.sh release-pgo   # same, profile-guided (about 20 min, about 50-80% faster per core)
```

Rust stable (see `rust-version` in `Cargo.toml`), a C compiler and Python 3.10+ are required. The build embeds the panel, the documentation and Swagger UI, so the binary has no runtime web dependencies. The Linux packages are profile-guided builds. The optional `mimalloc` allocator is described in [Memory allocator](docs/PERFORMANCE.md#memory-allocator).

## Performance

Requests per second on **one CPU core**, 1 KiB response, 64 keep-alive connections. Every server ran alone on the same core of the same machine, with the same backend, certificate and load generator.

![Reverse proxy results: RustProxy, HAProxy, Nginx, lighttpd, Apache, Traefik, Envoy, Caddy](docs/images/performance-proxy.svg)

![Static file results: lighttpd, RustProxy, Nginx, Apache, Caddy](docs/images/performance-static.svg)

All values are also in the [table below](#measured-in-the-same-conditions).

What these numbers say:

- **Reverse proxying:** RustProxy 0.54.1 is in the group of Nginx and HAProxy: 98% of HAProxy and 109% of Nginx for HTTP, 114% and 128% for HTTPS.
- **Small static files:** 2.6 times as fast as in 0.54.0. RustProxy serves 1.6 times (HTTP) and 1.9 times (HTTPS) as many as Nginx with default settings and is the fastest of the tested servers over HTTPS. Over HTTP lighttpd is still far ahead.
- **Large static files:** over 256 KiB RustProxy is level with Nginx with `sendfile: "auto"` and reaches about half with the default setting.
- **Cache with VCL rules:** 92,860 hits per second on one core with a typical VCL since 0.55.0; Varnish 7.7 serves 50,295 with the same rules ([all cases](docs/PERFORMANCE.md#cache-hits-with-rules-vcl)).
- **Many connections:** with 256 connections it reaches 93% of HAProxy and 97% of Nginx for proxying over HTTP, 110% and 116% over HTTPS.
- **Several cores:** every core has its own event loop, and 3 cores serve 2.3 to 3.0 times as many requests as one ([results against Nginx and HAProxy](docs/PERFORMANCE.md#more-than-one-core)).
- RustProxy keeps its statistics, traffic analytics and request log enabled in this test, because they are always on; the other servers ran without an access log.
- The results apply to requests on the [short path](#two-request-paths). Requests that need the general path reach about half of these values.

The method, the commands, results for 256 connections, uploads, large files, cache and HTTP/2, and tuning advice are in [Performance](docs/PERFORMANCE.md).

## Comparison with other servers

### Measured in the same conditions

| Server | Proxy HTTP | Proxy HTTPS | Static HTTP | Static HTTPS | Memory (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| **RustProxy 0.54.1** | 59,976 | 54,249 | 113,004 | 98,949 | 28 |
| HAProxy 3.0.11 | 61,286 | 47,789 | - | - | 27 |
| RustProxy 0.54.0 (previous release) | 57,760 | 50,616 | 43,392 | 39,318 | 33 |
| Nginx 1.26.3 | 55,142 | 42,388 | 71,714 | 52,530 | 10 |
| lighttpd 1.4.79 | 22,380 | 18,291 | 162,588 | 76,926 | 8 |
| Apache httpd 2.4.71 (event) | 20,471 | 14,295 | 20,327 | 15,929 | 49 |
| Envoy 1.40.2 | 15,698 | 14,613 | - | - | 70 |
| Traefik 3.8.3 | 15,349 | 15,701 | - | - | 140 |
| Caddy 2.11.9 | 12,657 | 11,134 | 16,959 | 17,633 | 63 |

Requests per second, median of three rounds of 4 s, 25 December 2026; memory after the test. 6-core Debian 13 virtual machine, one core per server, backend and `wrk` on separate cores, no cache, no compression. "-": the server was not tested as a file server. lighttpd opens a new backend connection for each proxied request in this configuration, which costs it most of its proxy result. Repeat the test with [`tools/bench/compare.sh`](tools/bench/compare.sh).

### Features

The table compares the free editions without third-party modules. "Module" is an official module that has to be added, "Add-on" is third-party or a separate program, "Paid" needs a commercial edition.

| Feature | RustProxy | Nginx | HAProxy | Caddy | Traefik | Envoy | Apache | lighttpd |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Reverse proxy and load balancing | Yes | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| Static web server | Yes | Yes | No | Yes | Add-on | Basic | Yes | Yes |
| PHP-FPM / FastCGI | Yes | Yes | Yes | Yes | No | No | Yes | Yes |
| HTTP/2 for clients | Yes | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| HTTP/3 (QUIC) | Yes | Yes | Yes | Yes | Yes | Yes | No | No |
| HTTP/2 to backends | Yes | 1.29.4+ | Yes | Yes | Yes | Yes | Experimental | No |
| WebSocket | Yes | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| TCP / UDP forwarding | Yes | Yes | TCP only | Add-on | Yes | Yes | No | No |
| Active health checks | Yes | Paid | Yes | Yes | Yes | Yes | Yes | No |
| Built-in ACME certificates | Yes | Module | Experimental | Yes | Yes | No | Yes | No |
| HTTP cache | Memory and disk | Disk | Memory, small | Add-on | Paid | Unfinished | Memory and disk | No |
| Cache ban and tag invalidation | Yes | Paid (purge) | No | No | Paid | No | No | No |
| VCL subset import | Yes | No | No | No | No | No | No | No |
| Live gzip / Brotli / Zstandard | All three | gzip | gzip | gzip, zstd | All three | All three | gzip, Brotli | All three |
| Request rate limit per client | Yes | Yes | Yes | Add-on | Yes | Yes | Add-on | No |
| Country rules with automatic database updates | Yes | Rules only | Maps only | Add-on | Add-on | Rules only | Add-on | Rules only |
| Basic Auth | Yes | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| Forward Auth (Authelia, authentik) | Yes | Yes | Add-on | Yes | Yes | Yes | Add-on | No |
| OIDC login | Yes | Paid | Paid | Add-on | Paid | OAuth2 | Add-on | No |
| Browser panel for configuration | Yes | No | No | No | Read-only | Read-only | Balancer only | No |
| Configuration history, diff and restore | Yes | No | No | No | No | No | No | No |
| Configuration API | Yes | Paid | Add-on | Yes | Limited | Yes | No | No |
| Prometheus metrics | Yes | Add-on | Yes | Yes | Yes | Yes | Add-on | No |
| Stored metrics history with charts | Yes | No | No | No | No | No | No | No |
| Live request log in the browser | Yes | No | No | No | No | No | No | No |
| Docker discovery | Yes | No | No | Add-on | Yes | No | No | No |
| Kubernetes ingress | [Planned](docs/TODO.md) | Add-on | Add-on | Add-on | Yes | Add-on | No | No |
| Web application firewall (WAF) | No | Add-on | Add-on | Add-on | Paid | Add-on | Add-on | No |
| Client certificates (mTLS) | No | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| PROXY protocol | Yes | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| OpenTelemetry tracing | No | Module | Add-on | Yes | Yes | Yes | Add-on | No |
| Scripts or plugins | No | Yes | Yes | Yes | Yes | Yes | Yes | Yes |

In short:

- **RustProxy covers the most in one free program:** it is the only one in this table that combines a configuration panel with history, cache with tag invalidation, OIDC login, ACME, a PHP web server, HTTP/3, TCP/UDP forwarding and stored statistics.
- **Choose something else when you need** a WAF, client certificates, tracing, Kubernetes ingress or your own scripts (none of these is available in RustProxy yet; Kubernetes ingress is [planned](docs/TODO.md)), or the highest static file throughput over plain HTTP (lighttpd) or for large files (Nginx).

Based on the vendors' documentation in December 2026: [Nginx](https://nginx.org/en/docs/) and [Nginx Plus](https://docs.nginx.com/nginx/admin-guide/), [HAProxy](https://docs.haproxy.org/), [Caddy](https://caddyserver.com/docs/), [Traefik](https://doc.traefik.io/traefik/v3.8/features/), [Envoy](https://www.envoyproxy.io/docs/envoy/latest/), [Apache httpd](https://httpd.apache.org/docs/2.4/), [lighttpd](https://wiki.lighttpd.net/). Editions change; check the current documentation before you decide. The benchmark used the versions given in the first table, not always the newest ones.

## License

Copyright © 2026 Mateusz Gruszczyński.

RustProxy is free software: you can redistribute it and/or modify it under the terms of the GNU Affero General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. It is distributed in the hope that it will be useful, but **without any warranty**. If you run a modified version as a network service, you must offer its users the corresponding source code. See [LICENSE](LICENSE) for the full text.
