mod quic_split_tests {
    use super::quic_split::SplitConnection;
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

    // The send half of a split request stream must keep working with hpx-h3 3.x: the response
    // is written while the request body is still being read in another task, and repeated
    // header values go through the dynamic QPACK table the client allows.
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
                .build(SplitConnection::new(connection))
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
        let (mut driver, mut sender) = h3::client::builder()
            .qpack_max_table_capacity(4096)
            .qpack_blocked_streams(16)
            .build::<_, _, Bytes>(h3::quinn::Connection::new(connection))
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
        drop(sender);
        client.close(0u32.into(), b"done");
        let _ = tokio::time::timeout(Duration::from_secs(2), drive).await;
        server_task.abort();
    }

    #[test]
    fn peer_qpack_table_capacity_is_rewritten_to_zero_in_place() {
        use super::quic_split::{rewrite_control_prefix, Prefix};
        // control stream type 0x00, SETTINGS frame 0x04, length 10:
        //   QPACK_MAX_TABLE_CAPACITY (0x01) = 65536 (4-byte varint),
        //   MAX_FIELD_SECTION_SIZE (0x06) = 16383 (2-byte varint),
        //   QPACK_BLOCKED_STREAMS (0x07) = 0 (1 byte)
        let original = vec![
            0x00, 0x04, 0x0a, 0x01, 0x80, 0x01, 0x00, 0x00, 0x06, 0x7f, 0xff, 0x07, 0x00,
        ];
        let mut frame = original.clone();
        assert_eq!(rewrite_control_prefix(&mut frame), Prefix::Rewritten);
        assert_eq!(frame.len(), original.len());
        assert_eq!(&frame[3..8], &[0x01, 0x80, 0x00, 0x00, 0x00]);
        assert_eq!(&frame[8..], &original[8..]);
        // Split delivery: incomplete until the whole SETTINGS payload is there.
        for cut in 0..original.len() {
            let mut partial = original[..cut].to_vec();
            assert_eq!(rewrite_control_prefix(&mut partial), Prefix::Incomplete, "cut {cut}");
        }
        // QPACK encoder (0x02) and other unidirectional streams are untouched.
        let mut encoder_stream = vec![0x02, 0x3f, 0xe1, 0x1f];
        assert_eq!(rewrite_control_prefix(&mut encoder_stream), Prefix::PassThrough);
        assert_eq!(encoder_stream, vec![0x02, 0x3f, 0xe1, 0x1f]);
    }
}
