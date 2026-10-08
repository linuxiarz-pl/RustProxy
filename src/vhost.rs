//! A vhost owns its frontend bindings, backend pool, paths and response policy.
//! A Host header is never evidence that traffic arrived on a private interface.

include!("vhost/model.rs");
include!("vhost/error_fallback.rs");
include!("vhost/redirect.rs");
include!("vhost/validation.rs");
#[cfg(test)]
include!("vhost/tests.rs");
