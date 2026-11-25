sub vcl_deliver { set resp.http.Vary = "X-Public"; }
