//! Dedicated read-only scrape endpoint, independent of administrator sessions.
//! Configured labels only: never export request URLs, queries, users or secrets.
include!("prometheus/model.rs");
include!("prometheus/core.rs");
include!("prometheus/traffic.rs");
include!("prometheus/web_php.rs");
include!("prometheus/vhosts_backends.rs");
include!("prometheus/docker_misc.rs");
mod json;
pub use json::{response as json_response, summary_response};

#[cfg(test)]
include!("prometheus/tests.rs");
