//! Local control plane. Never mounted on the public proxy listener.

include!("router.rs");
include!("access.rs");
include!("api_token_access.rs");
include!("session.rs");
include!("preferences.rs");
include!("dashboard_presets.rs");
include!("status.rs");
include!("logging_api.rs");
include!("config_reload.rs");
include!("api_tokens.rs");
include!("file_logs.rs");
include!("file_log_search.rs");
include!("operations.rs");
include!("certificate_api.rs");
include!("certificates.rs");
include!("tail.rs");

#[cfg(test)]
include!("tests.rs");
