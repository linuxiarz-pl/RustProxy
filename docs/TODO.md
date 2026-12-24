# TODO

Planned work that is not implemented yet. Items here are not features of the current release.

## LXC containers on Proxmox VE in Docker vhosts

Goal: discover Proxmox VE LXC containers the same way the Docker agent discovers Docker/Podman containers, and publish them as Docker vhosts (name, state, addresses, CPU/RAM/uptime, publishing by label/tag).

Why it is not a small change:

- **Backend address model.** Docker services are reached through a port published on the agent host (`bindings` / agent address + `public_port`). An LXC container has its own IP address on a bridge/VLAN and publishes nothing. The service model (`docker-agent/model.go` `service`, `src/docker/model.rs`, `reconcile.rs`) needs a per-service upstream address (container IP + port) and the reconciler must build backends from it, with the same private-address/ACL safeguards as ordinary vhosts.
- **Discovery source.** The agent talks to the Docker/Podman API over a unix socket. Proxmox needs an HTTPS API client (`https://<pve>:8006/api2/json`) with an API token (`PVEAPIToken=user@realm!id=secret`), TLS verification/pinning of the PVE certificate and a minimal read-only role (`VM.Audit`, `Sys.Audit`).
- **What to read:**
  - `GET /nodes` / nodes (or `/cluster/resources?type=vm` for a cluster-wide list, filter `type=lxc`);
  - `GET /nodes/{node}/lxc` / vmid, name, status, cpu, mem, maxmem, uptime, tags;
  - `GET /nodes/{node}/lxc/{vmid}/interfaces` / runtime IPv4/IPv6 per interface (fallback: static `ip=` from `GET /nodes/{node}/lxc/{vmid}/config` `net0..netN`);
  - `GET /nodes/{node}/lxc/{vmid}/status/current` / detailed runtime metrics.
- **Ports and publishing.** LXC has no port list. Use Proxmox tags or the description as labels, e.g. tags `rustproxy-enable`, `rustproxy-port-8080`, `rustproxy-scheme-https`, or `rustproxy.*=` lines in the description, mapped to the existing `rustproxy.*` label semantics.
- **UI/feature gaps.** Live logs, image, restart count and Docker health checks do not exist for LXC; hide them per runtime and show a runtime badge (Docker / Podman / LXC). Show node and vmid.
- **Alternative to evaluate:** run the agent inside each LXC that hosts Docker (works today) vs. one agent per Proxmox cluster talking to the API (needed for plain LXC services).

Steps:

1. Agent: `runtime` abstraction (Docker/Podman socket vs. Proxmox API), Proxmox client + config (`RUSTPROXY_PVE_URL`, token, node filter, certificate pin), tests with a fake PVE API.
2. Model/API: per-service `upstream_address`, `runtime`, `node`, `vmid`; backward-compatible defaults for existing Docker agents; OpenAPI.
3. Server: reconcile backends from `upstream_address`; private-address policy; Prometheus/alerts unchanged.
4. Panel: runtime badge, hide Docker-only actions, tag/label help.
5. Docs: `docs/DOCKER_DISCOVERY.md` Proxmox section (token role, tags, networking), FEATURES, CHANGELOG.

## Request-path performance (proxy and Web Server)

State of 0.54.0 (one core, `tools/bench/compare.sh`, `wrk -t2 -c64`, 6-core VM, PGO builds):

| Workload | RustProxy 0.53.2 | RustProxy 0.54.0 | 0.54.0 `mimalloc` | Nginx 1.26.3 | HAProxy 3.0.11 |
|---|---:|---:|---:|---:|---:|
| proxy HTTP | 29,807 | 57,213 | 59,360 | 56,294 | 59,217 |
| proxy HTTPS | 27,769 | 50,846 | 52,835 | 42,961 | 46,879 |
| static HTTP | 41,439 | 42,461 | 44,260 | 75,195 | - |
| static HTTPS | 38,634 | 38,778 | 41,397 | 54,570 | - |

Proxying of simple requests is done: the short HTTP/1 path (`src/proxy/lean.rs`) and the own backend transport (`src/upstream/inline_h1.rs`) brought it to the level of Nginx and HAProxy. The conditions are in [Performance](PERFORMANCE.md#the-short-request-path). Remaining gaps, largest first: static files, requests on the general path, HTTP/2.

Where one static request spends its time (`perf`, one core): about 42% in the kernel (TCP, mostly `read`/`write` on the two sockets), 20-25% in RustProxy's own code, the rest in Hyper and Tokio. A static request makes 7 system calls and about 47 heap allocations; opening the file is 10-12% of the CPU. Source changes alone moved nothing measurable (mimalloc, fewer allocations, a shared per-connection context, skipping log/analytics/request-id work, larger upstream pools, `Box::pin` on nested futures: all within the roughly +-7% noise); the gain so far comes from PGO.

Rules for every item below:

- Measure against the previous release **built the same way** (PGO against PGO). Accept a change only when it is clearly outside the noise on the standard scenarios and does not regress any other scenario in `tools/bench/bench.sh`.
- Behavior must not change: the path-traversal, `.ht*`, symlink, ACL and policy checks stay exactly as they are; add a test for each shortcut that skips a check.
- Do the work in one branch and test after the whole set, not per item (single changes are below the noise).

### 0. More requests on the short path

Requests on the general path reach about 60-65% of the speed of the short path (37,700 against 57,000 requests per second with an active rate limit). Candidates, by how often they are used in production; each one needs a differential test in `src/proxy/lean_tests.rs`:

- **Active rate limit** (per Vhost and global): the check is cheap, only the `429` response has to be handed over.
- **Cache enabled for the Vhost:** at least the HOT hit and the "not cacheable" decision. Largest effect, highest risk; keep the lookup, `Vary` and freshness code shared.
- **Country rules:** needs the GeoIP lookup result in the per-connection context.
- **Requests with a small body** (`Content-Length`, already buffered): the transport sends only `GET`/`HEAD` today, and retries must stay forbidden once a byte was sent.
- **Web Server source:** see item 1; the short path would remove the Hyper and axum part of a static request.
- **HTTP/2 clients:** they use the inline backend transport already, but still the general pipeline.

### 1. Static files (largest gap to Nginx, about 60% of its speed)

- **File open and metadata (10-12% CPU, most of the 7 system calls).** `src/web_server/routing.rs` `open_components` walks the path component by component, then `src/web_server/serve.rs` (calls near lines 211, 253, 304, 500) uses `opened.metadata`. Options: one `openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS` (Linux 5.6+, fall back to the current walk on `ENOSYS`/`EPERM` so older kernels and containers keep working); a short-TTL cache of directory descriptors and file metadata (validated by `mtime`/`ino`, invalidated on reload); skipping the second `stat` when the open already returned the metadata.
- **Small hot files from memory.** Serve files below a small size (for example 64 KiB) from a bounded in-memory cache with `mtime` revalidation instead of open + read + close per request. `InlineFileStream` (`src/web_server/response/file_body/mod.rs`) already reads small bodies inline; this removes the syscalls too. Needs an invalidation story (`mtime` granularity, `.htaccess` changes) and a memory budget in the config.
- **`sendfile` for plain HTTP** (for large files; TLS stays on userspace rustls, kTLS was ruled out as too risky). Measure first: large files are bound by the kernel network stack and gained least from PGO (+19%).
- **Per-request strings.** `take_routing_identity` (`src/proxy/identity.rs`) returns owned `String`s for host, original host and decoded path; `serve.rs` and `filesystem.rs` still call `to_string`/`format!`/`to_owned` on the hot path (about 7 and 4 sites). Use `Cow`/borrowed slices and `HeaderValue::from_static` for fixed headers.

### 2. Request pipeline shared by proxy and Web Server

- **Shrink the request future (11-13 KB).** `forward_request` in `src/proxy/forward_entry.rs` is one `async fn` of about 780 lines that keeps many locals alive across `await`. Move the synchronous prelude (CONNECT/WebSocket validation, routing identity, snapshot and policy lookup) into plain functions that return a small struct, drop big locals before the first `await`, and split the upstream part (`src/proxy/forward/upstream.rs`, `success_prepare.rs`, `success_finish.rs`) so the live state at each `await` is small. Check with `-Zprint-type-sizes` or `size_of_val` in a test. `Box::pin` on the nested futures was tried and was neutral to slightly slower.
- **Skip cache planning when the Vhost has the cache off** (`src/proxy/forward/cache_lookup.rs`, `src/proxy/cache_helpers.rs`, `src/proxy/forward/route_cache.rs`): decide once per compiled Vhost and avoid building cache keys, Vary lists and freshness state per request. Web Server revalidation headers already do this since 0.52.0.
- **Allocations (about 47 per request, target below 30).** Candidates: the `Exchange` (`src/proxy/body/mod.rs`) and its request id (moved, no longer cloned, since 0.53.0), header map rebuilds in `src/proxy/upstream_helpers.rs` (27 `clone()` calls), `Arc<Snapshot>` and `Arc<App>` clones per request, the `Arc<Mutex<HttpPolicyTransaction>>` created per request in `src/proxy/policy.rs` (create it lazily, only when a policy can fire), `InternalFallbackRoute` and `HttpPolicy` extensions that could move into the per-connection `ConnectionExt` (`src/server/http.rs`). First add a counting-allocator test (allocations per static and per proxied request) so the number cannot grow unnoticed.
- **HTTP/3 and the old extension types.** HTTP/3 and the tests still insert the separate peer/local/transport/lease extensions instead of `ConnectionExt` (`src/server/http.rs`); convert them and then delete the fallback readers.

### 3. Kernel and sockets (42% of the time)

- Check that a small response is written with one `writev` (headers + body) and that `TCP_NODELAY` is set on accepted and upstream sockets; count segments per request against Nginx (the 0.51.2 analysis found the same count for proxied requests, so expect only small gains here).
- Per-core accept loops with `SO_REUSEPORT` were not tried; worth a measurement with more than one core, where accept contention can show up (the current benchmark is one pinned core and cannot show it).

### 4. Logging, statistics, TLS

- **Statistics, access log and traffic analytics.** Removing all three entirely gave only +5% (static) and +7% (proxy), so they are low priority; if touched, use per-thread or sharded counters and a lock-free ring for the in-memory log history instead of shared locks.
- **TLS.** HTTPS static is 8% below HTTP at keep-alive. New-connection cost (handshake, session tickets, resumption) is not measured at all, see below.

### 5. Build and packaging

- Train the PGO profile on more paths (policies, ACL, authentication, WebSocket, HTTP/3, large files, many Vhosts): `tools/pgo/build.sh` currently covers static, proxy, uploads, browser headers, a rate-limited Vhost, HTTPS, cache off/on and HTTP/2.
- Measure PGO under the low-memory settings used by `install-debian13.sh` (no LTO, 8 codegen units); the +50-80% figures are for thin LTO with one codegen unit.
- Evaluate LLVM BOLT (post-link layout, for example through `cargo-pgo`) on top of PGO for the packages; not measured, adds a build dependency and time.
- Keep both packages (`rustproxy`, `rustproxy-mimalloc`) in the benchmark: record req/s and RSS for each release in `docs/PERFORMANCE.md`.

### 6. Measurement gaps (do these before choosing the next optimization)

- New connections per second (`wrk` with `Connection: close`, `h2load -n` with many connections) for HTTP and HTTPS against Nginx and HAProxy: only keep-alive is measured today.
- HTTP/2 and HTTP/3 against Nginx (RustProxy HTTP/2 static: 25.7k req/s with PGO, no Nginx figure yet).
- Production-like configuration: policies, ACL, rate limits, compression and access log on, many Vhosts (route lookup scaling), not only the stripped-down benchmark configuration.
- More than one core: scaling from 1 to 6 cores, to see lock and accept contention.
- A fresh `perf` profile of the PGO binary (the current one is of a normal build) to see what is left after PGO.
