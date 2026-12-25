pub mod external_config;
mod slots;
pub use slots::{RequestSlot, RequestSlots};
include!("runtime/types.rs");
include!("runtime/constructors.rs");
include!("runtime/updates.rs");
include!("runtime/certificates.rs");
include!("runtime/docker.rs");
include!("runtime/headless.rs");
include!("runtime/headless_tls/settings.rs");
include!("runtime/headless_tls/acme.rs");
include!("runtime/headless_tls/files.rs");
include!("runtime/health_endpoint.rs");

#[cfg(test)]
include!("runtime/tests.rs");
#[cfg(test)]
include!("runtime/headless_tls_tests.rs");

#[cfg(test)]
include!("runtime/policy_revision_tests.rs");
