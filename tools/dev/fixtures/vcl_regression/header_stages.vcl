sub vcl_recv {
    set req.http.X-Req-Scope = "first";
    set req.http.X-Req-Scope = "local";
    unset req.http.X-Remove;
    set req.http.X-Empty = "";
    if (req.http.X-Req-Scope == "local") { set req.http.X-Seen = "yes"; }
}
sub vcl_backend_response {
    set beresp.http.X-Beresp-Scope = "first";
    set beresp.http.X-Beresp-Scope = "local";
    unset beresp.http.X-Origin-Remove;
    if (beresp.http.X-Beresp-Scope == "local") { set beresp.http.X-Beresp-Seen = "yes"; }
}
sub vcl_deliver {
    set resp.http.X-Deliver-Scope = "first";
    set resp.http.X-Deliver-Scope = "local";
    unset resp.http.X-Origin-Deliver;
    set resp.http.X-Empty-Response = "";
}
