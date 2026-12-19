#[cfg(test)]
include!("cache_regression_tests.rs");

#[cfg(test)]
include!("policy/scope_tests.rs");

#[cfg(test)]
include!("dashboard_tests.rs");

#[cfg(test)]
include!("v022_cache_tests.rs");

#[cfg(test)]
include!("cold/cold_tier_tests.rs");

#[cfg(test)]
include!("invalidation/http_invalidation_tests.rs");

#[cfg(test)]
include!("lookup/hot_hit_034_tests.rs");

#[cfg(test)]
include!("varnish_compatible_tests.rs");

#[cfg(test)]
include!("rules_tests.rs");

#[cfg(test)]
include!("policy/decision_tests.rs");

#[cfg(test)]
include!("store_compression_tests.rs");
