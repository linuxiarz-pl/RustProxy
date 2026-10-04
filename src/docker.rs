//! Optional Docker host discovery through the standalone RustProxy Docker Agent.
//! Desired assignments are persisted in the normal configuration; observations
//! stay in memory and are reconciled into ephemeral vhosts without SQLite writes.

include!("docker/model.rs");
include!("docker/client.rs");
include!("docker/reconcile.rs");

#[cfg(test)]
include!("docker/tests.rs");
