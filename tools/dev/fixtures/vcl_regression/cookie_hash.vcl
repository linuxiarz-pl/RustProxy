sub vcl_recv { return(hash); }
sub vcl_hash { hash_data(req.http.Cookie); }
