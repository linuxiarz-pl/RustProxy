# Custom locations and path rules

Custom locations add exceptions to a Vhost's normal source. They are **not** required for the root path `/`: any request not matched by a custom rule continues to the Vhost's main backend pool or Web Service. Configure them under **Vhosts / Edit / Custom locations**.

## Panel layout

The list works as a routing table: each collapsed row shows its order, on/off state, ID, match type, path or conditions, the action (proxy target, Web Service, redirect or fixed response) and what it sets differently from the Vhost (access, headers, cache, own balancing, HTTP policies, error fallback). Click a row to edit it:

1. **When (match):** ID, match type, path or regular expression, *Internal named location* and optional request conditions.
2. **What (action):** proxy to a backend (one backend, the Vhost pool or a group), a Web Service, a redirect or a fixed response, plus the backend path rewrite. Only the fields of the chosen action are shown.
3. **Options:** tabs for Access (ACL profile, HTTP methods, countries, inline IP rules), Headers, Cache, Errors (error fallback), Backends & balancing and HTTP policies. A tab shows a short state when the location sets something there; empty tabs inherit the Vhost settings.

**Add location** offers starting points (path to another backend, files/PHP from a Web Service, redirect, fixed response, internal location for `error_page`, whole-host rule, empty location). They only pre-fill ordinary fields; everything stays editable. The effective behavior preview and the Up/Down/Delete actions remain at the bottom of each location. Saved JSON is identical to earlier releases.

## Path matching

| Match mode | Purpose | Priority |
|---|---|---|
| `exact` | One exact normalized path | Highest |
| `prefix_priority` | Longest prefix that suppresses regex evaluation | Ahead of regex when matched |
| `regex` / `regex_insensitive` | Case-sensitive or insensitive regular expression | Tested in configured order after priority-prefix rules |
| `prefix` | Ordinary longest matching path prefix | Fallback among matching rules |
| `any` | Every path: a rule for the whole host, selected only by its conditions | Same as regex: configured order, after priority-prefix rules |

Glob wildcards (`*.mp3`) are not supported; use a regular expression such as `\.mp3$`. Regular expressions use the Rust `regex` syntax (no look-around or back-references).

Encoded `/` separators (`%2F` / `%2f`) are normalized to real `/` only for location matching and security policy. Other ambiguous or unsafe encoded path forms remain rejected. In `preserve` rewrite mode the original encoded request target is forwarded unchanged to the upstream, so `/a%2Fb?x=1` is matched as `/a/b` but reaches the backend as `/a%2Fb?x=1`. Rewritten modes generate a new normalized target instead. Avoid overlapping regex rules when order matters; test paths with and without trailing `/`.

## Request conditions (routing by header, cookie, IP…)

Since 0.42.0, a location can also carry a `policy` object for
[HTTP policy actions](POLICY.md) after it has been selected. These policies do
not replace the path/condition selector below. Location `pre_route` rules are
rejected; use a global or Vhost `pre_route` policy when the request must change
before selection. Location policies run after global and Vhost policy at the
same stage, without changing existing VCL precedence.

A location can require extra **conditions** besides its path. The RustProxy equivalent of HAProxy ACLs in `use_backend <backend> if <acl> <acl>`. Each condition tests one request attribute:

| `source` | `name` | Operators | Notes |
|---|---|---|---|
| `header` | header name | `equals`, `exists`, `prefix`, `suffix`, `contains`, `regex` | Repeated header lines are tested one by one. |
| `cookie` | cookie name | same as header | |
| `query` | parameter name | same as header | Raw (not URL-decoded) value. |
| `method` | - | `equals` | `GET`, `POST`… (case-insensitive). |
| `ip` | - | `cidr` | Client address after trusted forwarding / Cloudflare handling; values are IPs or networks (`10.0.0.0/8`, `2001:db8::/32`). |
| `host` | - | `equals`, `prefix`, `suffix`, `contains`, `regex` | Host name without port, lower-case; useful with wildcard Vhosts. |
| `country` | - | `equals` | ISO codes from the GeoIP database or Cloudflare (`PL`, `DE`). |

Rules: **all conditions of a location must hold (AND)**; a condition matches when **any of its `values`** matches (OR); `negate` inverts one condition; `ignore_case` makes header, cookie and query comparisons case-insensitive. For an OR between whole rules add several locations. Up to 16 conditions per location and 64 values per condition.

Selection with conditions:

1. A location whose conditions fail is **skipped** and the next candidate is tried. So `/api/` with `X-Beta: 1` and a plain `/api/` can coexist, and the request falls through to the plain one without the header.
2. For exact paths and for prefixes of equal length a location with conditions is preferred over one without; regular expressions and `any` rules are tried **in list order** (move rules with **↑ / ↓** in the panel). A conditional regex placed after an identical unconditional one would never match and is rejected.
3. **Rule for the whole host:** match type `any` (panel: *Add rule for the whole host*) applies to every path, like a frontend-level `use_backend … if …`. It needs at least one condition and ranks like a regular expression: exact paths and priority prefixes still win, ordinary prefixes lose.
4. Responses of locations with conditions are **never cached** (their content depends on request attributes outside the cache key), and `cache` must be inherit or off. Unconditional locations and the main source cache as before.
5. Internal (error-fallback) locations cannot have conditions.

Example: beta testers by header, office network with a staff cookie for the whole host, `.mp3` files for EU visitors:

```json
"routes": [
  { "id": "api-beta", "path_prefix": "/api/", "backend_ids": ["beta"],
    "conditions": [{ "source": "header", "name": "X-Beta", "values": ["1"] }] },
  { "id": "api", "path_prefix": "/api/" },
  { "id": "office", "match_type": "any", "backend_ids": ["office"],
    "conditions": [
      { "source": "ip", "operator": "cidr", "values": ["10.0.0.0/8"] },
      { "source": "cookie", "name": "staff", "operator": "exists" } ] },
  { "id": "mp3-eu", "match_type": "regex_insensitive", "path_prefix": "\\.mp3$",
    "backend_ids": ["mp3_eu_1", "mp3_eu_2"], "load_balancing": { "algorithm": "hash" },
    "conditions": [{ "source": "country", "values": ["PL", "DE", "FR"] }] }
]
```

### Routing tester

**Vhosts / Edit / Custom locations / Test routing** evaluates the unsaved draft in the browser: enter a method, URL, client IP, country and headers (cookies as a `Cookie:` header) to see which location wins, why every other location was skipped (path ✓/✗ and each condition ✓/✗), the backend or hash target and whether the cache is bypassed. Its matching logic is checked against the proxy with the shared cases in `tests/fixtures/routing_conditions_cases.json`. Regular expressions are run by the browser engine, which covers the common syntax; the server always validates the saved configuration.

## Actions

- **Proxy:** use the Vhost backend pool, a **backend group** (`backend_ids`) or one specific backend. The pool or group can use its own algorithm, hash key and affinity (`load_balancing`), for example a consistent hash of the path for `.mp3` files only. See [Load balancing](LOAD_BALANCING.md#location-backend-groups). A location can have an explicit cache override.
- **Web Server:** reference an existing Web Service with its saved document root and PHP/static settings.
- **Local response:** return a chosen `200-599` status, content type and body without connecting to an origin. `HEAD`, `204` and `304` do not return a body.
- **Redirect:** issue `301`, `302`, `303`, `307` or `308` to a valid absolute HTTP(S) target. Query preservation is configurable. Redirect rewrite expressions may reference regex captures.

**Web Service Vhosts do not need a Reverse Proxy backend** just to use a Redirect or Local response location. Only the main Reverse Proxy source or an enabled Proxy location requires a backend pool. To redirect only `/` to an application prefix, choose **Exact** match for `/` (not Prefix `/`, which also matches application subpaths), **Redirect**, and a code such as **302** with an absolute destination URL.

### Path rewriting

`preserve` forwards the original path, `strip_prefix` removes the matched prefix, `replace_prefix` substitutes a new normalized prefix and `regex` rewrites using captures such as `$1` or `${name}`. Queries remain intact unless a redirect explicitly changes handling. Public cache keys are based on the client-facing URL, not an internal rewritten backend path.

**Example:** send `example.com/api/*` to a dedicated application while `/` remains on the main website. Create a `/api/` prefix location, select its backend and choose whether to preserve or strip `/api/`. Inspect the editor's effective-behavior preview before saving.

### Varnish `regsub()` migration: route + backend + cookies

The VCL importer is **not a VCL runtime**: it does not import arbitrary
`set req.url = regsub(req.url, ...)`, `set req.http.Host`, or
`set req.backend_hint = ...` commands. Configure the equivalent reverse-proxy
route through **Vhosts / Edit / Custom locations**, without writing a VCL
script. Unlike VCL, the location rewrite matches the **path only** and keeps
the original query string automatically.

For the following Varnish fragment:

```vcl
if (req.http.host ~ "^domena.xx.pl") {
    unset req.http.Cookie;
    set req.http.host = "storage.local";
    set req.url = regsub(req.url, "(.*)", "/v1/qwqwqwqwq\1");
    set req.backend_hint = nazwa_backendu;
}
```

Configure:

1. A Vhost with hostname `domena.xx.pl` (or its explicit host patterns) and
   a backend pool member named `nazwa_backendu` pointing to
   `http://storage.local:80` (use a different origin address if necessary).
   Disable **Preserve Host** on this backend; RustProxy will send the origin
   authority rather than `domena.xx.pl`. With port 80, the `Host` field is
   `storage.local:80` (not the bare `storage.local` literal).
2. Add a **Proxy** custom location with **Regex** path match `^(/.*)$`,
   **Rewrite / Regex** and replacement `/v1/qwqwqwqwq$1`. Choose
   **one specific backend**: `nazwa_backendu`. This includes the root path.
3. Under **Options / Headers** for that location, add a **Request / Remove**
   operation on `Cookie` (this removes **all** request cookies). If sessions
   are used by the origin, do not remove them; use a narrower cookie-removal
   cache rule where appropriate.

A client request `GET /logo.png?size=2` becomes the upstream request
`GET /v1/qwqwqwqwq/logo.png?size=2` with the backend's Host authority.
The browser still sees `domena.xx.pl` and does **not** receive a redirect.
Regex replacement uses Rust `$1` / `${name}`, **not** Varnish `\1` syntax;
only the path is rewritten, not the query. A Vhost's host matching already
limits its routes to that Vhost; for one hostname inside a wildcard Vhost,
add a `host` request condition instead. As with other proxy backends,
internal destinations must pass the configured private-address and listener
safety checks. Test the result in **Test routing**, then verify the actual
Host and path received by the origin.

## Headers, access and method rules

Each location can add request/response header operations (`set`, `append`, `remove`; values may use variables such as `%[srv_id]`. See [Variables in header values](RESPONSE_DELIVERY.md#variables-in-header-values-diagnostic-headers)), reusable ACL profiles, inline IP/CIDR rules, country access and HTTP-method allow/block lists. Every applicable host and Vhost policy must still pass; a location cannot remove a higher-level denial. Transport/forwarded-identity headers are protected from unsafe overrides. Authentication, Vhost and global rate limits, WebSocket policy and other Vhost settings continue to apply.

### Rate limit per location (since 0.51.2)

The **Rate limit** tab of a location limits requests to that location per client IP, for example `/login`, `/search`, `/api/` or a download path, without affecting the rest of the Vhost. It uses the same fields as the Vhost limit (requests per window, window in seconds, burst) and the same optional **country** and **User-Agent** overrides. The counter is separate for each location and client IP, and it is checked after the location is selected and its access rules passed. The global and Vhost limits are still counted first, so a location can only tighten the limit, never relax it. Exceeding it returns `429` with `Retry-After`. Country and User-Agent overrides also work while the base limit is off. The tab is hidden for internal locations (they are reached only by error fallback). Counters are kept in memory per process and reset on every configuration reload. In JSON the setting is `rate_limit` on the location; it is omitted when unused, so existing configurations do not change.

## Internal error fallback

Mark a location **Internal** to make it unavailable to ordinary public URI matching. A Vhost or location may direct specific origin responses (`403`, `404`, `500`, `502`, `503`, `504`) to a named internal location ID in the same Vhost. The dispatch is internal, not a browser redirect; request context and access evaluation are preserved. Invalid targets or loops are rejected.

In the panel, the Vhost **Locations** tab has an **Error fallback (error_page)** section for the main route (requests not matched by any location), and each location has the same two controls under **Options / Errors**: the fallback location (suggestions list the enabled internal locations) and a status picker. A location's fallback applies only to requests it handles; it does not inherit the Vhost-level fallback. The statuses are inactive until a fallback location is set, and at least one status stays selected.

If all you need is a different error **page body**, use **Vhost / Pages / Intercept application error responses**, which keeps the original status without making a second origin request.

## Not an Nginx configuration parser

The editor does not run arbitrary Nginx snippets, filesystem aliases, arbitrary `if` rules or per-location static roots. Configure static paths in a reusable Web Service, then assign that service to the location. For PHP, CGI and other FastCGI scripts, mount a dedicated Web Service with its own document root, backend socket, extensions and public `SCRIPT_NAME` prefix; see [FastCGI / CGI](FASTCGI.md). Inspect [Vhosts](VHOSTS.md) and [Access](ACCESS.md) for the policies applied before connecting to the backend.
