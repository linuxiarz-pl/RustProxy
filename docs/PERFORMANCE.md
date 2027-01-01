# Performance

RustProxy runs on Tokio with an asynchronous, streaming request path. This guide shows how fast it is, how that was measured, which requests take the short path introduced in 0.54.0 and extended in 0.54.1 and 0.55.0, and which settings matter in production.

## Results (0.54.1)

One CPU core per server, 1 KiB response, 64 keep-alive connections, requests per second (median of three rounds of 4 s), 25 December 2026:

| Workload | RustProxy 0.54.0 | RustProxy 0.54.1 | Nginx 1.26.3 | HAProxy 3.0.11 |
|---|---:|---:|---:|---:|
| proxy HTTP | 57,760 | 59,976 | 55,142 | 61,286 |
| proxy HTTPS | 50,616 | 54,249 | 42,388 | 47,789 |
| static HTTP | 43,392 | 113,004 | 71,714 | - |
| static HTTPS | 39,318 | 98,949 | 52,530 | - |

![Reverse proxy results of all tested servers](images/performance-proxy.svg)

- Proxying reaches 98% of HAProxy and 109% of Nginx over HTTP, 114% and 128% over HTTPS.
- Small static files are 2.6 times (HTTP) and 2.5 times (HTTPS) as fast as in 0.54.0, and 1.6 and 1.9 times as fast as Nginx with its default settings.
- The slowest 1% of requests took at least 1.89 ms over HTTP and 1.87 ms over HTTPS when proxying (Nginx 1.69 and 2.18 ms, HAProxy 1.44 and 2.05 ms).
- RustProxy keeps its request statistics, traffic analytics and in-memory request log on, because they cannot be switched off. The other servers ran without an access log.

With 256 connections (three rounds of 4 s):

| Workload | RustProxy 0.54.1 | Nginx 1.26.3 | HAProxy 3.0.11 |
|---|---:|---:|---:|
| proxy HTTP | 51,602 | 53,111 | 55,215 |
| proxy HTTPS | 42,105 | 36,417 | 38,295 |
| static HTTP | 102,564 | 68,803 | - |
| static HTTPS | 81,070 | 48,529 | - |

Here HTTP proxying reaches 97% of Nginx and 93% of HAProxy, HTTPS proxying 116% and 110%. The slowest 1% of proxied requests took at least 9.9 ms over HTTP and 13.8 ms over HTTPS (Nginx 6.1 and 10.5 ms, HAProxy 6.8 and 104 ms).

### Static files

Requests per second over HTTP unless noted, 64 connections unless noted, median of three rounds of 2 s:

| File | 0.54.0 | 0.54.1 | 0.54.1, `sendfile: "auto"` | Nginx, `sendfile on` |
|---|---:|---:|---:|---:|
| 1 KiB | 42,817 | 111,647 | 110,509 | 69,626 |
| 1 KiB, 256 connections | 38,648 | 102,166 | 97,438 | 66,152 |
| 1,000 different files of 1 KiB | 36,743 | 97,116 | 95,000 | 68,458 |
| 10 KiB | 39,176 | 97,373 | 95,250 | 67,002 |
| 100 KiB | 20,650 | 48,858 | 48,743 | 45,002 |
| 100 KiB, HTTPS | 12,776 | 19,499 | 19,405 | 10,202 |
| 300 KiB | 10,318 | 13,428 | 25,548 | 25,988 |
| 1 MiB | 3,655 | 4,507 | 9,799 | 9,958 |

- Files up to 256 KiB are answered from memory, see [Small files in memory](WEB_SERVER.md#small-files-in-memory). Besides reading the request and writing the answer, only one system call is needed, to check that the file has not changed.
- **For larger files turn on `sendfile: "auto"`** in **Web Server / Edit service / Delivery**. It doubles the speed over plain HTTP and reaches the level of Nginx (98% for 300 KiB, 98% for 1 MiB). The default is `off`.
- Nginx is faster with `open_file_cache`, which is off by default: 106,929 requests per second for 1 KiB and 80,877 for 10 KiB, against 111,647 and 97,373 in RustProxy.
- A compressible CSS file requested with `Accept-Encoding: gzip`: 107,001 against 17,945 in 0.54.0, because it is compressed only once.
- The files in memory add at most 32 MiB to the process memory.

### Other request types

Final builds of both versions, 64 connections unless noted, median of three rounds (`tools/bench/paths.sh`):

| Request | 0.54.0 | 0.54.1 | Change |
|---|---:|---:|---:|
| POST, 512-byte body | 31,772 | 68,251 | +115% |
| GET, Vhost with a rate limit | 37,612 | 66,155 | +76% |
| GET, 200 KB response | 11,722 | 11,906 | +2% |
| GET, browser Accept-Encoding (compressed) | 22,714 | 23,191 | +2% |
| GET, cache hit | 54,986 | 107,355 | +95% |
| GET, 256 connections | 52,816 | 56,188 | +6% |
| GET, new connection each time | 29,239 | 31,702 | +8% |
| GET, HTTP/2 (16 clients x 8 streams) | 26,499 | 59,450 | +124% |

Small uploads, rate limits, cache hits and HTTP/2 use the short path since 0.54.1. Versions used on this page and the project page: Nginx 1.26.3, HAProxy 3.0.11, Envoy 1.40.2, Apache 2.4.71, lighttpd 1.4.79, Caddy 2.11.9 and Traefik 3.8.3. The [project page](../README.md#comparison-with-other-servers) compares all of them, including features.

### Cache hits

Requests per second served from the HOT cache on one CPU core, 64 connections unless noted, median of three rounds of 4 s, 25 December 2026:

| Request | 0.54.0 | 0.54.1 | Change |
|---|---:|---:|---:|
| One object of 1 KiB | 52,779 | 101,955 | +93% |
| One object of 1 KiB, HTTPS | 47,760 | 87,661 | +84% |
| One object of 1 KiB, 256 connections | 48,883 | 90,959 | +86% |
| 1,000 different objects of 1 KiB | 49,634 | 88,629 | +79% |
| One object of 100 KiB | 32,776 | 47,266 | +44% |

A hit of 1 KiB takes about 10 µs of CPU time and two system calls: one read and one write. It opens no file. Which hits use the short path is listed [below](#the-short-request-path); the others are as fast as in 0.54.0.

The `mimalloc` build was compared with 0.54.0 only: hits of 1 KiB were between 4% slower and 6% faster, within the noise, with 8 MiB more process memory. A hit sends an object that is already in memory, so there is little allocation to speed up.

### Cache hits with rules (VCL)

Since 0.55.0 [cache rules](VCL.md) no longer slow a Vhost down: hits and requests that pass the cache use the short path with them. One CPU core, 64 connections, 1 KiB response, median of three rounds of 4 s, 28 December 2026. RustProxy (imported) and Varnish 7.7 ran the same VCL: `pass` for other methods, `/admin` and `/api`, tracking parameters removed from the URL, cookies removed for static files, `pass` with a session cookie, a TTL for `404`, one header removed and one added in `vcl_deliver`.

| Request | RustProxy 0.54.3 | RustProxy 0.55.0 | Varnish 7.7 |
|---|---:|---:|---:|
| Hit | 33,069 | 92,860 | 50,295 |
| Hit, tracking cookies removed | 31,437 | 86,649 | 49,478 |
| Hit, static file requested with a session cookie | 33,745 | 91,322 | 49,918 |
| Hit, `utm_*` removed from the URL | 29,897 | 90,359 | 48,158 |
| `pass`, session cookie | 26,150 | 59,012 | 13,283 |
| `pass`, URL | 28,648 | 63,148 | 13,626 |
| Miss, new URL each time | 21,583 | 21,553 | 17,833 |

Hits with other rule sets, measured in the same way:

| Rules | RustProxy 0.54.3 | RustProxy 0.55.0 | Varnish 7.7 |
|---|---:|---:|---:|
| [Variants by request header](../examples/vcl/experiment-variants.vcl) (`hash_data`) | 35,069 | 90,588 | 52,351 |
| [Public JSON API](../examples/vcl/public-json-api.vcl) with its own TTL | 37,315 | 96,271 | 52,688 |
| [Request and response headers](../examples/vcl/headers-and-diagnostics.vcl) | 35,680 | 93,303 | 49,938 |
| [CDN cookies removed](../examples/vcl/cdn-technical-cookies.vcl), long regular expression | 35,457 | 89,072 | 51,230 |
| Google Analytics cookies removed by name | 32,890 | 85,461 | 50,149 |
| One copy per language cookie | 39,268 | 96,546 | 49,709 |
| 27 rules from 24 templates of the panel together | 29,392 | 86,716 | - |

- The same rules give 1.7 to 1.9 times the hits of Varnish and more than 4 times its passed requests. Rules cost about 11%: three simple ones gave 95,005 hits in the test where a Vhost without rules gave 106,925.
- Varnish has no counterpart for `remove_req_cookies` and `cookie_pass`; it ran a `regsuball` on the cookie and `pass` instead. The last row has no VCL form.
- Passed requests got faster without rules, too: a request with a login cookie to a Vhost with cache went from 32,912 to 64,940 per second.
- **Misses did not change:** a miss, a stale copy and a revalidation still use the general path.
- All 44 rule templates of the panel and all examples in `examples/vcl` qualify for the short path. The few conditions that do not are listed [below](#the-short-request-path).
- Vhosts without rules are as fast as in 0.54.3: proxying, static files, uploads, HTTP/2, 200 KB responses and new connections differ by less than 2%, within the noise.

Repeat it with `tools/bench/paths.sh`, which compares two builds and includes a Vhost with rules.

## More than one core

The same requests with the server on 1, 2 and 3 cores, 128 connections, requests per second (median of three rounds of 3 s, `tools/bench/cores.sh`, 25 December 2026). "Scaling" is the result on 3 cores divided by the result on 1 core. HTTP/2, cache hits and new HTTP connections on one core were measured in five rounds, for all servers:

| Request | Server | 1 core | 2 cores | 3 cores | Scaling |
|---|---|---:|---:|---:|---:|
| static HTTP | RustProxy 0.54.1 | 105,610 | 196,283 | 300,345 | 2.8 |
| | RustProxy 0.54.0 | 37,010 | 66,886 | 92,444 | 2.5 |
| | Nginx | 63,752 | 126,336 | 191,846 | 3.0 |
| static HTTPS | RustProxy 0.54.1 | 86,741 | 165,108 | 251,207 | 2.9 |
| | RustProxy 0.54.0 | 31,732 | 60,265 | 92,126 | 2.9 |
| | Nginx | 48,322 | 104,881 | 157,788 | 3.3 |
| proxy HTTP | RustProxy 0.54.1 | 64,477 | 123,703 | 180,538 | 2.8 |
| | RustProxy 0.54.0 | 59,123 | 105,444 | 162,620 | 2.8 |
| | Nginx | 65,349 | 125,532 | 202,518 | 3.1 |
| | HAProxy | 64,757 | 133,398 | 198,059 | 3.1 |
| proxy HTTPS | RustProxy 0.54.1 | 54,745 | 108,497 | 150,755 | 2.8 |
| | RustProxy 0.54.0 | 48,648 | 89,774 | 135,479 | 2.8 |
| | Nginx | 44,423 | 88,021 | 139,736 | 3.1 |
| | HAProxy | 48,097 | 99,677 | 150,313 | 3.1 |
| proxy HTTP, 200 KB response | RustProxy 0.54.1 | 12,593 | 25,459 | 31,852 | 2.5 |
| | Nginx | 5,387 | 10,424 | 16,130 | 3.0 |
| | HAProxy | 10,027 | 20,855 | 31,678 | 3.2 |
| proxy HTTPS, 200 KB response | RustProxy 0.54.1 | 6,945 | 14,155 | 17,109 | 2.5 |
| | Nginx | 4,652 | 9,683 | 14,347 | 3.1 |
| | HAProxy | 5,770 | 11,826 | 17,336 | 3.0 |
| POST, 512-byte body | RustProxy 0.54.1 | 62,335 | 120,225 | 178,257 | 2.9 |
| | RustProxy 0.54.0 | 28,949 | 50,103 | 71,321 | 2.5 |
| | Nginx | 62,284 | 121,061 | 194,270 | 3.1 |
| | HAProxy | 62,631 | 125,682 | 194,530 | 3.1 |
| proxy HTTP/2 | RustProxy 0.54.1 | 52,996 | 106,731 | 158,983 | 3.0 |
| | RustProxy 0.54.0 | 24,808 | 37,713 | 56,020 | 2.3 |
| | Nginx | 57,310 | 113,693 | 172,582 | 3.0 |
| | HAProxy | 55,948 | 114,410 | 177,701 | 3.2 |
| cache hit | RustProxy 0.54.1 | 103,280 | 188,209 | 236,509 | 2.3 |
| | RustProxy 0.54.0 | 53,325 | 99,121 | 137,418 | 2.6 |
| rate limit | RustProxy 0.54.1 | 63,413 | 121,925 | 163,513 | 2.6 |
| | RustProxy 0.54.0 | 35,295 | 63,759 | 89,694 | 2.5 |

- Since 0.54.1 every core has its own event loop. A client connection stays on the core it was given to, together with its timers, its HTTP/2 streams and its backend connections; a new connection goes to the core with the fewest. Before, one loop served all cores and they passed work to each other. Nothing has to be configured. The number of loops can be set with the environment variable `RUST_PROXY_CONNECTION_WORKERS` (`0`: one common loop, as in 0.54.0).
- Because of that, each core keeps its own backend connections. A backend may see a few more idle connections than before; the limit **Max idle connections** still counts all of them.
- Three cores give 2.3 to 3.0 times the speed of one. On 3 cores RustProxy reaches 89% of Nginx and 91% of HAProxy for HTTP proxying, 108% and 100% over HTTPS, 92% and 89% for HTTP/2, and serves 1.6 (HTTP) and 1.6 (HTTPS) times as many small files as Nginx.
- New HTTP connections per second on one core: 30,284, against 28,812 in Nginx and 32,583 in HAProxy. New HTTPS connections: 3,142, against 2,679 and 2,413; on two cores 3,750, against 5,282 and 4,775. The value for two cores is the limit of the load generator, which has to calculate the expensive P-384 key exchange as well: the server used 1.4 cores. Without P-384 it reached 4,339 on one core and 8,142 on two, see [TLS 1.3 P-384](TRANSPORT.md#tls-13-p-384-secp384r1).
- What does not scale perfectly: all cores update the same statistics, cache and log.
- The test machine has 6 cores, and the load generator and the origin use the rest. With the server on 4 cores the generator is the limit for proxying, so those X with one worker for each core and `reuseport`, HAProxy with one thread for each core. In this test `wrk` had up to five threads and 128 connections, so the values for one core differ from the tables above.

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

- `GET` or `HEAD` without a body over HTTP/1.1 or HTTP/2, or an HTTP/1.1 upload (`POST`, `PUT`, `PATCH`, `DELETE`) whose stated length is at most 64 KiB; no `Upgrade`, `Expect`, `TE` or `Transfer-Encoding`;
- the answer comes from a backend with protocol `http1` (the default) and keep-alive enabled, from a Web Service file that can be kept in memory (see [Web Server](WEB_SERVER.md#small-files-in-memory)), or from the memory tier of the object cache;
- the Vhost, its location and the global settings have no HTTP policy, Forward Auth, OIDC, Basic Auth, country rule, header template, transformation, conditional route, location error fallback or Cloudflare client address;
- for a cache hit also: a fresh copy, no conditional, range, `Cache-Control` or `Authorization` header in the request, no request header rules and no proactive refresh;
- with cache rules (VCL) also: no rule of the Vhost tests or hashes `Host`, `Forwarded`, `X-Forwarded-*`, `X-Real-IP` or `X-Request-ID` as a request header, because these get their final value on the general path (conditions on the Vhost host name, URL, path, method, cookies, client address and all other headers are fine);
- over HTTP/2 also: not a file larger than 256 KiB;
- the request is not answered by RustProxy itself (redirect, ACME challenge, blocked method, error page).

A Vhost with an enabled cache uses it too: hits come from memory, and files that the cache may not store (for example without a `Cache-Control` that allows it) are answered as in a Vhost without cache. Since 0.55.0 requests that pass the cache (a rule with `pass`, a login cookie or `Authorization`) use it as well, except for static file extensions with **Ignore request cookies for static files** on. A cache miss, a stale copy and a revalidation use the general path, with the same rules.

IP access lists, rate limits, static header rules, load balancing with all algorithms, sticky sessions, health checks, connection limits, live compression, statistics and logs work on the short path.

Every other request, and every backend error or retry, is answered by the general path. The result is the same; only the CPU time differs. Since 0.54.1 the connection stays on the short path after such a request, unless it had a large or chunked body. Before, the first such request moved the connection to the general path for good. Large uploads, WebSocket and HTTP/3 always use the general path, and so does a connection to a server with `sendfile=auto` after its first general request.

A small upload is sent to the backend when its body is complete. If the rest of it needs more than 50 ms to arrive, the general path streams it as before. An upload is never sent twice: when a kept backend connection turns out to be closed, only `GET` and `HEAD` are repeated on a new one.

Over HTTP/2, answers that are ready at the same time leave in one write.

There is no setting for this. The two paths are compared by tests that send the same raw requests through both.

Intentional differences: a `HEAD` response whose length the backend did not state no longer gets `Content-Length: 0` (RFC 9110, section 8.6), and an answer to an HTTP/1.1 client always says `HTTP/1.1`, even if the backend spoke HTTP/1.0. Over HTTP/2, `204` and `304` answers have no `Content-Length: 0`.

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
| 0.54.1 | same VM, static files in memory, one event loop for each core | 113,004 | 98,949 | 59,976 | 54,249 |

What was tried and did **not** produce a measurable gain on its own: removing the access-log entry, the analytics sample and the request ID with 64 connections; a larger upstream keep-alive pool; `Box::pin` on the nested request futures. The gap was the length of the general pipeline, not a single slow function. With 256 connections the log history did cost about 7%, because every request wrote to memory outside of the processor cache; since 0.54.1 it is kept in a smaller form.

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
| Limits | `--max-connections` (default 512) and `--max-inflight` (default 256) cap concurrency. Raise them on busy servers with enough memory. When less than a quarter of the connections is free, a client with more than an eighth of them gets no new ones (since 0.56.2); loopback, trusted proxies and PROXY protocol senders are exempt. |
| `sendfile` | Set `auto` for Web Services that send files larger than 256 KiB over plain HTTP on Linux: about twice the throughput on the test machine. No effect over HTTPS. |
| `file_cache` | Keep `auto`. Turn it off only for a Web Service whose files change all the time. |
| Memory allocator | Keep the default system allocator. See [Memory allocator](#memory-allocator) for when the optional `mimalloc` build is worth its extra memory. |
| TLS | TLS 1.3 with session resumption keeps handshake cost low; HTTP/2 or HTTP/3 reduce connection setup for browsers. Without P-384 a first visit needs one round trip less, see [TLS 1.3 P-384](TRANSPORT.md#tls-13-p-384-secp384r1). |

## Reproducing the test

```bash
# RustProxy, Nginx and HAProxy, separated cores
tools/bench/bench.sh --pin NEW=/path/to/rust-proxy OLD=/path/to/older/rust-proxy

# all servers whose binaries are given (HAPROXY_BIN, APACHE_BIN, LIGHTTPD_BIN, CADDY_BIN, TRAEFIK_BIN, ENVOY_BIN)
CADDY_BIN=/path/to/caddy tools/bench/compare.sh "RustProxy=/path/to/rust-proxy"

# uploads, large files, cache, browser headers, new connections, HTTP/2
tools/bench/paths.sh NEW=/path/to/rust-proxy OLD=/path/to/older/rust-proxy

# the same requests with the server on 1, 2, 3 and 4 cores
tools/bench/cores.sh --cores "1 2 3 4" nginx haproxy NEW=/path/to/rust-proxy
```

The scripts need `wrk`, `nginx`, `openssl` and `curl`, use `127.0.0.1` and a temporary directory only, and install nothing. Compare builds made the same way (profile-guided against profile-guided), on the same machine, and repeat each run.
