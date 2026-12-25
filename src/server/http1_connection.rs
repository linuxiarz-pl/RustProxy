#[allow(clippy::too_many_arguments)]
async fn connection<I>(
    stream: I,
    router: Router,
    peer: SocketAddr,
    local: SocketAddr,
    transport: Transport,
    tls_sni: Option<String>,
    h2: bool,
    extended_connect: bool,
    h2c_upgrade: bool,
    frontend_state: Option<Arc<App>>,
    lease: Arc<ConnectionLease>,
    stop: CancellationToken,
    grace: Duration,
    http2_settings: Http2Connections,
    sendfile_slots: TransportSendfileSlots,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if h2 {
        Box::pin(http2_connection(
            stream,
            router,
            peer,
            local,
            transport,
            tls_sni.clone(),
            extended_connect,
            frontend_state.clone(),
            lease,
            stop,
            grace,
            http2_settings,
        ))
        .await;
        return;
    }
    let formatted_peer = Arc::new(crate::forwarding::PeerFormatting::new(peer, local));
    // Simple proxied requests are served by the short path; the first request it does not
    // support continues here, with the bytes that were already read.
    let mut read = Bytes::new();
    let mut handover = None;
    let mut stream = stream;
    if let Some(state) = &frontend_state {
        use crate::proxy::lean;
        let context = lean::Connection {
            state: state.clone(),
            peer,
            local,
            tls: transport.tls,
            http2: false,
            formatted_peer: formatted_peer.clone(),
            lease: lease.clone(),
            stop: stop.clone(),
            // The general path sends files through these slots only from Hyper.
            router: sendfile_slots.is_none().then(|| router.clone()),
        };
        match lean::serve(stream, &context).await {
            lean::Outcome::Closed => return,
            lean::Outcome::Failed(error) => {
                log_protocol_error(
                    frontend_state.as_ref(), "http1_connection_error", &error, peer, local,
                    if transport.tls { "tls" } else { "tcp" }, "1.1", 400, tls_sni.clone(),
                );
                tracing::debug!(%error, "HTTP/1 connection closed");
                return;
            }
            lean::Outcome::General {
                stream: rest,
                read: bytes,
                handover: attempt,
            } => {
                stream = rest;
                read = bytes;
                handover = attempt;
            }
        }
    }
    // Large and rarely needed: kept out of the future that every connection allocates.
    Box::pin(async move {
        let stream = crate::proxy::lean::Replayed::new(read, stream);
        let handover = Arc::new(std::sync::Mutex::new(handover));
        let request_stop = stop.clone();
        let service_frontend_state = frontend_state.clone();
        let service = service_fn(move |mut request: Request<Incoming>| {
            let mut router = router.clone();
            let request_stop = request_stop.clone();
            let request_lease = lease.clone();
            let upgrade_state = service_frontend_state.clone();
            let formatted_peer = formatted_peer.clone();
            let handover = handover.lock().unwrap_or_else(|e| e.into_inner()).take();
            #[cfg(target_os = "linux")]
            let sendfile_slots = sendfile_slots.clone();
            async move {
                let extensions = request.extensions_mut();
                extensions.insert(ConnectionExt {
                    peer: PeerAddr(peer),
                    local: LocalAddr(local),
                    transport,
                    formatted_peer: Some(formatted_peer),
                    lease: request_lease.clone(),
                    stop: ServerShutdown(request_stop.clone()),
                });
                if let Some(handover) = handover {
                    extensions.insert(handover);
                }
                #[cfg(target_os = "linux")]
                if let Some(slots) = sendfile_slots {
                    extensions.insert(slots);
                }
                if let Some(response) = early_data_guard(&mut request) {
                    return Ok::<_, Infallible>(response);
                }

                if h2c_attempt(&request) {
                    if !h2c_upgrade {
                        let (authority, host) = request_log_identity(&request);
                        log_protocol_error_with_identity(
                            upgrade_state.as_ref(),
                            "h2c_upgrade_rejected",
                            "h2c upgrade is disabled on this listener",
                            peer,
                            local,
                            "tcp",
                            "1.1",
                            400,
                            authority,
                            host,
                            None,
                        );
                        return Ok::<_, Infallible>(
                            Response::builder()
                                .status(http::StatusCode::BAD_REQUEST)
                                .header(http::header::CACHE_CONTROL, "no-store")
                                .body(Body::from("h2c upgrade is disabled on this listener"))
                                .expect("static h2c disabled response"),
                        );
                    }
                    let injected_headers = match h2_headers_frame(&request) {
                        Ok(frame) => frame,
                        Err(message) => {
                            let (authority, host) = request_log_identity(&request);
                            log_protocol_error_with_identity(
                                upgrade_state.as_ref(),
                                "h2c_upgrade_invalid",
                                message,
                                peer,
                                local,
                                "tcp",
                                "1.1",
                                400,
                                authority,
                                host,
                                None,
                            );
                            return Ok::<_, Infallible>(
                                Response::builder()
                                    .status(http::StatusCode::BAD_REQUEST)
                                    .header(http::header::CACHE_CONTROL, "no-store")
                                    .body(Body::from(message))
                                    .expect("static h2c validation response"),
                            );
                        }
                    };
                    let on_upgrade = hyper::upgrade::on(&mut request);
                    let upgrade_router = router.clone();
                    let upgrade_stop = request_stop.clone();
                    let upgrade_lease = request_lease.clone();
                    let upgrade_state_for_task = upgrade_state.clone();
                    let task = async move {
                        match on_upgrade.await {
                            Ok(upgraded) => {
                                if let Some(state) = &upgrade_state_for_task {
                                    state
                                        .metrics
                                        .http2_connections
                                        .fetch_add(1, Ordering::Relaxed);
                                }
                                let extended_connect =
                                    upgrade_state_for_task.as_ref().is_some_and(|state| {
                                        state.config.load().websocket_rfc8441_on(local, false)
                                    });
                                let io = H2cUpgradeIo::new(TokioIo::new(upgraded), injected_headers);
                                http2_connection(
                                    io,
                                    upgrade_router,
                                    peer,
                                    local,
                                    Transport { tls: false },
                                    None,
                                    extended_connect,
                                    upgrade_state_for_task.clone(),
                                    upgrade_lease,
                                    upgrade_stop,
                                    grace,
                                    http2_settings,
                                )
                                .await;
                            }
                            Err(error) => {
                                log_protocol_error(
                                    upgrade_state_for_task.as_ref(),
                                    "h2c_transport_error",
                                    &error,
                                    peer,
                                    local,
                                    "tcp",
                                    "2",
                                    0,
                                    None,
                                );
                                tracing::debug!(%error, "h2c upgrade transport failed");
                            }
                        }
                    };
                    if let Some(state) = upgrade_state {
                        state.tunnels.spawn(task);
                    } else {
                        tokio::spawn(task);
                    }
                    return Ok::<_, Infallible>(
                        Response::builder()
                            .status(http::StatusCode::SWITCHING_PROTOCOLS)
                            .header(http::header::CONNECTION, "Upgrade")
                            .header(http::header::UPGRADE, "h2c")
                            .body(Body::empty())
                            .expect("static h2c switching response"),
                    );
                }

                router.call(request.map(Body::new)).await
            }
        });
        let mut builder = http1::Builder::new();
        builder
            .timer(TokioTimer::new())
            .keep_alive(true)
            .max_headers(64)
            .max_buf_size(65_536)
            .header_read_timeout(Duration::from_secs(10));
        let conn = builder
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        tokio::pin!(conn);
        tokio::select! {
            result = &mut conn => {
                if let Err(error) = result {
                    log_protocol_error(
                        frontend_state.as_ref(), "http1_connection_error", &error, peer, local,
                        if transport.tls { "tls" } else { "tcp" }, "1.1", 400, tls_sni.clone(),
                    );
                    tracing::debug!(%error, "HTTP/1 connection closed");
                }
            },
            _ = stop.cancelled() => {
                conn.as_mut().graceful_shutdown(); let _ = tokio::time::timeout(grace, &mut conn).await;
            },
        }
    })
    .await
}
