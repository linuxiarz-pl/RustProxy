# Performance

RustProxy runs on Tokio and Hyper with an asynchronous, streaming request path. This guide describes how performance is measured, where RustProxy stands compared with a similarly configured Nginx, and which settings matter in production.

## What is measured

Results are only comparable when both servers do the same work. A stock Nginx installation does very little per request, while RustProxy always records request statistics, traffic analytics and access logs and adds forwarding headers. The comparison therefore uses an Nginx configuration with a similar feature set:

| Feature | Nginx | RustProxy |
|---|---|---|
| Access log | `log_format` with timing fields, 64 KiB buffer | Built-in access log and live statistics (default) |
| Forwarding headers | `Host`, `X-Forwarded-For`, `X-Forwarded-Proto`, `X-Real-IP` | `Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `X-Request-Id` (default) |
| Response headers | `X-Request-ID`, `X-Content-Type-Options` | Request ID and default security headers |
| Upstream keep-alive | `keepalive 64`, HTTP/1.1 | Connection pool (default) |
| Cache | `proxy_cache` with `proxy_cache_lock` | HOT memory cache with request collapsing |
| Compression | `gzip on` | gzip/Brotli/Zstandard negotiation (default) |
| Static files | `root`, `etag on` | Web Service with validators (default) |

## Method

- Machine: 2 vCPU virtual machine, Linux 6.18, loopback networking.
- Each server is pinned to one CPU core (`worker_processes 1` for Nginx, `taskset` for RustProxy). The load generator and the origin share the second core.
- Load: `wrk -t1 -c50 -d8s`, HTTP/1.1 keep-alive, two or three runs per scenario, average reported.
- Origin: Nginx serving static files with `Cache-Control: public, max-age=600`.
- Nginx 1.24 and RustProxy release builds (`lto = "thin"`, `codegen-units = 1`).

## Results

Requests per second on one CPU core (higher is better):

| Scenario | Nginx | RustProxy 0.35.0 | RustProxy 0.35.2 | 0.35.2 vs 0.35.0 |
|---|---:|---:|---:|---:|
| Reverse proxy, 1 KiB response | 61,400 | 14,700 | 15,100 | +3% |
| Reverse proxy, 100 KiB response | 10,600 | 14,500 | 15,500 | +7% |
| Cache hit, 1 KiB response | 53,300 | 22,500 | 25,000 | +11% |
| Web Server, 1 KiB file | 85,000 | 15,200 | 26,000 | +71% |
| Web Server, 100 KiB file | 25,900 | 9,200 | 16,900 | +84% |

Reading the results:

- **Large proxied responses:** RustProxy streams the body directly between connections and is faster than Nginx in its default buffering mode, which spools larger upstream responses to temporary files.
- **Small requests:** Nginx remains ahead, because its fixed per-request cost is lower. In RustProxy this cost is dominated by per-request accounting (live statistics, traffic analytics, request IDs and logs) and by the asynchronous runtime. For most deployments it is far below the capacity of the backends behind the proxy.
- **Static files:** since 0.35.1 RustProxy reads files directly on the request task instead of a background thread pool, which nearly doubles static throughput.
- **Why small requests and cache hits trail Nginx:** each proxied request crosses the loopback network twice (client and backend), and on a VM about half of the CPU time goes to the kernel for those writes and the wake-ups of the other side. Most of the remaining time is RustProxy's per-request work that Nginx does not do in the same way: request IDs, live per-Vhost statistics, traffic analytics and structured access-log entries, plus the asynchronous runtime. A cache hit saves the backend hop but still pays for this accounting, so its gap is similar. No single function dominates the profile; closing the gap further would require architectural changes rather than tuning.
- **CPU per request:** at the 1 KiB proxy scenario RustProxy uses about 70 µs of CPU time per request on the test machine, Nginx about 17 µs. A single core therefore sustains well over 10,000 proxied requests per second.

Throughput scales with additional CPU cores; RustProxy uses all available cores automatically.

## Comparison with Nginx and HAProxy (0.51.2)

Measured with the reproducible script [`tools/bench/bench.sh`](../tools/bench/bench.sh) against Nginx 1.31.11 and HAProxy 3.5.1 built from source. Every server runs alone on one pinned CPU core (the origin and `wrk` share the other one), `wrk -t1 -c64`, HTTP/1.1 keep-alive, 1 KiB body, three 3-second rounds, median. A server must answer `200` before the measurement starts and a round with any non-2xx answer is discarded. Cache and access logs are off for all servers (`wrk` sends no `Accept-Encoding`, so nothing is compressed); only RustProxy's built-in request statistics, traffic analytics and in-memory log history cannot be switched off. Proxy scenarios go to the same local Nginx origin. HAProxy cannot serve files.

| Requests per second, one core | Static HTTP | Static HTTPS | Proxy HTTP | Proxy HTTPS |
|---|---:|---:|---:|---:|
| RustProxy 0.51.2 | 53,200 | 46,800 | 29,300 | 26,400 |
| RustProxy 0.51.2 + `mimalloc` | 55,900 | 43,100 | 31,700 | 27,600 |
| Nginx 1.31.11 | 102,100 | 82,900 | 86,500 | 76,600 |
| HAProxy 3.5.1 | - | - | 88,500 | 69,200 |

On one core RustProxy therefore reaches about 50% of Nginx for static files and about one third of Nginx and HAProxy for reverse proxying. The gap is not in the kernel: the system calls and TCP segments per request are the same as Nginx's (two writes and six segments per proxied request). A bare Hyper server returning 1 KiB on the same core reaches about 300,000 requests per second, so the remaining time is spent in RustProxy's own request pipeline (about 19 µs per static request against about 10 µs for Nginx).

What was tried and did **not** produce a measurable gain on this machine (differences within the roughly ±7% run-to-run noise):

- the optional `mimalloc` allocator (see [Memory allocator](#memory-allocator));
- removing the access-log entry, the traffic-analytics sample and the request ID generation completely (static HTTP +5%, proxy HTTP +7%);
- a larger upstream keep-alive pool (`max_idle_per_host`) at 128 and 256 concurrent connections: fewer new upstream connections, same throughput;
- `SO_REUSEPORT`, a different number of worker threads and kTLS were not pursued: they do not address a per-request CPU cost.

Where the time goes (sampling profile of the static path, one core): about 28% in the kernel for `read`/`write` on the two sockets, about 40% in RustProxy's own code (routing, policy and cache planning, header rewriting, response context, metered bodies) and the rest in Hyper and Tokio. The request future is 11-13 KB because `forward_request` keeps a large set of locals alive across `await` points. Reducing it, and skipping cache planning when the cache is off for a Vhost, are the next candidates, each worth a few percent; there is no single dominant cost.

Measure on your own hardware with `tools/bench/bench.sh --pin LABEL=/path/to/rust-proxy` (needs `wrk`, `nginx`, `haproxy`, `openssl`, `curl`). Without `--pin`, results on a 2 vCPU machine vary by 30% or more between runs because the load generator, the origin and the server compete for the same two cores.

### 0.53.0 branch experiments

Same build profile for both sides (no LTO, 16 codegen units, so it fits CI-less sandboxes), one pinned core, `wrk -t1 -c64`, median of 3x3 s, requests per second:

| Build | static HTTP | static HTTPS | proxy HTTP | proxy HTTPS |
|---|---:|---:|---:|---:|
| 0.52.0 | 36,355 | 27,733 | 21,832 | 19,002 |
| 0.53.0 branch (single connection context, no request-id clone) | 34,905 | 28,516 | 22,745 | 18,342 |
| same plus `Box::pin` on the nested request futures | 43,660 | 33,171 | 24,166 | 17,147 |

The shared host was noisy (identical binaries moved 10-20% between runs), so differences below that are not evidence. Boxing the nested futures was not kept: its static gain did not repeat and HTTPS proxying was lower.

### Profile-guided build (PGO), 0.53.0

The request path is a long chain of small steps (parsing, routing, policy, headers, logging)
with many branches and a large async state machine, which is where a profile-guided build
helps most. `tools/pgo/build.sh` builds an instrumented binary, trains it with a mix of static
and proxied requests (HTTP and HTTPS, cache off and on, plus HTTP/2 when `h2load` is
installed), then builds the final binary with that profile. The source and the Cargo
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

For reference, Nginx 1.26.3 and HAProxy 3.0.11 in the same run reached 78k (static HTTP) and
39k-41k req/s (proxying, one core); the PGO build brings proxying to within 15-20% of them
(33k against 39k and 41k) and static files to about 55% of Nginx (43k against 78k).
Large files are bound by the kernel network stack, so they gain least.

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
- Paths that the training does not exercise (WAF rules, ACL, authentication, WebSocket,
  HTTP/3) keep working identically; they are compiled as usual and may gain less.
- Behavior is unchanged. Run the normal test suite on the sources, and smoke-test the PGO
  binary before shipping it, exactly like any other build.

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

1. Start an origin (any static HTTP server) with a 1 KiB and a 100 KiB file.
2. Configure RustProxy with one Vhost pointing to the origin and one Web Service serving the same directory.
3. Configure Nginx with the equivalent features from the table above.
4. Pin each server to the same number of cores and run `wrk` from a different core:

```bash
taskset -c 1 wrk -t1 -c50 -d8s -H "Host: proxy.example" http://127.0.0.1:8080/1k.txt
```

Always compare matched configurations on the same machine, and repeat each run. Results on physical hardware and real networks differ from loopback measurements.
