// The cache keeps answering while no backend of the pool can take a request.
mod outage_cache_tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
        server::{LocalAddr, PeerAddr, Transport},
    };
    use http_body_util::BodyExt;
    use std::sync::atomic::AtomicUsize;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    use tower::ServiceExt;

    struct Fixture {
        app: Arc<App>,
        address: std::net::SocketAddr,
        served: Arc<AtomicUsize>,
        _directory: tempfile::TempDir,
    }

    /// `/fail` closes the connection, `/hold` never answers, everything else returns its path
    /// with the `Cache-Control` value given in the query.
    async fn origin(listener: TcpListener, served: Arc<AtomicUsize>) {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let served = served.clone();
            tokio::spawn(async move {
                let mut chunk = vec![0u8; 8192];
                while let Ok(count @ 1..) = stream.read(&mut chunk).await {
                    served.fetch_add(1, Ordering::Relaxed);
                    let head = String::from_utf8_lossy(&chunk[..count]).into_owned();
                    let target = head.split(' ').nth(1).unwrap().to_owned();
                    let (path, query) = target.split_once('?').unwrap_or((&target, "no-store"));
                    if path == "/fail" {
                        return;
                    }
                    if path == "/hold" {
                        continue;
                    }
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"1\"\r\n\
                         Cache-Control: {}\r\n\r\n{path}",
                        path.len(),
                        query.replace('+', ", "),
                    );
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    }

    impl Fixture {
        async fn new(backend: serde_json::Value, cache: bool, stale_on_connection: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let served = Arc::new(AtomicUsize::new(0));
            tokio::spawn(origin(listener, served.clone()));
            let address: std::net::SocketAddr = "127.0.0.1:18099".parse().unwrap();
            let mut member = serde_json::json!({"id": "one", "allow_private": true,
                "url": format!("http://127.0.0.1:{port}")});
            for (key, value) in backend.as_object().unwrap() {
                member[key] = value.clone();
            }
            let config: Config = serde_json::from_value(serde_json::json!({
                "vhosts": [{
                    "id": "app", "frontend": {"hosts": ["app.test"], "listener_ids": ["http"]},
                    "backends": [member],
                    "load_balancing": {
                        "health_check": {"mode": "off"},
                        "passive_health": {"enabled": true, "fall": 1}
                    },
                    "cache": {"enabled": cache}
                }],
                "cache": {"enabled": true, "bypass_query": false, "expose_cache_status": true,
                          "stale_if_error_connection": stale_on_connection},
                "geoip_updates": {"enabled": false},
                "listeners": {"endpoints": [{"id": "http", "name": "http", "enabled": true,
                    "binding": {"address": address.to_string(), "tls": false, "http2": false}}]}
            }))
            .unwrap();
            let directory = tempfile::TempDir::new().unwrap();
            let policy = ValidationPolicy {
                tls_addr: None,
                cert_dir: None,
                data_dir: None,
                proxy_addr: address,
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
                seconds(5),
                seconds(5),
                seconds(5),
            );
            Self {
                app,
                address,
                served,
                _directory: directory,
            }
        }

        async fn get(&self, target: &str) -> (StatusCode, HeaderMap, String) {
            let mut request = Request::builder()
                .uri(target)
                .header(HOST, "app.test")
                .body(Body::empty())
                .unwrap();
            let peer = "127.0.0.1:40000".parse().unwrap();
            request.extensions_mut().insert(PeerAddr(peer));
            request.extensions_mut().insert(LocalAddr(self.address));
            request.extensions_mut().insert(Transport { tls: false });
            let response = router(self.app.clone()).oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            (
                parts.status,
                parts.headers,
                String::from_utf8_lossy(&body).into_owned(),
            )
        }

        fn healthy(&self) -> bool {
            self.app.config.load().pools[0].members[0].state.healthy()
        }

        /// A failed request takes the only member out of service.
        async fn outage(&self) {
            assert!(self.healthy());
            assert_eq!(self.get("/fail").await.0, StatusCode::BAD_GATEWAY);
            assert!(!self.healthy());
        }

        fn served(&self) -> usize {
            self.served.load(Ordering::Relaxed)
        }
    }

    fn unavailable(answer: &(StatusCode, HeaderMap, String)) {
        assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE, "{}", answer.2);
        assert_eq!(answer.1["retry-after"], "1");
    }

    #[tokio::test]
    async fn fresh_copy_is_served_without_a_healthy_backend() {
        let fixture = Fixture::new(serde_json::json!({}), true, true).await;
        assert_eq!(fixture.get("/page?max-age=600").await.0, 200);
        fixture.outage().await;
        let served = fixture.served();
        let (status, headers, body) = fixture.get("/page?max-age=600").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "/page"));
        assert!(headers["cache-status"].to_str().unwrap().contains("hit"));
        // Nothing was stored for this one.
        unavailable(&fixture.get("/other?max-age=600").await);
        assert_eq!(fixture.served(), served, "the backend is left alone");
    }

    #[tokio::test]
    async fn expired_copy_is_served_when_stale_if_error_allows_it() {
        let fixture = Fixture::new(serde_json::json!({}), true, true).await;
        let allowed = "/allowed?max-age=1+stale-while-revalidate=0+stale-if-error=600";
        let grace = "/grace?max-age=1";
        let refused = "/refused?max-age=1+must-revalidate";
        for target in [allowed, grace, refused] {
            assert_eq!(fixture.get(target).await.0, 200, "{target}");
        }
        fixture.outage().await;
        let served = fixture.served();
        tokio::time::sleep(Duration::from_millis(2100)).await;
        for (target, body) in [(allowed, "/allowed"), (grace, "/grace")] {
            let answer = fixture.get(target).await;
            assert_eq!((answer.0, answer.2.as_str()), (StatusCode::OK, body));
        }
        unavailable(&fixture.get(refused).await);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            fixture.served(),
            served,
            "no refresh from a backend that is out of service"
        );
    }

    #[tokio::test]
    async fn outage_without_a_cache_is_still_refused() {
        let fixture = Fixture::new(serde_json::json!({}), false, true).await;
        assert_eq!(fixture.get("/page?max-age=600").await.0, 200);
        fixture.outage().await;
        unavailable(&fixture.get("/page?max-age=600").await);
    }

    #[tokio::test]
    async fn disabled_stale_on_connection_errors_applies_to_outages() {
        let fixture = Fixture::new(serde_json::json!({}), true, false).await;
        let target = "/page?max-age=1+stale-while-revalidate=0+stale-if-error=600";
        assert_eq!(fixture.get(target).await.0, 200);
        fixture.outage().await;
        tokio::time::sleep(Duration::from_millis(2100)).await;
        unavailable(&fixture.get(target).await);
    }

    #[tokio::test]
    async fn cached_copy_is_served_while_the_backend_is_at_its_limit() {
        let fixture = Fixture::new(
            serde_json::json!({"max_concurrent_requests": 1}),
            true,
            true,
        )
        .await;
        assert_eq!(fixture.get("/page?max-age=600").await.0, 200);
        let busy = fixture.get("/hold");
        tokio::pin!(busy);
        assert!(tokio::time::timeout(Duration::from_millis(200), &mut busy)
            .await
            .is_err());
        let hit = fixture.get("/page?max-age=600").await;
        assert_eq!((hit.0, hit.2.as_str()), (StatusCode::OK, "/page"));
        unavailable(&fixture.get("/other?max-age=600").await);
    }
}
