pub mod external_config;
include!("runtime/types.rs");
include!("runtime/constructors.rs");
include!("runtime/updates.rs");
include!("runtime/certificates.rs");
include!("runtime/docker.rs");

#[cfg(test)]
include!("runtime/tests.rs");
