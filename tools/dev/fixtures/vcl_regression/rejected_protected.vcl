sub vcl_recv {
    set req.http.X-Before = "yes";
    set req.http.Authorization = "unsafe";
    set req.http.Host = "unsafe.example";
    set req.http.X-After = "yes";
}
