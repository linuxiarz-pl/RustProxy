//! Layer-4 TCP/UDP forwarding. Stream hosts intentionally bypass the HTTP stack:
//! no vhost routing, ACL, cache, headers, compression or HTTP authentication.

include!("stream/model.rs");
include!("stream/pool.rs");
include!("stream/health.rs");
include!("stream/runtime.rs");

#[cfg(test)]
include!("stream/tests.rs");
