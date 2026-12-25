include!("types.rs");
include!("identity.rs");
include!("error_fallback.rs");
include!("cache_helpers.rs");
include!("policy.rs");
mod cache_plan;
pub(crate) mod lean;
pub(crate) use lean::RenderedFile;
mod web_cache_revalidation;
include!("cache_http_invalidation.rs");
include!("upstream_helpers.rs");
include!("redirect_helpers.rs");
include!("forward_entry.rs");

#[cfg(test)]
include!("headers/authority_tests.rs");
#[cfg(test)]
include!("forward/h3_navigation_tests.rs");

#[cfg(test)]
include!("cache_http_invalidation_tests.rs");
#[cfg(test)]
include!("forward/cache_fast_path_tests.rs");
#[cfg(test)]
include!("forward/static_cookie_policy_tests.rs");
#[cfg(test)]
include!("forward/vcl_policy_matrix_tests.rs");
#[cfg(test)]
include!("client_abort_tests.rs");
#[cfg(test)]
include!("outage_cache_tests.rs");
