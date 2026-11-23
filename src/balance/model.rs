use crate::{config::CompiledBackend, vhost::PoolMember};
use anyhow::{ensure, Result};
use axum::body::Body;
use http::{HeaderMap, HeaderValue, Request};
use rand::{distr::Alphanumeric, RngExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    net::IpAddr,
    sync::{
        atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, Weak,
    },
    time::{Duration, Instant},
};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Algorithm {
    RoundRobin,
    #[default]
    LeastConnections,
    LeastTraffic,
    Adaptive,
    IpHash,
    /// Consistent (rendezvous) hash of a request attribute selected by [`HashSettings`].
    Hash,
    /// Power of two random choices: two random members, the less loaded one wins.
    Random,
}
impl Algorithm {
    /// Algorithms usable when a hash key is missing from a request.
    pub fn valid_hash_fallback(self) -> bool {
        matches!(
            self,
            Self::RoundRobin | Self::LeastConnections | Self::LeastTraffic | Self::Adaptive | Self::Random
        )
    }
}
/// Request attribute used as the key of the `hash` algorithm.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashSource {
    /// Request path without the query string (HAProxy `balance hash path` / `balance uri`).
    #[default]
    Path,
    /// Path and query string (HAProxy `balance uri whole`).
    Uri,
    /// Request host name without the port.
    Host,
    /// Client address as seen by RustProxy (same input as `ip_hash`).
    Ip,
    /// Value of one request header (`name`).
    Header,
    /// Value of one request cookie (`name`).
    Cookie,
    /// Value of one query string parameter (`name`).
    Query,
}
impl HashSource {
    pub fn needs_name(self) -> bool {
        matches!(self, Self::Header | Self::Cookie | Self::Query)
    }
}
fn default_hash_fallback() -> Algorithm {
    Algorithm::RoundRobin
}
/// Settings of the `hash` algorithm. Hashing is always consistent: members are ranked
/// with weighted rendezvous hashing, so adding, removing or ejecting a member only moves
/// the keys that belong to that member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HashSettings {
    pub source: HashSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Number of leading path directories to hash; 0 hashes the whole path.
    pub path_depth: u8,
    pub ignore_case: bool,
    /// Consistent hashing with bounded loads (percent of the average load per member);
    /// 0 disables the bound, otherwise 101..=1000.
    pub balance_factor: u16,
    /// Algorithm used when the request has no value for the key.
    #[serde(default = "default_hash_fallback")]
    pub fallback: Algorithm,
}
impl Default for HashSettings {
    fn default() -> Self {
        Self {
            source: HashSource::Path,
            name: None,
            path_depth: 0,
            ignore_case: false,
            balance_factor: 0,
            fallback: default_hash_fallback(),
        }
    }
}
impl HashSettings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if self.source.needs_name() {
            let name = self.name.as_deref().unwrap_or("");
            ensure!(
                !name.is_empty() && name.len() <= 128,
                "hash key name is required for header, cookie and query keys (1..128 characters)"
            );
            if self.source == HashSource::Header {
                ensure!(
                    http::HeaderName::from_bytes(name.as_bytes()).is_ok(),
                    "hash header name is not a valid HTTP header name"
                );
            } else {
                ensure!(
                    name.bytes()
                        .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b'=' | b'&' | b',')),
                    "hash cookie/query name must be printable ASCII without ; = & or ,"
                );
            }
        } else {
            ensure!(
                self.name.as_deref().is_none_or(str::is_empty),
                "hash key name is only used with header, cookie and query keys"
            );
        }
        ensure!(self.path_depth <= 32, "hash path_depth must be 0..32");
        ensure!(
            self.balance_factor == 0 || (101..=1000).contains(&self.balance_factor),
            "hash balance_factor must be 0 (off) or 101..1000"
        );
        ensure!(
            self.fallback.valid_hash_fallback(),
            "hash fallback must be round_robin, least_connections, least_traffic, adaptive or random"
        );
        Ok(())
    }
    /// Extracts the hash key for a request; `None` when the request has no value.
    pub fn key(&self, peer: IpAddr, headers: &HeaderMap, uri: Option<&http::Uri>) -> Option<String> {
        let raw: String = match self.source {
            HashSource::Ip => return Some(crate::vhost::canonical_ip(peer).to_string()),
            HashSource::Path => {
                let path = uri.map(http::Uri::path).filter(|p| !p.is_empty())?;
                limit_path_depth(path, self.path_depth).to_owned()
            }
            HashSource::Uri => {
                let uri = uri?;
                let path = limit_path_depth(uri.path(), self.path_depth);
                match uri.query() {
                    Some(query) => format!("{path}?{query}"),
                    None => path.to_owned(),
                }
            }
            HashSource::Host => {
                let host = uri
                    .and_then(http::Uri::host)
                    .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_owned())
                    .or_else(|| {
                        headers
                            .get(http::header::HOST)
                            .and_then(|v| v.to_str().ok())
                            .map(|v| strip_port(v).to_owned())
                    })?;
                let host = host.trim_end_matches('.').to_ascii_lowercase();
                if host.is_empty() {
                    return None;
                }
                return Some(host);
            }
            HashSource::Header => {
                let name = self.name.as_deref()?;
                let values: Vec<&str> = headers
                    .get_all(name)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .map(str::trim)
                    .collect();
                let joined = values.join(",");
                if joined.is_empty() {
                    return None;
                }
                joined
            }
            HashSource::Cookie => {
                let name = self.name.as_deref()?;
                headers
                    .get_all(http::header::COOKIE)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .flat_map(|v| v.split(';'))
                    .filter_map(|pair| pair.trim().split_once('='))
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v.trim().to_owned())
                    .filter(|v| !v.is_empty())?
            }
            HashSource::Query => {
                let name = self.name.as_deref()?;
                uri?.query()?
                    .split('&')
                    .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v.to_owned())
                    .filter(|v| !v.is_empty())?
            }
        };
        Some(if self.ignore_case {
            raw.to_lowercase()
        } else {
            raw
        })
    }
}
fn strip_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split_once(']').map_or(host, |(inner, _)| inner);
    }
    match host.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}
/// Keeps the first `depth` directories of a path (`/a/b/c.mp3`, depth 2 → `/a/b`).
fn limit_path_depth(path: &str, depth: u8) -> &str {
    if depth == 0 {
        return path;
    }
    let mut seen = 0u8;
    for (index, byte) in path.bytes().enumerate() {
        if byte == b'/' && index > 0 {
            seen += 1;
            if seen == depth {
                return &path[..index];
            }
        }
    }
    path
}
/// Rendezvous score of one member for a key; the lowest score wins.
pub(crate) fn rendezvous_score(pool_id: &str, key: &str, member_id: &str, weight: u16) -> f64 {
    let mut hash = Sha256::new();
    hash.update(pool_id.as_bytes());
    hash.update(b"|");
    hash.update(key.as_bytes());
    hash.update(b"|");
    hash.update(member_id.as_bytes());
    let digest = hash.finalize();
    let n = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]);
    let unit = (n as f64 + 1.0) / (u64::MAX as f64 + 2.0);
    -unit.max(f64::MIN_POSITIVE).ln() / f64::from(weight.max(1))
}
/// Per-location balancing override: the location uses its own algorithm over its
/// backend group while sharing health state with the vhost pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RouteBalancing {
    pub algorithm: Algorithm,
    #[serde(skip_serializing_if = "HashSettings::is_default")]
    pub hash: HashSettings,
    pub sticky: StickyMode,
}
impl Default for RouteBalancing {
    fn default() -> Self {
        Self {
            algorithm: Algorithm::Hash,
            hash: HashSettings::default(),
            sticky: StickyMode::Off,
        }
    }
}
impl RouteBalancing {
    pub fn validate(&self) -> Result<()> {
        self.hash.validate()
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthMode {
    Off,
    #[default]
    Tcp,
    Http,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StickyMode {
    #[default]
    Off,
    Cookie,
    IpHash,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keepalive {
    pub enabled: bool,
    pub idle_timeout_seconds: u64,
    pub max_idle_per_host: usize,
    pub tcp_keepalive_seconds: u64,
    pub pool_recycle_requests: u64,
    pub pool_recycle_seconds: u64,
    pub http1_max_buffer_bytes: usize,
}
impl Default for Keepalive {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_timeout_seconds: 30,
            max_idle_per_host: 64,
            tcp_keepalive_seconds: 30,
            pool_recycle_requests: 25_000,
            pool_recycle_seconds: 3_600,
            http1_max_buffer_bytes: 131_072,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetryPolicy {
    pub max_retries: u8,
    pub retry_connect_errors: bool,
    pub retry_timeouts: bool,
    pub retry_statuses: Vec<u16>,
}
impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 1,
            retry_connect_errors: true,
            retry_timeouts: true,
            retry_statuses: vec![502, 503, 504],
        }
    }
}
impl RetryPolicy {
    pub fn retries_status(&self, status: u16) -> bool {
        self.max_retries > 0 && self.retry_statuses.contains(&status)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HealthCheck {
    pub mode: HealthMode,
    pub path: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub expect_body: Option<String>,
    pub interval_ms: u64,
    pub timeout_ms: u64,
    pub slow_response_ms: u64,
    pub fall: u16,
    pub rise: u16,
    pub expected_status_min: u16,
    pub expected_status_max: u16,
}
impl Default for HealthCheck {
    fn default() -> Self {
        Self {
            mode: HealthMode::Tcp,
            path: "/".into(),
            host: None,
            port: None,
            expect_body: None,
            interval_ms: 5000,
            timeout_ms: 2000,
            slow_response_ms: 1500,
            fall: 3,
            rise: 2,
            expected_status_min: 200,
            expected_status_max: 399,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PassiveHealth {
    pub enabled: bool,
    pub count_connect_errors: bool,
    pub count_timeouts: bool,
    pub count_io_errors: bool,
    pub count_http_5xx: bool,
    pub count_slow_responses: bool,
    pub fall: Option<u16>,
    pub rise: Option<u16>,
}
impl Default for PassiveHealth {
    fn default() -> Self {
        Self {
            enabled: false,
            count_connect_errors: true,
            count_timeouts: true,
            count_io_errors: true,
            count_http_5xx: true,
            count_slow_responses: false,
            fall: None,
            rise: None,
        }
    }
}
impl PassiveHealth {
    fn fall(&self, active: &HealthCheck) -> u16 {
        self.fall.unwrap_or(active.fall)
    }
    fn rise(&self, active: &HealthCheck) -> u16 {
        self.rise.unwrap_or(active.rise)
    }
    fn counts(&self, reason: &str) -> bool {
        match reason {
            "connect_error" => self.count_connect_errors,
            "timeout" => self.count_timeouts,
            "io_error" => self.count_io_errors,
            "http_5xx" => self.count_http_5xx,
            "slow_response" => self.count_slow_responses,
            _ => false,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sticky {
    pub mode: StickyMode,
    pub cookie_name: Option<String>,
    pub ttl_seconds: u64,
}
impl Default for Sticky {
    fn default() -> Self {
        Self {
            mode: StickyMode::Off,
            cookie_name: None,
            ttl_seconds: 3600,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub algorithm: Algorithm,
    pub health_check: HealthCheck,
    pub passive_health: PassiveHealth,
    pub keepalive: Keepalive,
    pub retry: RetryPolicy,
    pub sticky: Sticky,
    pub slow_start_seconds: u64,
    #[serde(skip_serializing_if = "HashSettings::is_default")]
    pub hash: HashSettings,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            algorithm: Algorithm::default(),
            health_check: HealthCheck::default(),
            passive_health: PassiveHealth::default(),
            keepalive: Keepalive::default(),
            retry: RetryPolicy::default(),
            sticky: Sticky::default(),
            slow_start_seconds: 10,
            hash: HashSettings::default(),
        }
    }
}
impl Settings {
    pub fn health_for(&self, member: &PoolMember) -> HealthCheck {
        let mut health = member
            .health_check
            .clone()
            .unwrap_or_else(|| self.health_check.clone());
        if health.host.is_none() && health.mode == HealthMode::Http {
            health.host = self.health_check.host.clone();
        }
        if !member.health_check_enabled {
            health.mode = HealthMode::Off;
        }
        health
    }
    pub fn passive_for(&self, member: &PoolMember) -> PassiveHealth {
        let mut passive = self.passive_health.clone();
        if !member.health_check_enabled {
            passive.enabled = false;
        }
        passive
    }
    pub fn validate(&self) -> Result<()> {
        self.hash.validate()?;
        let h = &self.health_check;
        let k = &self.keepalive;
        ensure!(
            (250..=300_000).contains(&h.interval_ms),
            "health interval_ms must be 250..300000"
        );
        ensure!(
            (50..=60_000).contains(&h.timeout_ms) && h.timeout_ms <= h.interval_ms,
            "health timeout_ms must be 50..60000 and <= interval_ms"
        );
        ensure!(
            h.slow_response_ms <= h.timeout_ms,
            "slow_response_ms must be 0 (off) or <= timeout_ms"
        );
        ensure!(
            (1..=20).contains(&h.fall) && (1..=20).contains(&h.rise),
            "health fall/rise must be 1..20"
        );
        ensure!(
            h.expected_status_min >= 100
                && h.expected_status_max <= 599
                && h.expected_status_min <= h.expected_status_max,
            "invalid health HTTP status range"
        );
        ensure!(
            h.path.starts_with('/')
                && !h.path.starts_with("//")
                && h.path.len() <= 1024
                && !h.path.contains('#')
                && !h.path.bytes().any(|b| b <= 32 || b == 127),
            "invalid health HTTP path"
        );
        ensure!(h.port != Some(0), "health check port must be 1..65535");
        if let Some(expected) = &h.expect_body {
            ensure!(
                !expected.is_empty() && expected.len() <= 256 && !expected.chars().any(char::is_control),
                "health check expected body text must be 1..256 printable characters"
            );
        }
        if let Some(host) = &h.host {
            crate::config::request_host(host)?;
            let _: HeaderValue = host.parse()?;
        }
        if let Some(fall) = self.passive_health.fall {
            ensure!(
                (1..=20).contains(&fall),
                "passive health fall must be 1..20"
            );
        }
        if let Some(rise) = self.passive_health.rise {
            ensure!(
                (1..=20).contains(&rise),
                "passive health rise must be 1..20"
            );
        }
        ensure!(
            (1..=3600).contains(&k.idle_timeout_seconds)
                && (1..=3600).contains(&k.tcp_keepalive_seconds)
                && (1..=64).contains(&k.max_idle_per_host)
                && (k.pool_recycle_requests == 0
                    || (1_000..=10_000_000).contains(&k.pool_recycle_requests))
                && (k.pool_recycle_seconds == 0
                    || (60..=604_800).contains(&k.pool_recycle_seconds))
                && (8_192..=1_048_576).contains(&k.http1_max_buffer_bytes),
            "invalid keepalive limits"
        );
        ensure!(
            self.retry.max_retries <= 3,
            "retry max_retries must be 0..3"
        );
        ensure!(
            self.retry.retry_statuses.len() <= 8
                && self
                    .retry
                    .retry_statuses
                    .iter()
                    .all(|status| (500..=599).contains(status)),
            "retry_statuses must contain at most 8 HTTP 5xx status codes"
        );
        ensure!(
            self.slow_start_seconds <= 300,
            "slow_start_seconds must be 0..300"
        );
        ensure!(
            (60..=604_800).contains(&self.sticky.ttl_seconds),
            "sticky ttl_seconds must be 60..604800"
        );
        if let Some(name) = &self.sticky.cookie_name {
            ensure!(!name.is_empty() && name.len() <= 96 && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-')),
                "affinity cookie name must use 1..96 ASCII letters, numbers, underscores or hyphens");
            ensure!(
                !name.eq_ignore_ascii_case(crate::auth::COOKIE_NAME),
                "affinity cannot use the administrator session cookie name"
            );
        }
        Ok(())
    }
}
#[derive(Debug)]
struct Health {
    healthy: bool,
    active_healthy: bool,
    passive_healthy: bool,
    checked: bool,
    failures: u16,
    passive_failures: u16,
    successes: u16,
    passive_successes: u16,
    next_probe: Instant,
    probing: bool,
    healthy_since: Instant,
    result: &'static str,
    passive_result: &'static str,
    last_probe_ms: u64,
    latency_us: u64,
    ewma_us: u64,
    transitions: u64,
    unhealthy_source: &'static str,
    unhealthy_reason: &'static str,
    active_unhealthy_source: &'static str,
    active_unhealthy_reason: &'static str,
    passive_unhealthy_source: &'static str,
    passive_unhealthy_reason: &'static str,
    passive_first_failure: Option<FailureObservation>,
    active_first_failure: Option<FailureObservation>,
    passive_probe_successes: u16,
    passive_ejected_at: Option<Instant>,
    passive_cooldown: Duration,
    last_io_counted_at: Option<Instant>,
}

#[derive(Debug)]
struct Traffic {
    at: Instant,
    total: u64,
    rate: f64,
}
#[derive(Debug, Clone)]
struct FailureObservation {
    at_ms: u64,
    class: &'static str,
    detail: String,
}
impl Default for FailureObservation {
    fn default() -> Self {
        Self {
            at_ms: 0,
            class: "none",
            detail: String::new(),
        }
    }
}
#[derive(Debug)]
pub struct BackendState {
    healthy_cached: AtomicBool,
    health: Mutex<Health>,
    traffic: Mutex<Traffic>,
    last_failure: Mutex<FailureObservation>,
    pub active: AtomicU64,
    pub requests: AtomicU64,
    pub errors: AtomicU64,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    pub last_status: AtomicU16,
    pub active_health_failures_total: AtomicU64,
    pub passive_health_failures_total: AtomicU64,
    pub http_5xx_total: AtomicU64,
    pub timeouts_total: AtomicU64,
    pub connect_errors_total: AtomicU64,
    pub io_errors_total: AtomicU64,
    pub slow_responses_total: AtomicU64,
    pub retry_attempts_total: AtomicU64,
    pub retry_successes_total: AtomicU64,
    pub capacity_rejections_total: AtomicU64,
    pub queue_timeouts_total: AtomicU64,
    pub dns_errors_total: AtomicU64,
    pub tls_errors_total: AtomicU64,
    pub response_header_timeouts_total: AtomicU64,
    pub read_timeouts_total: AtomicU64,
    pub send_timeouts_total: AtomicU64,
    pub last_ejected_ms: AtomicU64,
    pub last_recovered_ms: AtomicU64,
}
