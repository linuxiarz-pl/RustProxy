//! Desired configuration and its validated, immutable routing snapshot.
include!("config/model.rs");
include!("config/snapshot.rs");
include!("config/internal_routing.rs");
include!("config/backend.rs");
include!("config/routing.rs");
include!("config/compile.rs");

#[cfg(test)]
include!("config/tests.rs");
