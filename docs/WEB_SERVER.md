# Web Server - static sites, downloads and routing

The built-in Web Server serves local files and can forward executable scripts to **external PHP-FPM, fcgiwrap or generic FastCGI responders**. A reusable **Web Service** is referenced by a Vhost or by a Custom location. Its files and PHP settings are not duplicated in the Vhost.

## Create a Web Service

1. Open **Web Server / New Web Service**. Choose an ID/name and an absolute document root readable by the RustProxy service account.
2. Set index files (static default `index.html`, `index.htm`; when PHP-FPM for `.php` is enabled with that unchanged default, `index.php` is also tried last), whether directory listing is allowed (off by default), MIME handling and download extensions.
3. Add `try_files`, rewrites and response headers only if your application requires them. VCL-style cache rules (including `pass` / `cookie_pass`) are **not** evaluated for Web Server sources; the static-extension Cookie option and the regular cache policy still apply to local files.
4. Enable FastCGI only if you have a reachable, protected external PHP-FPM pool, CGI runner or compatible FastCGI responder; otherwise static files do not need an executable runtime.
5. Save, create or edit a **Vhost**, select **Web Server** as source and choose the service ID.
6. Test index files, static assets, missing files, direct directory access, downloads and headers.

A Web Service can be shared across several Vhosts. A Vhost may also use ordinary Reverse Proxy as its default and a Web Service for `/assets` or another custom location. Web Server and HTTP reverse proxy use the normal frontend TLS, access, logging and eligible cache pipeline.

**Linux DEB/RPM paths:** With the updated package unit, `/home/user/public_html`,
`/var/www/site` and `/srv/site` are readable using an appropriately scoped
service-user group or POSIX ACL; no `systemctl edit` or
`ReadOnlyPaths=` exception is needed. The filesystem remains read-only to the
service outside its private state/log/config paths. Grant execute/traversal
on each parent directory and read permission on served files; see
[Installation: external paths](INSTALL.md#linux-debrpm-read-only-access-to-external-paths).

### Generated filesystem permission commands

As you enter an absolute **Document root**, the editor generates permission commands immediately below the path. They refresh when opening or clearing a service, applying a preset or changing the root, so the displayed commands refer to the current field. The path must not contain `.`/`..` components or control characters and must resolve to an existing directory when the commands run; `/` is not accepted. Install the Linux `acl` tools if needed, review the commands and run them as an administrator on the web server. Saving a Web Service does not execute shell commands or grant filesystem permissions.

The helper grants the `rustproxy` service account traversal (`--x`) of parent directories, read/traversal (`r-x`) on the website's directories and read (`r--`) on regular files. Symlinked document roots are resolved when the commands run, so both the configured path and the target's ancestors can be traversed. Symlinks within the served tree are not followed by the permission walk. Read-only ACLs do not grant writes or relax the Web Service's own symlink policy. Keep private content outside the document root.

Default read/traverse ACLs are added to the existing website directories for newly created content. Default ACL inheritance takes precedence over the creator's `umask`; missing defaults are seeded from the directory's existing permissions. Explicit restrictive creation modes can still mask RustProxy's read access. Files moved into the tree or installed with preserved permissions may need the commands reapplied. Repeat the commands after a deployment changes the document-root symlink target. For a custom service account, change **Service user** under **Options and help** before copying; this changes only the instructions, not the process identity or saved configuration.

For PHP applications, the separate **PHP-FPM pool user** needs its own access to scripts and any writable application directories. The generated RustProxy ACLs do not configure that user. Files must also be visible within the service's container/systemd namespace and permitted by SELinux/AppArmor if used; filesystem ACLs cannot override those policies.

## File serving options

| Feature | Behavior / caution |
|---|---|
| **Document root** | A missing directory is not fatal: the service answers `404` until it exists. Files are served only through the configured root; keep private keys, source secrets and writable control files outside it. |
| **Indexes / listing** | Configurable index priority; directory listing is disabled by default. The listing page shows the RustProxy name and version only when the effective `Server` header policy (global or Vhost) is not *Hide completely*, which is the default. |
| **`try_files`** | Try requested paths, then a fallback such as `/index.html` or the PHP front controller. Useful for SPAs and frameworks. |
| **Rewrites** | Bounded regex internal rewrites or supported redirect statuses; evaluated in the Web Service routing pipeline. |
| **MIME / downloads** | Built-in type mapping with extensions and explicit attachment options. |
| **Headers / cache** | Service-level headers and optional static cache-control rules; later Vhost/location response rules may override. |
| **Compression** | Dynamic gzip/Brotli/Zstandard/deflate policy and eligible precompressed `.br`/`.gz` sidecars. |
| **File validators / ranges** | Conditional `ETag`/date checks, HEAD and supported byte ranges for eligible files. |
| **Symlinks** | `deny` by default; `inside_root` is an explicit less restrictive policy. |
| **Hardening** | Optional checks for common sensitive/attack paths and removal of selected server-identifying headers; not a full WAF. |

### Small files in memory

Since 0.54.1 RustProxy keeps the finished answer (headers and content) for files up to **256 KiB** in memory, at most **32 MiB** for all Web Services together. For larger files it keeps only the headers. This is on by default (`"file_cache": "auto"`) and can be turned off per Web Service in **Web Server / Edit service / Delivery**.

- **Changes are visible at once.** Before every answer RustProxy compares the identity of the file (inode, size, modification and change time) with one system call. A changed, replaced or deleted file is never answered from memory. Once per second the file is opened again with all symlink and permission checks.
- **Files changed in the last two seconds** are read from disk, because a second change could keep the same timestamp.
- **Precompressed files** (`.br`, `.gz`) that appear or disappear are noticed in the same way. With live compression, a file is compressed once and the result is kept.
- **Not used** for PHP and other scripts, with service rewrites, with `try_files` that does not start with `$uri`, and with `.htaccess` rules that depend on the request (rewrites, redirects, client addresses, `ExpiresActive`). Such services work as before.
- **Not a shared cache.** It needs no TTL and no purge. The object cache of the Vhost is separate and not needed for static files. If it is on, it answers for the files it may store; all others are answered from here.

### Static delivery (`sendfile`)
In **Web Server / Edit service / Delivery**, `sendfile` supports `off` (default) and `auto`. On **Linux**, eligible full static **GET** responses of at least **64 KiB** over **unencrypted HTTP/1.1** may use a kernel file-transfer path. TLS, HTTP/2, HTTP/3, ranged or transformed content, compressed responses and active object-cache responses keep the normal streaming path. This transport choice should not invalidate otherwise compatible cached objects. It matters for files larger than 256 KiB: on the test machine `auto` served them about twice as fast, see [Performance](PERFORMANCE.md#static-files). Smaller files are answered from memory. `sendfile` is intentionally not available over TLS: the kernel can only skip the copy to user space when it also encrypts the data (kTLS), which RustProxy does not use, so TLS responses are always encrypted in user space. Serving the same files over HTTPS through a second, cleartext Vhost does not avoid that encryption step.

## Rewrites and application presets

The editor supports common website presets to fill suggested fields; review their document root, `try_files`, MIME and PHP values before saving. The two independent hardening checkboxes (block common attack probes and remove fingerprinting headers) are directly below the preset selection and Apply action; the chosen values remain editable. Presets do not install WordPress, Roundcube or other applications. For a single-page app, a fallback similar to `$uri`, `$uri/`, `/index.html` serves the SPA entry for routes without an existing file. For PHP frameworks, use the appropriate front controller; see [PHP-FPM](PHP_FPM.md).

## `.htaccess` compatibility

An optional bounded Apache-style `.htaccess` compatibility layer supports a **subset** of rules useful for migrations, not arbitrary Apache modules or dynamic directive execution. It can scan configured paths and enforce stricter handling of unsupported expressions. Prefer explicit `try_files`/rewrite/header controls when possible and test migrated sites. A real Apache configuration cannot be pasted unchanged into RustProxy.

With **Strict unsupported-directive mode disabled**, unimplemented directives (such as unsupported `Options` tokens) are skipped and logged as warnings during Web Service validation/apply; inspect the server logs or expand **.htaccess compatibility warnings** on the Web Service card for file/line locations. They do **not** become active Apache functionality. Unsupported security/handler syntax is still rejected to avoid unintentionally exposing protected content.

`RedirectMatch 404 /\.` is accepted as a **status-only rule**: a matching request returns HTTP 404 without a `Location` header. `Redirect gone /old` and `RedirectMatch 410 <regex>` similarly return HTTP 410, while ordinary `Redirect 301 /old /new` and `RedirectMatch 302 <regex> /replacement` retain redirect behavior. This works without `RewriteEngine`. Safety filters for protected paths still run before rewrites and can return 403 for a hidden or otherwise forbidden file.

**PHP routing using `.htaccess`:** `RewriteEngine`, `RewriteBase` (absolute safe URL prefix), `RewriteCond` and `RewriteRule` are active. `AcceptPathInfo On` enables script suffix routing such as `index.php/devices/42/` even if the Web Service FastCGI **PATH_INFO** toggle is off. `AcceptPathInfo Off` disables it, even if that toggle is on; `Default` restores the Web Service toggle. These settings apply to eligible FastCGI script files, not arbitrary static files. RustProxy preserves the rewritten suffix, including the trailing `/`, in the FastCGI `PATH_INFO`; `SCRIPT_FILENAME` still refers only to the existing executable file under the document root. PHP-FPM must be enabled with the correct socket and `.php` extension. If an `.htaccess` rule rewrites to `.php` but that handler is missing, Web Service validation now produces an explicit warning rather than silently accepting a non-functional front controller. The stock Web Service index list additionally tries `index.php` *last* when PHP-FPM for `.php` is enabled, while explicit index lists are unchanged. An `.htaccess` edit requires re-applying the service.

`ErrorDocument 404 /error.php?404` and other **local** `ErrorDocument` targets (HTTP 400-599) are supported for GET/HEAD. RustProxy performs one internal Web Service request for the error document and preserves the original error status when the document succeeds. The same filesystem and security controls apply to that document; recursive error handling is prohibited. External URL targets and custom literal error messages are not supported. Errors from other methods keep their built-in error response. `Options FollowSymlinks` and `Options MultiViews` are **not** equivalent to RustProxy's symlink policy and Apache content negotiation: they are still warned/skipped with Strict off. `Options -MultiViews` is accepted because MultiViews is not enabled. Do not assume these options are active.

**Example of a front controller with `PATH_INFO`:**

```apache
RewriteEngine On
RewriteBase /
RewriteCond %{REQUEST_FILENAME} !-f
RewriteCond %{REQUEST_FILENAME} !-d
RewriteRule ^(.*)$ index.php/$1/ [L]
AcceptPathInfo On
ErrorDocument 404 /error.php?404
```

For application-specific route exclusions, remember that `%{REQUEST_URI}` begins with `/`; use `!^/api/` rather than `!^api/` when excluding `/api/` URLs. A rule containing `RewriteCond %{REQUEST_URI} !\.php` prevents repeatedly rewriting `/index.php/...` on subsequent passes. See [FastCGI](FASTCGI.md).

For common Apache 2.2 migrations, `Order deny,allow`, `Order allow,deny`, `Order mutual-failure`, `Allow from all` / `Deny from all`, and `Allow from` / `Deny from` explicit IP addresses or CIDR networks (IPv4/IPv6) are supported and **enforced** using the actual client IP. For instance, `Deny from all` blocks the affected directory, returning HTTP 403; it is not silently ignored. `Order allow,deny` denies unmatched clients by default, while `Order deny,allow` allows them by default. Hostname-based ACLs and other unsupported access/authentication constructs fail validation even with Strict disabled. Test allow/deny cases after migrating; legacy access rules are not a general Apache authorization emulator.

## Admin editor layout

The service list uses the same cards as Vhosts: usage and backend labels, ID and document root, **Edit / Copy / Delete**, a detail strip (FastCGI backend, index/try_files, .htaccess, delivery, Cache-Control, hardening, used by) and live metrics. **Copy** opens a new service with the same settings and an ID generated from the new name.

The editor tabs are General, Routing, FastCGI / PHP, .htaccess, Cache & headers, Delivery, MIME and Security. **General** starts with the service type (static files, SPA, PHP application with a framework preset, downloads, custom); choosing a type applies the matching preset to ordinary fields, which stay editable. The document root, ID/name and FastCGI endpoint are not replaced. **FastCGI / PHP** first asks where the settings come from: a **shared FastCGI profile** (a read-only summary with *Edit profile* and *Manage FastCGI profiles*) or **settings of this service** (endpoint, handler, request options, limits and php.ini overrides). In **Delivery**, static file delivery, dynamic compression and precompressed assets have separate sections.

**FastCGI profiles** list each profile with handler, number of services and endpoint; an expanded profile groups Profile and connection, Timeouts and capacity, Custom FastCGI parameters and PHP-FPM options (php.ini, PHP-FPM only). **Copy** creates a new profile with the same settings. A profile used by a Web Service cannot be deleted.

## FastCGI and error responses

A Web Service may use external PHP-FPM, fcgiwrap or another FastCGI responder via its local settings or an existing shared profile. RustProxy does not execute scripts itself. Combine multiple Web Services (distinct document roots, extensions and endpoints) using Vhost Custom locations; see the generic [FastCGI guide](FASTCGI.md). Existing PHP-FPM pool isolation rules continue to apply; see [PHP-FPM](PHP_FPM.md).

Missing static files return **HTTP 404 Not Found**, unreadable/blocked paths **403 Forbidden**, unsupported static methods **405 Method Not Allowed** (with `Allow: GET, HEAD`), and internal failures **500 Internal Server Error**. The built-in Web Server now uses the existing **application-style HTML error pages** for statuses with a bundled template (including 400, 403, 404, 500 and PHP-FPM gateway errors). Other generated error statuses, such as 405, use the shared styled HTML fallback. The regular built-in 502 is styled with RustProxy branding; auth-specific Tinyauth failure pages have their own wording and are served before any origin application is accessed. Neither internal filesystem paths nor `RustProxy: Web Server ...` diagnostics are included in the public body. Details for 5xx filesystem failures remain in server logs.

These generated HTML responses retain the actual HTTP status, `Content-Type: text/html; charset=utf-8`, `X-Content-Type-Options: nosniff` and `Cache-Control: no-store`; `HEAD` preserves the matching `Content-Length` but sends no body. Explicit application/origin responses are still passed through without forced replacement, subject to the Vhost error interception options below.

Since 0.42.3, **Settings / Pages** and **Vhost / Pages** can also select a pre-generated offline Cloudflare-style template for individual status responses, plus separate welcome and placeholder designs. These HTML/CSS files are in `src/admin/web/cf_page/` and are served by the same `include_str!` mechanism as existing built-in pages; nothing is read from disk at request time. See [Error pages](ERROR_PAGES.md) for selection, scope and limitations.

Vhosts can intercept selected application error bodies in **Pages** and return a configured HTML error page while preserving the status. Internal location `error_fallback` is different: it routes the error to a named internal handler. Error-page replacements are marked uncacheable. PHP/FastCGI responses and explicit `.htaccess ErrorDocument` bodies are preserved unless Vhost `intercept_statuses` explicitly includes their status. RustProxy-generated filesystem and Web Server error responses instead use Vhost then global error pages when configured, falling back to the built-in HTML body; `intercept_statuses` is not required for generated errors.

## Protected downloads: X-Accel-Redirect and internal locations (since 0.50.0)

The application checks permissions and lets RustProxy send the file, as with nginx `internal` + `X-Accel-Redirect`. PHP keeps no worker busy for the transfer and the file gets the normal static delivery: `Range`, `ETag`/`Last-Modified` conditionals, MIME types, `sendfile` and compression rules.

Configure on the Web Service (**File serving** section, or JSON):

```json
"accel_redirect": true,
"internal_locations": [
  { "prefix": "/protected/", "alias": "/srv/files" },
  { "prefix": "/private-in-root/" }
]
```

- **Internal location**: URL prefix (starts and ends with `/`, no dot segments, `%`, backslash or spaces; at most 32). Requests from clients under it, and rewrite or `try_files` targets under it, return **404**. With `alias` the prefix maps to that absolute directory (checked and opened at configuration time); without it files come from the document root. The service `symlink_policy` applies inside the alias too. The longest matching prefix wins.
- **`accel_redirect`** (off by default, needs at least one internal location): when a FastCGI/PHP answer of this service carries `X-Accel-Redirect: /protected/2026/manual.pdf`, RustProxy drops the PHP body and serves that file. The target is percent-decoded, its query string is ignored, and it must fall under an internal location: other targets, traversal or ambiguous paths answer **500** and are logged; a missing file answers **404**.
- The file response is a GET (HEAD stays HEAD), so a POST to the script can return a file. Content-Type, length and validators come from the file. From the PHP answer RustProxy keeps `Content-Disposition`, `Cache-Control`, `Expires`, `Set-Cookie` and `Content-Language`. Other `X-Accel-*` controls (`X-Accel-Limit-Rate`, `X-Accel-Buffering`, `X-Accel-Expires`, `X-Accel-Charset`) are not supported and are ignored.
- With `accel_redirect` off, RustProxy removes `X-Accel-Redirect` from PHP answers so internal paths never reach clients.
- PHP example:

```php
if (!user_may_download($id)) { http_response_code(403); exit; }
header('Content-Disposition: attachment; filename="manual.pdf"');
header('X-Accel-Redirect: /protected/2026/manual.pdf');
exit;
```

Limitations: only FastCGI answers of the same Web Service are honoured. An `X-Accel-Redirect` from a reverse-proxied HTTP backend of a Vhost is passed through unchanged.

## Monitoring and issues

A Web Service's dashboard shows request rate, status/error counts, response-header timing, delivered bytes and PHP permit usage (when PHP is configured). These are application observations, not proof of external PHP worker count or final compressed network bytes.

- **403 / unexpected block:** inspect document-root permissions (including parent traversal), symlink policy, hardening, inherited ACLs and any SELinux/AppArmor denial; verify the active systemd unit is the updated one.
- **404 / unwanted SPA rewrite:** check actual files, index list, `try_files`, location matching and rewrite order.
- **Wrong Content-Type/download:** check MIME override and attachment extensions.
- **PHP script downloaded instead of executed:** check PHP enablement, script extension and FPM endpoint.
- **Cache not filling:** inspect both global and Vhost cache, static response headers and cookies.

Keep all document roots and external application processes separately patched and secured.
