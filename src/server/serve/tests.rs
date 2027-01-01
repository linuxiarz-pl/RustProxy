mod h2c_tests {
    use super::*;
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn h2_prior_knowledge_preface_is_distinguished_from_http1() {
        assert!(h2_prior_knowledge_prefix(b"P"));
        assert!(h2_prior_knowledge_prefix(b"PRI * HTTP/2.0\r\n"));
        assert!(h2_prior_knowledge_prefix(HTTP2_PRIOR_KNOWLEDGE_PREFACE));
        assert!(!h2_prior_knowledge_prefix(b"POST / HTTP/1.1\r\n"));
        assert!(!h2_prior_knowledge_prefix(b"GET / HTTP/1.1\r\n"));
    }

    #[test]
    fn h2c_upgrade_validation_rejects_missing_settings_and_bodies() {
        let missing = Request::builder()
            .method("GET")
            .uri("/upgrade")
            .version(http::Version::HTTP_11)
            .header("host", "localhost")
            .header("connection", "Upgrade")
            .header("upgrade", "h2c")
            .body(())
            .unwrap();
        assert!(h2_headers_frame(&missing).is_err());

        let body = Request::builder()
            .method("POST")
            .uri("/upgrade")
            .version(http::Version::HTTP_11)
            .header("host", "localhost")
            .header("connection", "Upgrade, HTTP2-Settings")
            .header("upgrade", "h2c")
            .header("http2-settings", "")
            .header("content-length", "1")
            .body(())
            .unwrap();
        assert!(h2_headers_frame(&body).is_err());
    }

    async fn read_http1_head(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
        let mut all = Vec::new();
        let mut byte = [0u8; 1];
        while !all.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await.unwrap();
            all.push(byte[0]);
            assert!(all.len() < 8192, "HTTP/1 response head exceeded test bound");
        }
        all
    }

    async fn try_read_h2_frame(
        stream: &mut tokio::net::TcpStream,
    ) -> io::Result<(u8, u8, u32, Vec<u8>)> {
        let mut header = [0u8; 9];
        stream.read_exact(&mut header).await?;
        let length =
            ((header[0] as usize) << 16) | ((header[1] as usize) << 8) | header[2] as usize;
        if length > 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpectedly large HTTP/2 test frame",
            ));
        }
        let mut payload = vec![0u8; length];
        stream.read_exact(&mut payload).await?;
        let stream_id =
            u32::from_be_bytes([header[5], header[6], header[7], header[8]]) & 0x7fff_ffff;
        Ok((header[3], header[4], stream_id, payload))
    }

    async fn read_h2_frame(stream: &mut tokio::net::TcpStream) -> (u8, u8, u32, Vec<u8>) {
        try_read_h2_frame(stream).await.unwrap()
    }

    async fn start_direct_h2(
        router: Router,
        settings: Http2Connections,
    ) -> (
        tokio::net::TcpStream,
        CancellationToken,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let server_stop = stop.clone();
        let server = tokio::spawn(async move {
            let (stream, peer) = listener.accept().await.unwrap();
            let local = stream.local_addr().unwrap();
            let permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
            let lease = Arc::new(ConnectionLease {
                _client: None,
                _permit: permit,
                metrics: None,
                early: Default::default(),
            });
            http2_connection(
                stream,
                router,
                peer,
                local,
                Transport { tls: false },
                None,
                false,
                None,
                lease,
                server_stop,
                Duration::from_secs(5),
                settings,
            )
            .await;
        });
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client
            .write_all(HTTP2_PRIOR_KNOWLEDGE_PREFACE)
            .await
            .unwrap();
        client
            .write_all(&[0, 0, 0, 0x4, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        (client, stop, server)
    }

    #[tokio::test]
    async fn http1_h2c_upgrade_bootstraps_request_as_http2_stream_one() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let server_stop = stop.clone();
        let router = Router::new().route("/upgrade", get(|| async { "h2c-ok" }));
        let server = tokio::spawn(async move {
            serve_inner(
                listener,
                router,
                server_stop,
                Arc::new(Semaphore::new(8)),
                Duration::from_secs(1),
                None,
                None,
                true,
                None,
                Http2Connections::default(),
                None,
            )
            .await
            .unwrap();
        });

        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client
            .write_all(
                b"GET /upgrade HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: \r\n\r\n",
            )
            .await
            .unwrap();
        let response = read_http1_head(&mut client).await;
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 101"), "{response}");
        assert!(response.to_ascii_lowercase().contains("upgrade: h2c"));

        client
            .write_all(HTTP2_PRIOR_KNOWLEDGE_PREFACE)
            .await
            .unwrap();
        client
            .write_all(&[0, 0, 0, 0x4, 0, 0, 0, 0, 0])
            .await
            .unwrap();

        let mut saw_stream_one_headers = false;
        let mut body = Vec::new();
        for _ in 0..16 {
            let (kind, flags, stream_id, payload) =
                tokio::time::timeout(Duration::from_secs(2), read_h2_frame(&mut client))
                    .await
                    .expect("HTTP/2 response frame timeout");
            if kind == 0x1 && stream_id == 1 {
                saw_stream_one_headers = true;
            }
            if kind == 0x0 && stream_id == 1 {
                body.extend_from_slice(&payload);
                if flags & 0x1 != 0 {
                    break;
                }
            }
        }
        assert!(saw_stream_one_headers, "missing stream 1 response HEADERS");
        assert_eq!(body, b"h2c-ok");

        stop.cancel();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn h2_idle_connection_sends_goaway_before_closing() {
        let settings = Http2Connections {
            idle_timeout_seconds: 1,
            max_connection_lifetime_seconds: 0,
            drain_timeout_seconds: 1,
        };
        let (mut client, stop, server) = start_direct_h2(Router::new(), settings).await;
        let saw_goaway = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match try_read_h2_frame(&mut client).await {
                    Ok((0x7, _, 0, _)) => return true,
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        })
        .await
        .expect("idle HTTP/2 shutdown did not complete");
        assert!(saw_goaway, "idle shutdown must send GOAWAY");
        stop.cancel();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn accepted_sockets_do_not_block_and_know_their_peer() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(listener) = std::net::TcpListener::bind(address) else {
                continue; // No IPv6 on this machine.
            };
            let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (stream, peer) = accept_nonblocking(&listener).unwrap();
            assert_eq!(peer, client.local_addr().unwrap());
            assert_eq!(peer, stream.peer_addr().unwrap());
            let mut byte = [0];
            let error = std::io::Read::read(&mut &stream, &mut byte).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        }
    }

    /// The timer waits for a stream that is silent for longer than the idle time, and then for
    /// the idle time after its end.
    #[tokio::test]
    async fn h2_idle_wait_continues_after_a_long_stream() {
        let state = H2ConnectionState::new();
        let idle = Duration::from_millis(40);
        for _ in 0..3 {
            let stream = H2StreamLease::begin(state.clone());
            let wait = tokio::spawn(wait_for_h2_idle(state.clone(), idle));
            tokio::time::sleep(Duration::from_millis(120)).await;
            assert!(!wait.is_finished());
            let ended = std::time::Instant::now();
            drop(stream);
            tokio::time::timeout(Duration::from_secs(5), wait)
                .await
                .expect("the end of the last stream was missed")
                .unwrap();
            assert!(ended.elapsed() >= Duration::from_millis(35));
        }
    }

    #[tokio::test]
    async fn h2_idle_wait_does_not_close_an_active_stream() {
        let state = H2ConnectionState::new();
        let stream = H2StreamLease::begin(state.clone());
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(tokio::time::timeout(
            Duration::from_millis(30),
            wait_for_h2_idle(state.clone(), Duration::from_millis(10))
        )
        .await
        .is_err());
        drop(stream);
        tokio::time::timeout(
            Duration::from_millis(100),
            wait_for_h2_idle(state, Duration::from_millis(10)),
        )
        .await
        .expect("idle shutdown should become eligible after the stream finishes");
    }

    #[tokio::test]
    async fn h2_lifetime_goaway_is_bounded_by_drain_timeout() {
        let blocker = Arc::new(Notify::new());
        let wait = blocker.clone();
        let router = Router::new().route(
            "/hold",
            get(move || {
                let wait = wait.clone();
                async move {
                    wait.notified().await;
                    "done"
                }
            }),
        );
        let settings = Http2Connections {
            idle_timeout_seconds: 60,
            max_connection_lifetime_seconds: 1,
            drain_timeout_seconds: 1,
        };
        let (mut client, _stop, server) = start_direct_h2(router, settings).await;
        let upgrade = Request::builder()
            .method("GET")
            .uri("/hold")
            .version(http::Version::HTTP_11)
            .header("host", "localhost")
            .header("connection", "Upgrade, HTTP2-Settings")
            .header("upgrade", "h2c")
            .header("http2-settings", "")
            .body(())
            .unwrap();
        client
            .write_all(&h2_headers_frame(&upgrade).unwrap())
            .await
            .unwrap();

        let saw_goaway_and_close = tokio::time::timeout(Duration::from_secs(4), async {
            let mut saw_goaway = false;
            loop {
                match try_read_h2_frame(&mut client).await {
                    Ok((0x7, _, 0, _)) => saw_goaway = true,
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        return saw_goaway;
                    }
                    Err(_) => return saw_goaway,
                }
            }
        })
        .await
        .expect("lifetime/drain shutdown exceeded its bound");
        assert!(
            saw_goaway_and_close,
            "lifetime shutdown must send GOAWAY before drain timeout closes TCP"
        );
        server.await.unwrap();
        drop(blocker);
    }

    #[tokio::test]
    async fn h2_lifetime_allows_active_stream_to_finish_during_drain() {
        let blocker = Arc::new(Notify::new());
        let wait = blocker.clone();
        let router = Router::new().route(
            "/hold",
            get(move || {
                let wait = wait.clone();
                async move {
                    wait.notified().await;
                    "done"
                }
            }),
        );
        let settings = Http2Connections {
            idle_timeout_seconds: 60,
            max_connection_lifetime_seconds: 1,
            drain_timeout_seconds: 3,
        };
        let (mut client, _stop, server) = start_direct_h2(router, settings).await;
        let request = Request::builder()
            .method("GET")
            .uri("/hold")
            .version(http::Version::HTTP_11)
            .header("host", "localhost")
            .header("connection", "Upgrade, HTTP2-Settings")
            .header("upgrade", "h2c")
            .header("http2-settings", "")
            .body(())
            .unwrap();
        client
            .write_all(&h2_headers_frame(&request).unwrap())
            .await
            .unwrap();
        let release = blocker.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1_250)).await;
            release.notify_waiters();
        });

        let (saw_goaway, saw_end_stream) = tokio::time::timeout(Duration::from_secs(4), async {
            let mut saw_goaway = false;
            let mut saw_end_stream = false;
            loop {
                match try_read_h2_frame(&mut client).await {
                    Ok((0x7, _, 0, _)) => saw_goaway = true,
                    Ok((kind, flags, 1, _)) if (kind == 0x0 || kind == 0x1) && flags & 0x1 != 0 => {
                        saw_end_stream = true;
                        if saw_goaway {
                            return (true, true);
                        }
                    }
                    Ok(_) => {}
                    Err(_) => return (saw_goaway, saw_end_stream),
                }
            }
        })
        .await
        .expect("active stream did not drain within the configured bound");
        assert!(saw_goaway, "lifetime shutdown must send GOAWAY");
        assert!(
            saw_end_stream,
            "an accepted stream must be allowed to finish during drain"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn malformed_h2c_upgrade_is_rejected_before_switching_protocols() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let server_stop = stop.clone();
        let server = tokio::spawn(async move {
            serve_inner(
                listener,
                Router::new(),
                server_stop,
                Arc::new(Semaphore::new(8)),
                Duration::from_secs(1),
                None,
                None,
                true,
                None,
                Http2Connections::default(),
                None,
            )
            .await
            .unwrap();
        });
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client
            .write_all(
                b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: h2c\r\n\r\n",
            )
            .await
            .unwrap();
        let response = String::from_utf8(read_http1_head(&mut client).await).unwrap();
        assert!(response.starts_with("HTTP/1.1 400"), "{response}");
        stop.cancel();
        server.await.unwrap();
    }

    /// Counts writes and accepts at most seven bytes at a time once `narrow` is set.
    struct Recorder {
        writes: Vec<Vec<u8>>,
        narrow: bool,
    }
    impl AsyncWrite for Recorder {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut TaskContext<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            let count = if self.narrow { buf.len().min(7) } else { buf.len() };
            self.writes.push(buf[..count].to_vec());
            Poll::Ready(Ok(count))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn http2_frames_of_one_round_leave_together_and_in_order() {
        use tokio::io::AsyncWriteExt;
        for narrow in [false, true] {
            let mut io = H2BatchedIo::new(Recorder {
                writes: Vec::new(),
                narrow,
            });
            let mut sent = Vec::new();
            for size in [10usize, 300, 9_000, 9_000, 40_000, 5, H2_BATCH, 1] {
                let part: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
                io.write_all(&part).await.unwrap();
                sent.extend_from_slice(&part);
            }
            io.flush().await.unwrap();
            assert!(io.pending.is_empty());
            assert_eq!(io.inner.writes.concat(), sent);
            io.inner.writes.clear();
            for part in [&b"one "[..], b"two "] {
                io.write_all(part).await.unwrap();
            }
            assert!(io.inner.writes.is_empty(), "written with the flush");
            io.write_all(b"three").await.unwrap();
            io.shutdown().await.unwrap();
            assert_eq!(io.inner.writes.concat(), b"one two three");
            assert_eq!(io.inner.writes.len(), if narrow { 2 } else { 1 });
        }
    }

    #[tokio::test]
    async fn workers_serve_share_and_finish_connections() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (workers, running) = workers::Workers::spawn(2).unwrap();
        let workers: &'static workers::Workers = Box::leak(Box::new(workers));
        let router = Router::new()
            .route(
                "/place",
                axum::routing::get(|| async {
                    // A spawned task stays with its connection.
                    let task = tokio::spawn(async { workers::current() });
                    assert_eq!(task.await.unwrap(), workers::current());
                    workers::current().to_string()
                }),
            )
            .route(
                "/slow",
                axum::routing::get(|| async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    "done"
                }),
            )
            .route("/stuck", axum::routing::get(std::future::pending::<()>));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let listener = Acceptor::unregistered(listener, true).unwrap();
        let server = tokio::spawn(workers.listen(accept_loop(
            listener,
            router,
            stop.clone(),
            Arc::new(Semaphore::new(8)),
            Duration::from_millis(400),
            None,
            None,
            false,
            None,
            Http2Connections::default(),
            Some(workers),
        )));
        let mut clients = Vec::new();
        let mut places = Vec::new();
        for _ in 0..4 {
            let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
            for _ in 0..2 {
                client
                    .write_all(b"GET /place HTTP/1.1\r\nHost: a\r\n\r\n")
                    .await
                    .unwrap();
                let mut answer = vec![0; 1024];
                let count = client.read(&mut answer).await.unwrap();
                places.push(answer[count - 1]);
            }
            clients.push(client);
        }
        // Each connection stays where it is, and both workers have two of them.
        for pair in places.chunks(2) {
            assert_eq!(pair[0], pair[1]);
        }
        places.sort();
        assert_eq!(places, *b"11112222");
        clients[0].write_all(b"GET /slow HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
        clients[1].write_all(b"GET /stuck HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop.cancel();
        let mut answer = String::new();
        clients[0].read_to_string(&mut answer).await.unwrap();
        assert!(answer.ends_with("done"), "{answer}");
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("a stuck request does not hold the shutdown")
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
        tokio::task::spawn_blocking(move || drop(running)).await.unwrap();
    }
}
