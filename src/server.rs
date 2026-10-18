//! Bounded listeners. HTTP/2 is negotiated through TLS ALPN. Cleartext HTTP/2
//! is opt-in per listener and accepts both the HTTP/2 prior-knowledge preface and
//! a validated HTTP/1.1 `Upgrade: h2c` bootstrap.

include!("server/listeners.rs");
#[cfg(target_os = "linux")]
pub(crate) mod sendfile;
#[cfg(target_os = "linux")]
type TransportSendfileSlots = Option<sendfile::SendfileSlots>;
#[cfg(not(target_os = "linux"))]
type TransportSendfileSlots = ();
include!("server/http.rs");
include!("server/tls_runtime.rs");
include!("server/http1_connection.rs");
include!("server/serve.rs");
