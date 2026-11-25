sub vcl_recv {
    remove_req_cookies("parent_analytics", "SESS*");
    if (req.http.Cookie) { return(pass); }
    return(hash);
}
