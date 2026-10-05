use anyhow::{ensure, Context as _, Result};
use axum::{body::Body, response::Response};
use http::{HeaderMap, HeaderValue};
use http_body_util::{BodyExt, Limited};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use std::time::Duration;

mod css;
mod html;
mod js;
mod json;
mod svg;

const DEFAULT_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_MEMORY_BUDGET_BYTES: usize = 128 * 1024 * 1024;
const DEFAULT_MAX_INFLIGHT: usize = 32;
const TRANSFORM_MEMORY_UNIT_BYTES: usize = 64 * 1024;
static TRANSFORM_MEMORY_IN_USE_BYTES: AtomicUsize = AtomicUsize::new(0);
static TRANSFORM_INFLIGHT: AtomicUsize = AtomicUsize::new(0);
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const ALLOCATOR_TRIM_MIN_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Conservative,
    Recommended,
    Performance,
    Uber,
}

/// Large transformable responses can temporarily own the collected origin body,
/// a decoded buffer and the transformed output at the same time. On glibc, freed
/// pages may remain in malloc arenas for a long time. The systemd unit also caps
/// arena proliferation with `MALLOC_ARENA_MAX=2`; this low-frequency trim handles
/// the large transient buffers without adding a trim syscall to every request.
fn trim_allocator_after_large_transform(released_bytes: usize) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        if released_bytes < ALLOCATOR_TRIM_MIN_BODY_BYTES {
            return;
        }
        static LAST_TRIM_SECONDS: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let previous = LAST_TRIM_SECONDS.load(Ordering::Relaxed);
        if now.saturating_sub(previous) < 30 {
            return;
        }
        if LAST_TRIM_SECONDS
            .compare_exchange(previous, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            unsafe {
                libc::malloc_trim(0);
            }
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = released_bytes;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Global kill switch. Per-vhost opt-in is still required.
    pub enabled: bool,
    /// Last resource profile explicitly selected in the administrator UI. The
    /// numeric limits below are authoritative; this field only preserves UI
    /// intent across reloads.
    pub preset: Option<Preset>,
    pub javascript: bool,
    pub css: bool,
    pub html: bool,
    pub svg: bool,
    pub json: bool,
    /// Optional extension allow-list. Content-Type recognition remains available,
    /// but an extension outside this list is never transformed by extension alone.
    pub extensions: Vec<String>,
    /// Hard aggregation/decode ceiling for transformable static responses.
    pub max_body_bytes: usize,
    /// Process-wide ceiling for estimated temporary response buffers owned by
    /// active transformations. This is a limit, not a pre-allocation.
    pub memory_budget_bytes: usize,
    /// Process-wide number of transformation attempts allowed to own an active
    /// transform slot at the same time. Excess work fails open unchanged.
    pub max_inflight: usize,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: None,
            javascript: true,
            css: true,
            html: false,
            svg: false,
            json: false,
            extensions: vec!["js", "mjs", "cjs", "css", "html", "htm", "svg", "json"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            memory_budget_bytes: DEFAULT_MEMORY_BUDGET_BYTES,
            max_inflight: DEFAULT_MAX_INFLIGHT,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1024..=32 * 1024 * 1024).contains(&self.max_body_bytes),
            "transform.max_body_bytes must be 1 KiB..32 MiB"
        );
        ensure!(
            (1024 * 1024..=2 * 1024 * 1024 * 1024).contains(&self.memory_budget_bytes),
            "transform.memory_budget_bytes must be 1 MiB..2 GiB"
        );
        ensure!(
            (1..=1024).contains(&self.max_inflight),
            "transform.max_inflight must be 1..1024"
        );
        ensure!(
            self.extensions.len() <= 64,
            "at most 64 transform extensions"
        );
        let mut seen = std::collections::HashSet::new();
        for extension in &self.extensions {
            ensure!(
                !extension.is_empty()
                    && extension.len() <= 16
                    && extension.bytes().all(|b| b.is_ascii_alphanumeric()),
                "transform extensions must be 1..16 ASCII letters or numbers without a dot"
            );
            ensure!(
                seen.insert(extension.to_ascii_lowercase()),
                "duplicate transform extension"
            );
        }
        Ok(())
    }
}

/// Per-vhost transformation policy. Unlike cache overrides, transformation is
/// deliberately opt-in per vhost even when the global engine is enabled.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    pub enabled: bool,
    pub javascript: Option<bool>,
    pub css: Option<bool>,
    pub html: Option<bool>,
    pub svg: Option<bool>,
    pub json: Option<bool>,
    pub extensions: Option<Vec<String>>,
}
impl Default for Overrides {
    fn default() -> Self {
        Self {
            enabled: false,
            javascript: None,
            css: None,
            html: None,
            svg: None,
            json: None,
            extensions: None,
        }
    }
}
impl Overrides {
    pub fn resolve(&self, global: &Settings) -> Result<Settings> {
        let mut resolved = global.clone();
        resolved.enabled = global.enabled && self.enabled;
        if let Some(value) = self.javascript {
            resolved.javascript = value;
        }
        if let Some(value) = self.css {
            resolved.css = value;
        }
        if let Some(value) = self.html {
            resolved.html = value;
        }
        if let Some(value) = self.svg {
            resolved.svg = value;
        }
        if let Some(value) = self.json {
            resolved.json = value;
        }
        if let Some(value) = &self.extensions {
            resolved.extensions = value.clone();
        }
        resolved.validate()?;
        Ok(resolved)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Javascript,
    Css,
    Html,
    Svg,
    Json,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Javascript => "javascript",
            Self::Css => "css",
            Self::Html => "html",
            Self::Svg => "svg",
            Self::Json => "json",
        }
    }
}

/// Origin validators are retained separately because transformed bytes receive
/// a RustProxy validator that must never be sent back to the origin.
#[derive(Debug, Clone)]
pub struct OriginValidators {
    pub etag: Option<HeaderValue>,
    pub last_modified: Option<HeaderValue>,
}

#[derive(Debug, Clone, Copy)]
pub struct Applied {
    pub kind: Kind,
    pub original_bytes: usize,
    pub transformed_bytes: usize,
}

/// Internal observability marker for a response which was examined by the
/// transform stage but intentionally left unchanged. Reasons are fixed tokens
/// and never contain request or response data.
#[derive(Debug, Clone, Copy)]
pub struct Skipped {
    pub kind: Option<Kind>,
    pub reason: &'static str,
}

/// Marker restored on responses served from a cached transformed
/// representation. It lets diagnostics distinguish a transformed HIT from an
/// ordinary cached object without re-running the transformer.
#[derive(Debug, Clone, Copy)]
pub struct CachedTransformed;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counters {
    pub examined: u64,
    pub applied: u64,
    pub skipped: u64,
    pub errors: u64,
    pub cache_hits: u64,
    pub original_bytes: u64,
    pub transformed_bytes: u64,
    pub saved_bytes: u64,
    pub duration_us: u64,
    pub by_kind: BTreeMap<String, u64>,
    pub reasons: BTreeMap<String, u64>,
}

impl Counters {
    fn record_applied(&mut self, applied: Applied, elapsed: Duration) {
        self.examined = self.examined.saturating_add(1);
        self.applied = self.applied.saturating_add(1);
        self.duration_us = self
            .duration_us
            .saturating_add(elapsed.as_micros().min(u64::MAX as u128) as u64);
        self.original_bytes = self
            .original_bytes
            .saturating_add(applied.original_bytes as u64);
        self.transformed_bytes = self
            .transformed_bytes
            .saturating_add(applied.transformed_bytes as u64);
        self.saved_bytes = self.saved_bytes.saturating_add(
            applied
                .original_bytes
                .saturating_sub(applied.transformed_bytes) as u64,
        );
        *self
            .by_kind
            .entry(applied.kind.as_str().into())
            .or_default() += 1;
    }

    fn record_skipped(&mut self, skipped: Skipped, elapsed: Duration) {
        self.examined = self.examined.saturating_add(1);
        self.skipped = self.skipped.saturating_add(1);
        self.duration_us = self
            .duration_us
            .saturating_add(elapsed.as_micros().min(u64::MAX as u128) as u64);
        *self.reasons.entry(skipped.reason.into()).or_default() += 1;
    }

    fn record_error(&mut self, elapsed: Duration) {
        self.examined = self.examined.saturating_add(1);
        self.errors = self.errors.saturating_add(1);
        self.duration_us = self
            .duration_us
            .saturating_add(elapsed.as_micros().min(u64::MAX as u128) as u64);
        *self.reasons.entry("body_error".into()).or_default() += 1;
    }

    fn record_cache_hit(&mut self) {
        self.cache_hits = self.cache_hits.saturating_add(1);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScopeCounters {
    pub vhost: String,
    #[serde(flatten)]
    pub counters: Counters,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MetricsView {
    pub total: Counters,
    pub scopes: Vec<ScopeCounters>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ResourceUsage {
    /// Estimated temporary transform bytes currently reserved by active work.
    pub memory_reserved_bytes: usize,
    pub memory_budget_bytes: usize,
    pub inflight: usize,
    pub max_inflight: usize,
}

pub fn resource_usage(settings: &Settings) -> ResourceUsage {
    ResourceUsage {
        memory_reserved_bytes: TRANSFORM_MEMORY_IN_USE_BYTES.load(Ordering::Acquire),
        memory_budget_bytes: settings.memory_budget_bytes,
        inflight: TRANSFORM_INFLIGHT.load(Ordering::Acquire),
        max_inflight: settings.max_inflight,
    }
}

#[derive(Default)]
struct MetricsStore {
    total: Counters,
    scopes: BTreeMap<String, Counters>,
}

#[derive(Default)]
pub struct Metrics {
    inner: Mutex<MetricsStore>,
}

impl Metrics {
    fn with_scope(&self, scope: &str, mut update: impl FnMut(&mut Counters)) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        update(&mut inner.total);
        if inner.scopes.len() < 4096 || inner.scopes.contains_key(scope) {
            update(inner.scopes.entry(scope.to_owned()).or_default());
        }
    }

    pub fn record_response(&self, scope: &str, response: &Response, elapsed: Duration) {
        if let Some(applied) = response.extensions().get::<Applied>().copied() {
            self.with_scope(scope, |counters| counters.record_applied(applied, elapsed));
            return;
        }
        let skipped = response
            .extensions()
            .get::<Skipped>()
            .copied()
            .unwrap_or(Skipped {
                kind: None,
                reason: "not_applied",
            });
        self.with_scope(scope, |counters| counters.record_skipped(skipped, elapsed));
    }

    pub fn record_error(&self, scope: &str, elapsed: Duration) {
        self.with_scope(scope, |counters| counters.record_error(elapsed));
    }

    pub fn record_cache_hit(&self, scope: &str) {
        self.with_scope(scope, Counters::record_cache_hit);
    }

    pub fn total(&self) -> Counters {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total
            .clone()
    }

    pub fn view(&self) -> MetricsView {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        MetricsView {
            total: inner.total.clone(),
            scopes: inner
                .scopes
                .iter()
                .map(|(vhost, counters)| ScopeCounters {
                    vhost: vhost.clone(),
                    counters: counters.clone(),
                })
                .collect(),
        }
    }
}

/// Marks a response whose upstream content-negotiation dimension has been
/// normalized to the identity representation. The shared cache can therefore
/// ignore origin `Vary: Accept-Encoding`; downstream compression recreates the
/// client-specific encoding after the cache lookup.
#[derive(Debug, Clone, Copy)]
pub struct CanonicalIdentity;
