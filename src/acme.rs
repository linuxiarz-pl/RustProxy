//! Bounded control-plane adapter for Certbot HTTP-01/DNS-01 providers. Never on traffic paths.
//! Provider credentials enter via stdin, are encrypted in Secret Store, and never
//! travel through argv, logs or API responses.

include!("acme/model.rs");
include!("acme/runtime_env.rs");
include!("acme/providers.rs");
include!("acme/jobs.rs");
#[cfg(test)]
include!("acme/tests.rs");
