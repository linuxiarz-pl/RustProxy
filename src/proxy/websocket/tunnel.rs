impl TunnelTransport {
    fn from_protocol(protocol: &str) -> Self {
        if protocol.starts_with("h2-") {
            Self::H2
        } else if protocol.starts_with("h3-") {
            Self::H3
        } else {
            Self::H1
        }
    }

    fn increment(self, metrics: &crate::metrics::Metrics) {
        match self {
            Self::H1 => {
                metrics.websocket_h1_total.fetch_add(1, Ordering::Relaxed);
                metrics.websocket_h1_active.fetch_add(1, Ordering::Relaxed);
            }
            Self::H2 => {
                metrics.websocket_h2_total.fetch_add(1, Ordering::Relaxed);
                metrics.websocket_h2_active.fetch_add(1, Ordering::Relaxed);
            }
            Self::H3 => {
                metrics.websocket_h3_total.fetch_add(1, Ordering::Relaxed);
                metrics.websocket_h3_active.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn decrement_active(self, metrics: &crate::metrics::Metrics) {
        match self {
            Self::H1 => {
                metrics.websocket_h1_active.fetch_sub(1, Ordering::Relaxed);
            }
            Self::H2 => {
                metrics.websocket_h2_active.fetch_sub(1, Ordering::Relaxed);
            }
            Self::H3 => {
                metrics.websocket_h3_active.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
}

struct ActiveTunnel {
    exchange: Arc<Exchange>,
    started: Instant,
    transport: TunnelTransport,
    established: AtomicBool,
}
impl ActiveTunnel {
    fn establish(&self) {
        if self
            .established
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.exchange.websocket_phase("tunnel_started");
            self.exchange
                .metrics
                .websocket_total
                .fetch_add(1, Ordering::Relaxed);
            self.exchange
                .metrics
                .websocket_active
                .fetch_add(1, Ordering::Relaxed);
            self.transport.increment(&self.exchange.metrics);
        }
    }

    fn is_established(&self) -> bool {
        self.established.load(Ordering::Acquire)
    }
}
impl Drop for ActiveTunnel {
    fn drop(&mut self) {
        if !self.is_established() {
            return;
        }
        self.exchange
            .metrics
            .websocket_active
            .fetch_sub(1, Ordering::Relaxed);
        self.transport.decrement_active(&self.exchange.metrics);
        self.exchange
            .metrics
            .websocket_duration_us
            .fetch_add(self.started.elapsed().as_micros() as u64, Ordering::Relaxed);
        self.exchange
            .metrics
            .websocket_closed
            .fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TunnelInfo {
    pub id: u64,
    pub client: String,
    pub host: String,
    pub upstream: String,
    pub protocol: String,
    pub duration_ms: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Default)]
pub struct TunnelRegistry {
    entries: Mutex<BTreeMap<u64, Weak<TunnelSession>>>,
}

pub struct TunnelSession {
    registry: Weak<TunnelRegistry>,
    id: u64,
    client: String,
    host: String,
    upstream: String,
    protocol: String,
    started: Instant,
    rx_bytes: AtomicU64,
    tx_bytes: AtomicU64,
    activity: AtomicU64,
    cancel: CancellationToken,
    _active: ActiveTunnel,
    _lease: Option<Arc<ConnectionLease>>,
}

impl TunnelRegistry {
    fn register_inner(
        self: &Arc<Self>,
        exchange: Arc<Exchange>,
        upstream: String,
        protocol: &str,
        stop: CancellationToken,
        lease: Option<Arc<ConnectionLease>>,
        established: bool,
    ) -> Arc<TunnelSession> {
        let started = Instant::now();
        let transport = TunnelTransport::from_protocol(protocol);
        let client = {
            exchange
                .client_ip
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .unwrap_or_else(|| "-".into())
        };
        let session = Arc::new(TunnelSession {
            registry: Arc::downgrade(self),
            id: exchange.id,
            client,
            host: exchange.host.clone(),
            upstream,
            protocol: protocol.to_owned(),
            started,
            rx_bytes: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
            activity: AtomicU64::new(0),
            cancel: stop.child_token(),
            _active: ActiveTunnel {
                exchange,
                started,
                transport,
                established: AtomicBool::new(false),
            },
            _lease: lease,
        });
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session.id, Arc::downgrade(&session));
        if established {
            session.establish();
        }
        session
    }

    pub fn register(
        self: &Arc<Self>,
        exchange: Arc<Exchange>,
        upstream: String,
        protocol: &str,
        stop: CancellationToken,
        lease: Option<Arc<ConnectionLease>>,
    ) -> Arc<TunnelSession> {
        self.register_inner(exchange, upstream, protocol, stop, lease, true)
    }

    pub fn register_pending(
        self: &Arc<Self>,
        exchange: Arc<Exchange>,
        upstream: String,
        protocol: &str,
        stop: CancellationToken,
        lease: Option<Arc<ConnectionLease>>,
    ) -> Arc<TunnelSession> {
        self.register_inner(exchange, upstream, protocol, stop, lease, false)
    }

    pub fn list(&self) -> Vec<TunnelInfo> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut result = Vec::with_capacity(entries.len());
        entries.retain(|_, weak| {
            if let Some(session) = weak.upgrade() {
                if session._active.is_established() {
                    result.push(session.info());
                }
                true
            } else {
                false
            }
        });
        result
    }

    pub fn kill(&self, id: u64) -> Option<TunnelInfo> {
        let session = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .and_then(Weak::upgrade)?;
        let info = session.info();
        session.cancel.cancel();
        Some(info)
    }
}

impl TunnelSession {
    pub fn establish(&self) {
        self._active.establish();
    }

    fn info(&self) -> TunnelInfo {
        TunnelInfo {
            id: self.id,
            client: self.client.clone(),
            host: self.host.clone(),
            upstream: self.upstream.clone(),
            protocol: self.protocol.clone(),
            duration_ms: self.started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            rx_bytes: self.rx_bytes.load(Ordering::Relaxed),
            tx_bytes: self.tx_bytes.load(Ordering::Relaxed),
        }
    }

    fn record(&self, bytes: u64, client_to_backend: bool) {
        if bytes == 0 {
            return;
        }
        if client_to_backend {
            self.rx_bytes.fetch_add(bytes, Ordering::Relaxed);
        } else {
            self.tx_bytes.fetch_add(bytes, Ordering::Relaxed);
        }
        self.activity.store(
            self.started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            Ordering::Relaxed,
        );
    }

    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    fn inactive_for(&self) -> Duration {
        self.started
            .elapsed()
            .saturating_sub(Duration::from_millis(self.activity.load(Ordering::Relaxed)))
    }
}

impl Drop for TunnelSession {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            let mut entries = registry.entries.lock().unwrap_or_else(|e| e.into_inner());
            if entries
                .get(&self.id)
                .and_then(Weak::upgrade)
                .is_none_or(|session| std::ptr::eq(session.as_ref(), self))
            {
                entries.remove(&self.id);
            }
        }
    }
}

fn record_session_bytes(
    exchange: &Exchange,
    session: &TunnelSession,
    bytes: u64,
    client_to_backend: bool,
) {
    if bytes == 0 {
        return;
    }
    exchange.backend_bytes(bytes, client_to_backend);
    if client_to_backend {
        exchange
            .metrics
            .websocket_bytes_in
            .fetch_add(bytes, Ordering::Relaxed);
        exchange.request_bytes.fetch_add(bytes, Ordering::Relaxed);
    } else {
        exchange
            .metrics
            .websocket_bytes_out
            .fetch_add(bytes, Ordering::Relaxed);
        exchange.response_bytes.fetch_add(bytes, Ordering::Relaxed);
    }
    session.record(bytes, client_to_backend);
}

struct H2MeteredBody<B> {
    inner: Pin<Box<B>>,
    session: Arc<TunnelSession>,
    exchange: Arc<Exchange>,
    client_to_backend: bool,
    cancelled: Pin<Box<dyn Future<Output = ()> + Send>>,
}

impl<B> H2MeteredBody<B>
where
    B: HttpBody<Data = Bytes> + Send + 'static,
{
    fn new(
        inner: B,
        session: Arc<TunnelSession>,
        exchange: Arc<Exchange>,
        client_to_backend: bool,
    ) -> Self {
        let cancelled = session.cancellation().cancelled_owned();
        Self {
            inner: Box::pin(inner),
            session,
            exchange,
            client_to_backend,
            cancelled: Box::pin(cancelled),
        }
    }
}

impl<B> HttpBody for H2MeteredBody<B>
where
    B: HttpBody<Data = Bytes> + Send + 'static,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.cancelled.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        match self.inner.as_mut().poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    record_session_bytes(
                        &self.exchange,
                        &self.session,
                        data.len() as u64,
                        self.client_to_backend,
                    );
                }
                Poll::Ready(Some(Ok(frame)))
            }
            other => other,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().get_ref().is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.as_ref().get_ref().size_hint()
    }
}

pub fn wrap_h2_request_body(
    body: Body,
    session: Arc<TunnelSession>,
    exchange: Arc<Exchange>,
) -> Body {
    Body::new(H2MeteredBody::new(body, session, exchange, true))
}

pub fn wrap_h2_response_body(
    body: crate::upstream::UpstreamBody,
    session: Arc<TunnelSession>,
    exchange: Arc<Exchange>,
) -> Body {
    Body::new(H2MeteredBody::new(body, session, exchange, false))
}

pub fn spawn_h2_idle_watch(state: Arc<App>, session: &Arc<TunnelSession>) {
    let weak = Arc::downgrade(session);
    let idle = state.websocket_idle_timeout;
    let tracker = state.tunnels.clone();
    tracker.spawn(async move {
        loop {
            tokio::time::sleep(idle).await;
            let Some(session) = weak.upgrade() else {
                return;
            };
            if session.inactive_for() >= idle {
                session
                    ._active
                    .exchange
                    .failed
                    .store(true, Ordering::Relaxed);
                session
                    ._active
                    .exchange
                    .websocket_error("tunnel_error", "idle_timeout");
                session
                    ._active
                    .exchange
                    .metrics
                    .websocket_errors
                    .fetch_add(1, Ordering::Relaxed);
                session.cancel.cancel();
                return;
            }
        }
    });
}
