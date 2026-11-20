// Demonstrates the ONLY recognized req.url regsuball form.
// Import WILL WARN: converted to native strip_query with potentially
// different URL separator/empty-value normalization. Review and accept
// partial import only if the original URL parameters have no origin impact.
sub vcl_recv {
    if (req.url ~ "^/landing([?]|$)") {
        set req.url = regsuball(req.url, "([?&])(utm_source|utm_medium|gclid)=[^&]*", "\1");
    }
}
