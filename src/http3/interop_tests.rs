mod interop_tests {
    use bytes::{Buf, Bytes};
    use std::{net::SocketAddr, sync::Arc, time::Duration};

    fn tls_pair() -> (quinn::ServerConfig, quinn::ClientConfig) {
        let provider = Arc::new(crate::tls::ring_provider());
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let cert_der = cert.der().clone();
        let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
        let mut server = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der.clone()], key_der)
            .unwrap();
        server.alpn_protocols = vec![b"h3".to_vec()];
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert_der).unwrap();
        let mut client = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client.alpn_protocols = vec![b"h3".to_vec()];
        (
            quinn::ServerConfig::with_crypto(Arc::new(
                quinn::crypto::rustls::QuicServerConfig::try_from(server).unwrap(),
            )),
            quinn::ClientConfig::new(Arc::new(
                quinn::crypto::rustls::QuicClientConfig::try_from(client).unwrap(),
            )),
        )
    }


    /// Client-side QUIC connection that records every byte the server sends on its
    /// unidirectional streams, keyed by stream type.
    struct RecordingClient {
        inner: h3_quinn::Connection,
        seen: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    struct RecordingRecv {
        inner: h3_quinn::RecvStream,
        index: usize,
        seen: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    impl h3::quic::RecvStream for RecordingRecv {
        type Buf = Bytes;
        fn poll_data(
            &mut self,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<Option<Bytes>, h3::quic::StreamErrorIncoming>> {
            let polled = h3::quic::RecvStream::poll_data(&mut self.inner, cx);
            if let std::task::Poll::Ready(Ok(Some(chunk))) = &polled {
                self.seen.lock().unwrap()[self.index].extend_from_slice(chunk);
            }
            polled
        }
        fn stop_sending(&mut self, error_code: u64) {
            h3::quic::RecvStream::stop_sending(&mut self.inner, error_code)
        }
        fn recv_id(&self) -> h3::quic::StreamId {
            h3::quic::RecvStream::recv_id(&self.inner)
        }
    }

    impl h3::quic::Connection<Bytes> for RecordingClient {
        type RecvStream = RecordingRecv;
        type OpenStreams = h3_quinn::OpenStreams;
        fn poll_accept_recv(
            &mut self,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<RecordingRecv, h3::quic::ConnectionErrorIncoming>> {
            h3::quic::Connection::<Bytes>::poll_accept_recv(&mut self.inner, cx).map_ok(|inner| {
                let mut seen = self.seen.lock().unwrap();
                seen.push(Vec::new());
                RecordingRecv {
                    inner,
                    index: seen.len() - 1,
                    seen: self.seen.clone(),
                }
            })
        }
        fn poll_accept_bidi(
            &mut self,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<Self::BidiStream, h3::quic::ConnectionErrorIncoming>> {
            h3::quic::Connection::<Bytes>::poll_accept_bidi(&mut self.inner, cx)
        }
        fn opener(&self) -> h3_quinn::OpenStreams {
            h3::quic::Connection::<Bytes>::opener(&self.inner)
        }
    }

    impl h3::quic::OpenStreams<Bytes> for RecordingClient {
        type BidiStream = h3_quinn::BidiStream<Bytes>;
        type SendStream = h3_quinn::SendStream<Bytes>;
        fn poll_open_bidi(
            &mut self,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<Self::BidiStream, h3::quic::StreamErrorIncoming>> {
            h3::quic::OpenStreams::<Bytes>::poll_open_bidi(&mut self.inner, cx)
        }
        fn poll_open_send(
            &mut self,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<Self::SendStream, h3::quic::StreamErrorIncoming>> {
            h3::quic::OpenStreams::<Bytes>::poll_open_send(&mut self.inner, cx)
        }
        fn close(&mut self, code: h3::error::Code, reason: &[u8]) {
            h3::quic::OpenStreams::<Bytes>::close(&mut self.inner, code, reason)
        }
    }

    // The HTTP/3 server splits each request stream: the response is written while the request
    // body is still being read in another task (uploads, WebSocket over HTTP/3). The server
    // must send no QPACK decoder or encoder instructions (a regression seen with the hpx-h3
    // 3.0.2 fork, which made Chrome and curl close connections with QPACK_DECODER_STREAM_ERROR).
    #[tokio::test]
    async fn split_request_stream_sends_while_the_body_is_still_uploading() {
        let (server_config, client_config) = tls_pair();
        let server = quinn::Endpoint::server(
            server_config,
            "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        )
        .unwrap();
        let address = server.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let mut h3 = h3::server::builder()
                .build(h3_quinn::Connection::new(connection))
                .await
                .unwrap();
            while let Ok(Some(resolver)) = h3.accept().await {
                let (_request, stream) = resolver.resolve_request().await.unwrap();
                tokio::spawn(async move {
                    let (mut send, mut receive) = stream.split();
                    let reader = tokio::spawn(async move {
                        let mut total = 0usize;
                        while let Some(chunk) = receive.recv_data().await.unwrap() {
                            total += chunk.remaining();
                        }
                        total
                    });
                    let response = http::Response::builder()
                        .status(200)
                        .header("x-repeated", "a-long-header-value-that-should-be-indexed-0123456789")
                        .header("cache-control", "public, max-age=600, stale-while-revalidate=60")
                        .body(())
                        .unwrap();
                    send.send_response(response).await.unwrap();
                    send.send_data(Bytes::from_static(b"started;")).await.unwrap();
                    let total = reader.await.unwrap();
                    send.send_data(Bytes::from(format!("received={total}")))
                        .await
                        .unwrap();
                    send.finish().await.unwrap();
                });
            }
        });

        let mut client = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        client.set_default_client_config(client_config);
        let connection = client.connect(address, "localhost").unwrap().await.unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (mut driver, mut sender) = h3::client::builder()
            .build::<_, _, Bytes>(RecordingClient {
                inner: h3_quinn::Connection::new(connection),
                seen: seen.clone(),
            })
            .await
            .unwrap();
        let drive = tokio::spawn(async move { driver.wait_idle().await });

        for round in 0..5 {
            let request = http::Request::post("https://localhost/upload")
                .header("cookie", "session=0123456789abcdef0123456789abcdef")
                .body(())
                .unwrap();
            let mut stream = sender.send_request(request).await.unwrap();
            stream.send_data(Bytes::from(vec![b'a'; 1000])).await.unwrap();
            // Headers and the first chunk arrive before the upload is finished.
            let response = tokio::time::timeout(Duration::from_secs(5), stream.recv_response())
                .await
                .expect("response headers while the request body is still open")
                .unwrap();
            assert_eq!(response.status(), 200, "round {round}");
            assert_eq!(
                response.headers()["x-repeated"],
                "a-long-header-value-that-should-be-indexed-0123456789"
            );
            assert_eq!(
                response.headers()["cache-control"],
                "public, max-age=600, stale-while-revalidate=60"
            );
            let mut body = Vec::new();
            let first = stream.recv_data().await.unwrap().unwrap();
            body.extend_from_slice(first.chunk());
            assert_eq!(body, b"started;");
            stream.send_data(Bytes::from(vec![b'b'; 2000])).await.unwrap();
            stream.finish().await.unwrap();
            while let Some(mut chunk) = stream.recv_data().await.unwrap() {
                while chunk.has_remaining() {
                    let part = chunk.chunk().to_vec();
                    chunk.advance(part.len());
                    body.extend_from_slice(&part);
                }
            }
            assert_eq!(String::from_utf8(body).unwrap(), "started;received=3000");
        }
        // RFC 9204 4.4.1: no Section Acknowledgment for header blocks without dynamic references.
        // The server advertises a table capacity of 0, so its decoder stream (type 0x03) must
        // carry nothing but the stream type. The hpx-h3 3.0.2 fork sent one ack per request here.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let streams = seen.lock().unwrap().clone();
        let decoder: Vec<_> = streams.iter().filter(|bytes| bytes.first() == Some(&0x03)).collect();
        assert_eq!(decoder.len(), 1, "server QPACK decoder stream: {streams:?}");
        assert_eq!(decoder[0].as_slice(), &[0x03], "decoder instructions sent: {streams:?}");
        // Responses use the static table and literals only: no encoder instructions either.
        let encoder: Vec<_> = streams.iter().filter(|bytes| bytes.first() == Some(&0x02)).collect();
        assert!(encoder.iter().all(|bytes| bytes.len() == 1), "encoder instructions: {streams:?}");
        drop(sender);
        client.close(0u32.into(), b"done");
        let _ = tokio::time::timeout(Duration::from_secs(2), drive).await;
        server_task.abort();
    }

    // The proxy body must keep the typed HTTP/3 error, so that a cancelled upload is told apart
    // from an invalid one.
    #[tokio::test]
    async fn upload_reset_keeps_its_code_in_the_request_body_error() {
        use http_body_util::BodyExt;
        for (code, abort) in [
            (h3::error::Code::H3_REQUEST_CANCELLED, true),
            (h3::error::Code::H3_INTERNAL_ERROR, false),
        ] {
            let (server_config, client_config) = tls_pair();
            let server = quinn::Endpoint::server(
                server_config,
                "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            )
            .unwrap();
            let address = server.local_addr().unwrap();
            let server_task = tokio::spawn(async move {
                let connection = server.accept().await.unwrap().await.unwrap();
                let mut h3 = h3::server::builder()
                    .build(h3_quinn::Connection::new(connection))
                    .await
                    .unwrap();
                let resolver = h3.accept().await.unwrap().unwrap();
                let (_request, stream) = resolver.resolve_request().await.unwrap();
                let (_send, stream) = stream.split();
                let mut body = super::ReceiveBody {
                    stream,
                    expected: None,
                    received: 0,
                    data_done: false,
                    done: false,
                };
                loop {
                    match body.frame().await.expect("an error before the end") {
                        Ok(_) => {}
                        Err(error) => break error,
                    }
                }
            });
            let mut client = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
            client.set_default_client_config(client_config);
            let connection = client.connect(address, "localhost").unwrap().await.unwrap();
            let (mut driver, mut sender) =
                h3::client::new(h3_quinn::Connection::new(connection)).await.unwrap();
            let drive = tokio::spawn(async move { driver.wait_idle().await });
            let request = http::Request::post("https://localhost/upload").body(()).unwrap();
            let mut stream = sender.send_request(request).await.unwrap();
            stream.send_data(Bytes::from_static(b"part")).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            stream.stop_stream(code);
            let error = tokio::time::timeout(Duration::from_secs(5), server_task)
                .await
                .unwrap()
                .unwrap();
            let typed = error
                .get_ref()
                .and_then(|error| error.downcast_ref::<h3::error::StreamError>())
                .expect("typed HTTP/3 error");
            assert_eq!(super::client_aborted_upload(typed), abort, "{typed:?}");
            drive.abort();
        }
    }
}
