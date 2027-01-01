#[allow(clippy::too_many_arguments)]
async fn serve_inner(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    permits: Arc<Semaphore>,
    grace: Duration,
    metrics: Option<Arc<Metrics>>,
    tls: Option<TlsMode>,
    h2c: bool,
    frontend_state: Option<Arc<App>>,
    http2_settings: Http2Connections,
    workers: Option<&'static workers::Workers>,
) -> Result<()> {
    let listener = Acceptor::unregistered(listener, workers.is_some())?;
    accept_loop(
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
        workers,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
async fn accept_loop(
    listener: Acceptor,
    router: Router,
    shutdown: CancellationToken,
    permits: Arc<Semaphore>,
    grace: Duration,
    metrics: Option<Arc<Metrics>>,
    tls: Option<TlsMode>,
    h2c: bool,
    frontend_state: Option<Arc<App>>,
    http2_settings: Http2Connections,
    workers: Option<&'static workers::Workers>,
) -> Result<()> {
    let tasks = tokio_util::task::TaskTracker::new();
    let abort = CancellationToken::new();
    // Connections do not outlive this future, even when it is dropped.
    let _abort = abort.clone().drop_guard();
    let listener = listener.register()?;
    // All connections of a listener with a specific address have this one.
    let only_address = listener
        .local_addr()
        .ok()
        .filter(|address| !address.ip().is_unspecified());
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                let (stream, peer) = accepted.context("listener accept failed")?;
                let local = match only_address {
                    Some(address) => address,
                    None => stream.local_addr().context("accepted local address unavailable")?,
                };
                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    if let Some(m) = &metrics { m.rejected_connections.fetch_add(1, Ordering::Relaxed); }
                    let log_state = match &tls {
                        Some(TlsMode::Frontend(state, _)) => Some(state),
                        _ => frontend_state.as_ref(),
                    };
                    log_protocol_error(
                        log_state,
                        "connection_limit_rejected",
                        "connection concurrency limit reached",
                        peer, local,
                        if tls.is_some() { "tls" } else { "tcp" },
                        "", 0, None,
                    );
                    drop(stream); continue;
                };
                let public_state = match &tls {
                    Some(TlsMode::Frontend(state, _)) => Some(state),
                    Some(TlsMode::Fixed(..)) => None,
                    None => frontend_state.as_ref(),
                };
                let client = match public_state {
                    Some(state) => {
                        let client = state.client_connections.open(peer.ip(), || {
                            clients::shared_sender(&state.config.load(), peer.ip())
                        });
                        if client.is_none() {
                            if let Some(m) = &metrics { m.rejected_connections.fetch_add(1, Ordering::Relaxed); }
                            log_protocol_error(
                                Some(state), "client_connection_limit_rejected",
                                "too many connections from one client while few are free",
                                peer, local, if tls.is_some() { "tls" } else { "tcp" }, "", 0, None,
                            );
                            continue;
                        }
                        client
                    }
                    None => None,
                };
                let _ = stream.set_nodelay(true);
                if let Some(m) = &metrics {
                    m.connections.fetch_add(1, Ordering::Relaxed); m.active_connections.fetch_add(1, Ordering::Relaxed);
                }
                let lease = Arc::new(ConnectionLease { _permit: permit, _client: client, metrics: metrics.clone(), early: Default::default() });
                let router = router.clone(); let stop = shutdown.clone(); let tls = tls.clone(); let metrics = metrics.clone();
                let frontend_state = frontend_state.clone();
                let serve = async move {
                    let mut peer = peer;
                    // Registers the socket with the event loop that serves it.
                    let mut stream = match stream.into_tokio() {
                        Ok(stream) => stream,
                        Err(error) => {
                            tracing::warn!(%error, "accepted connection could not be registered");
                            return;
                        }
                    };
                    let public = match &tls {
                        Some(TlsMode::Frontend(state, _)) => Some(state),
                        Some(TlsMode::Fixed(..)) => None,
                        None => frontend_state.as_ref(),
                    };
                    if let Some(state) = public {
                        let snapshot = state.config.load_full();
                        if snapshot.expects_proxy_protocol(local, tls.is_some()) {
                            let read = tokio::select! {
                                _ = stop.cancelled() => return,
                                read = crate::stream::client_address(&snapshot.proxy_senders, &mut stream, peer) => read,
                            };
                            match read {
                                Ok(client) => peer = client,
                                Err(error) => {
                                    log_protocol_error(
                                        Some(state), "proxy_protocol_error", error, peer, local,
                                        if tls.is_some() { "tls" } else { "tcp" }, "", 0, None,
                                    );
                                    return;
                                }
                            }
                        }
                    }
                    match tls {
                        Some(TlsMode::Frontend(state, http2)) => Box::pin(async move {
                            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                            let acceptor = tokio_rustls::LazyConfigAcceptor::new(
                                rustls::server::Acceptor::default(),
                                stream,
                            );
                            let started = tokio::select! {
                                _ = stop.cancelled() => return,
                                started = tokio::time::timeout_at(deadline, acceptor) => started,
                            };
                            let start = match started {
                                Ok(Ok(start)) => start,
                                Ok(Err(error)) => {
                                    state.metrics.tls_handshake_errors.fetch_add(1, Ordering::Relaxed);
                                    log_protocol_error(
                                        Some(&state), "tls_client_hello_error", error, peer, local,
                                        "tls", "", 0, None,
                                    );
                                    return;
                                }
                                Err(_) => {
                                    state.metrics.tls_handshake_errors.fetch_add(1, Ordering::Relaxed);
                                    log_protocol_error(
                                        Some(&state), "tls_client_hello_timeout",
                                        "TLS ClientHello timeout", peer, local, "tls", "", 0, None,
                                    );
                                    return;
                                }
                            };
                            let host = start
                                .client_hello()
                                .server_name()
                                .and_then(|name| crate::config::request_host(name).ok());
                            let config = {
                                let snapshot = state.config.load();
                                let frontend = host
                                    .as_deref()
                                    .and_then(|host| snapshot.frontend(host, local, true));
                                let local_host = host
                                    .as_deref()
                                    .and_then(|host| snapshot.not_found_host_on(host, local, true));
                                if let Some(frontend) = frontend {
                                    if http2 && frontend.http2_enabled {
                                        frontend.tls.clone()
                                    } else {
                                        frontend.tls_http1.clone()
                                    }
                                } else if http2 && local_host.is_none_or(|item| item.http2_enabled) {
                                    snapshot.tls.clone()
                                } else {
                                    snapshot.tls_http1.clone()
                                }
                            };
                            let Some(config) = config else {
                                log_protocol_error(
                                    Some(&state), "tls_configuration_unavailable",
                                    "no TLS configuration is available for this connection",
                                    peer, local, "tls", "", 0, host.clone(),
                                );
                                return;
                            };
                            if config.max_early_data_size > 0 {
                                let early = lease.early.clone();
                                let tokio_rustls::StartHandshake { accepted, io, .. } = start;
                                let accepted = match accepted.into_connection(config) {
                                    Ok(conn) => {
                                        let accept = crate::tls::early::EarlyStream::accept(io, conn, early);
                                        tokio::select! {
                                            _ = stop.cancelled() => return,
                                            accepted = tokio::time::timeout_at(deadline, accept) => accepted,
                                        }
                                    }
                                    Err((error, _)) => Ok(Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error))),
                                };
                                match accepted {
                                    Ok(Ok(stream)) => {
                                        let h2 = stream.connection().alpn_protocol() == Some(b"h2".as_slice());
                                        frontend_tls_connection(
                                            stream, h2, &state, router, peer, local, host, lease, stop, grace,
                                            http2_settings,
                                        )
                                        .await;
                                    }
                                    Ok(Err(error)) => frontend_tls_failure(&state, "tls_handshake_error", error, peer, local, host),
                                    Err(_) => frontend_tls_failure(&state, "tls_handshake_timeout", "TLS handshake timeout", peer, local, host),
                                }
                                return;
                            }
                            let accepted = tokio::select! {
                                _ = stop.cancelled() => return,
                                accepted = tokio::time::timeout_at(deadline, start.into_stream(config)) => accepted,
                            };
                            match accepted {
                                Ok(Ok(stream)) => {
                                    let h2 = stream.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
                                    frontend_tls_connection(
                                        stream, h2, &state, router, peer, local, host, lease, stop, grace,
                                        http2_settings,
                                    )
                                    .await;
                                },
                                Ok(Err(error)) => frontend_tls_failure(&state, "tls_handshake_error", error, peer, local, host),
                                Err(_) => frontend_tls_failure(&state, "tls_handshake_timeout", "TLS handshake timeout", peer, local, host),
                            }
                        })
                        .await,
                        Some(TlsMode::Fixed(config, plaintext_router)) => Box::pin(async move {
                            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                            if let Some(plain) = plaintext_router {
                                let mut first = [0u8; 1];
                                let peeked = tokio::select! {
                                    _ = stop.cancelled() => return,
                                    peeked = tokio::time::timeout_at(deadline, stream.peek(&mut first)) => peeked,
                                };
                                match peeked {
                                    Ok(Ok(n)) if n > 0 && first[0] != 0x16 => {
                                        connection(
                                            stream,
                                            plain,
                                            peer,
                                            local,
                                            Transport { tls: false },
                                            None,
                                            false,
                                            false,
                                            false,
                                            None,
                                            lease,
                                            stop,
                                            grace,
                                            Http2Connections::default(),
                                            Default::default(),
                                        )
                                        .await;
                                        return;
                                    }
                                    Ok(Ok(n)) if n > 0 => {}
                                    _ => return,
                                }
                            }
                            let acceptor = tokio_rustls::TlsAcceptor::from(config);
                            let accepted = tokio::select! {
                                _ = stop.cancelled() => return,
                                accepted = tokio::time::timeout_at(deadline, acceptor.accept(stream)) => accepted,
                            };
                            if let Ok(Ok(stream)) = accepted {
                                let h2 = stream.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
                                connection(
                                    stream,
                                    router,
                                    peer,
                                    local,
                                    Transport { tls: true },
                                    None,
                                    h2,
                                    false,
                                    false,
                                    None,
                                    lease,
                                    stop,
                                    grace,
                                    Http2Connections::default(),
                                    Default::default(),
                                )
                                .await;
                            }
                        })
                        .await,
                        None => {
                            let prior_h2 = if h2c {
                                let detected = tokio::time::timeout(Duration::from_secs(10), async {
                                    let mut preface = [0u8; HTTP2_PRIOR_KNOWLEDGE_PREFACE.len()];
                                    loop {
                                        let n = stream.peek(&mut preface).await?;
                                        if n == 0 {
                                            return Ok::<bool, std::io::Error>(false);
                                        }
                                        let prefix = &preface[..n.min(HTTP2_PRIOR_KNOWLEDGE_PREFACE.len())];
                                        if !h2_prior_knowledge_prefix(prefix) {
                                            return Ok(false);
                                        }
                                        if n >= HTTP2_PRIOR_KNOWLEDGE_PREFACE.len() {
                                            return Ok(prefix == HTTP2_PRIOR_KNOWLEDGE_PREFACE);
                                        }
                                        tokio::task::yield_now().await;
                                    }
                                }).await;
                                matches!(detected, Ok(Ok(true)))
                            } else {
                                false
                            };
                            if prior_h2 {
                                if let Some(m) = &metrics { m.http2_connections.fetch_add(1, Ordering::Relaxed); }
                            }
                            let extended_connect = prior_h2
                                && frontend_state
                                    .as_ref()
                                    .is_some_and(|state| state.config.load().websocket_rfc8441_on(local, false));
                            #[cfg(target_os = "linux")]
                            if !prior_h2 && frontend_state.as_ref().is_some_and(|state| {
                                state.config.load().web_php_services.values()
                                    .any(|service| service.sendfile == crate::web_server::SendfileMode::Auto)
                            }) {
                                let (io, slots) = sendfile::SendfileIo::new(stream);
                                connection(
                                    io, router, peer, local, Transport { tls: false }, None,
                                    false, false, h2c, frontend_state, lease, stop, grace,
                                    http2_settings, Some(slots),
                                ).await;
                                return;
                            }
                            connection(
                                stream,
                                router,
                                peer,
                                local,
                                Transport { tls: false },
                                None,
                                prior_h2,
                                extended_connect,
                                h2c && !prior_h2,
                                frontend_state,
                                lease,
                                stop,
                                grace,
                                http2_settings,
                                Default::default(),
                            )
                            .await;
                        }
                    }
                };
                let abort = abort.clone();
                // Boxed once, so that the steps below do not copy it.
                let mut serve = Box::pin(serve);
                #[cfg(test)]
                assert!(std::mem::size_of_val(&*serve) < 8 * 1024);
                let serve = async move {
                    tokio::select! {
                        biased;
                        _ = &mut serve => {}
                        _ = abort.cancelled() => {}
                    }
                };
                match workers {
                    Some(workers) => workers.run(&tasks, serve),
                    None => {
                        tasks.spawn(serve);
                    }
                }
            },
        }
    }
    drop(listener);
    tasks.close();
    let _ = tokio::time::timeout(grace + Duration::from_secs(1), tasks.wait()).await;
    abort.cancel();
    tasks.wait().await;
    Ok(())
}

/// Accepts connections. For workers the socket is not registered with this event loop, because
/// it is served by another one.
enum Acceptor {
    Here(TcpListener),
    /// Not known to an event loop yet.
    #[cfg(unix)]
    Unregistered(std::net::TcpListener),
    #[cfg(unix)]
    Workers(tokio::io::unix::AsyncFd<std::net::TcpListener>),
}
impl Acceptor {
    fn unregistered(listener: TcpListener, workers: bool) -> io::Result<Self> {
        #[cfg(unix)]
        if workers {
            return Ok(Self::Unregistered(listener.into_std()?));
        }
        let _ = workers;
        Ok(Self::Here(listener))
    }
    /// Called on the event loop that accepts.
    fn register(self) -> io::Result<Self> {
        #[cfg(unix)]
        if let Self::Unregistered(listener) = self {
            // SAFETY: the listener owns its descriptor, keeps it open and never replaces it.
            let listener = unsafe {
                tokio::io::unix::AsyncFd::register_with_interest(
                    listener,
                    tokio::io::Interest::READABLE,
                )
            }?;
            return Ok(Self::Workers(listener));
        }
        Ok(self)
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        match self {
            Self::Here(listener) => listener.local_addr(),
            #[cfg(unix)]
            Self::Unregistered(listener) => listener.local_addr(),
            #[cfg(unix)]
            Self::Workers(listener) => listener.get_ref().local_addr(),
        }
    }
    async fn accept(&self) -> io::Result<(Accepted, SocketAddr)> {
        match self {
            Self::Here(listener) => {
                let (stream, peer) = listener.accept().await?;
                Ok((Accepted::Here(stream), peer))
            }
            #[cfg(unix)]
            Self::Unregistered(_) => Err(io::Error::other("listener is not registered")),
            #[cfg(unix)]
            Self::Workers(listener) => {
                let (stream, peer) = listener
                    .async_io(tokio::io::Interest::READABLE, accept_nonblocking)
                    .await?;
                Ok((Accepted::Worker(stream), peer))
            }
        }
    }
}
#[cfg(all(unix, not(target_os = "linux")))]
fn accept_nonblocking(
    listener: &std::net::TcpListener,
) -> io::Result<(std::net::TcpStream, SocketAddr)> {
    let (stream, peer) = listener.accept()?;
    stream.set_nonblocking(true)?;
    Ok((stream, peer))
}
/// The standard library needs a second system call for a socket that does not block.
#[cfg(target_os = "linux")]
fn accept_nonblocking(
    listener: &std::net::TcpListener,
) -> io::Result<(std::net::TcpStream, SocketAddr)> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let mut address = std::mem::MaybeUninit::<libc::sockaddr_storage>::zeroed();
    let mut length = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    let socket = loop {
        let socket = unsafe {
            libc::accept4(
                listener.as_raw_fd(),
                address.as_mut_ptr().cast(),
                &mut length,
                libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            )
        };
        if socket >= 0 {
            break socket;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    // SAFETY: a new descriptor that nothing else owns.
    let stream = unsafe { std::net::TcpStream::from_raw_fd(socket) };
    // SAFETY: zeroed or written by the kernel; the family tells which address it holds.
    let peer = unsafe {
        match libc::c_int::from((*address.as_ptr()).ss_family) {
            libc::AF_INET => {
                let v4 = *address.as_ptr().cast::<libc::sockaddr_in>();
                let ip = std::net::Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr));
                SocketAddr::from((ip, u16::from_be(v4.sin_port)))
            }
            libc::AF_INET6 => {
                let v6 = *address.as_ptr().cast::<libc::sockaddr_in6>();
                SocketAddr::V6(std::net::SocketAddrV6::new(
                    v6.sin6_addr.s6_addr.into(),
                    u16::from_be(v6.sin6_port),
                    v6.sin6_flowinfo,
                    v6.sin6_scope_id,
                ))
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
    };
    Ok((stream, peer))
}

enum Accepted {
    Here(tokio::net::TcpStream),
    #[cfg(unix)]
    Worker(std::net::TcpStream),
}
impl Accepted {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        match self {
            Self::Here(stream) => stream.local_addr(),
            #[cfg(unix)]
            Self::Worker(stream) => stream.local_addr(),
        }
    }
    fn set_nodelay(&self, on: bool) -> io::Result<()> {
        match self {
            Self::Here(stream) => stream.set_nodelay(on),
            #[cfg(unix)]
            Self::Worker(stream) => stream.set_nodelay(on),
        }
    }
    fn into_tokio(self) -> io::Result<tokio::net::TcpStream> {
        match self {
            Self::Here(stream) => Ok(stream),
            #[cfg(unix)]
            Self::Worker(stream) => tokio::net::TcpStream::from_std(stream),
        }
    }
}
#[allow(clippy::too_many_arguments)]
async fn frontend_tls_connection<I>(
    stream: I,
    h2: bool,
    state: &Arc<App>,
    router: Router,
    peer: SocketAddr,
    local: SocketAddr,
    host: Option<String>,
    lease: Arc<ConnectionLease>,
    stop: CancellationToken,
    grace: Duration,
    http2_settings: Http2Connections,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    state.metrics.tls_connections.fetch_add(1, Ordering::Relaxed);
    if h2 {
        state.metrics.http2_connections.fetch_add(1, Ordering::Relaxed);
    }
    let extended_connect = h2 && state.config.load().websocket_rfc8441_on(local, true);
    connection(
        stream,
        router,
        peer,
        local,
        Transport { tls: true },
        host,
        h2,
        extended_connect,
        false,
        Some(state.clone()),
        lease,
        stop,
        grace,
        http2_settings,
        Default::default(),
    )
    .await;
}

fn frontend_tls_failure(
    state: &Arc<App>,
    kind: &'static str,
    error: impl std::fmt::Display,
    peer: SocketAddr,
    local: SocketAddr,
    host: Option<String>,
) {
    state.metrics.tls_handshake_errors.fetch_add(1, Ordering::Relaxed);
    log_protocol_error(Some(state), kind, error, peer, local, "tls", "", 0, host);
}

#[derive(Clone, Copy, Debug)]
enum H2ShutdownCause {
    Idle,
    Lifetime,
    Process,
}
