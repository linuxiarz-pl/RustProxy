sub vcl_backend_response {
    if (bereq.url ~ "^/toggle") {
        set beresp.uncacheable = true;
        set beresp.uncacheable = false;
    }
    if (bereq.url ~ "^/no-store") {
        set beresp.uncacheable = false;
        set beresp.uncacheable = true;
    }
    if (bereq.url ~ "^/response-pass") { return(pass); }
    if (bereq.url ~ "^/private|^/origin-no-store|^/set-cookie|^/policy-no-store") {
        set beresp.uncacheable = false;
    }
    if (bereq.url ~ "^/drop-cookie") { unset beresp.http.Set-Cookie; }
    if (bereq.url ~ "^/public-override") {
        set beresp.http.Cache-Control = "public, max-age=300";
    }
    if (bereq.url ~ "^/response-stop") {
        set beresp.http.X-Response-Stop = "before";
        return(deliver);
        set beresp.http.X-Response-Stop = "after";
    }
}
sub vcl_deliver {
    set resp.http.X-After-Response-Stop = "yes";
    if (req.url ~ "^/deliver-stop") {
        set resp.http.X-Deliver-Stop = "before";
        return(deliver);
        set resp.http.X-Deliver-Stop = "after";
    }
}
