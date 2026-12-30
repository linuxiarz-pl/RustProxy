# Compression, transformations and response headers

RustProxy can compress eligible responses and optionally transform supported static content before caching or delivery. These controls are **separate**: compression changes transfer encoding; transformation changes representation bytes. Always verify content and response headers with a real client after enabling either feature.

## Response compression

Open **Settings / Response / Compression** to configure the global codec ceiling. Vhosts and Web Services may further restrict enabled codecs; a local override cannot enable a codec forbidden globally.

| Setting | Current default / behavior |
|---|---|
| `gzip` | Enabled globally |
| `br` (Brotli) | Enabled globally |
| `zstd` | Enabled globally; used only when the client accepts it |
| `deflate` | Disabled globally |
| `min_bytes` | 1,024 bytes by default, configurable from 32 to 1,048,576 |

RustProxy negotiates encoding against the request's `Accept-Encoding` values and quality weights. An eligible reply with a preexisting `Content-Encoding` is **not compressed again**. Compression is skipped for range responses, HEAD/204/304, upgrades, event streams, `Cache-Control: no-transform` and other ineligible cases. Unknown-length streams are handled without buffering the whole body merely to compress it.

Cached objects are compressed again for every HIT unless **stored compression** is enabled: with `cache.store_compression` (Varnish `do_gzip`) a body is compressed once before storage and sent unchanged to clients that accept that encoding. See [Stored compression](CACHE.md#stored-compression-do_gzip-since-0510).

The Web Server can additionally use precompressed `.br`/`.gz` file sidecars when eligible. Sidecar delivery is distinct from live response compression. Do not manually force a `Content-Encoding` header that does not match the actual body.

## Static response transformations

Under **Settings / Transform**, the engine is disabled by default. Even when enabled globally, **each Vhost must opt in**. The default globally enabled transform types, once the engine is turned on, are JavaScript and CSS. HTML, SVG and JSON transformations are individually optional. A Vhost may override the allowed types and extensions within global restrictions.

The five format switches select which operations are permitted. RustProxy identifies an eligible format from the response **`Content-Type` first**. Only if that header does not identify a supported type does RustProxy consider the URL suffix; then it checks **Advanced extensions**. The extension list is **not** a filter for responses with recognized `Content-Type`. For example, removing `js` will not stop a `Content-Type: application/javascript` response from being minified if JavaScript minification remains enabled. The global extension field is collapsed under **Settings / Transform / Advanced extensions** to make its fallback role clear. In **Vhosts / Transform**, the optional custom extension list sits immediately below its override checkbox. The list remains read-only until its override is enabled.

The available resource controls include:

- `max_body_bytes`: 2 MiB default per eligible response (1 KiB-32 MiB accepted).
- `memory_budget_bytes`: 128 MiB default process-wide budget (1 MiB-2 GiB accepted).
- `max_inflight`: 32 default concurrent transformation slots (1-1024 accepted).
- Presets in the panel can set suggested limits; the stored numeric settings determine actual limits.

Transformation is a bounded operation for eligible, supported representations, **not a general rewrite engine**. Unsupported MIME types, larger or unknown-size bodies, non-transformable responses and resource-saturated periods are skipped or handled without changing the original body. JavaScript files that contain a backtick (template literals) are not minified and keep their exact content; compression still applies to them. The same applies when a string or comment that opens after a `/` may continue on the next line. HTML minification only removes comments; it keeps conditional comments, markers of common frameworks, ESI, SSI and crawler directives, and every comment without spaces. If your application reads other comments, leave HTML off. Transforming JS/CSS/HTML can break applications that rely on specific syntax or content, so test before enabling site-wide.

**Subresource Integrity (SRI):** a transformed file no longer matches the hash in an `integrity` attribute of `<script>` or `<link>`, and the browser refuses to load it. Disable the matching format (JavaScript or CSS) in **Vhosts / Transform**, or send `Cache-Control: no-transform` from the backend for these files. `no-transform` also turns off live compression for them.

Transformations can run on eligible reverse-proxy and Web Server responses. When a transformed response is safely cacheable, the cache stores a representation compatible with its validators and later per-client encoding. Changing transform rules may invalidate affected cached content. See [Cache](CACHE.md).

## Custom and security headers

For conditional operations, named ACLs, full-field counts, regex replacement or
safe `Vary` list normalization, use [HTTP policy rules](POLICY.md) (0.42.0).
`backend_response` changes origin headers before cache planning; `deliver` runs
after VCL delivery and before compression; `after_response` runs after
compression and the existing dynamic header rules. Existing Custom Headers keep
their behavior. A normalization rule preserves all variant dimensions instead
of replacing them with a fixed list.

Configuring a `backend_response` policy, or adding a policy `hash_header`
dimension to a request, makes expired stale-while-revalidate objects use
foreground validation and disables proactive background refresh for that
request. Fresh HITs remain available. Foreground `304` validation uses
the same policy no-store/TTL decisions and existing VCL TTL/grace precedence.
See the policy guide for request-dependent cache bypass and explicit stale rules.

Configure global response headers, Vhost-specific policies and Web Server/location headers at the appropriate scope. Header rules can set, append or remove allowed names. Certain routing, forwarding, framing, cache diagnostics and security-sensitive fields are protected or subject to extra validation. Review especially HSTS, CSP, CORS and application-specific cookies before using a broad rule.

### Variables in header values (diagnostic headers)

Since 0.41.0 a `set`/`append` value can contain variables written as `%[name]`, like HAProxy sample fetches (`http-response set-header X-S %[srv_id]`). They work in global, Vhost and location rules, for both directions:

| Variable | Value |
|---|---|
| `%[srv_id]` | ID of the backend that served the request (e.g. `mp3_2`); `-` on a cache hit, when no backend was contacted |
| `%[srv_url]` | URL of that backend |
| `%[location]` | custom location ID, or `main` for the Vhost source |
| `%[vhost]` | Vhost ID |
| `%[lb_algorithm]` | balancing algorithm used (`hash`, `least_connections`, …) |
| `%[hash_key]` | key of consistent hashing (path, header value, client IP…) |
| `%[client_ip]` | client address as determined by RustProxy |
| `%[country]` | client country when GeoIP or Cloudflare provides it |
| `%[req_id]` | request ID |
| `%[method]`, `%[host]`, `%[path]` | request method, host name and routing path |
| `%[cache_status]` | `HIT`, `MISS` or `BYPASS`. Response rules only |
| `%[backend_time]` | backend response time, e.g. `12.40ms`: response rules only |

Example: show the shard in the response and tell the backend which shard it is:

```json
"headers": {
  "request":  [{ "op": "set", "name": "X-Shard", "value": "%[srv_id]" }],
  "response": [{ "op": "set", "name": "X-S", "value": "%[srv_id]" },
               { "op": "set", "name": "X-Debug", "value": "%[location] -> %[srv_id] (%[cache_status], %[hash_key])" }]
}
```

Rules:

- Rules with variables are evaluated **per request and applied last** in their direction: request rules after the backend is selected (on a failover retry the request keeps the first backend's value; the response shows the final backend), response rules at final delivery after cache handling. They are **never stored in the cache**, so a cached object never carries another client's values. Static rules behave as before.
- A variable without a value for the request renders as `-`. If the rendered value is not a valid header value the header is skipped (CR/LF can never be injected).
- Unknown variables, an unterminated `%[` and `%[cache_status]` / `%[backend_time]` in request rules are rejected when saving. Protected header names stay protected.
- Values such as `%[path]`, `%[host]` and `%[hash_key]` echo client input, and `%[srv_id]` / `%[srv_url]` reveal internal names. Use diagnostic headers for testing or restrict them to trusted locations.

In the panel the header-rule editors show clickable variable chips, and **Vhost / Headers / Backend diagnostics** has one-click presets (`X-Served-By`, `X-Location`, `X-LB`, `X-Debug`, `X-Shard` to the backend) that add the corresponding rules to the Vhost's header rules. The existing switch *Expose selected backend* (`X-Rust-Proxy-Backend`) is unchanged.

For controlled rollout:

1. Enable only the codec/types required, then test with and without `Accept-Encoding` and with ordinary browsers.
2. Compare response size, actual decoding, `Vary`, cache status and content hash for sensitive assets.
3. Check the **Transform** and **Cache** dashboards, response logs and browser console for errors.
4. Disable the particular Vhost or transform type if output changes unexpectedly; investigate before re-enabling.

The Transform dashboard provides examined/transformed/skipped/failed counts, saved bytes and resource-limit observations. These are runtime diagnostics, not a guarantee that every asset was transformed or that end-user page loads improved.
