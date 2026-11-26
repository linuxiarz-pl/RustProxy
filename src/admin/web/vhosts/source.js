"use strict";
// A local redirect or response terminates in RustProxy and never connects to an
// upstream. Disabled custom locations do not create a live backend dependency.
// Keep these checks aligned with Vhost::validate and config/routing.rs.
function locationRequiresProxy(route) {
  return route.enabled !== false
    && !route.response
    && !route.redirect
    && (route.source?.type || "reverse_proxy") === "reverse_proxy";
}
function vhostRequiresProxy(vhost) {
  return (vhost.source?.type || "reverse_proxy") === "reverse_proxy"
    || (vhost.routes || []).some(locationRequiresProxy);
}
