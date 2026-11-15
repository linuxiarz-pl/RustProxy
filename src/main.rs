#![allow(clippy::too_many_arguments)]
#![cfg_attr(test, allow(clippy::field_reassign_with_default))]

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

include!("main/bootstrap.rs");
include!("main/admin_runtime.rs");
include!("main/proxy_runtime.rs");
include!("main/tasks.rs");
include!("main/headless.rs");
include!("main/shutdown/mod.rs");
