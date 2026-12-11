pub async fn serve_udp(
    host: Host,
    socket: UdpSocket,
    shutdown: CancellationToken,
    metrics: Arc<Metrics>,
) -> Result<()> {
    let accept_stop = shutdown.clone();
    serve_udp_until(host, socket, shutdown, accept_stop, metrics).await
}

/// Serves a UDP stream until `accept_stop` or `shutdown`. UDP has no
/// connections to preserve, so both end the per-client sessions; the next
/// datagram from a client opens a session in the replacement task.
pub async fn serve_udp_until(
    host: Host,
    socket: UdpSocket,
    shutdown: CancellationToken,
    accept_stop: CancellationToken,
    metrics: Arc<Metrics>,
) -> Result<()> {
    let frontend = Arc::new(socket);
    let sessions: Arc<Mutex<HashMap<SocketAddr, UdpSession>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let slots = Arc::new(Semaphore::new(host.max_connections));
    let next_id = AtomicU64::new(1);
    let mut tasks = JoinSet::new();
    let pool = Pool::new(&host);
    metrics.pool.store(Some(pool.clone()));
    spawn_health(pool.clone(), &mut tasks, shutdown.clone());
    let mut buffer = vec![0u8; 65_535];
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            _ = accept_stop.cancelled() => break,
            _ = tasks.join_next(), if !tasks.is_empty() => {},
            received = frontend.recv_from(&mut buffer) => {
                let (length, peer) = received.context("stream UDP receive failed")?;
                metrics.packets_in.fetch_add(1, Ordering::Relaxed);
                metrics.bytes_in.fetch_add(length as u64, Ordering::Relaxed);
                let payload = Bytes::copy_from_slice(&buffer[..length]);
                if let Some(session) = sessions.lock().await.get(&peer).cloned() {
                    if session.tx.try_send(payload).is_err() {
                        metrics.rejected.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    metrics.rejected.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let Some(backend) = pool.choose() else {
                    metrics.rejected.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let bind = match backend.runtime.address.ip() {
                    IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
                    IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
                };
                let upstream = match UdpSocket::bind(bind).await {
                    Ok(socket) => socket,
                    Err(error) => {
                        metrics.errors.fetch_add(1, Ordering::Relaxed);
                        backend.error();
                        tracing::debug!(stream=%host.id, %peer, %error, "UDP stream ephemeral bind failed");
                        continue;
                    }
                };
                if let Err(error) = upstream.connect(backend.runtime.address).await {
                    metrics.errors.fetch_add(1, Ordering::Relaxed);
                    backend.error();
                    tracing::debug!(stream=%host.id, %peer, %error, "UDP stream upstream connect failed");
                    continue;
                }
                let (tx, rx) = mpsc::channel(64);
                let id = next_id.fetch_add(1, Ordering::Relaxed);
                sessions.lock().await.insert(peer, UdpSession { id, tx: tx.clone() });
                if tx.try_send(payload).is_err() {
                    metrics.rejected.fetch_add(1, Ordering::Relaxed);
                }
                let map = sessions.clone();
                let front = frontend.clone();
                let stop = shutdown.clone();
                let cfg = host.clone();
                let stream_metrics = metrics.clone();
                stream_metrics.sessions_total.fetch_add(1, Ordering::Relaxed);
                let active = ActiveSession::begin(stream_metrics.clone());
                tasks.spawn(async move {
                    let _permit = permit;
                    udp_session(cfg, peer, id, front, upstream, rx, map, stop, stream_metrics, active, backend).await;
                });
            }
        }
    }
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn udp_session(
    host: Host,
    peer: SocketAddr,
    id: u64,
    frontend: Arc<UdpSocket>,
    upstream: UdpSocket,
    mut incoming: mpsc::Receiver<Bytes>,
    sessions: Arc<Mutex<HashMap<SocketAddr, UdpSession>>>,
    shutdown: CancellationToken,
    metrics: Arc<Metrics>,
    _active: ActiveSession,
    backend: BackendLease,
) {
    let idle = Duration::from_secs(host.idle_timeout_seconds);
    let deadline = tokio::time::sleep_until(Instant::now() + idle);
    tokio::pin!(deadline);
    let mut buffer = vec![0u8; 65_535];
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            Some(data) = incoming.recv() => {
                if upstream.send(&data).await.is_err() {
                    metrics.errors.fetch_add(1, Ordering::Relaxed);
                    backend.error();
                    break;
                }
                if let Some(counter) = backend.detail(&backend.runtime.bytes_in) { counter.fetch_add(data.len() as u64, Ordering::Relaxed); }
                if let Some(counter) = backend.detail(&backend.runtime.packets_in) { counter.fetch_add(1, Ordering::Relaxed); }
                deadline.as_mut().reset(Instant::now() + idle);
            },
            received = upstream.recv(&mut buffer) => match received {
                Ok(length) => {
                    if frontend.send_to(&buffer[..length], peer).await.is_err() {
                        metrics.errors.fetch_add(1, Ordering::Relaxed);
                        backend.error();
                        break;
                    }
                    if let Some(counter) = backend.detail(&backend.runtime.bytes_out) { counter.fetch_add(length as u64, Ordering::Relaxed); }
                    if let Some(counter) = backend.detail(&backend.runtime.packets_out) { counter.fetch_add(1, Ordering::Relaxed); }
                    metrics.packets_out.fetch_add(1, Ordering::Relaxed);
                    metrics.bytes_out.fetch_add(length as u64, Ordering::Relaxed);
                    deadline.as_mut().reset(Instant::now() + idle);
                }
                Err(_) => {
                    metrics.errors.fetch_add(1, Ordering::Relaxed);
                    backend.error();
                    break;
                },
            },
            _ = &mut deadline => break,
        }
    }
    let mut map = sessions.lock().await;
    if map.get(&peer).is_some_and(|session| session.id == id) {
        map.remove(&peer);
    }
}

type CachedKey = (
    (String, String, Option<std::time::SystemTime>, Option<std::time::SystemTime>),
    Arc<rustls::sign::CertifiedKey>,
);

/// Builds the TLS termination config for a TCP stream. The certificate is
/// resolved by id from the live configuration on each handshake (cached by
/// file name and mtime), so ACME renewals apply without a restart.
pub fn tls_config(
    app: Arc<crate::runtime::App>,
    host: &Host,
) -> Result<Option<Arc<rustls::ServerConfig>>> {
    let Some(tls) = host.tls.clone() else {
        return Ok(None);
    };
    let directory = app
        .policy
        .cert_dir
        .clone()
        .context("stream TLS requires a certificate directory")?;
    let cache: Arc<std::sync::Mutex<Option<CachedKey>>> = Arc::new(std::sync::Mutex::new(None));
    let stream_id = host.id.clone();
    let lookup = {
        let app = app.clone();
        let cache = cache.clone();
        let directory = directory.clone();
        move || -> Result<Arc<rustls::sign::CertifiedKey>> {
            let snapshot = app.config.load();
            let settings = &snapshot.envelope.config.tls;
            // No explicit id: same default as HTTPS listeners.
            let id = tls
                .certificate_id
                .as_deref()
                .or(settings.default_certificate.as_deref());
            let (cert_file, key_file) = match id {
                Some(id) => {
                    let certificate = settings
                        .certificates
                        .iter()
                        .find(|item| item.id == id)
                        .with_context(|| format!("unknown certificate {id}"))?;
                    (certificate.cert_file.clone(), certificate.key_file.clone())
                }
                None => ("default.pem".to_owned(), "default.key".to_owned()),
            };
            let modified = |name: &str| {
                std::fs::metadata(directory.join(name))
                    .and_then(|meta| meta.modified())
                    .ok()
            };
            let key = (
                cert_file.clone(),
                key_file.clone(),
                modified(&cert_file),
                modified(&key_file),
            );
            let mut guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
            if let Some((cached, pair)) = guard.as_ref() {
                if *cached == key {
                    return Ok(pair.clone());
                }
            }
            let pair = crate::tls::load_certificate(&directory, &key.0, &key.1)?;
            *guard = Some((key, pair.clone()));
            Ok(pair)
        }
    };
    lookup().with_context(|| format!("stream {stream_id}: cannot load TLS certificate"))?;
    let fetch: crate::tls::CertificateFetch = Arc::new(move || match lookup() {
        Ok(pair) => Some(pair),
        Err(error) => {
            tracing::warn!(stream = %stream_id, %error, "stream TLS certificate unavailable");
            None
        }
    });
    let policy = app.config.load().envelope.config.tls.policy.clone();
    crate::tls::stream_server_config(&policy, fetch).map(Some)
}
