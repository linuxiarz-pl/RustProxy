sub vcl_recv {
    if (req.http.Authorization) { return(pass); }
    if (req.http.Cookie) { return(cookie_pass); }
}
