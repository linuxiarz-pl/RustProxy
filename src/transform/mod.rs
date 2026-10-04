//! Static-response transformation stage. Transformations run on the identity
//! representation before shared-cache storage and before downstream compression.

include!("model.rs");
include!("compile.rs");
include!("apply.rs");

#[cfg(test)]
include!("tests.rs");
