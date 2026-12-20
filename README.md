# RustProxy

**RustProxy** is a reverse proxy, web server, certificate manager and traffic monitor in a single service, managed from a built-in browser panel. It publishes many domains and backends without a separate configuration language: every setting is validated before it is applied and can be changed live from the panel or the API.

- Website: [rustproxy.linuxiarz.pl](https://rustproxy.linuxiarz.pl/)
- Source code: [git.linuxiarz.pl/gru/RustProxy](https://git.linuxiarz.pl/gru/RustProxy)
- Documentation: [docs/README.md](docs/README.md) (also built into the panel at `/docs`)
- License: [GNU AGPL v3.0 or later](LICENSE)

## Highlights

| Area | Capabilities |
| --- | --- |
| Reverse proxy | HTTP/HTTPS backends, HTTP/1.1, HTTP/2 and H2C upstreams, load balancing, health checks, connection reuse, WebSockets, custom locations, retries and error fallbacks |
| Frontends | HTTP, HTTPS, HTTP/2, HTTP/3 (QUIC), named listeners, exact and wildcard domains, redirects, optional post-quantum TLS key exchange, selectable ECDHE groups and separate TLS presets for Security (safe AEAD/PQC, no 0-RTT), maximum SSL Labs-style score, actual 256-bit suites and browser compatibility within rustls |
| Web Server | Static sites and downloads, `try_files`, rewrites, `.htaccess` subset, byte ranges, precompressed files, external PHP-FPM, CGI via fcgiwrap and generic FastCGI responders |
| Certificates | PEM import, ACME HTTP-01 and DNS-01 (Cloudflare, OVH, RFC 2136), ECDSA P-256/P-384 or RSA 2048 key selection and replacement, automatic/forced renewal, external Certbot files, hot reload |
| Access | IP/CIDR, DNS/DDNS and country rules, ACL profiles, rate limits, method and Content-Type policies, Basic Auth, Tinyauth, Authelia, authentik, OIDC |
| Delivery | Shared memory and disk cache, `Cache-Status`, purge/ban, gzip/Brotli/Zstandard compression, asset minification |
| HTTP policies | Named ACLs, nested conditions, maps, transaction variables and staged header/routing/cache actions; HAProxy subset import and cooperation with existing VCL |
| Monitoring | Live dashboard, optional compressed 30-day metrics history for Overview plus on-demand Cache/Transform/System Info graphs, 5-second default disk sampling and retention-size forecast, per-Vhost statistics, live and stored logs, per-sink JSON format mapping for file/Logstash/Loki, Prometheus exporter, JSON metrics, Grafana (Prometheus + Loki dashboards) and Nagios |
| Operations | Configuration history and restore, encrypted backups, Docker discovery, Nginx Proxy Manager import, REST API with OpenAPI, offline Cloudflare-style status, welcome and placeholder templates |

The complete list is in [Feature list](docs/FEATURES.md); a 90%-scale gallery of the real panel (13 themes, all sections and editors) is in [Screenshots](docs/SCREENSHOTS.md).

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

## Performance

RustProxy streams requests and responses asynchronously on Tokio and Hyper. On one CPU core it serves roughly 15,000 proxied and 26,000 static requests per second with full statistics and logging enabled, and it is faster than a comparably configured Nginx for large proxied responses. Benchmark method, the full comparison and tuning advice are in [Performance](docs/PERFORMANCE.md).

## Building

```bash
./dev.sh check     # cargo check for all targets
./dev.sh test      # complete test suite
./dev.sh release   # optimized binary in target/release/rust-proxy
./dev.sh release-pgo   # same, profile-guided (about 20 min, about 50-80% faster per core)
```

Rust stable (see `rust-version` in `Cargo.toml`), a C compiler and Python 3.10+ are required. The build embeds the panel, the documentation and Swagger UI, so the binary has no runtime web dependencies.

Optional memory allocator: `cargo build --release --features mimalloc` (or the `rustproxy-mimalloc` package) handles heavy HOT cache turnover faster but uses about 25% more memory; see [Performance](docs/PERFORMANCE.md#memory-allocator).

## License

Copyright © 2026 Mateusz Gruszczyński.

RustProxy is free software: you can redistribute it and/or modify it under the terms of the GNU Affero General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. It is distributed in the hope that it will be useful, but **without any warranty**. If you run a modified version as a network service, you must offer its users the corresponding source code. See [LICENSE](LICENSE) for the full text.
