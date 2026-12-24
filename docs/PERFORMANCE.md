# Performance

RustProxy runs on Tokio with an asynchronous, streaming request path. This guide shows how fast it is, how that was measured, which requests take the short path introduced in 0.54.0, and which settings matter in production.

## Results (0.54.0)

One CPU core per server, 1 KiB response, 64 keep-alive connections, requests per second (median of three rounds of 4 s):

| Workload | RustProxy 0.53.2 | RustProxy 0.54.0 | 0.54.0 `mimalloc` | Nginx 1.26.3 | HAProxy 3.0.11 |
|---|---:|---:|---:|---:|---:|
| proxy HTTP | 29,807 | 57,213 | 59,360 | 56,294 | 59,217 |
| proxy HTTPS | 27,769 | 50,846 | 52,835 | 42,961 | 46,879 |
| static HTTP | 41,439 | 42,461 | 44,260 | 75,195 | - |
| static HTTPS | 38,634 | 38,778 | 41,397 | 54,570 | - |

![Reverse proxy results of all tested servers](images/performance-proxy.svg)

- Proxying is 1.9 times (HTTP) and 1.8 times (HTTPS) as fast as in 0.53.2: 97% and 108% of HAProxy, 102% and 118% of Nginx.
- Static files were not the subject of this release and stay at about 56% (HTTP) and 71% (HTTPS) of Nginx.
- The `mimalloc` package is about 4% faster in the proxy scenarios and uses more memory, see [Memory allocator](#memory-allocator).
- RustProxy keeps its request statistics, traffic analytics and in-memory request log on, because they cannot be switched off. The other servers ran without an access log.

With 256 connections (`tools/bench/bench.sh --pin --conns 256`):

| Workload | RustProxy 0.53.2 | RustProxy 0.54.0 | Nginx 1.26.3 | HAProxy 3.0.11 |
|---|---:|---:|---:|---:|
| proxy HTTP | 23,204 | 46,349 | 50,848 | 53,592 |
| proxy HTTPS | 19,802 | 36,432 | 34,633 | 36,640 |

### Other request types

The same binaries on requests that differ from the main scenario, 64 connections unless noted, median of three rounds (`tools/bench/paths.sh`):

| Request | 0.53.2 | 0.54.0 | Change |
|---|---:|---:|---:|
| POST, 512-byte body | 30,679 | 32,078 | +5% |
| GET, Vhost with a rate limit | 31,400 | 37,669 | +20% |
| GET, 200 KB response | 9,269 | 11,725 | +26% |
| GET, browser Accept-Encoding (compressed) | 18,325 | 22,417 | +22% |
| GET, cache hit | 52,948 | 55,004 | +4% |
| GET, 256 connections | 23,806 | 51,157 | +115% |
| GET, new connection each time | 19,157 | 29,109 | +52% |
| GET, HTTP/2 (16 clients x 8 streams) | 23,626 | 27,042 | +14% |

Every other request type is faster too, including those on the general path. Versions used on this page and the project page: Nginx 1.26.3, HAProxy 3.0.11, Envoy 1.40.2, Apache 2.4.71, lighttpd 1.4.79, Caddy 2.11.9 and Traefik 3.8.3. The [project page](../README.md#comparison-with-other-servers) compares all of them, including features.

## Method

- Machine: 6-core Debian 13 virtual machine, loopback networking.
- The server under test runs alone on CPU 1 with one worker (`worker_processes 1`, `nbthread 1`, `GOMAXPROCS=1`, `--concurrency 1`). The origin (Nginx, two workers) has CPUs 2-3 and `wrk -t2` CPUs 4-5.
- HTTP/1.1 keep-alive on both sides where the server supports it, the same ECDSA P-256 certificate, no cache, no access log. `wrk` sends no `Accept-Encoding`, so nothing is compressed.
- A server must answer `200` before the measurement starts, is warmed up, and a round with any non-2xx answer is rejected.
- The script prints the CPU use of the server under test. It must be close to 100%; a lower value means that the load generator or the origin was the limit. This was the mistake in the comparison published with 0.53.0: `wrk` and the origin shared one core, limited Nginx and HAProxy, and showed RustProxy closer to them than it was.
- RustProxy binaries are profile-guided builds, like the published packages.

Run-to-run differences of a few percent are noise. Results on physical hardware and real networks differ from loopback measurements; for most sites the backend is the limit long before the proxy is.

## The short request path

Until 0.53.2 every request went through the complete pipeline: Hyper server, axum routing, statistics wrapper, the forwarding function with all features, and a Hyper client whose connection was driven by a separate task. Since 0.54.0 a public HTTP/1.1 connection (HTTP or HTTPS) starts on a short path in which one task does everything:

```text
 Stage                     until 0.53.2                       since 0.54.0 (simple request)

 1 read, parse head        Hyper connection                   direct read + httparse
 2 dispatch                axum router, extensions            -
 3 vhost, route, ACL       forward (all features)             same functions, only the needed ones
 4 headers, balancing      forward (all features)             same functions
 5 backend exchange        Hyper client -> channel ->         same task writes to and reads from
                           separate connection task           a pooled backend connection
 6 response, compression   Hyper body, several wrappers       one write with headers and body
 7 statistics, log         observe                            same functions
```

![Stages of a simple request before and since 0.54.0](images/before-after-0540.svg)

A request uses the short path when all of these apply:

- `GET` or `HEAD` over HTTP/1.1 without a body, `Upgrade`, `Expect` or `Transfer-Encoding`;
- the Vhost proxies to a backend with protocol `http1` (the default) and keep-alive enabled;
- the Vhost, its location and the global settings have no HTTP policy, Forward Auth, OIDC, Basic Auth, active rate limit, country rule, header template, VCL rule, transformation, conditional route, location error fallback or Cloudflare client address, and the cache is off for the Vhost (the default for a Vhost created in the panel);
- the request is not answered by RustProxy itself (redirect, ACME challenge, blocked method, error page).

IP access lists, static header rules, load balancing with all algorithms, sticky sessions, health checks, connection limits, live compression, statistics and logs work on the short path. Every other request, and every backend error or retry, is handed to the general path together with what was already read, and that connection stays there. The result is the same; only the CPU time differs. Uploads, HTTP/2, HTTP/3, WebSocket and the Web Server always use the general path.

There is no setting for this. The two paths are compared by tests that send the same raw requests through both.

One intentional difference: a `HEAD` response whose length the backend did not state no longer gets `Content-Length: 0` (RFC 9110, section 8.6).

## Profile-guided build (PGO), 0.53.0

The request path is a long chain of small steps (parsing, routing, policy, headers, logging)
with many branches and a large async state machine, which is where a profile-guided build
helps most. `tools/pgo/build.sh` builds an instrumented binary, trains it with a mix of static
and proxied requests (HTTP and HTTPS, uploads, browser headers, a Vhost with a rate limit, cache
off and on, plus HTTP/2 when `h2load` is installed), then builds the final binary with that
profile. The rate-limited Vhost and the uploads matter: without them only the short path is
trained, and uploads were measured about 10% slower than in 0.53.2. The source and the Cargo
configuration are unchanged; only inlining and code layout differ.

Measured on a 6-core Debian 13 VM, server pinned to one core, `wrk -t1`, 3 rounds, median
requests per second, normal release build (thin LTO) against the PGO build of the same sources:

| Workload | Normal | PGO | Gain |
|---|---:|---:|---:|
| static HTTP, 64 connections | 25,312 | 43,121 | +70% |
| static HTTPS | 22,116 | 39,569 | +79% |
| proxy HTTP | 20,460 | 32,609 | +59% |
| proxy HTTPS | 18,175 | 30,677 | +69% |

(The PGO column is the binary produced by `tools/pgo/build.sh`.)

Workloads the profile was not tuned for improve too, so the gain is not an artifact of
training on the benchmark itself (measured on an earlier build made by the same procedure):

| Workload | Normal | PGO | Gain |
|---|---:|---:|---:|
| static HTTP, 8 connections | 26,171 | 43,999 | +68% |
| static HTTP, 256 connections | 24,300 | 36,930 | +52% |
| proxy HTTP, 256 connections | 16,825 | 24,707 | +47% |
| static 200 KB file | 9,916 | 11,817 | +19% |
| proxy 200 KB file | 8,702 | 11,162 | +28% |
| HTTPS, 256 connections | 19,323 | 33,061 | +71% |
| cache hit, static vhost | 21,933 | 33,942 | +55% |
| cache hit, proxy vhost | 17,621 | 26,464 | +50% |
| cache hit, proxy vhost over TLS | 14,909 | 25,033 | +68% |
| HTTP/2 static (`h2load`, 16 clients x 8 streams) | 20,758 | 25,744 | +24% |

Usage and caveats:

- `./dev.sh release-pgo` runs `tools/pgo/build.sh` and installs the result as
  `target/release/rust-proxy` (`--features mimalloc` builds the mimalloc variant; both the
  instrumented and the final binary use the same feature list). It needs `wrk`, `openssl`, `curl`
  and the `llvm-tools-preview` rustup component (added automatically when rustup is present);
  it takes about 20 minutes on 6 cores (two release builds). The profile is not committed: it
  is tied to the exact source and compiler version.
- **The published Linux packages (`rustproxy`, `rustproxy-mimalloc`) are built this way** since
  0.53.0, each with its own profile, so the figures above apply to them. A plain
  `cargo build --release` or `./dev.sh release` is not profile-guided.
- Paths that the training does not exercise (policies, ACL, authentication, WebSocket,
  HTTP/3) keep working identically; they are compiled as usual and may gain less.
- Behavior is unchanged. Run the normal test suite on the sources, and smoke-test the PGO
  binary before shipping it, exactly like any other build.

## Earlier measurements

Requests per second on one core. The machines and methods changed, so only compare within one row group.

| Version | Change | Static HTTP | Static HTTPS | Proxy HTTP | Proxy HTTPS |
|---|---|---:|---:|---:|---:|
| 0.35.0 | 2 vCPU machine | 15,200 | - | 14,700 | - |
| 0.35.2 | files read on the request task | 26,000 | - | 15,100 | - |
| 0.51.2 | another 2 vCPU machine | 53,200 | 46,800 | 29,300 | 26,400 |
| 0.52.0 | 6-core VM, normal build | 25,312 | 22,116 | 20,460 | 18,175 |
| 0.53.2 | same VM, profile-guided build | 41,439 | 38,634 | 29,807 | 27,769 |
| 0.54.0 | same VM, short request path | 42,461 | 38,778 | 57,213 | 50,846 |

What was tried and did **not** produce a measurable gain on its own: removing the access-log entry, the analytics sample and the request ID; a larger upstream keep-alive pool; `Box::pin` on the nested request futures. The gap was the length of the general pipeline, not a single slow function.

## Memory allocator

Release builds use the operating system's allocator (glibc on most Linux distributions). An alternative allocator, [mimalloc](https://github.com/microsoft/mimalloc), can be compiled in as an optional feature:

```bash
cargo build --release --features mimalloc
```

It is off by default because of how it behaves with a large HOT cache. Measured on the test machine with a 300 MiB HOT cache under constant turnover (random objects of 1-260 KiB, continuous evictions):

| Build | Process memory (RSS) | Throughput under cache turnover |
|---|---:|---:|
| System allocator (default) | 614 MiB | 5,700 req/s |
| mimalloc | 760 MiB (+24%) | 20,300 req/s (3.5×) |
| mimalloc with `MIMALLOC_PURGE_DELAY=0` | 720 MiB (+17%) | 18,600 req/s |

In the standard scenarios from the results table (proxy, cache hits, static files) the two allocators performed within measurement noise. On a production server with a 600 MiB HOT cache the same difference showed as about 800 MiB versus 1.1-1.2 GiB of process memory.

Choose mimalloc only when all of these apply:

- the HOT cache holds many objects that are replaced constantly (high eviction rate on the **Cache** page);
- throughput under that turnover matters more than memory;
- the server has at least 30% RAM headroom above the configured HOT cache size.

The repository publishes both variants as separate packages, `rustproxy` (system allocator) and `rustproxy-mimalloc`; they conflict, share the service and data directories, and can be switched without losing configuration (see [Package variants](INSTALL.md#package-variants-rustproxy-and-rustproxy-mimalloc)). Both are profile-guided builds.

Otherwise keep the default. The system allocator returns memory from evicted cache entries to the operating system shortly after eviction, so process memory stays close to the configured cache size.

**Since 0.35.4** the default build returns freed memory to the operating system at most four times per second (plus the regular cache maintenance pass) instead of after every eviction. Most of the system allocator's slowdown under turnover came from these repeated trims, so the gap to mimalloc is now much smaller. Measured on the same 2 vCPU machine, one core, 256 MiB HOT cache filled with 100 KiB objects and every request a new URL:

| Build | RSS after load | Throughput under cache turnover |
|---|---:|---:|
| 0.35.3, system allocator | 595 MiB | 2,900 req/s |
| 0.35.4, system allocator | 639 MiB (+7%) | 7,000 req/s (2.4×) |

The mimalloc rows above were measured with 0.35.2 and a different object mix; re-measure on your own workload before choosing the optional build.

### Where the memory goes

Process memory is always larger than the configured HOT cache. The HOT size already includes RustProxy's estimate of per-object bookkeeping (index, keys, headers), but not allocator rounding and fragmentation, connection and TLS buffers, the runtime, logs or GeoIP data. Enable the optional **Memory breakdown** Overview card to see the split for your workload: if the "Outside cache" trend stays flat while the cache is full, the difference is overhead or fragmentation; a steady rise points to memory that is not released. Since 0.37.3 Docker agent polls no longer rebuild the configuration when nothing changed, which previously allocated and discarded the compiled configuration (TLS settings, certificates, routes) every few seconds and raised both CPU use and allocator fragmentation on servers with many vhosts. For reference, Varnish documents about 1 KiB of per-object overhead outside its storage size and notes that total use can reach about twice the configured storage.

## Production tuning

| Setting | Recommendation |
|---|---|
| Cache | Enable the HOT cache for cacheable content; hits avoid the backend completely. |
| Compression | Keep it enabled for text content. Use precompressed `.br`/`.gz` files for static sites. |
| Upstream protocol | Prefer HTTP/1.1 keep-alive or HTTP/2 to backends; avoid backends that close every connection. |
| Health checks | Use intervals of several seconds; frequent probes consume capacity on large installations. |
| Logging | Keep stored log files on fast local storage and use retention limits on busy servers. |
| Limits | `--max-connections` (default 512) and `--max-inflight` (default 256) cap concurrency. Raise them on busy servers with enough memory. |
| `sendfile` | Optional for large cleartext static files on Linux. On the test machine it gave no measurable gain, so keep `off` unless your own measurements show otherwise. |
| Memory allocator | Keep the default system allocator. See [Memory allocator](#memory-allocator) for when the optional `mimalloc` build is worth its extra memory. |
| TLS | TLS 1.3 with session resumption keeps handshake cost low; HTTP/2 or HTTP/3 reduce connection setup for browsers. |

## Reproducing the test

```bash
# RustProxy, Nginx and HAProxy, separated cores
tools/bench/bench.sh --pin NEW=/path/to/rust-proxy OLD=/path/to/older/rust-proxy

# all servers whose binaries are given (HAPROXY_BIN, APACHE_BIN, LIGHTTPD_BIN, CADDY_BIN, TRAEFIK_BIN, ENVOY_BIN)
CADDY_BIN=/path/to/caddy tools/bench/compare.sh "RustProxy=/path/to/rust-proxy"

# uploads, large files, cache, browser headers, new connections, HTTP/2
tools/bench/paths.sh NEW=/path/to/rust-proxy OLD=/path/to/older/rust-proxy
```

The scripts need `wrk`, `nginx`, `openssl` and `curl`, use `127.0.0.1` and a temporary directory only, and install nothing. Compare builds made the same way (profile-guided against profile-guided), on the same machine, and repeat each run.
