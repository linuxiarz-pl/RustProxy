// Google Analytics, AdSense, Ad Manager, Google Ads and Funding Choices set
// first-party cookies that only their scripts in the browser read. Removing them
// from the request lets anonymous visitors share one cached page.
// RustProxy VCL extension: remove_req_cookies() is NOT standard Varnish VCL.
//
// Install ABOVE every rule that bypasses the cache because of a Cookie. There is
// no return(hash): session and unknown cookies stay and still cause BYPASS.
// Do not use it if the backend itself reads one of these cookies.
// Server-side tagging cookies (FPID, FPLC, FPAU, FPGCL*) are left out on purpose.
sub vcl_recv {
    if ((req.method == "GET" || req.method == "HEAD") && req.http.Cookie) {
        remove_req_cookies("_ga", "_ga_*", "_gid", "_gat", "_gat_*", "_gac_*", "_dc_gtm_*", "__utm*", "AMP_TOKEN", "_gcl_*", "__gads", "__gpi", "__gpi_optout", "__eoi", "__gsas", "GED_PLAYLIST_ACTIVITY", "TESTCOOKIESENABLED", "FCCDCF", "FCNEC");
    }
}
