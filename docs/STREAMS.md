# TCP and UDP Streams

The **Streams** workspace forwards non-HTTP TCP or UDP traffic through dedicated sockets. It is separate from Vhost HTTP routing. Suitable examples include selected private TCP application ports and UDP protocols that need basic forwarding rather than HTTP features.

## Stream listeners

Named listeners in **Settings / Listeners** have a **Mode**:

- **HTTP/HTTPS (vhosts)** (default, `mode` omitted in JSON) is served by the HTTP engine. Any enabled HTTP listener answers with RustProxy HTTP, so it must never be used for SSH or other raw protocols.
- **Stream TCP/UDP (raw)** (`"mode": "stream"`) is never bound by the HTTP engine. It reserves exactly one `IP:port` for streams; TLS, HTTP/2, h2c, HTTP/3 and additional addresses are rejected. Vhosts, redirects, 404 hosts and Docker agents cannot select it.

**Streams / Add TCP/UDP listener** (also inside the stream editor) opens Settings / Listeners with a new listener already in stream mode. After saving it, choose it in the stream editor under **Listener & upstream / Listener**, or keep **Manual address (IP:port)** to type the socket directly. A stream stores the choice as `listener_id`; on validation its `listen` is replaced by that listener's address. A TCP and a UDP stream can share one stream listener (same port, different transport); two TCP streams cannot. A listener that is still referenced cannot be deleted. Saving fails with a clear message when a stream references an HTTP listener, an unknown listener or a disabled listener, or when a stream listener overlaps an HTTP/TLS or Prometheus socket.

## Configure a Stream

1. Open **Streams / Add** and choose `TCP` or `UDP`, a unique name/ID and enabled state.
2. Pick a stream listener (or enter the listening IP/port manually) and an upstream address, or configure a backend pool.
3. If using several backends, select weights, balancing, health checks and draining appropriately.
4. Configure connection/session limit, TCP connect timeout and idle timeout.
5. Optionally enable **TLS termination** (TCP only, see below).
6. Save — the change is applied live, no restart is needed — then test with a real client and inspect Stream metrics.

Live behaviour: a new or moved stream binds its socket at once; a change on the same address (backends, balancing, limits, health checks, TLS) switches to a new accept loop on the already bound socket. Established TCP sessions keep running with their old backend until they end; UDP sessions are re-created on the next datagram. A removed or disabled stream stops accepting immediately. If the new socket cannot be bound (for example the port is in use), the previous listener of that stream keeps working, the card shows **Not applied** with the error, and the change is retried every 30 seconds.

Example: SSH to an internal host through RustProxy on port 2222 — listener `ssh` in stream mode on `0.0.0.0:2222`, a TCP stream with `listener_id: "ssh"` and backend `10.0.0.5:22`, save, then `ssh -p 2222 user@proxy`.

## TLS termination (TCP)

Like HAProxy's `bind ... ssl crt`, a TCP stream can terminate TLS: set **TLS termination** to an installed certificate (`"tls": {"certificate_id": "..."}`) or to **Default certificate** (`"tls": {}`), which uses `tls.default_certificate` or, if none is set, the built-in self-signed `default.pem` — the same fallback HTTPS listeners use. Install a certificate in **Certificates** to serve a trusted one. Clients must speak TLS to the stream port; the backend receives the decrypted byte stream. The global TLS protocol policy applies; ALPN and 0-RTT are not offered, and the certificate is fixed by id (no SNI selection). Enabling, disabling or changing the certificate applies live; renewed or redeployed certificate files for that id are picked up on the next handshake. Handshake failures and timeouts (at least 5 s, otherwise the connect timeout) count as stream errors. UDP (DTLS) and TLS towards the backend are not supported.

The source model supports a legacy single-upstream configuration or a backend list (up to the validated per-host limit), with pool-based load balancing and health observations. Do not assume HTTP health-check response codes can be applied to a UDP-only application: use the probe options actually supported by the Stream type.

The stream editor has the tabs **Details**, **Listener & upstream**, **Backends**, **Health** and **Limits**. Backends are rows of a table (state, name, weight, address, live health and sessions, chips for drain, session limit, health check and detail metrics); an expanded row holds the connection and capacity fields and can be copied or removed. The **Health** tab holds the health check of every backend. The stream card shows the state (running, pending restart, disabled), protocol, health summary, limits and per-backend health. The backend editor groups connection/capacity settings separately from active health-check options. When **Health checks** is Off, probe tuning fields are hidden; selecting TCP connect/UDP probe reveals them without erasing their values. Hidden fields are excluded from browser validation.

## PROXY protocol (TCP)

Since 0.54.1 a TCP stream can receive and send the client address (**Limits** tab, versions 1 and 2):

- **Require PROXY protocol from clients** (`"accept_proxy_protocol": true`): every connection must start with a PROXY header from an address in `proxy_protocol.trusted`. Others are closed and counted as errors.
- **Send PROXY protocol** (`"send_proxy_protocol": "v1"` or `"v2"`): the backend receives the client address and must expect the header, for example Postfix `postscreen_upstream_proxy_protocol = haproxy`, Dovecot `haproxy = yes` or Nginx `listen ... proxy_protocol`.

With TLS termination the header is read before the handshake. UDP streams do not support it. Rules and trusted senders are described in [Transport](TRANSPORT.md#proxy-protocol-since-0541).

## Behavior and boundaries

- **TCP** forwards a bidirectional byte stream. The proxy does not interpret application messages; it terminates TLS only when **TLS termination** is configured.
- **UDP** maintains bounded per-client forwarding sessions; datagrams and inactivity timeouts behave differently from TCP connections.
- **Not available:** HTTP Vhost routing, Host/path matching, HTTP cookies, WebSocket logic, shared HTTP cache, HTTP Basic/Tinyauth, HTTP header rules or HTTP/3. Protect these endpoints with firewall rules and protocol-specific backend authentication/encryption.
- Listeners and backend IP/ports must be concrete, valid and nonconflicting with other RustProxy/admin/exporter sockets. Resource limits and network policy still apply.

## Status and testing

Stream views/Overview include sessions, connections, traffic, rejected/errors and backend health/capacity when enabled. Counters survive live configuration changes of a stream; they reset when the process restarts or the stream id is removed.

Run end-to-end client traffic through the configured Stream listener in an isolated test network. Verify data transfer, idle timeouts and backend failover for the selected protocol.

If a raw client (for example `ssh`) receives an HTTP response or `400 Bad Request`, the port belongs to an HTTP/HTTPS listener: switch that listener to stream mode or remove it, and select it in the stream. If clients cannot connect, inspect listen IP/port, host firewall, TCP vs UDP selection, routing to the chosen backend, backend health and stream logs. See [Security](SECURITY.md) and [Monitoring](MONITORING.md).
