sub vcl_recv {
    unset req.http.Cookie;
    return(hash);
}
