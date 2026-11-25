sub vcl_recv {
    set req.http.X-Flow = "before-pass";
    return(pass);
    set req.http.X-Flow = "after-pass";
    return(hash);
}
sub vcl_hash { hash_data(req.http.X-Bucket); }
sub vcl_backend_response { set beresp.http.X-Independent-Response = "yes"; }
sub vcl_deliver { set resp.http.X-Independent-Deliver = "yes"; }
