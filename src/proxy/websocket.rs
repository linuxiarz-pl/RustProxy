include!("websocket/handshake.rs");
include!("websocket/tunnel.rs");
include!("websocket/validation.rs");

#[cfg(test)]
include!("websocket/tests.rs");

#[cfg(test)]
include!("websocket/http2_tests.rs");
#[cfg(test)]
include!("websocket/http3_tests.rs");
