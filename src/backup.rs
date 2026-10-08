//! Password-encrypted full backup/restore for RustProxy durable data.
//! The format is streaming, authenticated and deliberately excludes caches,
//! logs, sockets and temporary runtime state.

include!("backup/archive.rs");
include!("backup/ownership.rs");
include!("backup/snapshot.rs");
include!("backup/validation.rs");

#[cfg(test)]
include!("backup/tests.rs");
