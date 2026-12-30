# HTTP cache - HOT, COLD and invalidation

RustProxy provides an optional shared HTTP response cache with a bounded in-memory **HOT** tier and optional persistent-disk **COLD** tier. Both the global cache and a Vhost's effective policy must permit caching. **COLD storage is disabled by default**, and newly created Vhosts do not automatically cache dynamic content.

## How the cache works

![Life of a cached object: fresh, grace, stale-if-error, removed](images/cache-lifecycle.svg)

1. **Lookup.** The key is built from the scheme, host, path, query and the headers named in `Vary`. HOT (memory) is searched first, then COLD (disk) when it is enabled. An object found in COLD can return to HOT.
2. **Fresh copy (HIT).** The answer comes from memory; the backend is not contacted.
3. **Copy after its TTL, within grace (STALE).** The visitor gets the old copy at once and one background request refreshes it.
4. **No copy (MISS).** The first request goes to the backend. Further requests for the same object wait for it instead of going to the backend (request collapsing).
5. **Backend failure.** A copy that is too old for grace can still be served when `stale-if-error` allows it. Since 0.54.0 this also works when every member of the pool is out of service.

The way of a whole request, including the cache, is shown in [Traffic flow](TRAFFIC_FLOW.md#3-cache).

### Main settings and defaults

| Setting (`cache.*`) | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Global switch. A Vhost can turn its cache on or off; without a value (`null`, or no `cache` section in JSON) it follows the global switch |
| `max_bytes`, `max_entries`, `max_object_bytes` | 256 MiB, `4096`, 16 MiB | Limits of the memory tier (HOT) |
| `default_ttl_seconds` | `0` | TTL when the backend gives none, also for [some listed non-200 statuses](#stored-object-rules); `0` means do not cache such responses |
| `max_ttl_seconds` | `86400` | Upper limit of every TTL |
| `varnish_grace_seconds` | `60` | How long an expired copy is served while it is refreshed |
| `collapse_enabled`, `collapse_wait_timeout_ms` | `true`, `1500` | One backend request for many simultaneous misses, and how long the others wait |
| `stale_if_error_connection`, `_timeout`, `_dns`, `_tls`, `_statuses` | on; `500, 502, 503, 504` | Failures for which an old copy may be served |
| `proactive_refresh_enabled` | `false` | Refresh popular objects shortly before they expire |
| `cold_enabled` | `false` | Disk tier |
| `store_compression` | `off` | Compress once before storing, one object for every client |
| `cacheable_statuses` | `[200]` | Response codes that may be stored |

The backend decides what is stored: with the default TTL of `0`, a response without `Cache-Control` or `Expires` is not cached. Set `"cache": { "enabled": false }` on a Vhost that must never be cached.

Smallest configuration for headless mode:

```json
{
  "cache": { "expose_cache_status": true },
  "vhosts": [{
    "id": "app",
    "frontend": { "hosts": ["app.example.com"] },
    "backends": [{ "id": "origin", "url": "http://10.0.0.10:8080", "allow_private": true }],
    "cache": { "enabled": true }
  }]
}
```

The backend should send, for example, `Cache-Control: public, max-age=600`. Check with two identical requests: `curl -sI https://app.example.com/ | grep -i cache-status`.

### What happens in typical situations

Checked with 0.54.0, default settings and a backend that sends `max-age`:

| Situation | Result |
|---|---|
| 50 simultaneous requests for one uncached object | 1 request to the backend |
| Copy expired a moment ago, backend needs 1 s | Old copy in under 1 ms, refresh in the background |
| Backend is down, fresh copy | Copy (`200`) |
| Backend is down, copy within grace | Copy (`200`) |
| Backend is down, object not cached | `503`, or the error fallback location |

How fast hits are served, also with cache rules: [Performance](PERFORMANCE.md#cache-hits).

### Cache controls in Settings

The **Rules** subtab holds the conditional cache rules described in [Cache rules (VCL-style)](#cache-rules-vcl-style).
The **Static & diagnostics** subtab provides **Ignore request cookies for static files** (`cache.static_ignore_cookies`, on by default) and **Ignore Vary: Cookie for public static assets** (`cache.static_ignore_vary_cookie`, on by default), plus the allowed extensions (`cache.static_extensions`). Both options are effective only on the configured file extensions and work together: the request Cookie is excluded from the cache key, and a qualifying backend `Vary: Cookie` is removed from the stored and delivered response. Other Vary dimensions (such as `Accept-Language` or `Accept-Encoding`) remain intact. A vhost may override either option independently, or inherit the global values.

**Safety requirement:** use both options only when the complete static response (body **and headers**) is identical for all visitors regardless of Cookie. `Vary: Cookie` is a declaration that content may vary, so overriding it on a genuinely session-dependent file can expose one user's cached variant to another. RustProxy applies this override only to responses with an explicit `Cache-Control: public` directive, positive remaining freshness (without mandatory revalidation) and no `Set-Cookie`, `private`, `no-store` or invalid Vary. A zero-TTL response, including `public` with no configured fallback TTL, retains `Vary: Cookie` even if it can be stored for later revalidation. If the response is not cacheable, `Vary: Cookie` is passed through unchanged. Do not enable this optimization for user-specific downloads, generated PDFs, account JSON, or any path where Flask or another origin changes content according to a session cookie; prefer removing the needless `Vary: Cookie` at the origin where possible.

### Cache statistics in the panel

The **Cache** statistics show nine equally sized tiles in one row on Full HD (including **Tier moves**). On very wide panels, all ten tiles appear in one row if each can remain at least 190 CSS pixels wide. On narrower panels, once the first nine wrap, the tenth tile (**Evicted / expired**) automatically joins their grid. When exactly nine fit and ten do not, the tenth stays hidden unless the **Additional cache statistic** control is expanded. The layout measures the available panel width (so sidebar and UI scale changes are supported), with equal-size tiles across rows and no enclosing card. The **Transform** statistics also use aligned responsive columns, preventing a lone tile from growing across a whole row. The **System information** statistics already use aligned columns. This changes neither metrics sampling nor the collected counters.

## Ready-made quick rules library

The **Add from template** dropdown is grouped by scenario. **Browse scenarios** opens a searchable panel with descriptions and one-click **Add** buttons for ready-made request, response and delivery rules. The library includes common application sessions, WordPress/WooCommerce, Django, Laravel, Auth.js, API and private routes, SSE/webhooks, TTL for verified public content and defensive headers. Some scenarios add multiple rules. Templates with a risk of unexpected shared-cache reuse are **disabled until reviewed**. The CDN and selective parent-domain cookie templates stay separate. See [Quick rules template library](CACHE_TEMPLATE_LIBRARY.md) for categories, order, defaults and tests. Adding rules changes the draft; save settings before relying on them.

### Google Analytics and AdSense

Google tags add cookies (`_ga`, `__gads`, ...) to every page request, which normally means `BYPASS`. The template **Google Analytics and AdSense** removes only these cookies and the click parameters (`gclid`, `gad_*`, `utm_*`) before the lookup; session cookies still bypass the cache. Details, limits and a check: [template library](CACHE_TEMPLATE_LIBRARY.md#google-analytics-and-adsense).

### CDN security cookies (opt-in VCL template)

The cache rules template menu now includes **CDN technical cookies** for Cloudflare (`__cf_bm`, `cf_clearance`, `_cfuvid`, `__cfruid`, `__cfseq`) and Akamai (`_abck`, `ak_bmsc`, `bm_sz`, `bm_sv`). It bypasses non-GET/HEAD methods, restricted application paths and `Authorization`. It strips the entire Cookie header **only if all Cookie fields contain allowlisted technical cookies**, and bypasses any request with a remaining Cookie (for example `session`, `wordpress_logged_in_*`, CSRF tokens or other personalized cookies). The source equivalent is [`examples/vcl/cdn-technical-cookies.vcl`](../examples/vcl/cdn-technical-cookies.vcl). Import it only after reviewing warnings; enable the graphical template only on tested public Vhosts. Some challenge cookies (especially `cf_clearance`, `_abck` and `ak_bmsc`) are important to specific origin/CDN configurations; removing them can break a challenge flow. **This is not turned on automatically for existing Vhosts.**

### Parent-domain cookies: opt-in per-Vhost name filtering

A parent domain may set `Set-Cookie: name=value; Domain=.example.test`, making browsers send it to subdomains. The incoming `Cookie` header **does not include the Domain attribute**: RustProxy cannot distinguish the parent cookie from a cookie with the same name set by this Vhost. Prefer configuring host-only cookies (omit `Domain`) at the issuing application.

Two **separate** opt-in templates remain available in the Vhost cache-rule editor:

1. **Vhost: remove selected parent-domain cookies** (inserted **disabled**): the operator supplies verified comma-separated cookie names or trailing-`*` prefixes in the `Remove selected cookies` action, replacing `REPLACE_WITH_VERIFIED_PARENT_COOKIE_NAME`. Only matching names are removed from incoming GET/HEAD requests; every other cookie, including the application's session, stays intact. The rule has **no** `return(hash)` and **does not stop** subsequent cache rules. It excludes Authorization and example private paths; review the path list for your application. The example is [`examples/vcl/public-vhost-remove-parent-cookies.vcl`](../examples/vcl/public-vhost-remove-parent-cookies.vcl).
2. **CDN technical cookies** (independent, unchanged): its safe-method/private-path/Authorization guards, its anchored whole-header CDN cookie allowlist and **CDN: bypass remaining cookies** continue to run after parent cookie removal. It never treats a remaining session cookie as a CDN cookie. See [`examples/vcl/cdn-technical-cookies.vcl`](../examples/vcl/cdn-technical-cookies.vcl).

**Order:** place the parent-cookie rule **above** `CDN: remove ONLY technical cookies` and especially **above** `CDN: bypass remaining cookies`; leave the CDN guard rules active at the top. **Delete/disable any old `Public vhost: ignore inherited cookies` rule that uses `strip_cookies: keep=[]` + `lookup`**. Updating the binary does not remove existing saved rules. Never add an application session cookie, login token, CSRF token, locale/personalization cookie or sticky-session identifier to the parent-name list. The only supported wildcard is a **single trailing `*`** (a case-sensitive prefix). For example, `SESS*` or `SSESS*` can discard Drupal 6 cookies from an unrelated parent application, but **only if this Vhost never relies on that cookie family**. Interior wildcards, `*` alone, prefixes shorter than 3 characters and arbitrary regexes are rejected. If the same cookie name or prefix can belong to the parent **and** this application, use host-only cookies at the issuer instead of the removal rule.

Resulting request behavior on public pages: `Cookie: parent_marketing=1` (listed) / stripped / cache eligible; `Cookie: parent_marketing=1; __cf_bm=2` / parent removed by this rule, then CDN removed by its separate template / eligible; `Cookie: parent_marketing=1; app_session=abc` / only parent removed, session retained / CDN remaining-cookie rule **BYPASS**; POST, Authorization and private paths are not rewritten by the new template. Verify each using **Cache rule tester** and live `X-Cache-Reason` headers. Responses with `Set-Cookie`, `private` or `no-store` still cannot enter shared storage. The origin's `Vary: Cookie` stays intact and is evaluated against the **remaining** Cookie value. Configure logged-in origin responses as `private, no-store` as defense in depth.

The import syntax `remove_req_cookies("name1", "name2");` is a **RustProxy-specific VCL extension**, not stock Varnish syntax. It performs exact, case-sensitive name matching or a case-sensitive prefix match for a **single trailing `*`**, preserves other cookies, and refuses to rewrite malformed Cookie fields. The graphical `Remove selected cookies` action uses the same implementation. For a Drupal 6 parent domain with local `session` cookies, see [`examples/vcl/drupal6-parent-session-cookies.vcl`](../examples/vcl/drupal6-parent-session-cookies.vcl). This new action is not the dangerous `Strip cookies` / "keep" operation, which can remove other cookies.

**Do not extend** `Ignore Vary: Cookie for public static assets` to a general "Ignore Vary" control. `Accept-Encoding`, `Accept-Language`, `Accept`, `Origin`, `User-Agent` and custom response-specific dimensions can change bytes, permissions or CORS headers. Keep the response's actual dimensions and use the existing safe normalization of recognized list fields below, or remove an unnecessary `Vary` at the origin only after proving the response is invariant. A VCL `unset beresp.http.Vary` is *possible*, but it is not the equivalent of a guarded static-file optimization.

## `Vary` matching (RFC 9111 §4.1)

Cached variants use the response's `Vary` field names together with the original request's nominated fields. Reuse requires a match in **every** retained `Vary` dimension; `Vary: *` is never reusable. An absent request field is not equivalent to a present but empty field.

To avoid unnecessary variants, RustProxy normalizes optional whitespace around commas, joins repeated header lines **only** for known comma-list fields, and preserves quoted strings. For valid `Accept-Language`, `Accept-Encoding` and `Accept-Charset` values it also normalizes case-insensitive tokens and equivalent `q` weights (`q=1` and an omitted weight are equivalent). `Accept` media type/subtype casing is normalized without changing case-sensitive parameter values. List order remains intact; values of `Cookie`, `User-Agent` and other opaque/custom fields are not parsed or reordered. Unsupported or malformed values fall back to conservative bytewise matching (aside from outer HTTP whitespace). This is **deliberately limited semantic normalization**, not a promise to reinterpret every possible extension header.

The corrected key algorithm uses a new internal variant-key domain. On upgrading an existing installation to the updated **0.38.7** sources, previously persisted COLD variants keyed by the older algorithm will miss and be repopulated; unvaried cached responses do not change. These cold misses are intentional to avoid unsafe cross-version reuse. No configuration changes or cache clearing are required.

When **Settings / Local metrics** history is enabled, the Cache panel offers a **Metrics** button that opens **Metrics history / Proxy / Cache**: stored HIT/MISS/BYPASS rates, hit ratio, HOT/transient/COLD size against limits, entries, evictions and disk I/O for a retention-bounded range. Historical rates use actual elapsed seconds and handle counter resets. The proxy view also charts backend bytes saved by the cache, stored objects, STALE/REVALIDATED answers and COLD hits. With the per-object **Vhost traffic** option, each vhost gets its own HIT/MISS/BYPASS, hit-ratio and saved-bytes history, and the opt-in **Cache per domain** option adds the same per domain inside a vhost (Metrics history / Objects). See [Local metrics](LOCAL_METRICS.md).

## Enable caching safely

1. Open **Settings / Cache**, enable the global cache and choose memory limits. Enable COLD only if you want durable disk storage and have enough private disk capacity.
2. On the appropriate Vhost, enable cache for public, repeatable responses. Restrict or disable it for login, personalized pages, uploads, APIs and responses carrying secrets.
3. Ensure the origin supplies a valid public freshness policy, or configure a safe default TTL where supported. `Cache-Control: private` and `no-store` must prevent shared storage.
4. Optionally enable HIT-only diagnostics. Send repeated identical requests using `curl`, then inspect **Cache / Domains / Stored objects** for `MISS / HIT`.
5. Review **Varnish-compatible cache policy**, enabled by default, then check TTL, revalidation and invalidation after updating the origin's content or configuration.

## Varnish-compatible cache policy
**Settings / Cache / Varnish-compatible cache policy** (`cache.varnish_compatible`, **enabled by default**) avoids needless cache replacement on browser hard reloads. On a fresh object it ignores only the client's `Cache-Control: no-cache`, `max-age=0` and `Pragma: no-cache` for cache **lookup/freshness**. It does not remove or modify these request headers when fetching from the origin, and it does not alter cache identity or request conditionals.

Set **Default grace (seconds)** in Settings / Cache (default **60**, range 0..604800). This affects only eligible objects in compatibility mode and never overwrites explicit origin `stale-while-revalidate`, including `=0`. Use the adjacent **i** information icon for the short operator explanation (PL/EN). Disabling the option restores the original strict client reload semantics. Changing modes invalidates currently stored representations across HOT/COLD so they are refilled under one consistent policy; no process restart is needed. Existing JSON configurations with no field inherit `true`. The setting also applies to eligible resources of the embedded Web Server.

| Condition | Enabled: Varnish-style optimized, RustProxy protections retained | Disabled: legacy strict |
|---|---|---|
| Client `no-cache`, `max-age=0`, `Pragma: no-cache` | **Fresh HIT** without replacing object or resetting `Age` / HIT counter | Can force origin revalidation (and `200` replacement without an origin validator) |
| Client `no-store` | **BYPASS**: do not use or populate a shared representation | Same |
| Client `only-if-cached` | **Fresh/stale eligible HIT**, or **504** if no reusable representation; never fetch origin on MISS | Same |
| Client `min-fresh`, `max-stale`, positive `max-age` | Keep constraints; an otherwise fresh object can be rejected by `min-fresh`, while eligible stale entries can be served by `max-stale` | Same |
| Origin `no-cache` with `ETag`/`Last-Modified`, fallback TTL = `0` | Store for **conditional revalidation** (`304`) but never fresh-HIT without checking origin | Same |
| Origin `no-cache` (with or without `public`) and explicit fallback TTL `> 0` | Treat the administrator's configured fallback TTL as shared freshness (capped by max TTL), even when the origin has no validator; this explicitly overrides origin `no-cache` | Validator-only revalidation, no override |
| Origin `max-age=0` / already expired, with `stale-if-error`, a validator or client `max-stale` | Retain the expired representation; it does not become a fresh HIT. Can serve stale on an eligible error, revalidate, or honor explicit client allowance | Same |
| No backend available (pool out of service or at its limit, since 0.54.0) | Fresh copy, then a copy within the grace period, then `stale-if-error` with connection errors enabled; otherwise the error fallback or `503`. No background refresh | Same, without the implicit grace |
| Origin `Surrogate-Control: no-store` | Do not store, even when a fallback TTL is configured; this is an additional compatibility-mode safeguard | Legacy response policy |
| Origin `private`, `no-store`, `Set-Cookie`, invalid `Vary` | Must not enter shared cache; configured static-cookie exceptions do not override response privacy | Same |
| Eligible cached object after TTL | Implicit background-refresh grace up to **60 seconds by default** (configurable with `cache.varnish_grace_seconds`, `0` disables it) **only** for entries initially fresh with **no** origin `stale-while-revalidate` directive; explicit `stale-while-revalidate=0` disables implicit grace. The background refresh uses `ETag` / `Last-Modified` when stored, otherwise a plain `GET` (since 0.55.2). Existing `must-revalidate` / `proxy-revalidate` restrictions still apply | No implicit grace |
| Cookie requests | Bypass by default; an explicit cache `lookup` action (imported from VCL `return(hash)`) can allow a GET/HEAD with Cookie to reach cache. A matching `pass` rule wins, and retained Cookie values always partition the cache variant. | Cookie requests bypass without this VCL exception |
| Authorization, `Vary`, per-vhost exclusions/force, query/range restrictions, BAN/PURGE, request collapse, transforms, compression, HOT/COLD | Existing RustProxy mechanisms remain in effect | Same |

**Important:** in compatibility mode, a positive fallback TTL overrides an origin response's `no-cache` **even without `public`**. This is an explicit administrative freshness override, not Varnish's built-in handling of `no-cache` (which normally does not cache it), nor strict RFC 9111 behavior. It can serve outdated content for that duration; leave fallback TTL at `0` if the backend's `no-cache` must always be honored. Privacy barriers (`private`, `no-store`, `Set-Cookie`, `Surrogate-Control: no-store`) still apply. The configured `max_ttl_seconds` caps freshness. With fallback TTL 0, origin `no-cache` needs an origin validator to be stored for revalidation. An origin `max-age=0` is never made fresh merely because `stale-if-error` is present.

### VCL ordering and supported backend header overrides

Imported VCL is compiled into the **same rule engine** as the global and per-Vhost graphical rules. The editor discards in-flight import results if its source is changed or the importer is closed, so cancelled conversions cannot silently add obsolete rules. The import endpoint returns `warnings` for unsupported Varnish operations; do not deploy an imported rule set until those warnings are reviewed. RustProxy is not an arbitrary VCL interpreter, and `pipe`, `restart`, `purge`, `synth`, dynamic VCL expressions and custom subroutines are not equivalent to Varnish.

- `vcl_recv` runs before `vcl_hash` (the latter runs after `return(hash)`). `return(pass)` stops normal request rules. Terminal `return(deliver)` stops the relevant response/deliver stage. Supported request rewrites also reach the origin on cache-disabled routes; such routes still cannot store or serve from cache.
- `if`/`elsif`/`else`, nested guards, supported `&&`/`||`/`!` expressions and request-cookie/query edits preserve order. Later matching conditions see supported earlier mutations.
- `vcl_backend_response` supports `set/unset beresp.http.Header` for **constant valid headers**, as well as TTL, grace and uncacheable controls. Backend header changes affect both admission policy and the response delivered to the client (also on BYPASS). Hop-by-hop, `Set-Cookie`, length, Host and other protected fields cannot be assigned by general header actions; use the dedicated Set-Cookie removal action.
- `vcl_deliver` supports constant `set/unset resp.http.Header` and `return(deliver)`; graphical `default_header` provides set-if-missing. Ordered operations are reflected in evaluation and delivery.
- Per-Vhost rules are evaluated before applicable global rules. A vhost edit to a request cookie/query rewrite, response/deliver header, or request routing aspect wins over a conflicting global edit. In the same scope, later writes supersede earlier ones unless a matching rule has `stop=true` or terminal `return`.
- Credential separation remains mandatory for shared caching. `return(hash)` on a request carrying `Cookie` partitions RustProxy's cache variant by the **complete remaining Cookie**, and includes `Vary: Cookie` for downstream caches. Session cookies must be intercepted by an earlier `return(pass)` rule. Authorization never becomes shareable through this exception.

### Complete VCL support and `Vary`/header overrides

See the [practical VCL traffic cookbook](VCL_TRAFFIC_COOKBOOK.md) for examples, expected request outcomes and curl tests; [VCL compatibility and header overrides](VCL.md) and the [exhaustive support matrix](VCL_SUPPORT_MATRIX.md) for a statement-by-statement compatibility matrix, global/per-Vhost priority, stage timing, exact `set`/`unset` support, `Vary` behavior and protected headers. **`beresp.http.Vary` affects cache variants; `resp.http.Vary` only affects the outgoing header.** Unsetting either can break downstream cache correctness. `set/unset beresp.http.Cache-Control` changes cache admission policy, while deliver-stage header edits do not. A deliberately rewritten `private`/`no-store` header or removed `Set-Cookie` no longer protects the representation, so use these actions only for public content.

### Explicit Cookie lookup with imported VCL

Varnish defaults to `pass` on `Cookie`, but custom `return(hash)` can opt in. RustProxy's VCL importer supports this explicit opt-in in `varnish_compatible` mode only. Use an early `pass` rule for session cookies, followed by `return(hash)` for eligible requests:

```vcl
sub vcl_recv {
    if (req.http.Cookie ~ "(^|; *)[sS][eE][sS][sS][iI][oO][nN][iI][dD]=") {
        return (pass);
    }
    return (hash);
}
```

The VCL importer supports a subset of VCL, not full Varnish runtime semantics. Imported `return(hash)` becomes a `lookup` request action. When Cookie remains on a request, RustProxy matches cache entries on that Cookie (not only the default URL key), avoiding accidental cross-user reuse; remove irrelevant tracking cookies first to improve HIT rate. `Authorization`, non-GET/HEAD methods, request `no-store`, access checks, private/no-store response headers and backend `Set-Cookie` are not overridden by this action. With compatibility disabled, the `lookup` action does not override Cookie BYPASS.

This is **a Varnish-inspired policy subset, not full Varnish binary/VCL compatibility**. RustProxy deliberately keeps an explicit zero-by-default fallback TTL instead of Varnish's implicit 120-second default, retains client controls beyond hard reload, enforces multi-tenant and cookie/Authorization safety rules, and does not implement hit-for-miss/hit-for-pass markers. The current compatibility-specific `Surrogate-Control` safeguard handles `no-store`; it does **not** interpret every Surrogate-Control extension or use Surrogate-Control `max-age` as a TTL override. Different VCL configurations can behave differently.

To verify with real GET requests (not `curl -I -X GET`):

```bash
URL=https://example.com/ui/style.css
curl -sS --compressed -D - -o /dev/null "$URL" | grep -iE '^(HTTP/|age:|x-cache:|x-cache-hits:|x-cache-reason:)'
curl -sS --compressed -H 'Cache-Control: no-cache' -H 'Pragma: no-cache' -D - -o /dev/null "$URL" | grep -iE '^(HTTP/|age:|x-cache:|x-cache-hits:|x-cache-reason:)'
curl -sS --compressed -D - -o /dev/null "$URL" | grep -iE '^(HTTP/|age:|x-cache:|x-cache-hits:|x-cache-reason:)'
```

With the policy enabled, the middle request stays `HIT` if the entry is fresh. Check safeguards separately: an uncached URL with `Cache-Control: only-if-cached` must return **504** without reaching the backend; a stale `only-if-cached` HIT must **not** start background validation/proactive refresh. `min-fresh` and `max-stale` still constrain stale reuse: an explicit `max-stale=0` must not be bypassed by the configured implicit grace. `Cache-Control: no-store` must bypass an existing fresh entry.

## Vhost editor options

In **Vhosts / Cache**, overrides for static extensions, bypass path prefixes and unsafe force targets each place the enable/override checkbox immediately above the associated multiline list. The fields are disabled while their individual override is off; their saved values and cache policy are unchanged. Never enable unsafe forced caching for personalized responses.

In corrected 0.42.0, forced-cache keys always partition by both `Cookie` and
`Authorization` **before lookup**. Missing, empty and nonempty fields remain
distinct, including when one credential appears only after another variant was
cached. Explicit VCL/HTTP-policy lookup partitions Cookie in the same way;
Authorization still bypasses unless the separate force option admits it.
The forwarded values after the existing credential filter and supported request
edits are used. An entirely empty input Cookie field is still removed by the
admin-cookie filter; a valid empty cookie such as `session=` remains distinct
from no Cookie. Responses add the corresponding `Vary` dimensions even when the
request lacks those fields. Explicit later delivery-header overrides retain
their documented behavior and must preserve dimensions needed downstream.

These keys use a new internal namespace, so older forced/VCL-lookup HOT/COLD
entries cannot satisfy the corrected lookups; they may remain on disk until
normal eviction or cleanup. Other cache keys and the COLD file format remain
compatible. Credential-partitioned fills do not schedule proactive background
refresh; ordinary foreground validation retains the matching request context.
Response privacy exclusions and explicit VCL `return(pass)` still apply.

## Cache decision precedence, explicit `pass` and public static assets

**Applies to RustProxy 0.39.2.** Every reason that keeps a request away from the HOT/COLD cache is classified by one central decision (`src/cache/policy/decision.rs`), used by live traffic and by **Test a request**. Reasons are evaluated strongest first:

| # | Source | Examples (`X-Cache-Reason`) | Can a static-file option override it? |
|---|---|---|---|
| 1 | **Security** | `admin_control_plane`, `basic_auth`, auth provider id (`tinyauth`, `oidc`, …), `sticky_cookie`, `request_authorization` | Never |
| 2 | **Configuration** | `cache_disabled`, `route_disabled`, `request_upgrade` | Never |
| 3 | **Explicit VCL `pass`** (`return(pass)`, action `pass`) | `cache_rule` | Never |
| 4 | **VCL Cookie guard** (`return(cookie_pass)`, action `cookie_pass`) | `cache_rule_cookie` | Yes, for public static assets only (below) |
| 5 | **Default request policy** | `request_cookie`, `request_method`, `request_body`, `path_excluded`, `query_excluded`, `request_no_store`, … | `request_cookie` only, for configured static extensions (existing behavior) |
| 6 | **Backend response** | `response_status`, `response_set_cookie`, `response_cache_control`, `response_vary`, `response_vary_cookie`, `response_static_not_public`, `response_static_dynamic`, … | Never |

### `pass` versus `cookie_pass`

- **`pass`** is an explicit, absolute bypass. RustProxy never relaxes it, whatever the resource type or the global options. Existing rules and imported `return(pass)` keep exactly this meaning; there is no automatic conversion.
- **`cookie_pass`** is a *Cookie/session guard*: "bypass because this request carries (session) cookies". For pages, HTML, APIs and every other non-static request it behaves exactly like `pass`. A `cookie_pass` rule must have at least one non-negated Cookie condition (the `cookie` field or the `Cookie` request header); other bypass reasons belong in a separate `pass` rule. In VCL it is written `return(cookie_pass);`: a **RustProxy extension** (stock Varnish only knows `return(pass)`).
- The session templates (**Any Cookie**, **Common session cookies**, WordPress/WooCommerce cookies, Django, Laravel/PHP, Auth.js, ASP.NET, Drupal) and **CDN: bypass remaining cookies** now insert `cookie_pass`. Path, method, Authorization, preview, checkout, webhook and other guards still insert `pass`. WordPress and WooCommerce now insert two rules (explicit path `pass` + Cookie guard) instead of one mixed *any* rule.

### Public static assets with a session cookie

Before this change a logged-in browser got `BYPASS / cache_rule` for every CSS, JS, image and font, because the session rule ran first and the static-file options never got a chance to apply. Now, with **Settings / Cache / Ignore request cookies for static files** on (default), a `cookie_pass` bypass is relaxed **only if all** of the following hold:

1. the winning request decision is a `cookie_pass` guard, not `pass`;
2. GET or HEAD, no `Authorization`, and a `Cookie` header is present;
3. the URL path ends in one of the configured static extensions (case-insensitive; the query string is ignored for this test and remains part of the cache key);
4. evaluating the rules **without any Cookie guard** gives no `pass`. So an explicit `pass` placed after a terminal Cookie guard (for example a `preview` cookie or `/admin` path rule) still wins;
5. evaluating the rules **without the Cookie header** gives no `pass`. The same URL is also cacheable for an anonymous client.

The relaxed request then follows the normal static-cookie policy: Cookie is excluded from the cache key, so logged-in and anonymous clients share one object; header, cookie and query edits of the *non-guard* rules (for example tracking-parameter stripping) apply as for any other client, and `hash_cookie` / `hash_header` variants keep partitioning the key. The first relaxed MISS is reported as `cache_miss_static_cookie`. Nothing has to be added to each session rule.

The extension is only a **candidate** signal. The browser's Cookie is still forwarded to the backend on a MISS, so the reply is stored only when it is **explicitly shareable**. This *shared-static guard* checks the original backend headers, so response rules such as `ignore_cache_control` do not relax it (the only exception is `strip_set_cookie`, see the table), for every static fill whose Cookie was ignored in the key:

| Backend reply | Result |
|---|---|
| Status other than 200 | not stored (`response_status`) |
| `Set-Cookie` | not stored (`response_set_cookie`), unless a matching response rule removes it (`strip_set_cookie`, VCL `unset beresp.http.Set-Cookie`). As in Varnish, the administrator then vouches that the file is the same for everyone; all other checks in this table still apply. Template: [Static files: ignore Set-Cookie, respect Cache-Control](CACHE_TEMPLATE_LIBRARY.md#4-public-content-and-cache-ttl-11-scenarios) |
| `Cache-Control: private`, `no-store` or `must-understand` (even with `ignore_cache_control`) | not stored (`response_cache_control`) |
| `Vary: *` or `Vary: Authorization` | not stored (`response_vary`) |
| `Content-Type: text/html` or `application/xhtml+xml` (SPA fallbacks, `/index.php/x.css`, error pages served as 200) | not stored (`response_static_dynamic`) |
| No explicit freshness: none of `public`, `s-maxage`, `max-age>0`, a future `Expires` (heuristic `Last-Modified`, `default_ttl_seconds` and rule TTLs do not count) | not stored (`response_static_not_public`) |
| `Vary: Cookie` | stored without the Cookie dimension only with **Ignore Vary: Cookie for public static assets** and `Cache-Control: public` (existing rule), otherwise `response_vary_cookie` |

When the guard refuses storage the client still receives its own response (`X-Cache: MISS`), and the next client goes to the origin. Proactive refresh of such shared objects is sent **without** the client's Cookie.

Disable **Ignore request cookies for static files** (globally or per Vhost) to restore the previous behavior exactly: `cookie_pass` then always bypasses, and the built-in policy reports `request_cookie`.

### Diagnostics

`X-Cache`, `X-Cache-Reason` and `Cache-Status` keep their names and formats; only new reason codes were added (`cache_rule_cookie`, `cache_miss_static_cookie`, `response_static_not_public`, `response_static_dynamic`). The source of a BYPASS can be read directly from the reason code using the precedence table above. **Test a request** additionally returns `reason_class` (`security`, `configuration`, `vcl_rule`, `vcl_cookie_guard`, `cookie`, `request_policy`, `response`, `cache`), `static_cookie_relaxed` and `shared_static_check`, and shows them in the panel.

### Migrating existing rules

- Saved rules are not changed. A `pass` rule that depends only on cookies keeps bypassing static files.
- In the rules editor such a rule shows a hint and a **Convert to Cookie guard** button (only for request rules whose conditions are Cookie conditions, optionally combined with a method condition). Review, convert and save; no cache purge is needed because the change only allows *new* public objects.
- For imported VCL replace `return(pass);` with `return(cookie_pass);` in Cookie/session branches only.
- Keep private resources protected by an explicit `pass` (path rules, **Private account routes**, `cache.bypass_prefixes`) or by `Cache-Control: private` / `no-store` at the origin. A Cookie guard alone does not protect `/account/avatar.png` if the origin labels it public.
- **Downgrade:** RustProxy 0.39.1 and older reject the unknown `cookie_pass` action when loading the configuration. Convert `cookie_pass` rules back to `pass` before installing an older binary.

### Limitations

- The decision trusts the origin's explicit public freshness for a Cookie-bearing fill. An origin that personalizes a `.css`/`.js`/image body and still sends `public` or `max-age` is misconfigured and would be shared; fix such resources with `private`/`no-store`, a path `pass` rule or `bypass_prefixes`.
- Only statics fetched **with** a Cookie need explicit freshness; objects filled by anonymous clients follow the ordinary cache policy and are then served to logged-in clients as well.
- Cache rules, including Cookie guards, do not apply to embedded Web Server sources (see [Web Server](WEB_SERVER.md)).

## Cache rules (VCL-style)

**Settings / Cache / Rules** holds global rules; **Vhosts / Cache / Cache rules for this vhost** holds rules for one vhost. They are built graphically ("If … Then …") and replace the most common Varnish VCL snippets without a scripting language.

| Stage | VCL equivalent | Conditions | Actions |
|---|---|---|---|
| Request | `vcl_recv`, `vcl_hash` | host, URL, path, extension, method, query parameter, request header, cookie, client IP | bypass cache (`pass`), Cookie/session guard (`cookie_pass`, see [precedence](#cache-decision-precedence-explicit-pass-and-public-static-assets)), explicit lookup (`hash`), remove cookies (all or all except listed), remove query parameters (list with `*`, or keep only listed), set/remove **safe request headers**, add a header or cookie value to the cache key |
| Backend response | `vcl_backend_response` | the request conditions plus status (`200`, `4xx`, `500-599`), Content-Type, response header | set TTL (remaining lifetime from storage, not reduced by an upstream `Age`), set grace, do not store or **undo a rule-imposed do-not-store**, ignore backend `Cache-Control`/`Expires`, remove `Set-Cookie`, set/remove permitted backend response headers |
| Deliver | `vcl_deliver` | the request and response conditions | set a response header, set it only if the response lacks it, or remove it |

- Rules run top to bottom (drag to reorder). Each rule matches when all (or any) of its conditions match; a rule without conditions matches every request. *Stop evaluating later rules* ends the stage, like `return` in VCL.
- Vhost rules run before applicable global rules. A matching vhost assignment to request routing/cookie stripping/query stripping, TTL or grace overrides the same aspect in a global rule. Within the same scope later matching assignments win unless a terminal rule stops evaluation. Response and delivered header edits have per-header ownership; `stop` and imported VCL `return(...)` stop the current stage. The tester shows suppressed scalar overrides. *Ignore global cache rules* switches global rules off for that vhost.
- Request rules change the request like VCL does: removed cookies, query parameters and safe selected request headers also affect the backend. Request-header edits are visible to subsequent rules and hashing; authorization, identity, transport and request cache policy fields are protected. Values added to the cache key create separate variants (for example one per `lang` cookie).
- Safeguards stay in place: only GET/HEAD without a body are cached, `Authorization`, Basic Auth, login providers and sticky sessions still bypass the cache, and a response with `Set-Cookie` is never stored unless a rule removes it. *Ignore backend Cache-Control* keeps the original header for the browser; it only changes what RustProxy stores.
- For the exact import syntax, warnings, `Vary` mutation semantics and header restrictions see [VCL compatibility](VCL.md).
- **Test a request** is a compact, responsive two-section tester (HTTP request / example backend response) shared by **Settings / Cache / Rules**, **Vhosts / Cache** and **Docker vhosts / Cache**. It checks rules on screen (including unsaved edits) against a sample URL, headers, client IP and backend response, and shows the decision, cache key, TTL/grace, matched and overridden rules. In global settings it tests unsaved **global** rules plus the selected vhost's *saved* rules/settings. In a vhost or Docker service editor it tests unsaved **local** rules plus the *saved* applicable global rules unless **Ignore global cache rules** is checked. This is a simulated decision, not a real HTTP request or a prediction of HIT after two requests. Other unsaved cache settings, such as the vhost TTL or the global compatibility toggle, are not submitted by the tester. For a path-only local test (e.g. `/product`), the panel supplies the current editor hostname as `Host` if the headers field does not already contain `Host`; a full URL or an explicit `Host` takes precedence. Unsaved/unpublished Docker vhosts may not yet have a saved vhost ID; the test then cannot model every saved per-vhost setting. Check the resulting host/key and rules before trusting the preview. **Import VCL** converts supported statements from `vcl_recv`, `vcl_hash`, `vcl_backend_response`/`vcl_fetch` and `vcl_deliver` (`if`/`elsif`/`else`, `~`, `!~`, `==`, `!=`, status comparisons, `return (pass)`, `unset req.http.Cookie`, safe constant `set/unset req.http.X`, restricted query-parameter `regsuball` on `req.url`, `hash_data(req.http.X)`, `beresp.ttl`, `beresp.grace`, `beresp.uncacheable = true/false`, `unset beresp.http.Set-Cookie`, `set beresp.do_gzip/do_gunzip/do_brotli = true|false` (stored compression), `set/unset beresp.http.X` (constant values; non-protected headers), `set/unset resp.http.X`, terminal `return(hash)`/`return(lookup)`/`return(pass)`/`return(deliver)`, nested boolean guards); unsupported operations (including arbitrary URL rewrites) produce import warnings rather than guessed actions. **Copy as VCL** is a read-only **approximate preview**, not an exact round-trip or configuration backup. Imports with warnings now require explicit **Add partial import (reviewed)** before converted rules are added to the unsaved editor.
- **Rules as text.** The tabs **VCL** and **JSON** hold all rules of the editor as text, and **Edit as VCL** in an open rule holds that rule or its imported block. The server checks the text while you type and the panel lists the changes by rule ID. **Apply to rules** replaces the draft only when the text has no errors or warnings; then save the settings. A changed text must be applied or restored before you leave the tab or save. See [VCL extensions](VCL.md#exact-vcl-export-and-rustproxy-extensions).
- **Pictograms and traffic flow.** Each rule shows five pictograms: request rules, cache, backend, response rules and delivery. The highlighted ones are the steps the rule acts on; a crossed circle means that it bypasses the cache or prevents storing. Click them to open **Traffic flow**: the way of one request through these steps, with the result `HIT`, `MISS` or `BYPASS`, the matching rules, whether this rule acts and which of its conditions are met. The example request is made from the conditions of the rule and can be edited; for a complex regular expression enter a matching URL or header yourself. The decisions come from the same simulation as **Test a request**, with the same limits. **Copy in cache** is an assumption, not a lookup: with a fresh copy the backend and the response rules are skipped.
- Limits: 128 rules per list, 16 conditions and 16 actions per rule, regular expressions with linear-time matching. Match counters live in memory (reset on restart) and are exported as `rust_proxy_cache_rule_matches_total{origin,vhost,rule}` when the *Domains and effectiveness* metric group is enabled.
- Rules apply to Reverse Proxy vhosts (including Docker vhosts) while the cache is active for the route; built-in web server sources are not affected.
- **Deliver rules apply to the whole application.** Since 0.37.2 they run for every response of the vhost, also when caching is switched off for it, for bypassed requests and for misses, so they can override headers such as `Cache-Control` for browsers, or add security headers, for an entire application. *Set header if missing* (`default_header`) keeps a header the backend already sent. Templates: *Browser cache for static files (30 days)*, *No browser cache for HTML and /admin*, *Default security headers*. Supported request rewrites and backend-response header edits can also affect normal reverse-proxy traffic on a cache-disabled route, but they do **not** enable cache storage. See [VCL stages](VCL.md#where-to-import-rule-order-and-activation) for the exact scope.
- Docker vhosts have their own rules too: in **Docker vhosts**, enable *Cache* for the service and open **Cache for this vhost** (default TTL and rules). The global rule vhost picker and the tester list Docker vhosts (marked *Docker*) next to ordinary vhosts; `GET /api/cache/rules/targets` returns the same list.

## Stored object rules

- Reuse is scoped by frontend scheme, Host, exact client URL, Vhost/content policy and eligible `Vary` dimensions. HTTP and HTTPS objects do not cross-share.
- GET and suitable HEAD requests may reuse a full object; changing request methods do not silently invalidate all cached GET results.
- Authorization, dynamic cookies, `Set-Cookie`, sticky-affinity cookies, Tinyauth and other private signals normally cause **BYPASS**. The static-extension exception may ignore `Vary: Cookie` only if the explicitly public response is otherwise safe to store and the global/vhost option is on. It never overrides `private`, `no-store` or `Set-Cookie`; the origin must guarantee that the complete asset response is not session-dependent. A static fill fetched with a Cookie must also pass the [shared-static guard](#public-static-assets-with-a-session-cookie).
- By default only status **200 OK** is stored in HOT/COLD. Since 0.50.0 **Cacheable HTTP statuses** (`cache.cacheable_statuses`, default `[200]`, per-Vhost override with `null` = inherit) can add `203`, `204`, `300`, `301`, `302`, `307`, `308`, `404`, `405`, `410`, `414`, `451` and `501`. A non-200 response is stored with **explicit freshness**: `s-maxage`, `max-age`, `Expires` or a cache-rule `ttl` (for example an imported `if (beresp.status == 404) { set beresp.ttl = 30s; }`). Since 0.55.2, in Varnish-compatible mode with a positive fallback TTL (`default_ttl_seconds`), listed `203`, `204`, `300`, `301`, `404`, `410` and `414` responses without explicit freshness get the fallback TTL and the default grace, like 200. As in Varnish, `302` and `307` always need explicit freshness; so do `308`, `405`, `451` and `501`. The `no-cache` override and store-and-revalidate entries never apply to non-200 responses. A cached non-200 object keeps its status, `Location` and body, is served whole (no `Range`/`206`) and never answers a conditional request with `304` (RFC 9110 §13.2.1). Its status survives COLD storage and revalidation. The panel picks the list with the shared dropdown picker (as for HTTP methods), and when any non-200 status is enabled the Cache page shows a collapsed per-status count of stored objects under **Domains and effectiveness** (API: `dashboard.domains[].status_counts`). Changing the list clears the cache like other cache-policy changes. Other response sizes, TTL, unsupported metadata and request/client cache directives can prevent fill or require validation.
- A Web Service selected as a Vhost source uses the same cache policy for eligible local files. File changes can be checked with `ETag` / `Last-Modified`; a 304 validation may refresh a stored body without downloading it again.

## COLD directory on another disk (since 0.51.0)

`cache.cold_path` (Settings / Cache / COLD, **COLD path**, shown as `cache/cold` with a *Change* button) accepts a relative path inside the data directory (default `cache/cold`) or an **absolute path**, for example a second disk mounted at `/mnt/disk2`:

1. Create an empty directory and give it to the service user: `mkdir -p /mnt/disk2/rustproxy-cold && chown rustproxy:rustproxy /mnt/disk2/rustproxy-cold && chmod 700 /mnt/disk2/rustproxy-cold`.
2. The shipped systemd unit uses `ProtectSystem=strict`, so allow writes: `systemctl edit rustproxy` and add `[Service]` / `ReadWritePaths=/mnt/disk2/rustproxy-cold`, then `systemctl restart rustproxy`. (Paths under `/home` are read-only with `ProtectHome=read-only`.)
3. Set the path in the panel and save. Changing the path starts an empty COLD tier; objects in the old directory are not moved.

Safety rules: the path needs at least two levels and may not be under `/bin`, `/boot`, `/dev`, `/etc`, `/lib*`, `/proc`, `/root`, `/run`, `/sbin`, `/sys`, `/tmp` or `/usr`. RustProxy deletes `.json`, `.body` and `.tmp` files in its COLD directory, so it adopts an absolute directory only when it is empty (it then writes a `.rustproxy-cold` marker) or already has that marker. Otherwise, or without write access, the COLD tier stays inactive and the log says `COLD cache directory is not usable` with the reason (retried every 30 s). *Clear entire cache* empties the directory but keeps the directory and the marker, so a mount point and its permissions survive.

## Stored compression (`do_gzip`, since 0.51.0)

**Settings / Cache / General / Stored compression** (`cache.store_compression`, default `off`) compresses cacheable bodies **once, before they are stored**, like Varnish `set beresp.do_gzip = true;`. Without it, a backend that does not compress makes RustProxy compress the same cached object again on every HIT, and a backend that does compress leaves one cached copy per `Accept-Encoding` variant.

| Value | Stored body | Varnish equivalent |
|---|---|---|
| `off` | As received from the backend (behavior before 0.51.0) | default |
| `gzip` | gzip | `set beresp.do_gzip = true;` |
| `br` | Brotli | RustProxy extension (`set beresp.do_brotli = true;` in imported VCL) |
| `zstd` | Zstandard | RustProxy extension |
| `identity` | Uncompressed; a compressed backend body is decoded before storage | `set beresp.do_gunzip = true;` |

How it works when the mode is not `off`:

- The request to the backend for a cacheable GET/HEAD is sent **without `Accept-Encoding`** (also for background and proactive refreshes), so the backend returns an uncompressed body. If the backend compresses anyway with gzip, Brotli, Zstandard or deflate, the body is decoded and re-encoded.
- After the whole body has been received, text-like content (`text/*`, JSON, JavaScript, XML, SVG, WebAssembly, fonts other than WOFF/WOFF2 and `+json`/`+xml` types) of at least 256 bytes is compressed with `store_compression_level` (`0` = codec default: gzip 6, Brotli 5, Zstandard 6; maximum gzip 9, Brotli 11, Zstandard 19). Compression runs on blocking worker threads (at most half the CPU cores, up to 8 at once; up to 64 fills wait for a slot, further fills are stored as received). If compression saves less than 5 %, the object is stored uncompressed. Images, video, audio, WOFF/WOFF2 and archives are stored as received.
- `Accept-Encoding` is **removed from the cache key**: one object serves every client. Stored headers get `Content-Encoding`, `Content-Length`, a weak `ETag` (`W/"…"`, as with live compression) and `Vary: Accept-Encoding` for downstream caches. Revalidation with the backend still uses the original validators.
- On a HIT, a client that accepts the stored encoding receives the cached bytes unchanged (no CPU). A client that does not (for example `curl` without `--compressed`) receives a decoded copy, which live [response compression](RESPONSE_DELIVERY.md#response-compression) may then encode with a codec that client accepts. A request without `Accept-Encoding` is treated as identity-only.
- A `Range` request on a compressed object is answered from the decoded body (`206` without `Content-Encoding`).
- Stored compression is skipped (body stored as received, `Vary` unchanged) for `Cache-Control: no-transform`, partial responses and unknown or stacked `Content-Encoding` values.
- COLD objects keep their stored encoding; the COLD format is unchanged.

Overrides: per Vhost (**Vhosts / Cache**, `null` = inherit) and per response with the cache-rule action **Store compressed** (`store_compression{encoding}`, imported from `set beresp.do_gzip = true|false;`, `set beresp.do_gunzip = true;` and `set beresp.do_brotli = true;`). A rule action changes how that response is stored, but does not strip `Accept-Encoding` from the backend request; only the global or Vhost setting does.

Changing the mode clears the cache once (like other cache-policy changes); changing only the level does not. Counters on the Cache page (**Stored compression**) and in Prometheus: `rust_proxy_cache_store_encoded_total`, `store_decoded_total`, `store_saved_bytes_total`, `store_encode_busy_total`, `store_encode_errors_total`, `hit_encoded_passthrough_total`, `hit_decoded_total`. Per Vhost and domain, like the other cache counters: Prometheus `rust_proxy_cache_domain_store_encoded`, `rust_proxy_cache_domain_store_saved_bytes`, `rust_proxy_cache_domain_hit_encoded_passthrough` and `rust_proxy_cache_domain_hit_decoded` (labels as `rust_proxy_cache_domain_hits`), the Vhost `cache` folder in Explorer and Metrics history charts for Vhosts and cache domains (see [LOCAL_METRICS.md](LOCAL_METRICS.md)). On **Overview**, the *Stored compression in cache* chart block (hidden by default; enable it in the Overview layout editor) shows the same counters per second (HIT sent compressed, HIT decoded, fills compressed) with saved memory in its header. Fills that were stored as received (busy, error) and `store_decoded` are counted globally only.

Verify:

```sh
curl -sS -H 'Accept-Encoding: br' -D - -o /dev/null "$URL" | grep -iE '^(content-encoding|content-length|vary|x-cache):'
curl -sS -D - -o /dev/null "$URL" | grep -iE '^(content-encoding|content-length|x-cache):'
```

The first HIT shows the stored encoding; the second (no `Accept-Encoding`) shows no `Content-Encoding` and the full length.

## Freshness and diagnostics

| State | Interpretation |
|---|---|
| `MISS` | No suitable fresh cached representation was found; the origin was consulted. The response may still be ineligible for storage. |
| `HIT` | A matching stored object was reused. |
| `BYPASS` | Cache was disabled or a policy intentionally skipped it (for example authorization, cookies or a path exclusion). |
| Revalidated | An existing representation was checked against the origin; a `304` can retain the body. |

`Age` is total HTTP age, not only the time spent in RustProxy. How the age of an incoming response is measured: with `varnish_compatible=true` an upstream `Age` header is authoritative, as in Varnish and CDN edges, so a cache behind RustProxy that keeps the origin's old `Date` does not make a fresh object look expired; `Date` is used only when there is no `Age` (since 0.49.6). Strict mode (`varnish_compatible=false`) follows RFC 9111 and uses the larger of `Age` and the `Date`-based apparent age. The optional `X-Cache-Resident-Age` reports the cache residency interval. Debug headers such as `X-Cache`, `X-Cache-Hits` and reason labels are optional and should be enabled deliberately. With `varnish_compatible=true`, browser hard reloads do not force revalidation while an object remains fresh. In strict mode hard reloads can force origin revalidation; compare with `curl` when investigating.

Example, replacing the listener and Host values with yours:

```bash
for n in 1 2 3; do
  curl -sS -D - -o /dev/null -H 'Host: app.example.com' \
    http://127.0.0.1:8080/public.css
  sleep 2
done
```

Look for cache reason labels including `request_cookie`, `request_authorization`, `cache_rule` (explicit VCL pass), `cache_rule_cookie` (VCL Cookie guard), `response_cache_control`, `response_static_not_public`, `route_disabled` and `cache_hit` when diagnostic headers are enabled; the [precedence table](#cache-decision-precedence-explicit-pass-and-public-static-assets) maps each code to its source. A `MISS` alone does not prove the object was admitted to HOT/COLD.

### Browser differs from curl (HTML, cookies, reloads)

Compare **two consecutive normal GET navigations** to exactly the same URL and inspect **Network / request headers** and **response headers** in the browser. Use `X-Cache-Reason` to distinguish `request_cookie` (BYPASS) from `request_no_cache` / `request_max_age` (revalidation) and from `cache_miss` (no matching stored variant). A browser may send session/analytics cookies absent from a plain curl request. `Vary: Cookie` is an explicit instruction to partition cached representations by the complete incoming Cookie header; a VCL rule stripping *approved technical cookies* from the request does not remove application cookies or automatically suppress `Vary: Cookie` for HTML. Do not remove the latter or strip session cookies unless the application guarantees that both headers and body are identical for every visitor.

For a faithful command-line comparison, use **Copy as cURL** for a browser request and repeat the resulting command without changing its Cookie, `Accept-Encoding`, URL or request cache directives. Then test a second invocation with only irrelevant technical cookies omitted, if appropriate. Different compression/`Vary` representations may each have their own initial MISS. For manual reloads, check **Disable cache** in DevTools and `Cache-Control`/`Pragma` on the *request*. With the default `varnish_compatible=true`, only the supported reload directives are ignored for fresh lookup; `no-store`, Cookie bypass and credential policy are not ignored.

An eligible uncached `HEAD` is forwarded upstream as `GET` (to a proxied backend and, except with a `Range` header, to a Web Service, including PHP) and can populate the same cache entry as a future GET. RustProxy returns the HEAD headers and drains the fetched body **without delivering it to the HEAD client**; the fill is asynchronous and bounded by the configured cache object size and a 30-second deadline. A GET requested before this fill has completed may still show MISS or wait for the in-flight fill; if the body exceeds the size/deadline or fails, no object is stored. HEAD responses to requests which bypass the cache are **not** drained by this mechanism.

### In-panel cache and VCL guide

Click **Cache & VCL guide** in **Settings / Cache**, **Vhosts / Cache** or a Docker service's **Cache** editor for the same interactive modal. The example-insertion target is the **editor that opened the modal** (global, ordinary vhost or Docker vhost), not always the global rules. The context badge identifies the destination, and the scope note explains which rules/settings are inherited and which are local. Opening the guide from a vhost does not save or modify global rules. It shows the **current form values** for compatibility mode, fallback TTL and grace, including a warning if the cache is disabled. The form may have unsaved changes; the modal does not apply settings. Example VCL snippets explain how `Cookie`, `Vary`, safe `req.http.*`, `beresp.http.*`, `resp.http.*`, `beresp.uncacheable = false` and `return(hash)` affect cache decisions. The **Insert into VCL importer** buttons copy a starting snippet into that editor's Rules import textarea (without importing or saving the rule) and invalidate older import previews; warnings now require explicit approval of a partial import. The guide warns that only 200 responses can be stored, and that VCL export is an approximate view. Validate the rule tester before saving. The modal explicitly lists unsupported VCL hooks and includes a short HIT/MISS/BYPASS checklist. For complete syntax, use [VCL import](VCL.md).

## Cache response headers and upstream diagnostics
**RFC 9211:** `Cache-Status` is a structured list of cache hops, ordered from the origin-side cache toward the client. RustProxy **does not replace or suppress** an upstream `Cache-Status`. When **Settings / Cache / Expose Cache-Status** is enabled and RustProxy makes a cache decision, it appends its own `RustProxy` member to the existing list; multiple HTTP header fields are an equivalent wire representation of the same list. There is no `backend=hit/miss` parameter: the upstream's own members already describe its cache decisions.

For example, with an upstream HIT and a RustProxy HIT:

```http
Cache-Status: BackendCache; hit; ttl=500
Cache-Status: RustProxy; hit; ttl=482; detail="cache_hit"
X-Cache: HIT
```

On first fill, RustProxy uses `RustProxy; fwd=miss; detail="cache_miss"` (unless another forwarding reason applies). A cache policy BYPASS uses `fwd=bypass`, and reuse of a stored body following origin `304` validation is reported as `fwd=stale; fwd-status=304`, **not** a fresh unforwarded RFC 9211 HIT. The existing `X-Cache: HIT` for that validation remains for legacy monitoring compatibility. The `ttl` parameter counts remaining seconds for a RustProxy HIT, not the upstream's TTL, and `detail` is a fixed RustProxy reason code. The optional `transformed` extension on RustProxy's member is applied only to its own entry.

**Legacy collisions:** `X-Cache`, `X-Cache-Hits`, `X-Cache-Reason` and `X-Cache-Resident-Age` are non-standard response fields. They do not define interoperable append/list semantics. When RustProxy is configured to emit a particular field, it owns that field and copies all origin values (if any) into `X-Upstream-Cache`, `X-Upstream-Cache-Hits`, `X-Upstream-Cache-Reason`, or `X-Upstream-Cache-Resident-Age` respectively. For example:

```http
X-Cache: HIT
X-Upstream-Cache: MISS
Cache-Status: BackendCache; fwd=miss
Cache-Status: RustProxy; hit; ttl=482; detail="cache_hit"
```

Here, the upstream MISS is the **original backend state when RustProxy filled the object**; it is not a fresh backend measurement on every RustProxy HIT. `X-Cache-Status` is forwarded unchanged because RustProxy does not generate that field. The `X-Upstream-*` aliases are a compatibility convenience, **not RFC 9211**; for new integrations use `Cache-Status` instead. Upstream headers are relayed as provided, without verifying the upstream's diagnostic accuracy.

**Display switches:** `Expose cache status`, `Expose cache hits`, `Expose cache resident age`, `Expose Cache-Status` and `Only on HIT` control **only RustProxy-generated headers**, not origin-supplied headers. Even when RustProxy caching is disabled, or a MISS/BYPASS is hidden by the Only on HIT option, backend-provided cache diagnostics remain visible. The `Via` header is governed separately by its configured cache policy. Backend diagnostics persist with eligible cached objects in HOT and COLD; responses which were never cacheable are still forwarded with their upstream fields intact.

To verify on a cacheable URL, use **GET** twice, without forced reload:

```bash
URL=https://example.com/public.css
for n in 1 2; do
  curl -sS -D - -o /dev/null "$URL" | grep -iE '^(HTTP/|age:|cache-status:|x-cache:|x-upstream-cache:|x-cache-hits:|x-upstream-cache-hits:)'
done
```

The initial request can show `RustProxy; fwd=miss`; an eligible repeat should show `RustProxy; hit; ttl=...`. If the origin sends no `Cache-Status`, there is no upstream member to display. If RustProxy diagnostic output is off, any visible `Cache-Status` is from upstream; absence of a RustProxy member is expected. The actual cache outcome should also be checked in server request logs.

## Detailed cache status: STALE and REVALIDATED

Two kinds of responses come from the cache but are not plain hits:

- **STALE**: served past its freshness: Varnish grace, `stale-while-revalidate`, `max-stale`, `stale-if-error` while the origin fails, or a request-collapse timeout.
- **REVALIDATED**: the stored object was confirmed by the origin with `304 Not Modified`.

Where they show:

| Place | Value |
|---|---|
| `Server-Timing` cache metric | always `STALE` / `REVALIDATED` |
| access log `cache` field, log filter and `rust-proxy logs` | always `STALE` / `REVALIDATED` (before 0.38.2: `HIT`); `cache_reason` gives the exact cause |
| `X-Cache` | `HIT` by default; `STALE` / `REVALIDATED` with **X-Cache shows STALE and REVALIDATED instead of HIT** (`cache.expose_detailed_status`, also per vhost) |
| Cache dashboard | counted as HIT for the hit ratio; the request line adds `/ N STALE / N REVALIDATED` (also `stale` and `revalidated` per domain in `/api/cache`) |

Panel HIT/MISS/BYPASS counts are final request outcomes, recorded once at response headers. STALE and REVALIDATED are HIT subcategories; collapsed requests served from the newly filled cache are HIT, even if their first lookup missed. Background refresh reasons remain visible as maintenance events without incrementing client HIT. Technical lookup counters remain separate and may record several operations per request. Domain counters reset when a cache representation change clears their catalog; global request counters reset only on service restart.

A growing STALE count while the origin is down means RustProxy is answering from cache instead of returning errors. `Only on HIT` treats STALE and REVALIDATED as hits. `X-Cache` stays `HIT` by default because monitoring scripts often match on it.

## Server-Timing

With **Expose Server-Timing diagnostics** (`timing_headers: true` on the vhost) RustProxy adds one `Server-Timing` field. Browsers show it in the developer tools (Network / Timing) and RUM tools read it through `PerformanceServerTiming`.

```http
Server-Timing: app;dur=7
Server-Timing: proxy;dur=2.31, upstream;dur=1.94, proxy-cache;desc="MISS"
```

| Metric | Meaning |
|---|---|
| `proxy;dur` | Total time in RustProxy until the response headers, in milliseconds. |
| `upstream;dur` | Time from sending the request to the backend until its response headers. Absent when the backend was not contacted. |
| `proxy-cache;desc` | `HIT`, `MISS`, `BYPASS`, `STALE` or `REVALIDATED` (see above). Absent when no cache decision was made. |

**Metric names** (`timing_header_names`, panel: **Server-Timing metric names**):

| Value | Names | When |
|---|---|---|
| `standard` (default) | `proxy`, `upstream`, `proxy-cache` | RustProxy as a reverse proxy or load balancer in front of the application. The names do not collide with a CDN in front of RustProxy (Cloudflare, Akamai, Fastly add their own `edge`, `origin`, `cdn-cache`, where *origin* means RustProxy) nor with an application's own `cache` metric. |
| `cdn` | `edge`, `origin`, `cdn-cache` | RustProxy is the outermost, CDN-like layer and a RUM tool expects the Akamai mPulse names. Do not use with a CDN in front of RustProxy. |
| `legacy` | `proxy`, `origin`, `cache` | Names used before 0.38.2, for existing dashboards. |

- On a MISS or BYPASS the origin's own `Server-Timing` metrics are kept and RustProxy's field is appended after them. With several RustProxy hops (edge / front / application) every hop appends its own field, so the inner hop's cache result stays visible.
- On a response served from the cache (`HIT`, `STALE`, `REVALIDATED`) the stored `Server-Timing` of the origin is removed, because it describes the request that filled the cache, not this one. This also applies when `timing_headers` is off.
- Scripts on the same origin can always read `Server-Timing`. For scripts on another origin (a RUM collector, an assets domain) list those origins in **Timing-Allow-Origin** (`timing_allow_origin: ["https://app.example.com"]`, or `["*"]`); the header is only sent together with Server-Timing.
- Turn Server-Timing off on public production sites if response timings should not be exposed.

## Advanced behavior

- **Budget limits:** HOT RAM capacity, object count/size, transient fill memory and optional COLD byte/object limits. Configure based on real workload and monitor disk/RSS.
- **Memory presets (Settings / Cache / Memory and limits):** the panel takes the effective RAM (host RAM capped by cgroup), keeps a reserve for the system and RustProxy (10%, min 384 MiB, max 4 GiB) and fits HOT RAM + transient RAM + about 2 KiB per object + ~8% allocator slack into the rest. **Conservative / Recommended / Performance / Dedicated cache server** use roughly 20 / 40 / 60 / 78% of that budget for HOT and assume an average object of 64 / 48 / 40 / 40 KiB to size `max_entries` (max 262144). On 3 GiB RAM, Dedicated gives about 2 GiB HOT and 53k objects. Presets only fill the fields; the numeric values are authoritative.
- **COLD presets:** **Light** (2 GiB / 20k objects), **Recommended** (8 GiB / 100k) and **Large** (32 GiB / 400k) enable idle, LRU and shutdown demotion and leave age-based demotion (`cold_on_age`) off. The COLD index uses about 1 KiB of RAM per object, so the object limit is capped to ~10% of RAM. Free disk space is not checked.
- **Sliders (since 0.51.0):** every numeric memory, HOT-trim, TTL and COLD field has a slider next to its number box. The green band is the range between the smallest and largest preset that fits the detected RAM (for fields without presets: a fixed recommended range), the red part starts above the largest preset (for the COLD queue: above the transient RAM budget), and the markers under the slider are the preset values (click to apply one). Below each slider: the recommended value and range. Sizes and counts use a logarithmic scale; the number box stays editable for exact values and is what is saved.
- **HOT/COLD movement:** entries may be demoted, recovered or expired; a periodic/explicit COLD cleanup is available. Cache storage is not a permanent archive.
- **Request collapsing:** eligible concurrent MISS requests can share a bounded fill, limiting origin bursts.
- **Stale-if-error and refresh:** conditional options can help on eligible backend failures, but are not an unconditional stale-serving guarantee. Web Server local-file validation has a distinct policy.
- **Compression/transformation:** cached variants and validators must remain compatible with client encoding and content-modification settings.

## Clear or invalidate content

Authenticated Cache page/API operations can purge selected entries, domains or larger scopes. The optional public HTTP `PURGE`/`BAN` interface is **disabled by default**. Enable it only by listing trusted client IPs/CIDRs under **Settings / Cache / HTTP BAN / PURGE IP allowlist**; operations are additionally subject to Vhost binding and normal access controls. `PURGE` addresses an exact URL; `BAN` applies the supported bounded matching rules. Never allow untrusted Internet clients to purge all tenants' objects.

### Tag invalidation: Cache-Tag, Surrogate-Key, xkey (since 0.50.0)

Every stored object keeps the tags from the origin response headers `Cache-Tag` (Cloudflare style), `Cache-Tags`, `Surrogate-Key` (Fastly) and `xkey` (Varnish xkey module): space- or comma-separated, at most 64 tags of 1..128 characters `A-Z a-z 0-9 _ - . : /` per object; other values are ignored. Before 0.50.0 only `Cache-Tag` was read.

HTTP `PURGE` and `BAN` from an allowlisted address select tags with the request header `xkey-purge` or `Surrogate-Key` (several tags separated by spaces or commas, at most 64 per request):

```
curl -X PURGE -H 'xkey-purge: thread:17 forum:3' https://forum.example/
curl -X BAN   -H 'Surrogate-Key: product:42' -H 'X-RustProxy-Ban-TTL: 600' https://shop.example/
```

- With a tag header the URL path is ignored and each tag is invalidated across **all hosts of the matched Vhost** (other Vhosts are never touched). `PURGE` removes tagged HOT and COLD objects at once; `BAN` adds one tag ban per tag that hides tagged objects stored before the ban, as in Varnish; `X-RustProxy-Ban-TTL` (default 3600 s) sets how long the ban is checked.
- `X-RustProxy-Confirm-Wide` is rejected with tags. A request body, an invalid tag or more than 64 tags return `400`.
- The answer is `{"results": [...], "affected_entries": N}` with one result per tag (`200` for PURGE, `202` for BAN); URL PURGE/BAN keep the single `{"result": ...}` answer.
- The authenticated API `POST /api/cache/invalidate` already accepted `"selector": "tag"`; it now also matches tags read from the new headers.
- Same allowlist, queue and audit (`tags=...`) as URL PURGE/BAN.

### Per-Vhost BAN/PURGE allowlist (since 0.48.0)

The global list applies to every Vhost, so an allowed address can invalidate objects on all sites. To limit an address to particular Vhosts, open **Vhosts / Edit / Cache**, enable **Use a vhost-specific BAN/PURGE allowlist** and enter the permitted IPs/CIDRs. The Vhost field is `cache.http_invalidation_allowed_cidrs`:

| Vhost value | Effect |
|---|---|
| omitted / `null` (default) | Inherit the global `cache.http_invalidation_allowed_cidrs` (unchanged behavior for existing configs). |
| `[]` | HTTP `BAN`/`PURGE` is disabled on this Vhost, even for globally allowed addresses. |
| `["10.0.0.5", "192.0.2.0/28"]` | Replaces the global list on this Vhost only. |

The same limits apply as globally: at most 32 entries, no `/0`, no duplicates. For strict per-tenant isolation leave the global list empty and set a list on each Vhost that needs it:

```json
{"cache": {"http_invalidation_allowed_cidrs": []},
 "vhosts": [
   {"id": "shop", "cache": {"http_invalidation_allowed_cidrs": ["10.0.0.5"]}},
   {"id": "blog", "cache": {"http_invalidation_allowed_cidrs": ["10.0.0.6"]}}
 ]}
```

Check with `curl -i -X PURGE https://shop.example/path` from `10.0.0.5` (expected `200`) and the same request to `blog.example` (expected `403`). The Vhost [security bypass list](VHOSTS.md#trusted-clients-security-bypass) does **not** grant BAN/PURGE. Changing either list does not purge stored objects.

### BAN/PURGE concurrency and queue (since 0.48.1)

HTTP `BAN`/`PURGE` and the authenticated Cache page/API purge and invalidate operations share a bounded set of maintenance slots. When every slot is busy, a request waits in a first-in-first-out queue instead of failing at once. It is answered `429 Too Many Requests` (`RustProxy: cache maintenance busy`) only when the queue is already full or no slot becomes free within the wait timeout; HTTP responses then carry `Retry-After` (the timeout in whole seconds, at least 1). Allowlisted addresses are not exempt from these limits.

| Setting (global `cache`) | Default | Range | Meaning |
|---|---|---|---|
| `invalidation_concurrency` | `8` | 1..64 | Maintenance operations running at the same time. |
| `invalidation_queue_max` | `64` | 0..4096 | Requests allowed to wait for a slot. |
| `invalidation_queue_timeout_ms` | `5000` | 0..60000 | Maximum wait for a slot; `0` restores the pre-0.48.1 fail-fast behaviour. |

Panel: **Settings / Cache / HTTP BAN / PURGE**. Changes apply without a restart and never purge stored objects; operations already running finish under the previous limit. A client that disconnects while queued leaves the queue without using a slot. Releases before 0.48.1 used a fixed limit of two slots without a queue, so a burst of parallel `PURGE` requests (for example ten at once from a deploy script) mostly received `429`. Deploy scripts should still treat `429` as retryable and honour `Retry-After`.

Check: send ten parallel requests, for example `for i in $(seq 10); do curl -s -o /dev/null -w '%{http_code}\n' -X PURGE https://shop.example/path & done; wait`, from an allowed address; all should print `200`. A rejected request is logged as `cache HTTP invalidation rejected: maintenance busy` with `busy=QueueFull` or `busy=Timeout`.

Which configuration saves invalidate stored objects:

| Change | Effect on HOT/COLD |
|---|---|
| Global cache **tuning**: memory and object limits (`max_bytes`, `max_entries`, `max_object_bytes`, `transient_max_bytes`, `cold_queue_max_bytes`, `hot_eviction_max_objects`), HOT auto-trim, COLD demotion/GC/limits (`cold_after_seconds`, `cold_on_*`, `cold_max_*`, `cold_gc_*`), request coalescing (`collapse_*`), `stale_if_error_*`, proactive refresh, memory/COLD presets, diagnostic headers, `via_header`, bypass paths/query, HTTP invalidation CIDRs and queue limits (`invalidation_*`) | **Nothing is purged** (since 0.39.2). New values apply to the next requests; a lowered memory/entry limit evicts least-recently-used objects immediately. |
| Global **representation or privacy** settings: cache on/off, `varnish_compatible`, TTL/grace, static Cookie options and extensions, global cache rules, `cold_enabled`/`cold_path`, transformations, global headers/forwarding, Web Services, PHP-FPM profiles | **All** HOT/COLD objects of every Vhost are invalidated. |
| Vhost content settings: hosts, routes, backends' URLs, Vhost cache settings and rules | Only that Vhost's objects are invalidated. |
| Vhost operational settings: TLS, ACL, rate limit, security bypass list, BAN/PURGE allowlist, timeouts, load balancing, weights/health checks, authentication, diagnostic headers | Nothing is purged. |

COLD entries carry the same fingerprint, so after a restart objects survive tuning-only changes and are discarded after representation/privacy changes. Validate the cache after configuration edits and during upgrades; earlier persistent cache entries may need refilling following format/compatibility transitions.

## Troubleshooting

- **Always BYPASS:** check both cache enable switches, login/cookies, exclusion rules, methods, Tinyauth and sticky sessions.
- **MISS never becomes HIT:** check response `Cache-Control`, status, object size, `Vary`, `Set-Cookie`, incomplete origin streams and whether the same scheme/Host/query is used.
- **Content unexpectedly old:** inspect Age, TTL, validators, stale rules and previous invalidation; purge only affected content after confirming its identity.
- **Memory/disk pressure:** review HOT/COLD budgets and cleanup, rather than increasing limits without measurements.

See [Monitoring](MONITORING.md) for cache telemetry and [Security](SECURITY.md) for privacy boundaries.
