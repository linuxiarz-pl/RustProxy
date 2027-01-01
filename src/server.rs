include!("server/listeners.rs");
pub mod clients;
pub mod workers;
#[cfg(target_os = "linux")]
pub(crate) mod sendfile;
#[cfg(target_os = "linux")]
type TransportSendfileSlots = Option<sendfile::SendfileSlots>;
#[cfg(not(target_os = "linux"))]
type TransportSendfileSlots = Option<std::convert::Infallible>;
include!("server/http.rs");
include!("server/tls_runtime.rs");
include!("server/http1_connection.rs");
include!("server/serve/mod.rs");
