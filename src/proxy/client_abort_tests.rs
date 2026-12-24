// Requests whose body the client breaks off, sent through the whole proxy over real sockets.
mod client_abort_tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
        logging::LogEntry,
        server::{LocalAddr, PeerAddr, Transport},
    };
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use tempfile::TempDir;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::mpsc,
    };
    use tower::ServiceExt;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Origin {
        /// Reads requests and never answers.
        Http1Silent,
        /// Answers with response headers at once, then keeps reading.
        Http1EarlyResponse,
        /// Closes the connection after the request head.
        Http1Close,
        Http2Silent,
    }

    struct Fixture {
        app: Arc<App>,
        h1: std::net::SocketAddr,
        h2: std::net::SocketAddr,
        /// One message per read of the origin.
        received: mpsc::UnboundedReceiver<()>,
        logs: tokio::sync::broadcast::Receiver<LogEntry>,
        _directory: TempDir,
    }

    async fn origin(listener: TcpListener, kind: Origin, received: mpsc::UnboundedSender<()>) {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let received = received.clone();
            tokio::spawn(async move {
                if kind == Origin::Http2Silent {
                    let mut connection = h2::server::handshake(stream).await.unwrap();
                    let mut requests = Vec::new();
                    while let Some(Ok(request)) = connection.accept().await {
                        let _ = received.send(());
                        requests.push(request);
                    }
                    return;
                }
                let mut chunk = [0u8; 4096];
                let mut answered = false;
                while let Ok(1..) = stream.read(&mut chunk).await {
                    let _ = received.send(());
                    if kind == Origin::Http1Close {
                        return;
                    }
                    if kind == Origin::Http1EarlyResponse && !answered {
                        answered = true;
                        let head = b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npart";
                        stream.write_all(head).await.unwrap();
                    }
                }
            });
        }
    }

    impl Fixture {
        async fn new(kind: Origin) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (sender, received) = mpsc::unbounded_channel();
            tokio::spawn(origin(listener, kind, sender));

            let h1_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let h1 = h1_listener.local_addr().unwrap();
            let h2_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let h2 = h2_listener.local_addr().unwrap();
            let protocol = if kind == Origin::Http2Silent {
                "http2"
            } else {
                "http1"
            };
            let config: Config = serde_json::from_value(serde_json::json!({
                "vhosts": [{
                    "id": "app", "frontend": {"hosts": ["app.test"], "listener_ids": ["http"]},
                    "backends": [{"id": "one", "allow_private": true, "protocol": protocol,
                                  "url": format!("http://127.0.0.1:{port}")}],
                    // A single counted failure takes the backend out of service.
                    "load_balancing": {
                        "health_check": {"mode": "off"},
                        "passive_health": {"enabled": true, "fall": 1}
                    },
                    "cache": {"enabled": false}
                }],
                "cache": {"enabled": false},
                "geoip_updates": {"enabled": false},
                "listeners": {"endpoints": [{"id": "http", "name": "http", "enabled": true,
                    "binding": {"address": h1.to_string(), "tls": false, "http2": false}}]}
            }))
            .unwrap();
            let directory = TempDir::new().unwrap();
            let policy = ValidationPolicy {
                tls_addr: None,
                cert_dir: None,
                data_dir: None,
                proxy_addr: h1,
                admin_addr: "127.0.0.1:9090".parse().unwrap(),
            };
            let store = Store::open(&directory.path().join("db"), &config)
                .await
                .unwrap();
            let auth = Auth::new(store.clone(), directory.path().to_owned())
                .await
                .unwrap();
            let snapshot = config::compile(config, 0, &policy).unwrap();
            let seconds = Duration::from_secs;
            let app = App::new(
                store,
                snapshot,
                policy,
                auth,
                32,
                seconds(20),
                seconds(20),
                seconds(30),
            );
            tokio::spawn(crate::server::serve_frontend(
                h1_listener,
                router(app.clone()),
                app.shutdown.clone(),
                Arc::new(tokio::sync::Semaphore::new(64)),
                seconds(1),
                app.metrics.clone(),
                None,
                false,
                Some(app.clone()),
            ));
            let proxy = router(app.clone());
            tokio::spawn(async move {
                loop {
                    let (stream, peer) = h2_listener.accept().await.unwrap();
                    let proxy = proxy.clone();
                    let service = hyper::service::service_fn(
                        move |mut request: http::Request<hyper::body::Incoming>| {
                            // The virtual host is bound to the HTTP/1 listener.
                            request.extensions_mut().insert(PeerAddr(peer));
                            request.extensions_mut().insert(LocalAddr(h1));
                            request.extensions_mut().insert(Transport { tls: false });
                            proxy.clone().oneshot(request.map(Body::new))
                        },
                    );
                    tokio::spawn(
                        hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                            .serve_connection(TokioIo::new(stream), service),
                    );
                }
            });
            let logs = app.logs.subscribe();
            Self {
                app,
                h1,
                h2,
                received,
                logs,
                _directory: directory,
            }
        }

        async fn origin_read(&mut self) {
            tokio::time::timeout(Duration::from_secs(5), self.received.recv())
                .await
                .expect("origin receives the request")
                .unwrap();
        }

        async fn log(&mut self) -> LogEntry {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let entry = self.logs.recv().await.unwrap();
                    if entry.event == "request" {
                        break entry;
                    }
                }
            })
            .await
            .expect("request log entry")
        }

        /// Errors of the backend, its I/O errors and whether it is in service.
        async fn backend(&self) -> (u64, u64, bool) {
            // Upstream connection tasks may still be reporting.
            tokio::time::sleep(Duration::from_millis(50)).await;
            let snapshot = self.app.config.load();
            let state = &snapshot.pools[0].members[0].state;
            (
                state.errors.load(Ordering::Relaxed),
                state.io_errors_total.load(Ordering::Relaxed),
                state.healthy(),
            )
        }

        /// Starts a POST over HTTP/2 and leaves its body open.
        async fn upload(
            &self,
            data: &'static [u8],
        ) -> (h2::client::ResponseFuture, h2::SendStream<Bytes>) {
            let stream = TcpStream::connect(self.h2).await.unwrap();
            let (client, connection) = h2::client::handshake(stream).await.unwrap();
            tokio::spawn(connection);
            let request = http::Request::post("http://app.test/v").body(()).unwrap();
            let mut client = client.ready().await.unwrap();
            let (response, mut body) = client.send_request(request, false).unwrap();
            if !data.is_empty() {
                body.send_data(Bytes::from_static(data), false).unwrap();
            }
            (response, body)
        }
    }

    const UNTOUCHED: (u64, u64, bool) = (0, 0, true);

    #[tokio::test]
    async fn http2_cancel_during_upload_is_not_a_backend_error() {
        for kind in [Origin::Http1Silent, Origin::Http2Silent] {
            for data in [&b""[..], b"first part"] {
                let mut fixture = Fixture::new(kind).await;
                let (_response, mut body) = fixture.upload(data).await;
                fixture.origin_read().await;
                body.send_reset(h2::Reason::CANCEL);
                let entry = fixture.log().await;
                let case = format!("{kind:?}, {} bytes", data.len());
                assert_eq!(entry.outcome, "cancelled", "{case}");
                assert_eq!(entry.backend.as_deref(), Some("app/one"), "{case}");
                assert_eq!(fixture.backend().await, UNTOUCHED, "{case}");
            }
        }
    }

    #[tokio::test]
    async fn http2_cancel_after_early_response_is_not_a_backend_error() {
        let mut fixture = Fixture::new(Origin::Http1EarlyResponse).await;
        let (response, mut body) = fixture.upload(b"first part").await;
        let response = response.await.unwrap();
        assert_eq!(response.status(), 200);
        body.send_reset(h2::Reason::CANCEL);
        assert_eq!(fixture.log().await.outcome, "cancelled");
        assert_eq!(fixture.backend().await, UNTOUCHED);
    }

    #[tokio::test]
    async fn http2_connection_loss_during_upload_is_not_a_backend_error() {
        let mut fixture = Fixture::new(Origin::Http1Silent).await;
        let stream = TcpStream::connect(fixture.h2).await.unwrap();
        let (client, connection) = h2::client::handshake(stream).await.unwrap();
        let connection = tokio::spawn(connection);
        let request = http::Request::post("http://app.test/v").body(()).unwrap();
        let mut client = client.ready().await.unwrap();
        let _open = client.send_request(request, false).unwrap();
        fixture.origin_read().await;
        connection.abort();
        assert_eq!(fixture.log().await.outcome, "cancelled");
        assert_eq!(fixture.backend().await, UNTOUCHED);
    }

    #[tokio::test]
    async fn http1_disconnect_during_upload_is_not_a_backend_error() {
        for head in [
            "Content-Length: 100\r\n\r\nabc",
            "Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
        ] {
            let mut fixture = Fixture::new(Origin::Http1Silent).await;
            let mut client = TcpStream::connect(fixture.h1).await.unwrap();
            client
                .write_all(format!("POST /v HTTP/1.1\r\nHost: app.test\r\n{head}").as_bytes())
                .await
                .unwrap();
            fixture.origin_read().await;
            drop(client);
            assert_eq!(fixture.log().await.outcome, "cancelled", "{head}");
            assert_eq!(fixture.backend().await, UNTOUCHED, "{head}");
        }
    }

    #[tokio::test]
    async fn invalid_upload_is_a_failed_request_but_not_a_backend_error() {
        let mut fixture = Fixture::new(Origin::Http1Silent).await;
        let mut client = TcpStream::connect(fixture.h1).await.unwrap();
        client
            .write_all(
                b"POST /v HTTP/1.1\r\nHost: app.test\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
            )
            .await
            .unwrap();
        fixture.origin_read().await;
        client.write_all(b"not a chunk size\r\n").await.unwrap();
        let entry = fixture.log().await;
        assert_eq!((entry.outcome, entry.status), ("body_error", 400));
        assert_eq!(fixture.backend().await, UNTOUCHED);
    }

    #[tokio::test]
    async fn backend_that_drops_the_connection_is_still_a_backend_error() {
        let mut fixture = Fixture::new(Origin::Http1Close).await;
        let (response, _open) = fixture.upload(b"first part").await;
        assert_eq!(response.await.unwrap().status(), 502);
        let entry = fixture.log().await;
        assert_eq!(
            (entry.outcome, entry.status),
            ("proxy_or_upstream_error", 502)
        );
        assert_eq!(fixture.backend().await, (1, 1, false));
    }
}
