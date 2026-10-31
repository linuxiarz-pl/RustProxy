// Boundary/runtime helpers intentionally keep explicit typed parameters; Clippy's
// argument-count threshold is stylistic and does not improve these call sites.
#![allow(clippy::too_many_arguments)]
#![cfg_attr(test, allow(clippy::field_reassign_with_default))]

include!("main/bootstrap.rs");
include!("main/admin_runtime.rs");
include!("main/proxy_runtime.rs");
include!("main/tasks.rs");
include!("main/shutdown/mod.rs");
