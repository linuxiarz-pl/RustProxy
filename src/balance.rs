//! Bounded backend pools: active health checks, passive failures, weighted
//! balancing, opaque affinity and leases held through the complete exchange.

include!("balance/model.rs");
include!("balance/health.rs");
include!("balance/lease_runtime.rs");
include!("balance/pool_core.rs");
include!("balance/pool_selection.rs");
include!("balance/pool_view.rs");

#[cfg(test)]
include!("balance/tests.rs");
