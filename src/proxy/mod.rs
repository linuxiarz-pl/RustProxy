include!("types.rs");
include!("error_fallback.rs");
include!("cache_helpers.rs");
include!("upstream_helpers.rs");
include!("redirect_helpers.rs");
include!("forward_entry.rs");

#[cfg(test)]
include!("tests/authority_tests.rs");
