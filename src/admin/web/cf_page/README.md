# Pre-generated Cloudflare-style pages

These `error_*.html`, `welcome.html` and `placeholder.html` files are static, self-contained, English-language HTML/CSS pages. They were prepared for RustProxy 0.42.3, using the classic three-stage diagnostic layout of the open-source [cloudflare-error-page](https://github.com/donlon/cloudflare-error-page) project (Anthony Donlon, MIT license). They are adapted and branded for RustProxy with the exact RustProxy dashboard `r/p` brand mark and matching typography, border, dimensions and colors, a gray status band and compact two-column help: no Cloudflare logo, hyperlinks, generated Ray ID, service claims, telemetry or remote assets. The short footer reads "Powered by RustProxy". The status appears once in the heading; HTTP 200 is a success and HTTP 204 has no HTML body. Welcome and placeholder variants do not hard-code a status.

- Each template lives in this directory in the source tree; `scripts/generate_cf_pages.py` regenerates them deterministically.
- `src/pages/mod.rs` selects the file for the configured HTTP code through the **same `include_str!` pattern used by the existing RustProxy `error_*.html` pages**.
- There is **no file I/O on public HTTP requests**, static-file mounting, template engine, JavaScript or external stylesheet.
- The browser receives `text/html; charset=utf-8`, `Cache-Control: no-store` and the correct HTTP status; status 401 keeps `WWW-Authenticate` through existing page replacement logic.
- This directory is not a public document root and these templates are not routed through the admin file server.
- Existing/default error pages remain unchanged unless `cloudflare`, `cloudflare_welcome` or `cloudflare_placeholder` is explicitly selected.

Before distributing modified templates, review the upstream project's [MIT license](https://github.com/donlon/cloudflare-error-page/blob/main/LICENSE.txt) and its trademark disclaimer. The pages here are an independent RustProxy-branded adaptation, not Cloudflare's official error pages.
