// Static files whose backend adds Set-Cookie (for example a refreshed session).
// Drops only the Set-Cookie of the file and lets the origin's Cache-Control decide:
// there is no beresp.ttl here, so max-age / s-maxage stay in force.
// Only for files that are identical for every visitor. Everything without an
// explicit "public", or with private, no-store or no-cache, stays untouched.
// Limit the path (for example ^/uploads/) when only one directory is public.
sub vcl_backend_response {
    if (bereq.url ~ "(?i)^[^?]*[.](?:css|js|mjs|png|jpg|jpeg|gif|webp|avif|svg|ico|woff|woff2)(?:[?]|$)" && beresp.status == 200 && beresp.http.Cache-Control ~ "(?i)(?:^|,)[ \t]*public[ \t]*(?:,|$)" && beresp.http.Cache-Control !~ "(?i)(?:^|,)[ \t]*(?:private|no-store|no-cache|must-understand)[ \t]*(?:[=,]|$)" && beresp.http.Content-Type !~ "(?i)^[ \t]*(?:text/html|application/xhtml)") {
        unset beresp.http.Set-Cookie;
    }
}
