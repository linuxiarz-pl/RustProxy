impl<B> HttpBody for H2TrackedBody<B>
where
    B: HttpBody,
{
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_frame(cx) {
            Poll::Ready(None) => {
                this.stream.take();
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(error))) => {
                this.stream.take();
                Poll::Ready(Some(Err(error)))
            }
            other => other,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().get_ref().is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.as_ref().get_ref().size_hint()
    }
}

async fn wait_for_h2_idle(state: Arc<H2ConnectionState>, idle: Duration) {
    loop {
        let notified = state.notify.notified();
        tokio::pin!(notified);
        if state.active_streams.load(Ordering::Acquire) > 0 {
            notified.as_mut().await;
            continue;
        }
        let idle_for = state.idle_for();
        if idle_for >= idle {
            return;
        }
        tokio::select! {
            _ = tokio::time::sleep(idle.saturating_sub(idle_for)) => {},
            _ = notified.as_mut() => {},
        }
    }
}

struct ActiveHttp2Connection(Option<Arc<Metrics>>);
impl ActiveHttp2Connection {
    fn begin(metrics: Option<Arc<Metrics>>) -> Self {
        if let Some(metrics) = &metrics {
            metrics
                .http2_active_connections
                .fetch_add(1, Ordering::Relaxed);
        }
        Self(metrics)
    }
}
impl Drop for ActiveHttp2Connection {
    fn drop(&mut self) {
        if let Some(metrics) = &self.0 {
            metrics
                .http2_active_connections
                .fetch_sub(1, Ordering::Relaxed);
        }
    }
}

fn h2_prior_knowledge_prefix(bytes: &[u8]) -> bool {
    bytes.len() <= HTTP2_PRIOR_KNOWLEDGE_PREFACE.len()
        && HTTP2_PRIOR_KNOWLEDGE_PREFACE.starts_with(bytes)
}

#[derive(Clone, Copy)]
pub struct PeerAddr(pub SocketAddr);
#[derive(Clone, Copy)]
pub struct LocalAddr(pub SocketAddr);
#[derive(Clone, Copy, Default)]
pub struct Transport {
    pub tls: bool,
}

#[allow(clippy::too_many_arguments)]
fn log_protocol_error_with_identity(
    state: Option<&Arc<App>>,
    kind: &'static str,
    detail: impl std::fmt::Display,
    peer: SocketAddr,
    local: SocketAddr,
    transport: &'static str,
    http_version: &'static str,
    status: u16,
    authority: Option<String>,
    host: Option<String>,
    tls_sni: Option<String>,
) {
    if let Some(state) = state {
        let resolved = state.config.load().resolve_logging_vhost(
            local,
            matches!(transport, "tls" | "quic"),
            None,
            authority.as_deref(),
            host.as_deref(),
            tls_sni.as_deref(),
        );
        let (vhost, matched_by) = resolved
            .map(|resolved| (Some(resolved.vhost), resolved.matched_by))
            .unwrap_or((None, "none"));
        state.logs.push_protocol_error_attributed(
            kind,
            detail,
            peer,
            local,
            transport,
            http_version,
            status,
            tls_sni,
            authority.or(host),
            vhost,
            matched_by,
        );
    }
}

fn request_log_identity<B>(request: &Request<B>) -> (Option<String>, Option<String>) {
    let authority = request
        .uri()
        .authority()
        .map(|value| value.as_str().to_owned());
    let host = request
        .headers()
        .get(http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    (authority, host)
}

fn log_protocol_error(
    state: Option<&Arc<App>>,
    kind: &'static str,
    detail: impl std::fmt::Display,
    peer: SocketAddr,
    local: SocketAddr,
    transport: &'static str,
    http_version: &'static str,
    status: u16,
    tls_sni: Option<String>,
) {
    log_protocol_error_with_identity(
        state,
        kind,
        detail,
        peer,
        local,
        transport,
        http_version,
        status,
        None,
        None,
        tls_sni,
    );
}
#[derive(Clone)]
pub struct ServerShutdown(pub CancellationToken);
#[derive(Clone)]
enum TlsMode {
    Frontend(Arc<App>, bool),
    Fixed(Arc<rustls::ServerConfig>, Option<Router>),
}
pub struct ConnectionLease {
    _permit: OwnedSemaphorePermit,
    metrics: Option<Arc<Metrics>>,
    early: crate::tls::early::EarlyData,
}
impl ConnectionLease {
    pub fn early_data_pending(&self) -> bool {
        self.early.pending()
    }
}
pub fn early_data_guard<B>(request: &mut http::Request<B>) -> Option<Response<Body>> {
    if !early_data_pending(request) {
        return None;
    }
    if crate::tls::early::safe_request(request.method(), request.headers()) {
        request.headers_mut().insert(
            http::HeaderName::from_static("early-data"),
            http::HeaderValue::from_static("1"),
        );
        return None;
    }
    Some(
        Response::builder()
            .status(http::StatusCode::TOO_EARLY)
            .header(http::header::CACHE_CONTROL, "no-store")
            .body(Body::from("425 Too Early\n"))
            .expect("static too early response"),
    )
}
pub fn early_data_pending<B>(request: &http::Request<B>) -> bool {
    request
        .extensions()
        .get::<crate::tls::early::EarlyData>()
        .is_some_and(crate::tls::early::EarlyData::pending)
        || request
            .extensions()
            .get::<Arc<ConnectionLease>>()
            .is_some_and(|lease| lease.early_data_pending())
}
impl Drop for ConnectionLease {
    fn drop(&mut self) {
        if let Some(m) = &self.metrics {
            m.active_connections.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
pub async fn serve(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    max_connections: usize,
    grace: Duration,
    metrics: Option<Arc<Metrics>>,
) -> Result<()> {
    serve_inner(
        listener,
        router,
        shutdown,
        Arc::new(Semaphore::new(max_connections)),
        grace,
        metrics,
        None,
        false,
        None,
        Http2Connections::default(),
    )
    .await
}
pub async fn serve_public(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    permits: Arc<Semaphore>,
    grace: Duration,
    metrics: Arc<Metrics>,
    tls: Option<Arc<App>>,
) -> Result<()> {
    serve_frontend(
        listener,
        router,
        shutdown,
        permits,
        grace,
        metrics,
        tls.clone().map(|app| (app, true)),
        false,
        tls,
    )
    .await
}
pub async fn serve_frontend(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    permits: Arc<Semaphore>,
    grace: Duration,
    metrics: Arc<Metrics>,
    tls: Option<(Arc<App>, bool)>,
    h2c: bool,
    frontend_state: Option<Arc<App>>,
) -> Result<()> {
    let http2_settings = frontend_state
        .as_ref()
        .map(|state| state.config.load().envelope.config.http2)
        .unwrap_or_default();
    serve_frontend_with_http2(
        listener,
        router,
        shutdown,
        permits,
        grace,
        metrics,
        tls,
        h2c,
        frontend_state,
        http2_settings,
    )
    .await
}

pub async fn serve_frontend_with_http2(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    permits: Arc<Semaphore>,
    grace: Duration,
    metrics: Arc<Metrics>,
    tls: Option<(Arc<App>, bool)>,
    h2c: bool,
    frontend_state: Option<Arc<App>>,
    http2_settings: Http2Connections,
) -> Result<()> {
    serve_inner(
        listener,
        router,
        shutdown,
        permits,
        grace,
        Some(metrics),
        tls.map(|(app, http2)| TlsMode::Frontend(app, http2)),
        h2c,
        frontend_state,
        http2_settings,
    )
    .await
}
pub async fn serve_tls(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    max_connections: usize,
    grace: Duration,
    tls: Arc<rustls::ServerConfig>,
) -> Result<()> {
    serve_inner(
        listener,
        router,
        shutdown,
        Arc::new(Semaphore::new(max_connections)),
        grace,
        None,
        Some(TlsMode::Fixed(tls, None)),
        false,
        None,
        Http2Connections::default(),
    )
    .await
}
pub async fn serve_tls_with_plain_redirect(
    listener: TcpListener,
    router: Router,
    plaintext_router: Router,
    shutdown: CancellationToken,
    max_connections: usize,
    grace: Duration,
    tls: Arc<rustls::ServerConfig>,
) -> Result<()> {
    serve_inner(
        listener,
        router,
        shutdown,
        Arc::new(Semaphore::new(max_connections)),
        grace,
        None,
        Some(TlsMode::Fixed(tls, Some(plaintext_router))),
        false,
        None,
        Http2Connections::default(),
    )
    .await
}
