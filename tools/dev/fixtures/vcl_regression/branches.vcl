sub vcl_recv {
    if (req.http.X-Mode == "alpha" && !req.http.X-Skip) {
        set req.http.X-Class = "alpha";
    } elsif (req.http.X-Mode ~ "^b" || req.http.X-Fallback == "yes") {
        set req.http.X-Class = "beta";
    } else {
        set req.http.X-Class = "other";
    }
    if (req.http.X-Class == "alpha") { set req.http.X-Seen = "yes"; }
    return(hash);
}
sub vcl_hash { hash_data(req.http.X-Class); }
