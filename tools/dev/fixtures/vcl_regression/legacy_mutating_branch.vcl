sub vcl_recv {
    if (req.http.X-State == "before") {
        set req.http.X-State = "after";
    } else {
        set req.http.X-Wrong = "yes";
    }
}
