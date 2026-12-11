use crate::{
    config::{self, Snapshot, Update, ValidationPolicy},
    db::Store,
    logging::Logs,
    metrics::Metrics,
};
use arc_swap::ArcSwap;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};

type DockerApplied = (std::sync::Weak<Snapshot>, [u8; 32]);

pub struct App {
    pub basic_workers: Arc<Semaphore>,
    pub basic_limits: crate::basic_auth::Limits,
    pub active_prometheus: crate::prometheus::Settings,
    pub prometheus_token_hash: arc_swap::ArcSwapOption<String>,
    pub active_administration: crate::settings::Administration,
    pub active_administration_tls_policy: crate::tls::ProtocolPolicy,
    pub active_administration_certificate_files: Option<(String, String)>,
    pub max_inflight: usize,
    pub config: ArcSwap<Snapshot>,
    pub store: Store,
    pub policy: ValidationPolicy,
    /// HTTP/HTTPS frontends that are actually bound right now. Updated by
    /// the listener supervisor after every configuration change.
    pub active_listeners: ArcSwap<Vec<crate::vhost::Listener>>,
    /// Stream hosts in their applied form (bound, or disabled).
    pub active_streams: ArcSwap<Vec<crate::stream::Host>>,
    pub stream_metrics: ArcSwap<HashMap<String, Arc<crate::stream::Metrics>>>,
    /// Listener/stream sockets that could not be applied live.
    pub listener_errors: ArcSwap<Vec<crate::listener_supervisor::ApplyError>>,
    /// Wakes the listener supervisor after a configuration snapshot change.
    pub listener_changes: tokio::sync::Notify,
    pub startup_listeners: (std::net::SocketAddr, Option<std::net::SocketAddr>),
    pub startup_locks: crate::settings::StartupLocks,
    pub auth: Arc<crate::auth::Auth>,
    pub viewer_slots: Arc<Semaphore>,
    pub certificate_slots: Arc<Semaphore>,
    pub cache_invalidation: Arc<crate::cache::MaintenanceGate>,
    pub metrics: Arc<Metrics>,
    pub transform_metrics: Arc<crate::transform::Metrics>,
    pub traffic: Arc<crate::traffic::Analytics>,
    pub cache: Arc<crate::cache::Cache>,
    pub geoip: ArcSwap<crate::geoip::Database>,
    pub rate_limiter: Arc<crate::rate_limit::Limiter>,
    pub acme: Arc<crate::acme::Manager>,
    pub diagnostics: Arc<crate::diagnostics::Diagnostics>,
    pub docker: Arc<crate::docker::Manager>,
    pub logs: Arc<Logs>,
    pub software_update: Arc<crate::update_check::SharedStatus>,
    pub shutdown: tokio_util::sync::CancellationToken,
    pub tunnels: tokio_util::task::TaskTracker,
    pub tunnel_registry: Arc<crate::proxy::websocket::TunnelRegistry>,
    pub websocket_idle_timeout: Duration,
    pub inflight: Arc<Semaphore>,
    pub started: Instant,
    pub header_timeout: Duration,
    pub body_idle_timeout: Duration,
    pub config_file: Mutex<Option<(std::path::PathBuf, external_config::Fingerprint)>>,
    update_lock: Mutex<()>,
    docker_applied: std::sync::Mutex<Option<DockerApplied>>,
    update_slots: Arc<Semaphore>,
}
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.0, Json(json!({"error": self.1}))).into_response();
        if self.0 == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert("retry-after", http::HeaderValue::from_static("60"));
        }
        response
    }
}
#[derive(Debug)]
enum CacheInvalidation {
    None,
    All(u64),
    Scopes(Vec<String>),
}

fn cache_revision(config: &config::Config) -> u64 {
    let mut cache = config.cache.clone();
    cache.memory_preset = None;
    cache.cold_preset = None;
    cache.bypass_query = false;
    cache.bypass_prefixes.clear();
    cache.http_invalidation_allowed_cidrs.clear();
    cache.expose_status = false;
    cache.expose_hits = false;
    cache.expose_cache_status = false;
    cache.expose_resident_age = false;
    cache.expose_only_hits = false;
    cache.expose_detailed_status = false;
    cache.via_header = None;
    let neutral = crate::cache::Settings::default();
    cache.invalidation_concurrency = neutral.invalidation_concurrency;
    cache.invalidation_queue_max = neutral.invalidation_queue_max;
    cache.invalidation_queue_timeout_ms = neutral.invalidation_queue_timeout_ms;
    cache.max_bytes = neutral.max_bytes;
    cache.max_object_bytes = neutral.max_object_bytes;
    cache.max_entries = neutral.max_entries;
    cache.transient_max_bytes = neutral.transient_max_bytes;
    cache.cold_queue_max_bytes = neutral.cold_queue_max_bytes;
    cache.hot_eviction_max_objects = neutral.hot_eviction_max_objects;
    cache.hot_auto_trim_enabled = neutral.hot_auto_trim_enabled;
    cache.hot_auto_trim_after_seconds = neutral.hot_auto_trim_after_seconds;
    cache.hot_auto_trim_target_percent = neutral.hot_auto_trim_target_percent;
    cache.cold_max_bytes = neutral.cold_max_bytes;
    cache.cold_max_entries = neutral.cold_max_entries;
    cache.cold_gc_interval_seconds = neutral.cold_gc_interval_seconds;
    cache.cold_gc_max_delete = neutral.cold_gc_max_delete;
    cache.cold_after_seconds = neutral.cold_after_seconds;
    cache.cold_on_idle = neutral.cold_on_idle;
    cache.cold_max_hot_seconds = neutral.cold_max_hot_seconds;
    cache.cold_on_age = neutral.cold_on_age;
    cache.cold_on_lru = neutral.cold_on_lru;
    cache.cold_on_shutdown = neutral.cold_on_shutdown;
    cache.collapse_enabled = neutral.collapse_enabled;
    cache.collapse_wait_timeout_ms = neutral.collapse_wait_timeout_ms;
    cache.collapse_timeout_fallback = neutral.collapse_timeout_fallback;
    cache.stale_if_error_timeout = neutral.stale_if_error_timeout;
    cache.stale_if_error_connection = neutral.stale_if_error_connection;
    cache.stale_if_error_dns = neutral.stale_if_error_dns;
    cache.stale_if_error_tls = neutral.stale_if_error_tls;
    cache.stale_if_error_statuses = neutral.stale_if_error_statuses;
    cache.proactive_refresh_enabled = neutral.proactive_refresh_enabled;
    cache.proactive_refresh_before_expiry_seconds = neutral.proactive_refresh_before_expiry_seconds;
    cache.proactive_refresh_percent = neutral.proactive_refresh_percent;
    cache.proactive_refresh_max_inflight = neutral.proactive_refresh_max_inflight;
    let mut transform = config.transform.clone();
    transform.preset = None;
    transform.memory_budget_bytes = 0;
    transform.max_inflight = 0;
    let mut web_services = config.web_services.clone();
    for service in &mut web_services {
        service.sendfile = crate::web_server::SendfileMode::Off;
    }
    let legacy = cache_digest(&(
        &cache,
        &transform,
        &config.headers,
        &config.forwarding,
        &web_services,
        &config.php_fpm_profiles,
    ));
    if config.policy.is_empty() {
        legacy
    } else {
        cache_digest(&(legacy, &config.policy))
    }
}

fn cache_digest<T: serde::Serialize>(value: &T) -> u64 {
    let encoded = serde_json::to_vec(value).expect("serializable cache compatibility view");
    let digest = Sha256::digest(encoded);
    u64::from_be_bytes(digest[..8].try_into().expect("sha256 prefix"))
}

fn vhost_cache_revision(vhost: &crate::vhost::Vhost) -> u64 {
    let mut view = vhost.clone();
    view.websockets = false;
    view.websocket_legacy_support = false;
    view.websocket_rfc8441 = false;
    view.websocket_rfc9220 = false;
    view.http2_enabled = true;
    view.http3_enabled = true;
    view.enabled = true;
    view.force_ssl = false;
    view.www_redirect = false;
    view.www_redirect_target = None;
    view.timing_headers = false;
    view.timing_header_names = Default::default();
    view.timing_allow_origin.clear();
    view.backend_header = false;
    view.backend_timing_header = false;
    view.certificate_id = None;
    view.tls_policy = None;
    view.server_header = None;
    view.diagnostic_headers = None;
    view.rate_limit = Default::default();
    view.method_policy = Default::default();
    view.content_type_policy = Default::default();
    view.basic_auth = Default::default();
    view.tinyauth = Default::default();
    view.authelia = Default::default();
    view.authentik = Default::default();
    view.acl = None;
    view.acl_profile_id = None;
    view.user_agent_blocking = Default::default();
    view.proxy_timeouts = Default::default();
    view.security_bypass_cidrs.clear();
    view.frontend.listener_ids.clear();
    view.cache.http_invalidation_allowed_cidrs = None;
    view.cache.expose_only_hits = None;
    view.cache.expose_detailed_status = None;
    view.load_balancing = Default::default();
    for member in &mut view.backends {
        member.weight = 1;
        member.backup = false;
        member.drain = false;
        member.health_check_enabled = true;
        member.health_check = None;
        member.max_concurrent_requests = 0;
        member.queue_timeout_ms = 0;
    }
    cache_digest(&view)
}

fn vhost_cache_revisions(config: &config::Config) -> HashMap<String, u64> {
    config
        .vhosts
        .iter()
        .map(|vhost| (vhost.id.clone(), vhost_cache_revision(vhost)))
        .collect()
}

fn cache_invalidation(previous: &config::Config, next: &config::Config) -> CacheInvalidation {
    let before = cache_revision(previous);
    let after = cache_revision(next);
    if before != after {
        return CacheInvalidation::All(after);
    }
    let old = vhost_cache_revisions(previous);
    let new = vhost_cache_revisions(next);
    let mut changed: Vec<_> = old
        .iter()
        .filter(|(id, revision)| new.get(*id) != Some(*revision))
        .map(|(id, _)| id.clone())
        .collect();
    changed.extend(new.keys().filter(|id| !old.contains_key(*id)).cloned());
    changed.sort();
    changed.dedup();
    if changed.is_empty() {
        CacheInvalidation::None
    } else {
        CacheInvalidation::Scopes(changed)
    }
}
