use super::{
    inline_h1::{InlineError, InlinePool, UpstreamBody},
    public_roots, roots, AddressPolicy, BackendCertificateVerificationDisabled, TimedConnector,
    CONNECT_TIMEOUT,
};
use crate::config::{Backend, UpstreamProtocol};
use anyhow::{Context, Result};
use arc_swap::ArcSwap;
use axum::body::Body;
use http::{Method, Request, Response, Version};
use http_body::Body as _;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{
    client::legacy::{Client, Error as ClientError},
    rt::{TokioExecutor, TokioTimer},
};
use rustls::ClientConfig;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};

pub fn is_graceful_h2_goaway(error: &(dyn std::error::Error + 'static)) -> bool {
    let chain = format!("{error:?}");
    chain.contains("GoAway(") && chain.contains("NO_ERROR") && chain.contains("Remote")
}

/// Failure of an upstream request, from either transport.
pub enum UpstreamError {
    Pooled(ClientError),
    Inline(InlineError),
}
impl UpstreamError {
    pub fn is_connect(&self) -> bool {
        match self {
            Self::Pooled(error) => error.is_connect(),
            Self::Inline(error) => matches!(error, InlineError::Connect(_)),
        }
    }
    fn inner(&self) -> &(dyn std::error::Error + 'static) {
        match self {
            Self::Pooled(error) => error,
            Self::Inline(error) => error,
        }
    }
}
impl std::fmt::Debug for UpstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.inner(), f)
    }
}
impl std::fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.inner(), f)
    }
}
impl std::error::Error for UpstreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.inner().source()
    }
}

/// One generation of upstream connections. Rotation replaces both pools together.
struct RawProxyClient {
    pooled: PooledClient,
    /// Present for backends that only speak HTTP/1 and keep connections alive.
    inline: Option<Arc<InlinePool>>,
}

/// Whether the inline transport can send this request. Request bodies, upgrades and unusual
/// targets need the pooled client.
fn inline_eligible(request: &Request<Body>) -> bool {
    let headers = request.headers();
    request.body().is_end_stream()
        && matches!(*request.method(), Method::GET | Method::HEAD)
        && matches!(request.version(), Version::HTTP_10 | Version::HTTP_11)
        && request.uri().path_and_query().is_some()
        && headers.contains_key(http::header::HOST)
        && !headers.contains_key(http::header::UPGRADE)
        && !headers.contains_key(http::header::CONTENT_LENGTH)
        && !headers.contains_key(http::header::TRANSFER_ENCODING)
}

static MONOTONIC_START: OnceLock<Instant> = OnceLock::new();
type PooledClient = Client<super::TimedConnector, Body>;

fn monotonic_millis() -> u64 {
    MONOTONIC_START
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

#[derive(Clone, PartialEq, Eq)]
struct ClientFactory {
    backend: Backend,
    policy: AddressPolicy,
    websocket: bool,
    keepalive: crate::balance::Keepalive,
    timeout: Duration,
}

struct RotatingClient {
    current: ArcSwap<RawProxyClient>,
    factory: ClientFactory,
    generation: AtomicU64,
    generation_requests: AtomicU64,
    generation_started_ms: AtomicU64,
    rotations: AtomicU64,
    rotating: AtomicBool,
    observed_version: AtomicU64,
    observed_at_ms: AtomicU64,
    observed_h1: AtomicU64,
    observed_h2: AtomicU64,
    graceful_goaway_at_ms: AtomicU64,
}

#[derive(Clone)]
pub struct ProxyClient {
    inner: Arc<RotatingClient>,
}

#[derive(Debug, Clone, Copy)]
pub struct ClientRotationStats {
    pub generation: u64,
    pub generation_requests: u64,
    pub generation_age_seconds: u64,
    pub rotations: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpstreamProtocolStats {
    pub last_version: Option<&'static str>,
    pub observed_at_ms: u64,
    pub http1_responses: u64,
    pub http2_responses: u64,
}

impl std::fmt::Debug for ProxyClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProxyClient")
            .field("rotation", &self.rotation_stats())
            .finish_non_exhaustive()
    }
}

impl ProxyClient {
    pub fn built_with(
        &self,
        backend: &Backend,
        policy: &AddressPolicy,
        websocket: bool,
        keepalive: &crate::balance::Keepalive,
        timeout: Duration,
    ) -> bool {
        let factory = &self.inner.factory;
        factory.websocket == websocket
            && factory.timeout == timeout
            && factory.backend == *backend
            && factory.policy == *policy
            && factory.keepalive == *keepalive
    }

    fn new(current: RawProxyClient, factory: ClientFactory) -> Self {
        Self {
            inner: Arc::new(RotatingClient {
                current: ArcSwap::from_pointee(current),
                factory,
                generation: AtomicU64::new(0),
                generation_requests: AtomicU64::new(0),
                generation_started_ms: AtomicU64::new(monotonic_millis()),
                rotations: AtomicU64::new(0),
                rotating: AtomicBool::new(false),
                observed_version: AtomicU64::new(0),
                observed_at_ms: AtomicU64::new(0),
                observed_h1: AtomicU64::new(0),
                observed_h2: AtomicU64::new(0),
                graceful_goaway_at_ms: AtomicU64::new(0),
            }),
        }
    }

    pub async fn request(
        &self,
        request: Request<Body>,
    ) -> Result<Response<UpstreamBody>, UpstreamError> {
        let client = self.inner.client_for_request();
        if let Some(pool) = &client.inline {
            if inline_eligible(&request) {
                let response = pool.request(request).await.map_err(UpstreamError::Inline)?;
                self.inner.observe_protocol(response.version());
                return Ok(response);
            }
        }
        let generation = self.inner.generation.load(Ordering::Acquire);
        // Boxed: the pooled client's future is large and most requests do not use it.
        let response = Box::pin(client.pooled.request(request))
            .await
            .map(|response| response.map(UpstreamBody::Pooled))
            .map_err(UpstreamError::Pooled);
        match &response {
            Ok(value) => self.inner.observe_protocol(value.version()),
            Err(error) if is_graceful_h2_goaway(error) => {
                self.note_graceful_goaway(generation);
            }
            Err(_) => {}
        }
        response
    }

    /// Whether GET and HEAD requests to this backend use the inline transport.
    pub(crate) fn has_inline_transport(&self) -> bool {
        self.inner.current.load().inline.is_some()
    }

    /// Sends a serialized request over the inline transport; `None` when this backend does not
    /// use it. `replay`: the request is safe to repeat.
    pub(crate) async fn exchange_head(
        &self,
        head: &[u8],
        head_request: bool,
        replay: bool,
    ) -> Option<Result<Response<UpstreamBody>, UpstreamError>> {
        let client = self.inner.client_for_request();
        let pool = client.inline.as_ref()?;
        let response = pool.exchange(head, head_request, replay).await;
        if let Ok(response) = &response {
            self.inner.observe_protocol(response.version());
        }
        Some(response.map_err(UpstreamError::Inline))
    }

    #[cfg(test)]
    pub(super) fn inline_pool(&self) -> Option<Arc<InlinePool>> {
        self.inner.current.load().inline.clone()
    }

    pub fn note_graceful_goaway(&self, generation: u64) {
        self.inner
            .graceful_goaway_at_ms
            .store(monotonic_millis().saturating_add(1), Ordering::Release);
        self.inner.rotate(generation, "h2_goaway_no_error", false);
    }

    pub fn recently_saw_graceful_goaway(&self) -> bool {
        let at = self.inner.graceful_goaway_at_ms.load(Ordering::Acquire);
        at != 0 && monotonic_millis().saturating_add(1).saturating_sub(at) <= 1_000
    }

    pub fn protocol_stats(&self) -> UpstreamProtocolStats {
        self.inner.protocol_stats()
    }

    pub fn rotation_stats(&self) -> ClientRotationStats {
        self.inner.stats()
    }

    pub(crate) fn reusable_with(&self, other: &Self) -> bool {
        self.inner.factory == other.inner.factory
    }

    pub(crate) fn maintain_rotation(&self) {
        self.inner.maintain_rotation();
    }
}

impl RotatingClient {
    fn observe_protocol(&self, version: Version) {
        let code = match version {
            Version::HTTP_2 => 2,
            Version::HTTP_10 | Version::HTTP_11 => 1,
            _ => return,
        };
        if code == 2 {
            self.observed_h2.fetch_add(1, Ordering::Relaxed);
        } else {
            self.observed_h1.fetch_add(1, Ordering::Relaxed);
        }
        self.observed_version.store(code, Ordering::Relaxed);
        self.observed_at_ms
            .store(crate::logging::now_ms(), Ordering::Relaxed);
    }

    fn protocol_stats(&self) -> UpstreamProtocolStats {
        UpstreamProtocolStats {
            last_version: match self.observed_version.load(Ordering::Relaxed) {
                1 => Some("h1"),
                2 => Some("h2"),
                _ => None,
            },
            observed_at_ms: self.observed_at_ms.load(Ordering::Relaxed),
            http1_responses: self.observed_h1.load(Ordering::Relaxed),
            http2_responses: self.observed_h2.load(Ordering::Relaxed),
        }
    }

    fn stats(&self) -> ClientRotationStats {
        let now = monotonic_millis();
        ClientRotationStats {
            generation: self.generation.load(Ordering::Relaxed),
            generation_requests: self.generation_requests.load(Ordering::Relaxed),
            generation_age_seconds: now
                .saturating_sub(self.generation_started_ms.load(Ordering::Relaxed))
                / 1_000,
            rotations: self.rotations.load(Ordering::Relaxed),
        }
    }

    fn client_for_request(&self) -> Arc<RawProxyClient> {
        let observed_generation = self.generation.load(Ordering::Acquire);
        let requests = self
            .generation_requests
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let now = monotonic_millis();
        let age_ms = now.saturating_sub(self.generation_started_ms.load(Ordering::Relaxed));
        let request_due = self.factory.keepalive.pool_recycle_requests > 0
            && requests > self.factory.keepalive.pool_recycle_requests;
        let age_due = self.factory.keepalive.pool_recycle_seconds > 0
            && age_ms
                >= self
                    .factory
                    .keepalive
                    .pool_recycle_seconds
                    .saturating_mul(1_000);
        if request_due || age_due {
            self.rotate(
                observed_generation,
                if request_due { "requests" } else { "age" },
                true,
            );
        }
        self.current.load_full()
    }

    fn maintain_rotation(&self) {
        self.maintain_rotation_at(monotonic_millis());
    }

    fn maintain_rotation_at(&self, now_ms: u64) {
        let recycle_seconds = self.factory.keepalive.pool_recycle_seconds;
        if recycle_seconds == 0 {
            return;
        }
        let age_ms = now_ms.saturating_sub(self.generation_started_ms.load(Ordering::Relaxed));
        if age_ms >= recycle_seconds.saturating_mul(1_000) {
            self.rotate(self.generation.load(Ordering::Acquire), "age", false);
        }
    }

    fn rotate(&self, observed_generation: u64, reason: &'static str, triggering_request: bool) {
        if self.generation.load(Ordering::Acquire) != observed_generation
            || self
                .rotating
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        if self.generation.load(Ordering::Acquire) != observed_generation {
            self.rotating.store(false, Ordering::Release);
            return;
        }

        match build_raw_client(&self.factory) {
            Ok(client) => {
                let next_generation = observed_generation.saturating_add(1);
                self.current.store(Arc::new(client));
                self.generation_requests
                    .store(if triggering_request { 1 } else { 0 }, Ordering::Relaxed);
                self.generation_started_ms
                    .store(monotonic_millis(), Ordering::Relaxed);
                self.generation.store(next_generation, Ordering::Release);
                self.rotations.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(
                    backend = %self.factory.backend.id,
                    generation = next_generation,
                    reason,
                    "recycled upstream client pool"
                );
            }
            Err(error) => {
                self.generation_requests.store(0, Ordering::Relaxed);
                self.generation_started_ms
                    .store(monotonic_millis(), Ordering::Relaxed);
                tracing::warn!(
                    backend = %self.factory.backend.id,
                    error = %error,
                    "could not recycle upstream client pool; keeping current generation"
                );
            }
        }
        self.rotating.store(false, Ordering::Release);
    }
}

pub fn client(backend: &Backend, policy: AddressPolicy, websocket: bool) -> Result<ProxyClient> {
    client_with_keepalive(
        backend,
        policy,
        websocket,
        &crate::balance::Keepalive::default(),
    )
}

pub fn client_with_keepalive(
    backend: &Backend,
    policy: AddressPolicy,
    websocket: bool,
    keepalive: &crate::balance::Keepalive,
) -> Result<ProxyClient> {
    client_with_timeout(backend, policy, websocket, keepalive, CONNECT_TIMEOUT)
}

pub fn client_with_timeout(
    backend: &Backend,
    policy: AddressPolicy,
    websocket: bool,
    keepalive: &crate::balance::Keepalive,
    timeout: Duration,
) -> Result<ProxyClient> {
    let factory = ClientFactory {
        backend: backend.clone(),
        policy,
        websocket,
        keepalive: keepalive.clone(),
        timeout,
    };
    let current = build_raw_client(&factory)?;
    Ok(ProxyClient::new(current, factory))
}

fn build_raw_client(factory: &ClientFactory) -> Result<RawProxyClient> {
    let backend = &factory.backend;
    let policy = &factory.policy;
    let websocket = factory.websocket;
    let keepalive = &factory.keepalive;
    let timeout = factory.timeout;
    let is_https = url::Url::parse(&backend.url)?.scheme() == "https";
    let protocol = if websocket || backend.proxy_protocol.is_some() {
        UpstreamProtocol::Http1
    } else if is_https && backend.protocol == UpstreamProtocol::Http2 {
        UpstreamProtocol::Auto
    } else {
        backend.protocol
    };
    let provider = Arc::new(crate::tls::ring_provider());
    let trust_roots = if backend.tls_verify {
        roots(backend)?
    } else {
        public_roots()
    };
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(trust_roots)
        .with_no_client_auth();
    if !backend.tls_verify {
        let supported_schemes = provider
            .signature_verification_algorithms
            .supported_schemes();
        config.dangerous().set_certificate_verifier(Arc::new(
            BackendCertificateVerificationDisabled { supported_schemes },
        ));
    }
    let connect_host = if backend.tls_server_name.is_some() {
        Some(
            url::Url::parse(&backend.url)?
                .host_str()
                .context("backend host missing")?
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned(),
        )
    } else {
        None
    };
    let mut http = hyper_util::client::legacy::connect::HttpConnector::new_with_resolver(
        super::GuardedResolver {
            policy: policy.clone(),
            connect_host,
        },
    );
    http.enforce_http(false);
    http.set_connect_timeout(Some(timeout));
    http.set_nodelay(true);
    http.set_keepalive(
        keepalive
            .enabled
            .then_some(Duration::from_secs(keepalive.tcp_keepalive_seconds)),
    );
    let http = super::HeaderConnector {
        inner: http,
        version: backend.proxy_protocol,
    };
    // A connection with this header belongs to one client, so it carries one request.
    let reuse = keepalive.enabled && backend.proxy_protocol.is_none();
    let builder = HttpsConnectorBuilder::new()
        .with_tls_config(config)
        .https_or_http();
    let protocol = if !is_https && protocol == UpstreamProtocol::Auto {
        UpstreamProtocol::Http1
    } else {
        protocol
    };
    let inner = match protocol {
        UpstreamProtocol::Http1 => builder.enable_http1().wrap_connector(http),
        UpstreamProtocol::Http2 | UpstreamProtocol::H2 => {
            builder.enable_http2().wrap_connector(http)
        }
        UpstreamProtocol::Auto => builder.enable_http1().enable_http2().wrap_connector(http),
    };
    let mut builder = Client::builder(TokioExecutor::new());
    builder
        .http1_title_case_headers(true)
        .http1_max_buf_size(keepalive.http1_max_buffer_bytes)
        .pool_timer(TokioTimer::new())
        .pool_idle_timeout(Duration::from_secs(keepalive.idle_timeout_seconds))
        .pool_max_idle_per_host(if reuse {
            keepalive.max_idle_per_host
        } else {
            0
        })
        .retry_canceled_requests(false)
        .http2_only(matches!(
            protocol,
            UpstreamProtocol::Http2 | UpstreamProtocol::H2
        ))
        .timer(TokioTimer::new())
        .http2_keep_alive_interval(
            keepalive
                .enabled
                .then_some(Duration::from_secs(keepalive.tcp_keepalive_seconds)),
        )
        .http2_keep_alive_timeout(Duration::from_secs(10))
        .http2_keep_alive_while_idle(false);
    let origin = url::Url::parse(&backend.url)?;
    let network_host = match origin.host().context("backend host missing")? {
        url::Host::Ipv6(ip) => format!("[{ip}]"),
        host => host.to_string(),
    };
    let port = origin
        .port_or_known_default()
        .context("backend port missing")?;
    let tls_name = backend
        .tls_server_name
        .as_deref()
        .map(crate::config::normalize_host)
        .transpose()?
        .unwrap_or(network_host);
    let destination: http::Uri = format!("{}://{tls_name}:{port}", origin.scheme())
        .parse()
        .context("invalid configured backend transport authority")?;
    let connector = TimedConnector {
        inner,
        policy: policy.clone(),
        timeout,
        destination,
    };
    let inline = (protocol == UpstreamProtocol::Http1
        && !websocket
        && reuse
        && keepalive.max_idle_per_host > 0)
        .then(|| {
            InlinePool::new(
                connector.clone(),
                keepalive.http1_max_buffer_bytes,
                Duration::from_secs(keepalive.idle_timeout_seconds),
                keepalive.max_idle_per_host,
            )
        });
    Ok(RawProxyClient {
        pooled: builder.build(connector),
        inline,
    })
}

#[cfg(test)]
include!("client_tests.rs");
