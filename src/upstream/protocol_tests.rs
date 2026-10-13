// Real Hyper + Rustls upstream peers, independent of the Python mock.
async fn tls_origin(
    offer_h2: bool,
) -> (
    std::net::SocketAddr,
    tokio::sync::oneshot::Receiver<(Option<Vec<u8>>, Version)>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![pair.cert.der().clone()], key.into())
        .unwrap();
    config.alpn_protocols = if offer_h2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let (observed_tx, observed_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        // For an H2-only client and H1-only server, negotiation can fail
        // before any HTTP request is delivered. That is the desired error.
        let Ok(tls) = acceptor.accept(tcp).await else {
            return;
        };
        let alpn = tls.get_ref().1.alpn_protocol().map(|value| value.to_vec());
        let observed = Arc::new(std::sync::Mutex::new(Some(observed_tx)));
        let negotiated_h2 = alpn.as_deref() == Some(b"h2".as_slice());
        let service = service_fn(move |request: Request<hyper::body::Incoming>| {
            let observed = observed.clone();
            let alpn = alpn.clone();
            async move {
                if let Some(sender) = observed.lock().unwrap().take() {
                    let _ = sender.send((alpn, request.version()));
                }
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"upstream-ok"))))
            }
        });
        if negotiated_h2 {
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls), service)
                .await;
        } else {
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tls), service)
                .await;
        }
    });
    (address, observed_rx, server)
}

fn protocol_backend(address: std::net::SocketAddr, scheme: &str, mode: &str) -> Backend {
    serde_json::from_value(serde_json::json!({
        "id": "protocol-probe",
        "url": format!("{scheme}://{address}"),
        "protocol": mode,
        "allow_private": true
    }))
    .unwrap()
}

async fn protocol_request(
    backend: &Backend,
    websocket: bool,
) -> Result<Response<hyper::body::Incoming>, hyper_util::client::legacy::Error> {
    let client = client(backend, AddressPolicy::new(backend).unwrap(), websocket).unwrap();
    let request = Request::builder()
        .uri(format!("{}/probe", backend.url))
        .body(Body::empty())
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), client.request(request))
        .await
        .expect("TLS/HTTP handshake exceeded test deadline")
}

#[tokio::test]
async fn https_auto_chooses_h2_by_alpn_without_replaying_request() {
    let (address, observed, server) = tls_origin(true).await;
    let backend = protocol_backend(address, "https", "auto");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        Bytes::from_static(b"upstream-ok")
    );
    let (alpn, version) = observed.await.unwrap();
    assert_eq!(alpn.as_deref(), Some(b"h2".as_slice()));
    assert_eq!(version, Version::HTTP_2);
    server.abort();
}

#[tokio::test]
async fn https_auto_negotiates_http1_before_sending_to_h1_only_peer() {
    let (address, observed, server) = tls_origin(false).await;
    let backend = protocol_backend(address, "https", "auto");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    let (alpn, version) = observed.await.unwrap();
    assert_eq!(alpn.as_deref(), Some(b"http/1.1".as_slice()));
    assert_eq!(version, Version::HTTP_11);
    server.abort();
}

#[tokio::test]
async fn explicit_https_h2_requires_h2_and_refuses_h1_only_peer() {
    let (address, _observed, server) = tls_origin(false).await;
    let backend = protocol_backend(address, "https", "h2");
    assert!(protocol_request(&backend, false).await.is_err());
    server.abort();
}

#[tokio::test]
async fn explicit_https_h2_selects_h2_via_alpn() {
    let (address, observed, server) = tls_origin(true).await;
    let backend = protocol_backend(address, "https", "h2");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    let (alpn, version) = observed.await.unwrap();
    assert_eq!(alpn.as_deref(), Some(b"h2".as_slice()));
    assert_eq!(version, Version::HTTP_2);
    server.abort();
}

#[tokio::test]
async fn saved_legacy_https_http2_keeps_h1_fallback() {
    let (address, observed, server) = tls_origin(false).await;
    let backend = protocol_backend(address, "https", "http2");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    let (alpn, version) = observed.await.unwrap();
    assert_eq!(alpn.as_deref(), Some(b"http/1.1".as_slice()));
    assert_eq!(version, Version::HTTP_11);
    server.abort();
}

#[tokio::test]
async fn saved_legacy_https_http2_still_prefers_h2() {
    let (address, observed, server) = tls_origin(true).await;
    let backend = protocol_backend(address, "https", "http2");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    let (alpn, version) = observed.await.unwrap();
    assert_eq!(alpn.as_deref(), Some(b"h2".as_slice()));
    assert_eq!(version, Version::HTTP_2);
    server.abort();
}

#[tokio::test]
async fn explicit_https_http1_does_not_offer_h2_to_h2_capable_peer() {
    let (address, observed, server) = tls_origin(true).await;
    let backend = protocol_backend(address, "https", "http1");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    let (alpn, version) = observed.await.unwrap();
    assert_ne!(alpn.as_deref(), Some(b"h2".as_slice()));
    assert_eq!(version, Version::HTTP_11);
    server.abort();
}

#[tokio::test]
async fn websocket_isolated_client_stays_on_http1_even_with_h2_backend() {
    let (address, observed, server) = tls_origin(true).await;
    let backend = protocol_backend(address, "https", "http2");
    let response = protocol_request(&backend, true).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    let (alpn, version) = observed.await.unwrap();
    assert_ne!(alpn.as_deref(), Some(b"h2".as_slice()));
    assert_eq!(version, Version::HTTP_11);
    server.abort();
}

#[tokio::test]
async fn cleartext_auto_does_not_attempt_unsafe_h2c_probe() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let service = service_fn(|request: Request<hyper::body::Incoming>| async move {
            assert_eq!(request.version(), Version::HTTP_11);
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"h1"))))
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(tcp), service)
            .await;
    });
    let backend = protocol_backend(address, "http", "auto");
    let response = protocol_request(&backend, false).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    server.abort();
}

#[test]
fn default_protocol_and_serialization_are_backward_compatible() {
    let backend: Backend = serde_json::from_value(serde_json::json!({
        "id": "legacy", "url": "http://example.org", "allow_private": false
    }))
    .unwrap();
    assert_eq!(backend.protocol, crate::config::UpstreamProtocol::Http1);
    for (name, expected) in [
        ("http1", crate::config::UpstreamProtocol::Http1),
        ("auto", crate::config::UpstreamProtocol::Auto),
        ("http2", crate::config::UpstreamProtocol::Http2),
        ("h2", crate::config::UpstreamProtocol::H2),
    ] {
        assert_eq!(
            serde_json::from_str::<crate::config::UpstreamProtocol>(&format!("\"{name}\""))
                .unwrap(),
            expected
        );
        assert_eq!(
            serde_json::to_string(&expected).unwrap(),
            format!("\"{name}\"")
        );
    }
}

// Exercise real TLS ALPN and the actual Hyper connector rather than only the
// local authority helper. The public Host must never become a DNS/TCP target.
async fn tls_authority_origin(
    offer_h2: bool,
) -> (
    std::net::SocketAddr,
    tokio::sync::oneshot::Receiver<(Version, Option<String>, Option<String>, Option<String>)>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions().unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![pair.cert.der().clone()], key.into()).unwrap();
    config.alpn_protocols = if offer_h2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let (observed_tx, observed_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let tls = acceptor.accept(stream).await.unwrap();
        let sni = tls.get_ref().1.server_name().map(str::to_owned);
        let observed = Arc::new(std::sync::Mutex::new(Some(observed_tx)));
        let service = service_fn(move |request: Request<hyper::body::Incoming>| {
            let observed = observed.clone();
            let sni = sni.clone();
            async move {
                if let Some(tx) = observed.lock().unwrap().take() {
                    let authority = request.uri().authority().map(|v| v.as_str().to_owned());
                    let host = request.headers().get("host")
                        .map(|v| v.to_str().unwrap().to_owned());
                    let _ = tx.send((request.version(), authority, host, sni));
                }
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"ok"))))
            }
        });
        if offer_h2 {
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls), service).await;
        } else {
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tls), service).await;
        }
    });
    (address, observed_rx, server)
}

#[tokio::test]
async fn strict_h2_preserves_public_authority_while_tcp_and_sni_use_private_origin() {
    let (address, seen, server) = tls_authority_origin(true).await;
    let mut backend = protocol_backend(address, "https", "h2");
    backend.tls_server_name = Some("localhost".into());
    backend.preserve_host = true;
    let client = client(&backend, AddressPolicy::new(&backend).unwrap(), false).unwrap();
    let request = Request::builder().version(Version::HTTP_2)
        .uri("https://unitraklub.pl/block_refresh/block/10")
        .body(Body::empty()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(5), client.request(request))
        .await.unwrap().unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    let (version, authority, host, sni) = seen.await.unwrap();
    assert_eq!(version, Version::HTTP_2);
    assert_eq!(authority.as_deref(), Some("unitraklub.pl"));
    assert!(host.is_none(), "Strict H2 must not duplicate :authority with Host");
    assert_eq!(sni.as_deref(), Some("localhost"));
    server.abort();
}

#[tokio::test]
async fn auto_h1_fallback_preserves_public_host_without_resolving_it() {
    let (address, seen, server) = tls_authority_origin(false).await;
    let mut backend = protocol_backend(address, "https", "auto");
    backend.tls_server_name = Some("localhost".into());
    backend.preserve_host = true;
    let client = client(&backend, AddressPolicy::new(&backend).unwrap(), false).unwrap();
    let request = Request::builder().version(Version::HTTP_11)
        .uri("https://unitraklub.pl/block_refresh/block/10")
        .header("host", "unitraklub.pl")
        .body(Body::empty()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(5), client.request(request))
        .await.unwrap().unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    let (version, _authority, host, sni) = seen.await.unwrap();
    assert_eq!(version, Version::HTTP_11);
    assert_eq!(host.as_deref(), Some("unitraklub.pl"));
    assert_eq!(sni.as_deref(), Some("localhost"));
    server.abort();
}

#[tokio::test]
async fn auto_h2_alpn_retains_same_public_host_and_pinned_tls_origin() {
    let (address, seen, server) = tls_authority_origin(true).await;
    let mut backend = protocol_backend(address, "https", "auto");
    backend.tls_server_name = Some("localhost".into());
    backend.preserve_host = true;
    let client = client(&backend, AddressPolicy::new(&backend).unwrap(), false).unwrap();
    let request = Request::builder().version(Version::HTTP_11)
        .uri("https://unitraklub.pl/block_refresh/block/10")
        .header("host", "unitraklub.pl")
        .body(Body::empty()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(5), client.request(request))
        .await.unwrap().unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    let (version, authority, host, sni) = seen.await.unwrap();
    assert_eq!(version, Version::HTTP_2);
    // Legacy Hyper may preserve H1-compatible Host on ALPN H2; neither value
    // may select a different origin or differ from the intended public name.
    assert_eq!(authority.or(host).as_deref(), Some("unitraklub.pl"));
    assert_eq!(sni.as_deref(), Some("localhost"));
    server.abort();
}

#[tokio::test]
async fn cleartext_h2c_preserves_public_authority_and_pins_socket() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, observed) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let result = Arc::new(std::sync::Mutex::new(Some(tx)));
        let service = service_fn(move |request: Request<hyper::body::Incoming>| {
            let result = result.clone();
            async move {
                if let Some(tx) = result.lock().unwrap().take() {
                    let _ = tx.send(request.uri().authority().map(|v| v.as_str().to_owned()));
                }
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"ok"))))
            }
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(stream), service).await;
    });
    let backend = protocol_backend(address, "http", "h2");
    let client = client(&backend, AddressPolicy::new(&backend).unwrap(), false).unwrap();
    let request = Request::builder().version(Version::HTTP_2)
        .uri("http://unitraklub.pl/test")
        .body(Body::empty()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(5), client.request(request))
        .await.unwrap().unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    assert_eq!(observed.await.unwrap().as_deref(), Some("unitraklub.pl"));
    server.abort();
}
