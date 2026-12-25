# HTTP transport, TLS, HTTP/2 and HTTP/3

RustProxy distinguishes **frontend** client protocols from the **upstream** protocol used to contact an application. Selecting HTTP/3 on a listener does not require an HTTP/3 backend.

## Frontend listeners

- **HTTP/1.1:** default plaintext HTTP and standard Upgrade-based WebSocket support where enabled.
- **HTTPS / HTTP/2:** TLS listeners may negotiate HTTP/2 and HTTP/1.1. Settings include H2 idle/connection-drain controls.
- **HTTP/3 (QUIC):** optional UDP transport on an enabled TLS frontend, using the listener certificate and supported H3 settings. The host firewall/NAT must pass UDP on the actual HTTPS port, not only TCP/443. Browsers can fall back to H2/H1 when H3 is unavailable.
- **H2C:** explicit cleartext HTTP/2 capability only where the listener or upstream policy enables it; it is not ordinary browser HTTPS.

In **Settings / Listeners** the *Currently active* bindings are shown at the top, and every listener is a compact card with its name, ID, bind addresses and badges (Internal/Public, TLS, H1, H2 or h2c, H3, disabled). Click a card to expand its editor; new listeners open expanded, and a listener with an invalid field opens automatically when saving. The **Enable listener** switch is independent of the **Protocols** section and appears above the Identity/Protocols cards. Disabling it does not erase the selected transport settings. Listener changes need a restart (the card shows *RESTART*).

Transport settings attach to **named listeners**, and a Vhost must select the appropriate listener IDs. Addresses locked by CLI/systemd startup cannot be rewritten from the panel. Listener changes apply live without a restart; see [Live listener changes](#live-listener-changes).

A named listener accepts up to 16 bind addresses sharing one HTTP/TLS protocol policy. Use bracketed IPv6 notation, for example `0.0.0.0:80` together with `[2001:db8::10]:80`, when the IPv6 address is assigned to the host. An IPv4 wildcard and a **specific** IPv6 address may coexist on the same port because their sockets do not overlap. Overlapping bind addresses on the same port are rejected: `0.0.0.0:80` plus `192.0.2.10:80`, or `[::]:80` plus another address on port 80. The IPv6 wildcard `[::]` is conservatively considered dual-stack; avoid combining it with an IPv4 bind on the same port. Use separate ports or explicit addresses instead. Changes to bind sockets require a service restart. Verify the resulting sockets with `ss -ltn` (TCP) and `ss -lun` (HTTP/3 UDP).

### Saving HTTP/3 settings

- **Immediately after a successful panel save:** H2/H1 TLS responses use the saved `alt_svc_max_age` (`Alt-Svc`), provided a matching UDP listener was actually bound at startup. Origin `Alt-Svc` never passes through. The value `0` publishes `ma=0`.
- **Disabling H3 on a Vhost or an existing listener:** new H1/H2 responses publish `Alt-Svc: clear` to remove the browser's cached alternative service. A browser may keep an established QUIC connection until it closes; `clear` does not forcibly terminate it.
- **For new QUIC connections only:** updates to `max_concurrent_bidistream`, `max_concurrent_unistream`, `max_idle_timeout`, `keep_alive_interval`, `keep_alive_mode` and reductions to `max_concurrent_connections` are applied without restart. Existing QUIC connections keep their negotiated limits. If no existing UDP socket matches the saved listener address, no H3 is advertised or accepted on the old address.
- **Endpoint recreated live:** enabling/disabling H3, changing UDP socket buffer sizes or raising `max_concurrent_connections` above the value the endpoint was created with stops the old QUIC endpoint (its connections drain for up to the shutdown grace period), then binds the same UDP port again. Clients use HTTP/2 during that window. No process restart is needed.

## PROXY protocol (since 0.54.1)

When another load balancer stands in front and forwards plain TCP, every connection seems to come from that load balancer. The PROXY protocol solves this: the load balancer sends the client address before the first byte. RustProxy reads and sends versions 1 (text) and 2 (binary).

### Receiving

1. Enter the addresses of the load balancers in **Settings / Client identity / PROXY protocol: trusted senders**.
2. Turn on **Require PROXY protocol** for the listener in **Settings / Listeners**.

```json
{
  "proxy_protocol": { "trusted": ["10.0.0.5", "10.0.1.0/24"] },
  "listeners": { "endpoints": [{
    "id": "https", "enabled": true,
    "binding": { "address": "0.0.0.0:443", "tls": true, "http2": true, "proxy_protocol": true }
  }] }
}
```

- The header is **required** on such a listener. A connection without it, or from an address that is not trusted, is closed without an answer and logged as `proxy_protocol_error`. There is no automatic detection, because a client could then choose its own address. Use a second listener for clients that connect directly.
- The address from the header is the client address for ACL, country rules, rate limits, balancing, `X-Forwarded-For`, statistics and logs. An `X-Forwarded-For` sent by the client is trusted only if that client is in the trusted proxy list, as usual.
- The header is read before TLS, so HTTPS and HTTP/2 work. HTTP/3 does not carry it and must be off on that listener.
- `LOCAL` (version 2) and `UNKNOWN` (version 1), used by health checks, keep the address of the load balancer. Extensions of version 2 (TLV) are skipped; a checksum in them is not verified.

Matching settings of the sender: HAProxy `server ... send-proxy-v2` (with `check-send-proxy` for checks), Nginx `proxy_protocol on;` in a `stream` server.

### Sending to a backend

Set **Send PROXY protocol** in the advanced options of a backend (`"proxy_protocol": "v1"` or `"v2"`). The backend must expect the header, for example Nginx `listen 8080 proxy_protocol;` or HAProxy `bind :8080 accept-proxy`.

- The header names the client of the connection to RustProxy. If that is a proxy in front, use `X-Forwarded-For` for the original visitor.
- A backend connection then belongs to one client, so every request opens its own HTTP/1.1 connection. This is slower; prefer `X-Forwarded-For` where the backend supports it. HTTP/2 to such a backend is refused by validation.
- Requests without a client (background cache refresh, HTTP health checks) send `LOCAL` or `UNKNOWN`. A TCP health check only opens the connection.

TCP Streams support both directions too, see [Streams](STREAMS.md#proxy-protocol-tcp).

## Live listener changes

Saving **Settings / Listeners** (or any change that alters the effective listener set, such as Docker reconciliation) is applied by the listener supervisor without restarting the process:

- **Unchanged listeners** keep running untouched.
- **Changed protocol settings on the same address** (TLS, HTTP/2, h2c, HTTP/2 lifecycle limits) switch to a new accept loop on the *same, already bound socket* (a duplicated descriptor), so the port is never released and no connection is refused. Connections accepted before the change finish under the old settings and are closed gracefully (keep-alive end, HTTP/2 `GOAWAY`) within the shutdown grace period.
- **Removed or moved addresses** stop accepting immediately and release the socket; their connections drain as above. New addresses are bound right after saving.
- **Bind failures** (address in use, address not assigned to the host, missing privilege for ports below 1024) do not stop RustProxy. The listener is reported in `status.listeners.apply_errors` / `status.streams.apply_errors`, `restart_required` stays `true`, the panel shows the error, and the supervisor retries every 30 seconds.
- Only portable socket operations are used (bind, descriptor duplication, close; no `SO_REUSEPORT`), so the behaviour is the same on Linux, FreeBSD, macOS and in containers. Ports below 1024 need the same privilege at runtime as at startup: systemd `AmbientCapabilities=CAP_NET_BIND_SERVICE` (shipped unit), root or `NET_BIND_SERVICE` in Docker (published container ports are unaffected), and on FreeBSD root, `mac_portacl` or `net.inet.ip.portrange.reservedhigh`.
- At process start binding stays fail-fast: if a listener cannot be bound, RustProxy exits as before.
- **No per-listener "non-local bind" option (by design).** RustProxy does not set `IP_FREEBIND` / `IP_BINDANY`, so a listener on an IP address that is not assigned to the host fails to bind and is reported. This keeps typos and wrong addresses visible instead of showing a listener as running that never receives traffic. For a VIP or failover address use one of: put the VIP on the loopback interface, listen on `0.0.0.0` / `[::]` (Vhosts are selected by listener ID, not by local IP), or on Linux allow non-local binds system-wide with `sysctl -w net.ipv4.ip_nonlocal_bind=1` and `net.ipv6.ip_nonlocal_bind=1` (persist in `/etc/sysctl.d/`). nginx takes the same approach and has no such `listen` option either.
- Still restart-only: the administration listener and its TLS, the Prometheus exporter listener and `--health-listen`.

### QUIC keep-alive (long requests over HTTP/3)

A QUIC connection is closed when no packet crosses it for `max_idle_timeout` (default 10 s; the effective
value is the lower of the client's and the server's). A request that is legitimately silent for longer, long polling, ActiveSync `Ping`, Server-Sent Events, a slow upstream before its response headers, is then
cut off together with the connection, and mobile NATs drop idle UDP mappings even sooner. HTTP/2 over TCP
does not have this problem.

| Parameter | Default | Accepted values | Meaning |
|---|---:|---|---|
| `keep_alive_interval` | `0` (off) | 0-3600 s, shorter than `max_idle_timeout` unless that is `0` | Seconds between QUIC PING frames sent by RustProxy |
| `keep_alive_mode` | `active_requests` | `active_requests`, `always` | When the PINGs keep a connection open |

- `active_requests` (recommended): PINGs keep every connection alive at the transport level, and RustProxy
  itself closes a connection (HTTP/3 GOAWAY) once it has had no request in progress for `max_idle_timeout`.
  Idle browser connections therefore still close as before, while connections with a long request stay open.
- `always`: every connection is kept alive until the client closes it. Use only with a sufficient
  `max_concurrent_connections`, because idle connections are no longer reclaimed by the server.

Suggested values for sites with long requests: `max_idle_timeout` 30 s and `keep_alive_interval` 15 s (below
typical mobile NAT UDP timeouts). The settings apply to new QUIC connections without a restart. The response
header/read timeouts of the Vhost still apply. For ActiveSync, disabling HTTP/3 on the Vhost remains the most
robust choice.

### QUIC UDP socket buffers

The HTTP/3 settings of each TLS listener include:

| Parameter | Default | Accepted values | Takes effect |
|---|---:|---|---|
| `udp_receive_buffer_bytes` | 4194304 (4 MiB) | `0` (OS default) or 65536-16777216 | Live (QUIC endpoint recreated) |
| `udp_send_buffer_bytes` | 4194304 (4 MiB) | `0` (OS default) or 65536-16777216 | Live (QUIC endpoint recreated) |

Use **Settings / HTTP/3** to edit these as whole MiB values (0-16); the JSON API stores bytes. No global `net.core.*_default` adjustment is necessary: RustProxy explicitly sets its own socket options. An OS limit may still clamp the request. Linux doubles `setsockopt(SO_RCVBUF / SO_SNDBUF)` values for bookkeeping; RustProxy targets the final effective size shown as `rb`/`tb` in `ss`.

For a 4 MiB target on Debian/Linux, if the default `net.core.rmem_max` or `net.core.wmem_max` prevents reaching the target, set adequate socket *maxima* after reviewing host memory constraints, for example:

```bash
sudo sysctl -w net.core.rmem_max=8388608
sudo sysctl -w net.core.wmem_max=8388608
sudo systemctl restart rustproxy.service
sudo ss -uapm | grep -A1 rust-proxy
```

Read the `HTTP/3 UDP effective socket buffers` startup log message. `ss` should show approximately `rb4194304,tb4194304` (or larger if the OS adjusts values) when the requested size is granted. Changes to the OS maxima alone do not resize an existing socket; the configured buffer size is applied when a QUIC listener starts. High default/maxima for every program are not recommended as a substitute for explicit per-socket configuration. No specific throughput gain is guaranteed; compare H2/H3 at matched traffic before/after.

### HTTP/3 library and QPACK (since 0.51.1)

Since 0.51.1 the HTTP/3 server uses the official `h3` and `h3-quinn` crates (hyperium) instead of the `hpx-h3` fork. Header compression is unchanged from earlier versions: QPACK uses the static table and literals only, in both directions (RustProxy advertises `QPACK_MAX_TABLE_CAPACITY = 0` and sends no encoder or decoder instructions). Request bodies (uploads, WebSocket over HTTP/3 per RFC 9220) are read in parallel with sending the response.

An intermediate 0.51.1 build used `hpx-h3` 3.0.2, which sends a QPACK Section Acknowledgment for every request. RFC 9204 forbids this, and Chrome (also on iOS) and curl close the connection with `QPACK_DECODER_STREAM_ERROR` (`ERR_CONNECTION_CLOSED`; error log `http3_navigation_interrupted` with `phase=response_headers` and `body_bytes_sent=0`). To check a server after any change to the HTTP/3 stack, run `curl --http3-only -sv -o /dev/null https://<host>/` with an HTTP/3-capable curl (nghttp3): it must print a status line, not `QPACK_DECODER_STREAM_ERROR`. If a client fails only over HTTP/3, disable HTTP/3 on the listener to confirm (clients may remember the `Alt-Svc` advertisement for up to `alt_svc_max_age`; a private tab forgets it), then check `journalctl -u rustproxy` and the stored `http3_*` protocol errors.

## Backend protocol selection

| Backend mode | HTTPS origin | Plain HTTP origin |
|---|---|---|
| `http1` | HTTP/1.1 | HTTP/1.1 |
| `auto` | ALPN H2 or H1 | HTTP/1.1 |
| Legacy `http2` | Compatible ALPN H2/H1 | H2C |
| Strict `h2` | Requires H2 | Requires H2C |

WebSockets normally use HTTP/1.1 Upgrade. HTTP/2/HTTP/3 client requests can still reach HTTP/1.1 backends when the selected bridge/path is supported; do not assume the frontend and origin protocol always match. HTTP/2 GOAWAY, H3 stream cancellation and retries are constrained to safe lifecycle cases. Use backend protocol telemetry and logs when diagnosing negotiation.

## TLS and trust

Public HTTPS requires a correct certificate with hostname coverage. Administration TLS is separate. Backend `https://` encrypts traffic, but **upstream certificate verification is opt-in by default** in the current backend model; enable it and specify CA/name where needed. Private/loopback addresses and routing to a local RustProxy listener require explicit risk overrides.

### Cipher configurator

**Settings / TLS policy** shows the cipher suites as a table grouped by TLS 1.3 and TLS 1.2, with the certificate type each suite needs (RSA, ECDSA or either), the encryption, key size and a rating. Presets set versions, suites and, where specified, classical ECDHE groups in one click:

- **Maximum browser compatibility (within rustls)**: TLS 1.2/1.3, all rustls AEAD suites and P-384/X25519/P-256 classical groups, with PQC and 0-RTT off. Supports older TLS 1.2 clients that negotiate AEAD, including Chrome 49/Firefox 49 on XP with a compatible RSA certificate and P-256. It cannot provide CBC or static-RSA handshakes, so some older IE and Safari remain excluded.
- **Security**: TLS 1.2/1.3, all available rustls AEAD suites (**AES-128-GCM, AES-256-GCM and ChaCha20-Poly1305**, TLS 1.2 ECDHE-RSA/ECDHE-ECDSA where offered), all three classical ECDHE groups, hybrid **X25519MLKEM768 PQC on**, **0-RTT off**. AES-128-GCM is safe and improves interoperability; this profile does not add deprecated TLS versions, CBC, static RSA, RC4 or 3DES. The profile does **not** automatically change certificates or HSTS. Existing saved policies remain unchanged until a preset is explicitly applied.
- **Maximum Score**: TLS 1.2/1.3 with **AES-256-GCM and ChaCha20-Poly1305 only**, *classical P-384 only*, **PQC on** and **0-RTT off**. It reproduces the selected key exchange policy in the supplied 100/100/100 preview. It targets a **potential** 100% across SSL Labs-style protocol, exchange and cipher categories; P-384-only limits legacy browser support, and a real SSL Labs scan can differ. This preset does **not** enable HSTS, replace a certificate or guarantee A+.
- **256-bit suites only**: the same 256-bit AEAD suites as Maximum Score, but **all three classical ECDHE groups** remain on for broader compatibility, with PQC on and 0-RTT off. This is a genuine cipher selection restriction, not a score profile. AES-128 is also secure; the restriction is not inherently safer than Security. **HTTP/3 exception**: to keep QUIC functional, RustProxy can add TLS 1.3 AES-128-GCM when a restricted policy would otherwise omit it; the TLS preview warns about that effective difference.
- **Modern**, **ECDSA certificates** and **RSA certificates** restrict versions or cipher families; Modern does not reset unrelated group/0-RTT switches. Any other combination shows *Custom*.

Below the cipher table, **Classical key exchange** displays P-384, X25519 and P-256 in compact responsive cards with short descriptions, contextual `i` help and switches. **Post-quantum (PQC)** and **TLS 1.3 early data (0-RTT)** use matching cards. The same layout is used for global TLS and per-Vhost overrides. Certificate key algorithms are shown separately in the preview as an expandable inventory with per-algorithm counts and certificate IDs; those keys are not TLS ECDHE groups. These are presentation changes only; stored JSON fields and their constraints are unchanged.

Manual controls below the table can independently allow or remove P-384, X25519 and P-256; at least one classical group must remain enabled. The P-384 switch **actually filters rustls' offered groups**, but P-384 was already preferred in rustls 0.23.48, so keeping the switch on by itself does not force the client to negotiate P-384. Clicking a preset changes the form; **Save** is required for the configuration to apply to new connections. Ticking every cipher suite stores an empty list (rustls defaults). TLS 1.3 and TLS 1.2 are switched in the group rows and each enabled version must retain at least one matching cipher; saving is refused otherwise.

HTTP/3 (QUIC) always keeps `TLS13_AES_128_GCM_SHA256` available, because QUIC uses it for its Initial packets. When the selection excludes it, RustProxy orders the selected suites first and uses AES-128 only for clients that support nothing else.

A per-Vhost TLS override (Vhost editor / SSL settings) uses the same table, limited to the versions, suites and classical groups the global policy allows. An empty `key_exchange_groups` list inherits the global allowlist for a Vhost, or uses rustls defaults globally. HTTP/3 Vhosts must match the effective global TLS policy.

The global TLS policy now counts **all installed certificates by key algorithm**, not just the SNI fallback/default certificate. The per-Vhost preview uses the selected certificate (or the global fallback). The detail disclosure lists certificate IDs. The handshake signature follows the certificate key, not the cipher selection: an ECDSA P-384 certificate always signs with `ecdsa_secp384r1_sha384`, which some clients and TLS libraries reject or flag as weak. For the widest support use an ECDSA P-256 or RSA 2048 certificate.

Next to the table an **SSL Labs-style estimate** grades protocols, key exchange and cipher strength and reacts to the **effective HSTS** policy: global settings for the global TLS policy, and global inheritance or an explicit local override for each Vhost. With TLS 1.3 enabled, the local preview shows **A** when HSTS is absent, invalid or configured for less than six months; a real SSL Labs scan has returned A without HSTS, although the published SSL Labs 2009r grading guide indicates missing HSTS can reduce the grade to **A-**. The panel retains a warning instead of asserting an automatic downgrade. **A+** still requires a valid HSTS header for at least six months (`max-age >= 15768000`) plus TLS 1.3 in this preview; without TLS 1.3 it estimates **A-**. Enabling `preload` without `includeSubDomains` makes the **preload configuration** invalid for saving but does **not** invalidate the HSTS header itself. TLS 1.2 and TLS 1.3 both score 100% for protocol support (supporting both is still 100%). Mixed AES-128/256 suites yield 90% cipher strength; pure AES-128 yields 80%; AES-256-only yields 100% potential cipher strength. Key-exchange scoring is a **potential**, not a live measurement. The preview permits 100% for hybrid PQC with TLS 1.3, even with other classical groups and RSA 2048, or for exclusively P-384 with a suitable/unknown certificate. This matches the fact that actual SSL Labs tests may award 100% to PQC-enabled servers that advertise RSA 2048 and multiple classic groups. Without these conditions the preview shows a conservative 90%. It still cannot guarantee a real 100% result: certificate selection, negotiated groups and handshake results matter.

The display is a local estimate, **not an SSL Labs scan**: it cannot check a valid/trusted certificate, hostname SAN matching, exploitable vulnerabilities, redirects or whether the HTTPS response actually contains HSTS. SSL Labs can return **M** (name mismatch), **T** (untrusted certificate) or a lower grade independently. **Client compatibility** simulates versions, cipher suite families, selected P-256 group availability and known RSA/ECDSA certificate algorithms for representative clients. It does not simulate full signature preferences, retries, actual certificates served for each hostname or all TLS extensions; it is not a handshake test.

For "older systems" there is a hard limit: rustls implements only AEAD suites with forward secrecy, so SSL 3, TLS 1.0/1.1, CBC, RC4, 3DES and static RSA key exchange cannot be enabled, neither globally nor per Vhost. This is a deliberate rustls design choice, listed under [Non-features in the rustls manual](https://docs.rs/rustls/latest/rustls/manual/_04_features/index.html#non-features), not a RustProxy setting. XP itself is **not** an automatic TLS mismatch: SSL Labs reports TLS 1.2 + AES-GCM for Chrome 49 and Firefox 49 on XP SP3. Some IE 11 versions on Windows 7/8.1 and Safari 6–8 with TLS 1.2 still require ECDHE-RSA-CBC; those clients cannot connect to a rustls-only RustProxy. IE 6–10, Android 4.3 and older and Java 6/7 also lack the required TLS 1.2 AEAD combinations. The client simulator checks selected P-256 group availability and known certificate algorithms for representative old clients, but is not a live handshake. If such a client must be supported, put a separate TLS terminator (for example nginx or HAProxy built with OpenSSL) in front of RustProxy for that one host, preferably on its own address or port, and forward from it to RustProxy or directly to the backend. The server applies its own suite order. Stored as before: `tls.policy.tls12`, `tls13`, `cipher_suites`.

### HSTS scope and inheritance

**Settings / Rules and headers / Security headers** configures the global HSTS baseline for public HTTP listeners. It is emitted only over HTTPS. The `max-age` input and the expanded **Subdomains and preload** options are explicit. **Do not enable `includeSubDomains` globally** unless *every* subdomain of *every* affected parent hostname supports HTTPS (and trusted certificates). This directive includes all subdomains; the HSTS header cannot specify a list. Configure HSTS on individual Vhosts for more precise scope. Preload requires at least one year, `includeSubDomains`, and intentional registration with a browser preload list.

Each **Vhost / Security / HSTS** has **Override global HSTS for this vhost**: leave it off to inherit the global header; turn it on to configure local max-age/subdomains/preload, or turn it on and leave **Enable HSTS** off to suppress the global HSTS header for that Vhost. Existing Vhosts with local HSTS enabled remain overriding. The effective header is sent over HTTPS only, on normal/redirect responses following the usual vhost matching. Changing the header does not erase existing browsers' cached HSTS rules until the relevant browser sees `max-age=0` over HTTPS; to deliberately expire a policy, send `max-age=0` from the appropriate hostname before disabling the header entirely.

### TLS 1.3 P-384 (`secp384r1`)

The bundled `rustls 0.23.48` supports **secp384r1** (NIST P-384) as an ephemeral ECDHE key-exchange group for TLS 1.2 and TLS 1.3 with both `ring` and the optional PQC-enabled `aws-lc-rs` provider. **Settings / TLS policy / Allow ECDHE P-384** is on by default for existing and new configurations. P-384 is already preferred over X25519 and P-256 among classical groups, so this is an **allow/disable** control, not a new speed or grading optimization. With PQC, `X25519MLKEM768` stays first. Selectable **Allow X25519** and **Allow ECDHE P-256** controls provide the remaining group allowlist. The server lists the saved effective groups under **Settings / TLS policy / Key exchange groups**.

Config/API: `tls.policy.key_exchange_groups` and `vhosts[].tls_policy.key_exchange_groups` (array of the allowed groups `secp384r1`, `X25519`, `secp256r1`, or empty for provider defaults/inheritance). The order in the array has no effect: P-384 always comes first when it is allowed, then X25519 and P-256. The legacy `secp384r1` Boolean is retained; false explicitly disables P-384. Vhosts can only narrow global allowed groups and may inherit an absent/empty allowlist. For HTTP/3, overrides must match the effective global TLS policy. Changes affect **new** handshakes.

**Cost.** Browsers send key shares for `X25519` (and often `X25519MLKEM768`) in their first message, not for P-384. When P-384 is the first choice of the server, it asks the client to start again, which adds one network round trip to every full TLS 1.3 handshake, and the calculation is more expensive. On the test machine one core completed 3,142 new connections per second with P-384 and 4,339 with `"key_exchange_groups": ["X25519", "secp256r1"]`. Since 0.54.1 P-384 is calculated by `aws-lc-rs` in both cases; before, it was about 1,200. Keep the default when the SSL Labs key-exchange score matters more than the first visit; otherwise turn off **Allow ECDHE P-384**.

P-384 *key exchange* is unrelated to the **P-384 certificate signing key**. A P-256 certificate can negotiate P-384 ECDHE; conversely, an ECDSA P-384 certificate can still use X25519 exchange. P-384 may allow a stronger SSL Labs key-exchange result, but 100% is not assured: the certificate key, negotiated group, client support and actual server response also matter. Test with `openssl s_client -connect example.com:443 -servername example.com -tls1_3 -groups secp384r1 -brief`, then verify in SSL Labs against the hostname, ensuring traffic is not terminated by a CDN.

## Post-quantum TLS key exchange (optional)

**Settings / TLS policy / Post-quantum key exchange** enables the hybrid TLS 1.3 group **X25519MLKEM768** (X25519 combined with ML-KEM-768) for incoming TLS. It is a key-exchange group, not a cipher suite: certificates and AES-GCM/ChaCha20-Poly1305 ciphers stay unchanged, and classic groups remain available as a fallback. The setting is off by default and requires TLS 1.3.

When enabled, incoming TLS uses the `aws-lc-rs` provider; otherwise `ring` is used. Outbound connections (backends, ACME, update checks) are not affected. The setting is stored as `tls.policy.post_quantum`:

```json
{"tls": {"policy": {"tls12": true, "tls13": true, "cipher_suites": [], "post_quantum": true}}}
```

- Vhosts inherit the global policy. A per-Vhost `tls_policy` override can disable PQC but cannot enable it when the global switch is off. HTTP/3 Vhosts need an override that matches the global policy exactly.
- Only new handshakes use the updated policy; open connections keep their keys.
- Hybrid handshakes are larger and may hit MTU or middlebox limits, especially over QUIC; some legacy clients reject them.
- Roll back by unchecking the switch and saving.

Verify the negotiated group with OpenSSL 3.5 or newer, directly against the RustProxy listener (not a CDN in front of it):

```bash
openssl s_client -connect example.com:443 -servername example.com \
  -tls1_3 -groups X25519MLKEM768 -brief
```

## TLS 1.3 early data / 0-RTT (optional)

**Settings / TLS policy / TLS 1.3 early data (0-RTT)** lets a client resuming a TLS 1.3 session send its first request together with the ClientHello, saving one round trip. It applies to TLS over TCP and to HTTP/3. The setting is off by default, requires TLS 1.3 and is stored as `tls.policy.early_data`:

```json
{"tls": {"policy": {"tls12": true, "tls13": true, "cipher_suites": [], "early_data": true}}}
```

Early data can be replayed by an attacker, so RustProxy follows RFC 8470:

- Only `GET`, `HEAD` and `OPTIONS` without an `Upgrade` header run before the handshake completes. They reach the backend with `Early-Data: 1`; a backend that does not want to process such a request can answer `425 Too Early` and the client retries it after the handshake.
- Any other request received in early data gets `425 Too Early` from RustProxy and the client sends it again once the handshake is complete.
- Requests received after the handshake completes are processed normally, without the header.
- Session tickets are single-use and kept in memory, so a restart ends 0-RTT for existing sessions. The first connection is always a full handshake.
- Over HTTP/3, RustProxy gives clients address-validation tokens, so a returning client skips the QUIC Retry round trip. Without a token the Retry discards 0-RTT packets and the request is sent after the handshake instead.
- A per-Vhost `tls_policy` override can disable 0-RTT but cannot enable it when the global switch is off. HTTP/3 Vhosts follow the global policy.

Turn it on only if backends treat `GET` and `HEAD` as safe to repeat. Verify with OpenSSL (`-sess_out` on the first connection, `-sess_in` and `-early_data` on the second) or `curl --tls-earlydata` with a build that supports it.

## Timeouts, request bodies and streaming

Idle/read/connect/response-header timeouts and backend connection pools are configurable. A response may stream after its headers have arrived; response-header metrics are not full-body duration. WebSockets and Streams have separate idle lifetimes and should be tested with the actual application. RustProxy rejects suspicious ambiguous request targets rather than normalizing them into potentially unsafe backend paths.

## Troubleshooting

- **HTTPS works but H3 does not:** check UDP firewall/NAT, listener H3 enablement, TLS certificate, network middleboxes and actual browser negotiation.
- **502 / protocol error to backend:** verify origin supports selected `auto`, `http2`, `h2` or H2C mode and the correct TLS hostname/verification policy.
- **WebSocket disconnects:** enable websocket forwarding in the Vhost and ensure idle limits/proxy/backend are compatible.
- **Unexpected HTTP/HTTPS redirect:** inspect Vhost `force_ssl`, selected listeners and actual public scheme.

For listener configuration see [Configuration](CONFIGURATION.md); for safer deployment see [Security](SECURITY.md).

## Docker vhost frontend protocols

A published Docker vhost stores `http2_enabled` and `http3_enabled` (both `true` by default, including older assignments without these fields). Both can be disabled individually in **Docker vhosts / Configure vhost / Frontend protocols**. HTTP/1.1 remains available. These switches control only the frontend transport on listeners selected for the agent; the separate Docker backend HTTP/HTTPS scheme is unchanged. Disabled H2 is not offered by SNI/ALPN; disabled H3 rejects HTTP/3 requests and withdraws `Alt-Svc` where HTTP/3 was previously advertised. A listener must already support a protocol to use it, and adding a new QUIC listener may require a restart.
