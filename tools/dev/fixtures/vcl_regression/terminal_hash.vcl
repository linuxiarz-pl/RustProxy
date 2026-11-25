sub vcl_recv {
    set req.http.X-Flow = "before-hash";
    return(hash);
    set req.http.X-Flow = "after-hash";
    return(pass);
}
sub vcl_hash {
    hash_data(req.url);
    hash_data(req.http.Host);
    hash_data(req.http.X-Bucket);
}
sub vcl_backend_response { set beresp.http.X-Independent-Response = "yes"; }
sub vcl_deliver { set resp.http.X-Independent-Deliver = "yes"; }
