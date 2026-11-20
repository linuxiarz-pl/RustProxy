// Request header sanitation (safe, ordinary representation headers only).
// Deliver mutations do not change the object stored in cache.
sub vcl_recv {
    if (req.url ~ "^/catalog(/|[?]|$)") {
        unset req.http.X-Marketing-Source;
        set req.http.X-Edge-Policy = "catalog-v1";
    }
}

sub vcl_deliver {
    if (req.url ~ "^/catalog(/|[?]|$)") {
        unset resp.http.X-Debug;
        set resp.http.X-Edge-Policy = "catalog-v1";
    }
}
