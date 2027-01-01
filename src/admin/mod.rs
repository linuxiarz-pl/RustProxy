include!("router.rs");
include!("access.rs");
include!("api_token_access.rs");
include!("redact.rs");
include!("session.rs");
include!("preferences.rs");
include!("dashboard_presets.rs");
include!("metric_views.rs");
include!("status.rs");
include!("local_metrics_api.rs");
include!("local_metrics_entities_api.rs");
include!("local_metrics_series_api.rs");
include!("config_sections.rs");
include!("logging_api.rs");
include!("config_reload.rs");
include!("api_tokens.rs");
include!("file_logs.rs");
include!("file_log_search.rs");
include!("operations.rs");
include!("cache_rules.rs");
include!("policy.rs");
include!("alerts.rs");
include!("certificate_api.rs");
include!("certificates.rs");
include!("tail.rs");

#[cfg(test)]
mod tests;
