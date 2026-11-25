sub vcl_backend_response {
    if (bereq.url ~ "^/ttl") {
        set beresp.ttl = 2s;
        set beresp.grace = 0s;
    }
    if (bereq.url ~ "^/grace") {
        set beresp.ttl = 2s;
        set beresp.grace = 3s;
    }
    if (bereq.url ~ "^/validation-no-store") {
        set beresp.ttl = 2s;
        set beresp.grace = 0s;
        if (beresp.status == 304) { set beresp.uncacheable = true; }
    }
}
