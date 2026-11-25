sub vcl_recv {
    set req.http.X-Req-Scope = "global";
    set req.http.X-Global-Request = "global";
    if (req.url ~ "^/global-pass") { return(pass); }
}
sub vcl_backend_response {
    set beresp.http.X-Beresp-Scope = "global";
    set beresp.http.X-Global-Response = "global";
    if (bereq.url ~ "^/ttl-priority") { set beresp.ttl = 60s; }
}
sub vcl_deliver {
    set resp.http.X-Deliver-Scope = "global";
    set resp.http.X-Global-Delivery = "global";
}
