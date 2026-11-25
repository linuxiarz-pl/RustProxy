sub vcl_recv {
    if (req.http.X-Flag) {
        unset req.http.X-Flag;
        if (!req.http.X-Flag) { set req.http.X-Nested = "yes"; }
        set req.http.X-Tail = "yes";
    }
}
