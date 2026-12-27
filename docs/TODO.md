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

## Kubernetes Ingress

Goal: publish services of a Kubernetes cluster as RustProxy vhosts, managed like Docker vhosts.

Proposed shape: a separate controller, like the Docker agent, that watches the Kubernetes API and reports services to RustProxy. The proxy itself then needs no access to the cluster.

- **Objects to watch:** `Ingress` (`networking.k8s.io/v1`) and `IngressClass`, `Service`, `EndpointSlice`, TLS `Secret`. Only Ingresses of the RustProxy class are used. The Gateway API can follow later.
- **Backends:** pod addresses from `EndpointSlice` (ready endpoints only), so balancing, sticky sessions and health checks work per pod. RustProxy must reach the pod network; otherwise use `NodePort`. The per-service upstream address planned for [LXC](#lxc-containers-on-proxmox-ve-in-docker-vhosts) is needed here too.
- **Mapping:** host and path (`Prefix`, `Exact`) to vhosts and custom locations; annotations `rustproxy.*` with the meaning of the existing Docker labels.
- **Certificates:** from the `Secret` of the Ingress, or issued by RustProxy (ACME). Private keys never go to logs or to the inventory shown in the panel.
- **Frequent changes:** pods come and go, so endpoint updates must be grouped and must not reload unrelated vhosts or break open connections.
- **Status and rights:** write the public address to the Ingress status; a minimal read-only `ClusterRole` plus `ingresses/status`; leader election when there is more than one replica.
- **Packaging:** container image, manifests and a Helm chart.

Steps: per-service upstream address (shared with LXC); controller with a fake API server in tests; mapping and reconcile; certificates; panel; docs and a test on a small cluster (kind or k3s).

## Request-path performance (proxy and Web Server)

State of 0.54.1 (one core, `tools/bench/compare.sh`, `wrk -t2 -c64`, 6-core VM, PGO builds):

| Workload | RustProxy 0.54.0 | RustProxy 0.54.1 | Nginx 1.26.3 | HAProxy 3.0.11 |
|---|---:|---:|---:|---:|
| proxy HTTP | 57,760 | 59,976 | 55,142 | 61,286 |
| proxy HTTPS | 50,616 | 54,249 | 42,388 | 47,789 |
| static HTTP | 43,392 | 113,004 | 71,714 | - |
| static HTTPS | 39,318 | 98,949 | 52,530 | - |

Simple proxied requests, small files, memory cache hits, rate limits, small uploads and simple HTTP/2 requests use the short path (`src/proxy/lean.rs`). The conditions are in [Performance](PERFORMANCE.md#the-short-request-path). Remaining gaps on one core, largest first: new HTTP connections (93% of HAProxy, 105% of Nginx), HTTP/2 (92% of Nginx, 95% of HAProxy) and HTTP proxying with 256 connections (93% of HAProxy, 97% of Nginx). On three cores HTTP proxying reaches 89% of Nginx.

Rules for every item below:

- Measure against the previous release **built the same way** (PGO against PGO). Accept a change only when it is clearly outside the noise on the standard scenarios and does not regress any other scenario in `tools/bench/bench.sh`.
- Behavior must not change: the path-traversal, `.ht*`, symlink, ACL and policy checks stay exactly as they are; add a test for each shortcut that skips a check.
- Do the work in one branch and test after the whole set, not per item (single changes are below the noise).

### 0. More requests on the short path

Rate limits, memory cache hits, static files, small uploads and HTTP/2 were added in 0.54.1. Requests on the general path reach about half of the speed of the short path. Remaining candidates; each one needs a differential test in `src/proxy/lean_tests.rs`:

- **Vhosts with cache rules (do this first).** One rule, even one that never matches or only concerns responses, sends every request of the Vhost to the general path (`frontend.cache.compiled_rules.is_none()` in `Site::resolve`, `src/proxy/lean.rs`). Memory cache hits of 1 KiB without a Cookie drop from 76,000-81,000 to 22,000-27,000 requests per second (0.54.3, short runs on a shared 2-core VM without LTO and PGO: repeat with `tools/bench`). Steps, each useful alone:
  1. Vhosts with **response rules only**: they act when an object is stored, so a fresh hit does not need them. A miss, a stale object or a revalidation goes to the general path with its rules.
  2. **Request rules:** evaluate them on the short path before the lookup, with the same result for `pass`, `cookie_pass` and its static-file relaxation, `lookup`, header, cookie and query edits, and `hash_*` variants. A `pass` may simply use the general path.
  3. **Deliver rules:** apply them to hits as well, and keep the rule hit counters correct.

  The cache key, cookie separation and rule order (Vhost before global) must be identical on both paths. A difference could serve one user's object to another, so compare hits, misses and bypasses with and without cookies for every action.
- **HTTP/2:** 52,996 requests per second on one core and 158,983 on three, 92% and 92% of Nginx. What is left is mostly in Hyper and `h2` (one task for each stream, several locks and allocations for each frame).
- **Large and chunked uploads**, small uploads over HTTP/2, HTTP/3.
- **Country rules:** needs the GeoIP lookup result in the per-connection context.
- **Cache misses and conditional requests** of Vhosts with cache, and `304`/`Range` answers for objects in memory.

### 1. Static files

- **Files over 256 KiB** are level with Nginx with `sendfile: "auto"` and reach about half without it. Evaluate `auto` as the default: a connection to a server with `auto` stays on the general path after its first request there.
- **Large files over HTTPS** are encrypted in user space, as in Nginx without kTLS. kTLS was ruled out as too risky.
- **A budget setting** for the files in memory (now fixed: 256 KiB per file, 32 MiB in total), if larger sites need it.

### 1a. COLD cache (disk)

A COLD hit reads two files (metadata and body), parses JSON, verifies SHA-256 and moves the object to HOT, so the next request does not touch the disk. Keeping descriptors open helps only when the active set is larger than HOT and objects keep moving between the tiers. Measure that case first; keeping the metadata in the index or in one file with the body may give more.

### 2. Request pipeline shared by proxy and Web Server

- **Shrink the request future (11-13 KB).** `forward_request` in `src/proxy/forward_entry.rs` is one `async fn` of about 780 lines that keeps many locals alive across `await`. Move the synchronous prelude (CONNECT/WebSocket validation, routing identity, snapshot and policy lookup) into plain functions that return a small struct, drop big locals before the first `await`, and split the upstream part (`src/proxy/forward/upstream.rs`, `success_prepare.rs`, `success_finish.rs`) so the live state at each `await` is small. Check with `-Zprint-type-sizes` or `size_of_val` in a test. `Box::pin` on the nested futures was tried and was neutral to slightly slower.
- **Skip cache planning when the Vhost has the cache off** (`src/proxy/forward/cache_lookup.rs`, `src/proxy/cache_helpers.rs`, `src/proxy/forward/route_cache.rs`): decide once per compiled Vhost and avoid building cache keys, Vary lists and freshness state per request. Web Server revalidation headers already do this since 0.52.0.
- **Allocations (about 47 per request, target below 30).** Candidates: the `Exchange` (`src/proxy/body/mod.rs`) and its request id (moved, no longer cloned, since 0.53.0), header map rebuilds in `src/proxy/upstream_helpers.rs` (27 `clone()` calls), `Arc<Snapshot>` and `Arc<App>` clones per request, the `Arc<Mutex<HttpPolicyTransaction>>` created per request in `src/proxy/policy.rs` (create it lazily, only when a policy can fire), `InternalFallbackRoute` and `HttpPolicy` extensions that could move into the per-connection `ConnectionExt` (`src/server/http.rs`). First add a counting-allocator test (allocations per static and per proxied request) so the number cannot grow unnoticed.
- **HTTP/3 and the old extension types.** HTTP/3 and the tests still insert the separate peer/local/transport/lease extensions instead of `ConnectionExt` (`src/server/http.rs`); convert them and then delete the fallback readers.

### 3. Kernel and sockets (42% of the time)

- Check that a small response is written with one `writev` (headers + body) and that `TCP_NODELAY` is set on accepted and upstream sockets; count segments per request against Nginx (the 0.51.2 analysis found the same count for proxied requests, so expect only small gains here).
- Every core has its own event loop since 0.54.1, but one of them accepts all connections of a listener. Accept loops on every core with `SO_REUSEPORT` were not tried. With keep-alive no accept contention was visible on 1 to 4 cores; new connections were not measured there.

### 4. Logging, statistics, TLS

- **Statistics, access log and traffic analytics.** Removing all three entirely gave only +5% (static) and +7% (proxy), so they are low priority; if touched, use per-thread or sharded counters and a lock-free ring for the in-memory log history instead of shared locks.
- **TLS.** Small files over HTTPS are 14% slower than over HTTP at keep-alive. New-connection cost (handshake, session tickets, resumption) is not measured at all, see below.

### 5. Build and packaging

- Train the PGO profile on more paths (policies, ACL, authentication, WebSocket, HTTP/3, large files, many Vhosts): `tools/pgo/build.sh` currently covers static, proxy, uploads, browser headers, a rate-limited Vhost, HTTPS, cache off/on and HTTP/2.
- Measure PGO under the low-memory settings used by `install-debian13.sh` (no LTO, 8 codegen units); the +50-80% figures are for thin LTO with one codegen unit.
- Evaluate LLVM BOLT (post-link layout, for example through `cargo-pgo`) on top of PGO for the packages; not measured, adds a build dependency and time.
- Keep both packages (`rustproxy`, `rustproxy-mimalloc`) in the benchmark: record req/s and RSS for each release in `docs/PERFORMANCE.md`.

### 6. Measurement gaps (do these before choosing the next optimization)

- New connections per second (`wrk` with `Connection: close`, `h2load -n` with many connections) for HTTP and HTTPS against Nginx and HAProxy: only keep-alive is measured today.
- HTTP/3 against Nginx.
- Production-like configuration: policies, ACL, rate limits, compression and access log on, many Vhosts (route lookup scaling), not only the stripped-down benchmark configuration.
- More than four cores: `tools/bench/cores.sh` on a larger machine, with the load generator on another host.
- A fresh `perf` profile of the PGO binary (the current one is of a normal build) to see what is left after PGO.
