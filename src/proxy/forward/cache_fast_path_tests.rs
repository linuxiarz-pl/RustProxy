mod cache_fast_path_tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, Update, ValidationPolicy},
        db::Store,
    };
    use std::net::SocketAddr;
    use tempfile::TempDir;
    use tower::ServiceExt;

    const CSS: &[u8] = b"/* origin comment */\nbody { color: red; margin: 0px; }\n";

    struct Fixture {
        app: Arc<App>,
        _directory: TempDir,
    }
    struct Received {
        status: StatusCode,
        headers: HeaderMap,
        body: Bytes,
    }

    impl Fixture {
        async fn new(config: Config) -> Self {
            let directory = TempDir::new().unwrap();
            let policy = ValidationPolicy {
                tls_addr: None,
                cert_dir: None,
                data_dir: None,
                proxy_addr: "127.0.0.1:8080".parse().unwrap(),
                admin_addr: "127.0.0.1:9090".parse().unwrap(),
            };
            let store = Store::open(&directory.path().join("db"), &config)
                .await
                .unwrap();
            let auth = Auth::new(store.clone(), directory.path().to_owned())
                .await
                .unwrap();
            let snapshot = config::compile(config, 0, &policy).unwrap();
            let app = App::new(
                store,
                snapshot,
                policy,
                auth,
                32,
                Duration::from_secs(5),
                Duration::from_secs(5),
                Duration::from_secs(30),
            );
            Self {
                app,
                _directory: directory,
            }
        }

        async fn send(
            &self,
            method: Method,
            path: &str,
            headers: &[(&str, &str)],
            body: Body,
        ) -> Received {
            send(self.app.clone(), method, path, headers, body).await
        }

        async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Received {
            self.send(Method::GET, path, headers, Body::empty()).await
        }

        async fn change(&self, edit: impl FnOnce(&mut Config)) {
            let current = self.app.config.load_full();
            let mut config = current.envelope.config.clone();
            edit(&mut config);
            self.app
                .update(Update {
                    expected_revision: current.envelope.revision,
                    config,
                })
                .await
                .unwrap();
        }

        async fn stop(self) {
            self.app.shutdown.cancel();
            self.app.tunnels.close();
            self.app.tunnels.wait().await;
            self.app.store.close().await;
        }
    }

    fn assert_cache_outcomes(fixture: &Fixture, hits: u64, misses: u64, bypasses: u64, other: u64) {
        let outcomes = fixture.app.metrics.cache_request_outcomes();
        assert_eq!(
            (
                outcomes.hits,
                outcomes.misses,
                outcomes.bypasses,
                outcomes.other
            ),
            (hits, misses, bypasses, other)
        );
        let totals = fixture.app.cache.scope_totals();
        assert_eq!(totals.values().map(|v| v.hits).sum::<u64>(), hits);
        assert_eq!(totals.values().map(|v| v.misses).sum::<u64>(), misses);
        assert_eq!(totals.values().map(|v| v.bypasses).sum::<u64>(), bypasses);
    }

    async fn send(
        app: Arc<App>,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Body,
    ) -> Received {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "localhost")
            .header(USER_AGENT, "cache-plan-regression/1.0");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let mut request = builder.body(body).unwrap();
        request
            .extensions_mut()
            .insert(PeerAddr("192.0.2.50:45678".parse().unwrap()));
        request
            .extensions_mut()
            .insert(LocalAddr("127.0.0.1:8080".parse().unwrap()));
        let response = router(app).oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        Received {
            status: parts.status,
            headers: parts.headers,
            body,
        }
    }

    fn config_for(origin: SocketAddr, enabled: bool) -> Config {
        let mut config = config::demo_config(origin);
        config.cache.enabled = enabled;
        config.cache.expose_status = true;
        config.cache.expose_hits = true;
        config.cache.expose_cache_status = true;
        config.cache.expose_only_hits = false;
        config.cache.static_ignore_cookies = false;
        config
    }

    fn web_config(directory: &TempDir, enabled: bool) -> Config {
        std::fs::write(directory.path().join("style.css"), CSS).unwrap();
        let mut config = config_for("127.0.0.1:9000".parse().unwrap(), enabled);
        config.web_services.push(crate::web_server::Service {
            id: "site".into(),
            name: "Site".into(),
            document_root: directory.path().to_owned(),
            cache_control: Some("public, max-age=600".into()),
            ..Default::default()
        });
        config.vhosts[0].source = crate::vhost::Source::WebServer {
            web_service_id: "site".into(),
        };
        config.vhosts[0].backends.clear();
        config.vhosts[0].routes.clear();
        config
    }

    #[tokio::test]
    async fn content_type_policy_denies_before_local_web_server_and_cache_and_updates_live() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, true);
        config.vhosts[0].content_type_policy = crate::vhost::ContentTypePolicy {
            enabled: true,
            blocked: vec!["multipart/form-data".into(), "image/*".into()],
        };
        let fixture = Fixture::new(config).await;
        assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);
        assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);
        assert_eq!(
            fixture
                .get(
                    "/style.css",
                    &[("content-type", "multipart/form-data; boundary=example")]
                )
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fixture
                .get("/style.css", &[("content-type", "IMAGE/PNG")])
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fixture
                .send(
                    Method::POST,
                    "/style.css",
                    &[("content-type", "multipart/form-data; boundary=x")],
                    Body::from("sample")
                )
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fixture
                .get("/style.css", &[("content-type", "text/plain")])
                .await
                .status,
            StatusCode::OK
        );
        assert_eq!(
            fixture
                .get(
                    "/style.css",
                    &[("content-type", "application/json, multipart/form-data")]
                )
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        fixture
            .change(|config| config.vhosts[0].content_type_policy.enabled = false)
            .await;
        assert_eq!(
            fixture
                .get("/style.css", &[("content-type", "multipart/form-data")])
                .await
                .status,
            StatusCode::OK
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn content_type_policy_denies_before_reverse_proxy_upstream_request() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, false);
        config.vhosts[0].content_type_policy = crate::vhost::ContentTypePolicy {
            enabled: true,
            blocked: vec!["multipart/form-data".into()],
        };
        let fixture = Fixture::new(config).await;
        let blocked = fixture
            .send(
                Method::POST,
                "/",
                &[("content-type", "Multipart/Form-Data; boundary=abc")],
                Body::from("--abc\r\n"),
            )
            .await;
        assert_eq!(blocked.status, StatusCode::FORBIDDEN);
        assert_eq!(origin.requests.load(Ordering::Relaxed), 0);
        let allowed = fixture
            .get("/", &[("content-type", "application/json")])
            .await;
        assert_eq!(allowed.status, StatusCode::OK);
        assert_eq!(origin.requests.load(Ordering::Relaxed), 1);
        assert_cache_outcomes(&fixture, 0, 0, 1, 1);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn web_cache_disabled_keeps_get_head_range_conditionals_and_observability() {
        let directory = TempDir::new().unwrap();
        let fixture = Fixture::new(web_config(&directory, false)).await;
        let first = fixture.get("/style.css", &[]).await;
        assert_eq!(first.status, StatusCode::OK);
        assert_eq!(first.body, CSS);
        assert!(!first.headers.contains_key("x-cache"));
        let etag = first.headers["etag"].to_str().unwrap();
        let head = fixture
            .send(Method::HEAD, "/style.css", &[], Body::empty())
            .await;
        assert_eq!(head.status, StatusCode::OK);
        assert_eq!(head.headers["content-length"], CSS.len().to_string());
        assert!(head.body.is_empty());
        let partial = fixture
            .get("/style.css", &[("range", "bytes=0-3"), ("if-range", etag)])
            .await;
        assert_eq!(partial.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(partial.body, &CSS[..4]);
        let mismatch = fixture
            .get(
                "/style.css",
                &[("range", "bytes=0-3"), ("if-range", "\"different\"")],
            )
            .await;
        assert_eq!(mismatch.status, StatusCode::OK);
        assert_eq!(mismatch.body, CSS);
        let conditional = fixture.get("/style.css", &[("if-none-match", etag)]).await;
        assert_eq!(conditional.status, StatusCode::NOT_MODIFIED);
        assert!(conditional.body.is_empty());
        let invalid = fixture
            .get("/style.css", &[("range", "bytes=99999-")])
            .await;
        assert_eq!(invalid.status, StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            invalid.headers["content-range"],
            format!("bytes */{}", CSS.len())
        );
        let only_cached = fixture
            .get("/style.css", &[("cache-control", "only-if-cached")])
            .await;
        assert_eq!(only_cached.body, CSS);
        let logs = fixture.app.logs.recent();
        assert_eq!(logs.len(), 7);
        assert!(logs
            .iter()
            .all(|entry| entry.cache_reason == "cache_disabled"));
        assert!(logs.iter().all(|entry| entry.request_id.len() == 64));
        assert_eq!(fixture.app.metrics.completed.load(Ordering::Relaxed), 7);
        assert_eq!(fixture.app.metrics.active.load(Ordering::Relaxed), 0);
        assert_eq!(fixture.app.logs.stats().queue_dropped, 0);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn web_cache_hot_toggles_keep_miss_hit_and_bypass_diagnostics() {
        let directory = TempDir::new().unwrap();
        let fixture = Fixture::new(web_config(&directory, false)).await;
        assert!(!fixture
            .get("/style.css", &[])
            .await
            .headers
            .contains_key("x-cache"));
        fixture.change(|config| config.cache.enabled = true).await;
        assert_eq!(
            fixture.get("/style.css", &[]).await.headers["x-cache"],
            "MISS"
        );
        let hit = fixture.get("/style.css", &[]).await;
        assert_eq!(hit.headers["x-cache"], "HIT");
        assert_eq!(hit.body, CSS);
        fixture
            .change(|config| {
                config.vhosts[0].routes.push(crate::vhost::PathRoute {
                    id: "uncached".into(),
                    path_prefix: "/style.css".into(),
                    cache: Some(false),
                    source: crate::vhost::Source::WebServer {
                        web_service_id: "site".into(),
                    },
                    ..Default::default()
                })
            })
            .await;
        let bypass = fixture.get("/style.css", &[]).await;
        assert_eq!(bypass.headers["x-cache"], "BYPASS");
        assert_eq!(bypass.headers["x-cache-reason"], "cache_disabled");
        fixture
            .change(|config| {
                config.vhosts[0].routes.clear();
                config.vhosts[0].cache.enabled = Some(false);
            })
            .await;
        assert!(!fixture
            .get("/style.css", &[])
            .await
            .headers
            .contains_key("x-cache"));
        fixture
            .change(|config| config.vhosts[0].cache.enabled = None)
            .await;
        assert_eq!(
            fixture.get("/style.css", &[]).await.headers["x-cache"],
            "MISS"
        );
        assert_eq!(
            fixture.get("/style.css", &[]).await.headers["x-cache"],
            "HIT"
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn web_head_miss_fills_the_cache_like_a_get() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, true);
        config.compression.gzip = false;
        config.compression.br = false;
        config.compression.zstd = false;
        // Over the small-file limit: this answer comes from the general file path.
        let large = vec![b'x'; 400 * 1024];
        std::fs::write(directory.path().join("large.css"), &large).unwrap();
        config.cache.max_object_bytes = 1024 * 1024;
        let fixture = Fixture::new(config).await;
        for (path, expected) in [("/style.css", CSS.as_ref()), ("/large.css", large.as_slice())] {
            let miss = fixture.send(Method::HEAD, path, &[], Body::empty()).await;
            assert_eq!(miss.status, StatusCode::OK, "{path}");
            assert_eq!(miss.headers["x-cache"], "MISS", "{path}");
            assert!(miss.body.is_empty(), "{path}");
            assert_eq!(miss.headers["content-length"], expected.len().to_string(), "{path}");
            // The fill finishes in the background, so the next HEAD may still be early.
            let mut hit = None;
            for _ in 0..200 {
                let next = fixture.send(Method::HEAD, path, &[], Body::empty()).await;
                if next.headers["x-cache"] == "HIT" {
                    hit = Some(next);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let hit = hit.expect("HEAD alone fills the cache");
            assert!(hit.body.is_empty(), "{path}");
            assert_eq!(hit.headers["content-length"], miss.headers["content-length"], "{path}");
            assert_eq!(hit.headers["etag"], miss.headers["etag"], "{path}");
            let get = fixture.get(path, &[]).await;
            assert_eq!(get.headers["x-cache"], "HIT", "{path}");
            assert_eq!(get.body, expected, "{path}");
        }
        fixture.stop().await;
    }

    #[tokio::test]
    async fn web_head_with_range_or_unstorable_answer_does_not_fill_the_cache() {
        let directory = TempDir::new().unwrap();
        let fixture = Fixture::new(web_config(&directory, true)).await;
        let range = fixture
            .send(Method::HEAD, "/style.css", &[("range", "bytes=0-1")], Body::empty())
            .await;
        assert!(range.body.is_empty());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(fixture.get("/style.css", &[]).await.headers["x-cache"], "MISS");

        fixture
            .change(|config| config.web_services[0].cache_control = Some("no-store".into()))
            .await;
        for _ in 0..2 {
            let answer = fixture.send(Method::HEAD, "/style.css", &[], Body::empty()).await;
            assert_eq!(answer.status, StatusCode::OK);
            assert!(answer.body.is_empty());
            assert_ne!(answer.headers["x-cache"], "HIT");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        fixture.stop().await;
    }

    /// Answers every FastCGI request with 2 MiB and reports the method and whether all was read.
    async fn php_backend(control: &'static str) -> (SocketAddr, tokio::sync::mpsc::Receiver<(bool, bool)>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut params = Vec::new();
                loop {
                    let mut head = [0u8; 8];
                    stream.read_exact(&mut head).await.unwrap();
                    let length = u16::from_be_bytes([head[4], head[5]]) as usize;
                    let mut content = vec![0u8; length + head[6] as usize];
                    stream.read_exact(&mut content).await.unwrap();
                    match head[1] {
                        4 => params.extend_from_slice(&content[..length]),
                        5 if length == 0 => break,
                        _ => {}
                    }
                }
                let as_get = params.windows(17).any(|part| part == b"REQUEST_METHODGET");
                let record = |kind: u8, content: &[u8]| {
                    let [high, low] = (content.len() as u16).to_be_bytes();
                    let mut out = vec![1, kind, 0, 1, high, low, 0, 0];
                    out.extend_from_slice(content);
                    out
                };
                let mut complete = stream
                    .write_all(&record(6, format!(
                        "Content-Type: text/html\r\nCache-Control: {control}\r\n\r\n").as_bytes()))
                    .await
                    .is_ok();
                for _ in 0..64 {
                    complete &= stream.write_all(&record(6, &[b'p'; 32 * 1024])).await.is_ok();
                }
                complete &= stream.write_all(&record(3, &[0; 8])).await.is_ok();
                let _ = tx.send((as_get, complete)).await;
            }
        });
        (address, rx)
    }

    #[tokio::test]
    async fn web_head_to_php_fills_the_cache_and_never_aborts_the_script() {
        for (control, stored) in [("public, max-age=60", true), ("no-store", false)] {
            let directory = TempDir::new().unwrap();
            std::fs::write(directory.path().join("page.php"), b"<?php").unwrap();
            let (address, mut seen) = php_backend(control).await;
            let mut config = web_config(&directory, true);
            config.cache.max_object_bytes = 4 * 1024 * 1024;
            config.web_services[0].cache_control = None;
            config.web_services[0].php = crate::web_server::Php {
                enabled: true,
                endpoint: format!("tcp:{address}"),
                ..Default::default()
            };
            let fixture = Fixture::new(config).await;
            let miss = fixture.send(Method::HEAD, "/page.php", &[], Body::empty()).await;
            assert_eq!(miss.status, StatusCode::OK, "{control}");
            assert_eq!(miss.headers["x-cache"], "MISS", "{control}");
            assert!(miss.body.is_empty(), "{control}");
            let (as_get, complete) = tokio::time::timeout(Duration::from_secs(5), seen.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(as_get, "{control}");
            assert!(complete, "{control}: the script was aborted");
            tokio::time::sleep(Duration::from_millis(100)).await;
            let get = fixture.get("/page.php", &[]).await;
            assert_eq!(get.headers["x-cache"] == "HIT", stored, "{control}");
            assert_eq!(get.body.len(), 2 * 1024 * 1024, "{control}");
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn web_transform_remains_independent_of_disabled_cache_and_range() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, false);
        config.transform.enabled = true;
        config.vhosts[0].transform.enabled = true;
        let fixture = Fixture::new(config).await;
        let normal = fixture.get("/style.css", &[]).await;
        assert_eq!(normal.status, StatusCode::OK);
        assert!(
            normal.body.len() < CSS.len(),
            "transform must remain active with cache off"
        );
        let range = fixture
            .get(
                "/style.css",
                &[("range", "bytes=0-3"), ("accept-encoding", "gzip")],
            )
            .await;
        assert_eq!(range.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(range.body, &CSS[..4]);
        assert!(!range.headers.contains_key("content-encoding"));
        fixture
            .change(|config| config.vhosts[0].transform.enabled = false)
            .await;
        assert_eq!(fixture.get("/style.css", &[]).await.body, CSS);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn cache_fast_paths_keep_global_and_location_access_control() {
        let directory = TempDir::new().unwrap();
        for enabled in [false, true] {
            let mut config = web_config(&directory, enabled);
            let deny = crate::acl::Acl {
                default: crate::acl::Action::Deny,
                rules: vec![],
            };
            config.host_policies.push(config::HostPolicy {
                hosts: vec!["localhost".into()],
                acl: deny.clone(),
            });
            let fixture = Fixture::new(config).await;
            assert_eq!(
                fixture.get("/style.css", &[]).await.status,
                StatusCode::FORBIDDEN
            );
            fixture
                .change(|config| {
                    config.host_policies.clear();
                    config.vhosts[0].routes.push(crate::vhost::PathRoute {
                        id: "private".into(),
                        path_prefix: "/style.css".into(),
                        acl: Some(deny),
                        source: crate::vhost::Source::WebServer {
                            web_service_id: "site".into(),
                        },
                        ..Default::default()
                    });
                })
                .await;
            assert_eq!(
                fixture.get("/style.css", &[]).await.status,
                StatusCode::FORBIDDEN
            );
            fixture.stop().await;
        }
    }

    struct Origin {
        addr: SocketAddr,
        requests: Arc<AtomicU64>,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Origin {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn origin() -> Origin {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicU64::new(0));
        let count = requests.clone();
        let app = Router::new().fallback(move |request: Request| {
            let count = count.clone();
            async move {
                let request_number = count.fetch_add(1, Ordering::Relaxed) + 1;
                let (parts, body) = request.into_parts();
                if parts.uri.path() == "/slow" {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                let input = body.collect().await.unwrap().to_bytes();
                let variant = parts
                    .headers
                    .get("x-variant")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("default");
                let output = if parts.method == Method::POST {
                    input
                } else {
                    Bytes::from(format!("origin-{variant}"))
                };
                let mut response = Response::new(Body::from(output.clone()));
                response
                    .headers_mut()
                    .insert("etag", HeaderValue::from_static("\"origin-v1\""));
                response.headers_mut().insert(
                    "cache-control",
                    HeaderValue::from_static(match parts.uri.path() {
                        "/private" | "/vary-cookie-private.css" => "private, max-age=600",
                        "/backend-no-cache" | "/cache-headers-revalidate" => {
                            "public, no-cache, max-age=600"
                        }
                        "/backend-zero-stale" | "/stale-then-503" => {
                            "public, max-age=0, stale-if-error=120"
                        }
                        "/grace" | "/stale-no-validator" => "public, max-age=1",
                        _ => "public, max-age=600",
                    }),
                );
                response.headers_mut().insert(
                    "vary",
                    HeaderValue::from_static(if parts.uri.path().starts_with("/vary-cookie") {
                        "Cookie, X-Variant"
                    } else {
                        "X-Variant"
                    }),
                );
                if parts.uri.path() == "/vary-cookie-set.css" {
                    response
                        .headers_mut()
                        .insert("set-cookie", HeaderValue::from_static("session=private"));
                }
                response
                    .headers_mut()
                    .insert("content-type", HeaderValue::from_static("text/plain"));
                if matches!(
                    parts.uri.path(),
                    "/cache-headers" | "/cache-headers-revalidate"
                ) {
                    for (name, value) in [
                        ("x-cache", "backend-MISS"),
                        ("x-cache-hits", "14"),
                        ("x-cache-status", "origin-status"),
                        ("x-cache-reason", "origin_reason"),
                        ("x-cache-resident-age", "16"),
                    ] {
                        response.headers_mut().insert(name, value.parse().unwrap());
                    }
                    response.headers_mut().append(
                        "cache-status",
                        HeaderValue::from_static("InnerCache; hit; ttl=120"),
                    );
                    response.headers_mut().append(
                        "cache-status",
                        HeaderValue::from_static("OriginCache; fwd=miss"),
                    );
                }
                for name in [
                    "range",
                    "if-range",
                    "if-none-match",
                    "cookie",
                    "authorization",
                    "x-request-id",
                ] {
                    if name == "cookie" && parts.uri.path().starts_with("/vary-cookie") {
                        continue;
                    }
                    if let Some(value) = parts.headers.get(name) {
                        let echoed: http::HeaderName = format!("x-seen-{name}").parse().unwrap();
                        response.headers_mut().insert(echoed, value.clone());
                    }
                }
                if parts.uri.path() == "/stale-no-validator" {
                    response.headers_mut().remove("etag");
                }
                if matches!(parts.uri.path(), "/server-timing" | "/stale-then-503") {
                    response
                        .headers_mut()
                        .insert("server-timing", HeaderValue::from_static("app;dur=7"));
                }
                if parts.uri.path() == "/stale-then-503" && request_number > 1 {
                    *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
                    *response.body_mut() = Body::from("origin failed");
                } else if parts
                    .headers
                    .get("if-none-match")
                    .is_some_and(|v| v == "\"origin-v1\"")
                {
                    *response.status_mut() = StatusCode::NOT_MODIFIED;
                    *response.body_mut() = Body::empty();
                } else if parts.headers.get("range").is_some_and(|v| v == "bytes=0-2")
                    && parts
                        .headers
                        .get("if-range")
                        .is_none_or(|v| v == "\"origin-v1\"")
                {
                    *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                    response.headers_mut().insert(
                        "content-range",
                        format!("bytes 0-2/{}", output.len()).parse().unwrap(),
                    );
                    *response.body_mut() = Body::from(output.slice(..3));
                }
                response
            }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Origin {
            addr,
            requests,
            task,
        }
    }

    #[tokio::test]
    async fn proxy_disabled_cache_preserves_headers_post_and_conditionals() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, false)).await;
        let range = fixture
            .get(
                "/inspect",
                &[
                    ("range", "bytes=0-2"),
                    ("if-range", "\"origin-v1\""),
                    ("cookie", "session=one"),
                    ("authorization", "Bearer example"),
                ],
            )
            .await;
        assert_eq!(range.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(range.body, "ori");
        assert_eq!(range.headers["x-seen-range"], "bytes=0-2");
        assert_eq!(range.headers["x-seen-if-range"], "\"origin-v1\"");
        assert_eq!(range.headers["x-seen-cookie"], "session=one");
        assert_eq!(range.headers["x-seen-authorization"], "Bearer example");
        assert_eq!(range.headers["x-seen-x-request-id"].as_bytes().len(), 64);
        assert!(!range.headers.contains_key("x-cache"));
        let conditional = fixture
            .get("/inspect", &[("if-none-match", "\"origin-v1\"")])
            .await;
        assert_eq!(conditional.status, StatusCode::NOT_MODIFIED);
        assert!(conditional.body.is_empty());
        let input = futures_util::stream::iter([
            Ok::<_, std::io::Error>(Bytes::from_static(b"streamed ")),
            Ok(Bytes::from_static(b"content")),
        ]);
        let post = fixture
            .send(Method::POST, "/echo", &[], Body::from_stream(input))
            .await;
        assert_eq!(post.status, StatusCode::OK);
        assert_eq!(post.body, "streamed content");
        assert_eq!(origin.requests.load(Ordering::Relaxed), 3);
        assert!(fixture
            .app
            .logs
            .recent()
            .iter()
            .all(|entry| entry.cache_reason == "cache_disabled"));
        fixture.stop().await;
    }

    fn cache_chain(headers: &HeaderMap) -> Vec<&str> {
        headers
            .get_all("cache-status")
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn origin_cache_headers_survive_bypass_and_hot_storage_when_rustproxy_debug_is_off() {
        for cache_enabled in [false, true] {
            let origin = origin().await;
            let mut config = config_for(origin.addr, cache_enabled);
            config.cache.expose_status = false;
            config.cache.expose_hits = false;
            config.cache.expose_cache_status = false;
            config.cache.expose_resident_age = false;
            let fixture = Fixture::new(config).await;
            for _ in 0..2 {
                let response = fixture.get("/cache-headers", &[]).await;
                assert_eq!(response.status, StatusCode::OK);
                assert_eq!(response.headers["x-cache"], "backend-MISS");
                assert_eq!(response.headers["x-cache-hits"], "14");
                assert_eq!(response.headers["x-cache-status"], "origin-status");
                assert_eq!(response.headers["x-cache-reason"], "origin_reason");
                assert_eq!(response.headers["x-cache-resident-age"], "16");
                assert_eq!(
                    cache_chain(&response.headers),
                    vec!["InnerCache; hit; ttl=120", "OriginCache; fwd=miss",]
                );
            }
            assert_eq!(
                origin.requests.load(Ordering::Relaxed),
                if cache_enabled { 1 } else { 2 }
            );
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn origin_and_rustproxy_diagnostics_coexist_on_miss_hit_and_hit_only() {
        for hit_only in [false, true] {
            let origin = origin().await;
            let mut config = config_for(origin.addr, true);
            config.cache.expose_only_hits = hit_only;
            config.cache.expose_resident_age = true;
            let fixture = Fixture::new(config).await;
            let miss = fixture.get("/cache-headers", &[]).await;
            assert_eq!(miss.status, StatusCode::OK);
            assert_eq!(
                miss.headers["x-cache"],
                if hit_only { "backend-MISS" } else { "MISS" }
            );
            assert_eq!(miss.headers["x-cache-status"], "origin-status");
            let miss_chain = cache_chain(&miss.headers);
            assert_eq!(
                &miss_chain[..2],
                &["InnerCache; hit; ttl=120", "OriginCache; fwd=miss"][..]
            );
            if hit_only {
                assert_eq!(miss_chain.len(), 2);
                assert!(!miss.headers.contains_key("x-upstream-cache"));
            } else {
                assert_eq!(miss.headers["x-upstream-cache"], "backend-MISS");
                assert_eq!(miss.headers["x-upstream-cache-hits"], "14");
                assert!(miss_chain[2].starts_with("RustProxy; fwd=miss; detail="));
            }
            let hit = fixture.get("/cache-headers", &[]).await;
            assert_eq!(hit.status, StatusCode::OK);
            assert_eq!(hit.headers["x-cache"], "HIT");
            assert_eq!(hit.headers["x-upstream-cache"], "backend-MISS");
            assert_eq!(hit.headers["x-upstream-cache-hits"], "14");
            assert_eq!(hit.headers["x-upstream-cache-reason"], "origin_reason");
            assert_eq!(hit.headers["x-upstream-cache-resident-age"], "16");
            assert_eq!(hit.headers["x-cache-status"], "origin-status");
            let hit_chain = cache_chain(&hit.headers);
            assert_eq!(
                &hit_chain[..2],
                &["InnerCache; hit; ttl=120", "OriginCache; fwd=miss"][..]
            );
            assert_eq!(hit_chain.len(), 3);
            assert!(hit_chain[2].starts_with("RustProxy; hit; ttl="));
            assert!(hit_chain[2].ends_with("; detail=\"cache_hit\""));
            assert_eq!(origin.requests.load(Ordering::Relaxed), 1);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn origin_cache_status_survives_conditional_304_and_hot_refresh() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.default_ttl_seconds = 0;
        let fixture = Fixture::new(config).await;
        let first = fixture.get("/cache-headers-revalidate", &[]).await;
        assert_eq!(first.headers["x-cache"], "MISS");
        assert_eq!(first.headers["x-upstream-cache"], "backend-MISS");
        assert_eq!(cache_chain(&first.headers).len(), 3);
        let validated = fixture.get("/cache-headers-revalidate", &[]).await;
        assert_eq!(validated.status, StatusCode::OK);
        assert_eq!(validated.headers["x-cache"], "HIT");
        assert_eq!(validated.headers["x-cache-reason"], "cache_revalidated");
        assert_eq!(validated.headers["x-upstream-cache"], "backend-MISS");
        assert_eq!(validated.headers["x-cache-status"], "origin-status");
        let chain = cache_chain(&validated.headers);
        assert_eq!(
            &chain[..2],
            &["InnerCache; hit; ttl=120", "OriginCache; fwd=miss"][..]
        );
        assert_eq!(chain.len(), 3);
        assert_eq!(
            chain[2],
            "RustProxy; fwd=stale; fwd-status=304; detail=\"cache_revalidated\""
        );
        assert_eq!(origin.requests.load(Ordering::Relaxed), 2);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn rfc9211_fresh_forced_validation_is_request_not_stale() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.varnish_compatible = false;
        let fixture = Fixture::new(config).await;
        let first = fixture.get("/vary", &[]).await;
        assert_eq!(first.headers["x-cache"], "MISS");
        assert!(cache_chain(&first.headers)
            .last()
            .unwrap()
            .starts_with("RustProxy; fwd=miss"));
        let revalidated = fixture.get("/vary", &[("cache-control", "no-cache")]).await;
        assert_eq!(revalidated.status, StatusCode::OK);
        assert_eq!(revalidated.headers["x-cache"], "HIT");
        assert_eq!(
            cache_chain(&revalidated.headers).last().copied(),
            Some("RustProxy; fwd=request; fwd-status=304; detail=\"cache_revalidated\""),
        );
        let posted = fixture
            .send(Method::POST, "/echo", &[], Body::from("posted"))
            .await;
        assert_eq!(posted.status, StatusCode::OK);
        assert_eq!(posted.body, "posted");
        assert_eq!(
            cache_chain(&posted.headers).last().copied(),
            Some("RustProxy; fwd=method; detail=\"request_method\""),
        );
        assert_cache_outcomes(&fixture, 1, 1, 1, 0);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn rfc9211_upstream_503_stale_if_error_reports_forwarded_status() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, true)).await;
        let first = fixture.get("/stale-then-503", &[]).await;
        assert_eq!(first.status, StatusCode::OK);
        assert_eq!(first.headers["x-cache"], "MISS");
        let stale = fixture.get("/stale-then-503", &[]).await;
        assert_eq!(stale.status, StatusCode::OK);
        assert_eq!(stale.headers["x-cache"], "HIT");
        assert_eq!(
            cache_chain(&stale.headers).last().copied(),
            Some("RustProxy; fwd=stale; fwd-status=503; detail=\"cache_stale_if_error\""),
        );
        assert_eq!(origin.requests.load(Ordering::Relaxed), 2);
        assert_cache_outcomes(&fixture, 1, 1, 0, 0);
        fixture.stop().await;
    }

    fn server_timing(headers: &HeaderMap) -> Vec<String> {
        headers
            .get_all("server-timing")
            .iter()
            .map(|value| value.to_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn server_timing_appends_to_origin_metrics_and_replaces_them_on_hits() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.vhosts[0].timing_headers = true;
        let fixture = Fixture::new(config).await;
        let miss = server_timing(&fixture.get("/server-timing", &[]).await.headers);
        assert_eq!(miss.len(), 2, "{miss:?}");
        assert_eq!(miss[0], "app;dur=7");
        assert!(miss[1].starts_with("proxy;dur="), "{miss:?}");
        assert!(miss[1].contains(", upstream;dur="), "{miss:?}");
        assert!(miss[1].ends_with(", proxy-cache;desc=\"MISS\""), "{miss:?}");
        let hit = server_timing(&fixture.get("/server-timing", &[]).await.headers);
        assert_eq!(hit.len(), 1, "{hit:?}");
        assert!(hit[0].starts_with("proxy;dur="), "{hit:?}");
        assert!(!hit[0].contains("upstream;dur="), "{hit:?}");
        assert!(hit[0].ends_with(", proxy-cache;desc=\"HIT\""), "{hit:?}");
        fixture
            .change(|config| {
                config.vhosts[0].timing_header_names = crate::vhost::TimingHeaderNames::Cdn;
                config.vhosts[0].timing_allow_origin = vec!["https://rum.example.com".into()];
            })
            .await;
        let cdn = fixture.get("/server-timing", &[]).await.headers;
        let cdn_timing = server_timing(&cdn);
        assert!(cdn_timing[0].starts_with("edge;dur="), "{cdn_timing:?}");
        assert!(
            cdn_timing[0].ends_with(", cdn-cache;desc=\"HIT\""),
            "{cdn_timing:?}"
        );
        assert_eq!(cdn["timing-allow-origin"], "https://rum.example.com");
        fixture
            .change(|config| {
                config.vhosts[0].timing_header_names = crate::vhost::TimingHeaderNames::Legacy
            })
            .await;
        let legacy = server_timing(&fixture.get("/server-timing", &[]).await.headers);
        assert_eq!(legacy.len(), 1, "{legacy:?}");
        assert!(legacy[0].starts_with("proxy;dur="), "{legacy:?}");
        assert!(legacy[0].ends_with(", cache;desc=\"HIT\""), "{legacy:?}");
        fixture.stop().await;
    }

    #[tokio::test]
    async fn server_timing_reports_stale_and_drops_cached_metrics_without_timing_headers() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.vhosts[0].timing_headers = true;
        let fixture = Fixture::new(config).await;
        fixture.get("/stale-then-503", &[]).await;
        let stale = server_timing(&fixture.get("/stale-then-503", &[]).await.headers);
        assert_eq!(stale.len(), 1, "{stale:?}");
        assert!(
            stale[0].ends_with(", proxy-cache;desc=\"STALE\""),
            "{stale:?}"
        );
        fixture.get("/cache-headers-revalidate", &[]).await;
        let revalidated =
            server_timing(&fixture.get("/cache-headers-revalidate", &[]).await.headers);
        assert_eq!(revalidated.len(), 1, "{revalidated:?}");
        assert!(
            revalidated[0].contains(", upstream;dur="),
            "{revalidated:?}"
        );
        assert!(
            revalidated[0].ends_with(", proxy-cache;desc=\"REVALIDATED\""),
            "{revalidated:?}"
        );
        fixture
            .change(|config| config.vhosts[0].timing_headers = false)
            .await;
        let quiet = fixture.get("/server-timing", &[]).await;
        assert_eq!(server_timing(&quiet.headers), vec!["app;dur=7".to_owned()]);
        let cached = fixture.get("/server-timing", &[]).await;
        assert_eq!(cached.headers["x-cache"], "HIT");
        assert!(server_timing(&cached.headers).is_empty());
        fixture.stop().await;
    }

    #[tokio::test]
    async fn detailed_cache_status_reaches_x_cache_logs_and_domain_counters() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.expose_detailed_status = true;
        let fixture = Fixture::new(config).await;
        assert_eq!(
            fixture.get("/stale-then-503", &[]).await.headers["x-cache"],
            "MISS"
        );
        assert_eq!(
            fixture.get("/stale-then-503", &[]).await.headers["x-cache"],
            "STALE"
        );
        fixture.get("/cache-headers-revalidate", &[]).await;
        let revalidated = fixture.get("/cache-headers-revalidate", &[]).await;
        assert_eq!(revalidated.headers["x-cache"], "REVALIDATED");
        assert_eq!(
            fixture.get("/server-timing", &[]).await.headers["x-cache"],
            "MISS"
        );
        assert_eq!(
            fixture.get("/server-timing", &[]).await.headers["x-cache"],
            "HIT"
        );
        let mut logged = Vec::new();
        for _ in 0..50 {
            logged = fixture
                .app
                .logs
                .recent()
                .into_iter()
                .filter(|entry| entry.event == "request")
                .map(|entry| entry.cache)
                .collect();
            if logged.len() >= 6 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            logged,
            ["HIT", "MISS", "REVALIDATED", "MISS", "STALE", "MISS"]
        );
        let dashboard = fixture.app.cache.dashboard(None, 0, 10);
        let stale: u64 = dashboard.domains.iter().map(|row| row.counters.stale).sum();
        let revalidated: u64 = dashboard
            .domains
            .iter()
            .map(|row| row.counters.revalidated)
            .sum();
        let hits: u64 = dashboard.domains.iter().map(|row| row.counters.hits).sum();
        assert_eq!((stale, revalidated, hits), (1, 1, 3));
        fixture
            .change(|config| config.cache.expose_detailed_status = false)
            .await;
        assert_eq!(
            fixture.get("/stale-then-503", &[]).await.headers["x-cache"],
            "HIT"
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn rfc9211_stale_origin_200_is_fwd_stale_not_fwd_miss() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.varnish_grace_seconds = 0;
        let fixture = Fixture::new(config).await;
        let first = fixture.get("/stale-no-validator", &[]).await;
        assert_eq!(first.headers["x-cache"], "MISS");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let stale = fixture.get("/stale-no-validator", &[]).await;
        assert_eq!(stale.status, StatusCode::OK);
        assert_eq!(stale.headers["x-cache"], "MISS");
        assert!(cache_chain(&stale.headers)
            .last()
            .unwrap()
            .starts_with("RustProxy; fwd=stale"),);
        assert_eq!(origin.requests.load(Ordering::Relaxed), 2);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn public_static_vary_cookie_is_shared_but_other_vary_fields_remain() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.static_ignore_cookies = true;
        config.cache.static_ignore_vary_cookie = true;
        let fixture = Fixture::new(config).await;
        let first = fixture
            .get(
                "/vary-cookie.css",
                &[("cookie", "session=alpha"), ("x-variant", "a")],
            )
            .await;
        assert_eq!(first.headers["x-cache"], "MISS");
        assert_eq!(first.headers["vary"], "X-Variant");
        assert_eq!(first.body, "origin-a");
        let second = fixture
            .get(
                "/vary-cookie.css",
                &[("cookie", "session=beta"), ("x-variant", "a")],
            )
            .await;
        assert_eq!(second.headers["x-cache"], "HIT");
        assert_eq!(second.headers["vary"], "X-Variant");
        assert_eq!(second.body, "origin-a");
        let other = fixture
            .get(
                "/vary-cookie.css",
                &[("cookie", "session=gamma"), ("x-variant", "b")],
            )
            .await;
        assert_eq!(other.headers["x-cache"], "MISS");
        assert_eq!(other.body, "origin-b");
        assert_eq!(origin.requests.load(Ordering::Relaxed), 2);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn static_vary_cookie_can_be_disabled_per_vhost_and_private_stays_private() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.static_ignore_cookies = true;
        config.cache.static_ignore_vary_cookie = true;
        config.vhosts[0].cache.static_ignore_vary_cookie = Some(false);
        let fixture = Fixture::new(config).await;
        let first = fixture
            .get("/vary-cookie.css", &[("cookie", "session=alpha")])
            .await;
        assert_eq!(first.headers["x-cache-reason"], "response_vary_cookie");
        assert_eq!(first.headers["vary"], "Cookie, X-Variant");
        let second = fixture
            .get("/vary-cookie.css", &[("cookie", "session=beta")])
            .await;
        assert_eq!(second.headers["x-cache"], "MISS");
        assert_eq!(origin.requests.load(Ordering::Relaxed), 2);
        fixture
            .change(|config| {
                config.vhosts[0].cache.static_ignore_vary_cookie = None;
            })
            .await;
        let private = fixture.get("/vary-cookie-private.css", &[]).await;
        assert_eq!(private.headers["vary"], "Cookie, X-Variant");
        assert_eq!(private.headers["x-cache"], "MISS");
        let set_cookie = fixture.get("/vary-cookie-set.css", &[]).await;
        assert_eq!(set_cookie.headers["vary"], "Cookie, X-Variant");
        assert!(set_cookie.headers.contains_key("set-cookie"));
        fixture.stop().await;
    }

    #[tokio::test]
    async fn proxy_cache_on_preserves_vary_private_revalidation_and_ranges() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, true)).await;
        for variant in ["a", "b"] {
            assert_eq!(
                fixture
                    .get("/vary", &[("x-variant", variant)])
                    .await
                    .headers["x-cache"],
                "MISS"
            );
        }
        let hit = fixture.get("/vary", &[("x-variant", "a")]).await;
        assert_eq!(hit.headers["x-cache"], "HIT");
        assert_eq!(hit.body, "origin-a");
        let range = fixture
            .get(
                "/vary",
                &[
                    ("x-variant", "a"),
                    ("range", "bytes=0-2"),
                    ("if-range", "\"origin-v1\""),
                ],
            )
            .await;
        assert_eq!(range.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(range.headers["x-cache"], "HIT");
        assert_eq!(range.body, "ori");
        let validated = fixture
            .get(
                "/vary",
                &[("x-variant", "a"), ("cache-control", "no-cache")],
            )
            .await;
        assert_eq!(validated.status, StatusCode::OK);
        assert_eq!(validated.headers["x-cache"], "HIT");
        assert_eq!(
            validated.headers["x-cache-reason"], "cache_hit",
            "default compatibility mode must not revalidate a fresh object"
        );
        assert_eq!(validated.body, "origin-a");
        let conditional = fixture
            .get(
                "/vary",
                &[("x-variant", "a"), ("if-none-match", "\"origin-v1\"")],
            )
            .await;
        assert_eq!(conditional.status, StatusCode::NOT_MODIFIED);
        let bypass = fixture
            .get("/vary", &[("authorization", "Bearer example")])
            .await;
        assert_eq!(bypass.headers["x-cache-reason"], "request_authorization");
        for _ in 0..2 {
            assert_eq!(
                fixture.get("/private", &[]).await.headers["x-cache"],
                "MISS"
            );
        }
        assert_eq!(origin.requests.load(Ordering::Relaxed), 5);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn compatible_only_if_cached_on_miss_never_contacts_origin() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, true)).await;
        let miss = fixture
            .get("/missing", &[("cache-control", "no-cache, only-if-cached")])
            .await;
        assert_eq!(miss.status, StatusCode::GATEWAY_TIMEOUT);
        assert!(!miss.headers.contains_key("cache-status"));
        assert_eq!(
            origin.requests.load(Ordering::Relaxed),
            0,
            "only-if-cached MISS must not contact backend"
        );
        let primed = fixture.get("/vary", &[]).await;
        assert_eq!(primed.headers["x-cache"], "MISS");
        let hit = fixture
            .get("/vary", &[("cache-control", "only-if-cached")])
            .await;
        assert_eq!(hit.headers["x-cache"], "HIT");
        assert_eq!(origin.requests.load(Ordering::Relaxed), 1);
        let blocked = fixture.get("/vary", &[("cache-control", "no-store")]).await;
        assert_eq!(blocked.headers["x-cache-reason"], "request_no_store");
        assert_eq!(
            origin.requests.load(Ordering::Relaxed),
            2,
            "no-store must bypass even a fresh HIT"
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn compatible_origin_no_cache_preserves_etag_revalidation_and_fallback_ttl() {
        let origin = origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.default_ttl_seconds = 0;
        let fixture = Fixture::new(config).await;
        assert_eq!(
            fixture.get("/backend-no-cache", &[]).await.headers["x-cache"],
            "MISS"
        );
        let cached_only = fixture
            .get("/backend-no-cache", &[("cache-control", "only-if-cached")])
            .await;
        assert_eq!(cached_only.status, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(origin.requests.load(Ordering::Relaxed), 1);
        let validated = fixture.get("/backend-no-cache", &[]).await;
        assert_eq!(validated.status, StatusCode::OK);
        assert_eq!(validated.headers["x-cache"], "HIT");
        assert_eq!(validated.headers["x-cache-reason"], "cache_revalidated");
        assert_eq!(origin.requests.load(Ordering::Relaxed), 2);
        fixture.stop().await;

        let origin = self::origin().await;
        let mut config = config_for(origin.addr, true);
        config.cache.default_ttl_seconds = 45;
        let fixture = Fixture::new(config).await;
        assert_eq!(
            fixture.get("/backend-no-cache", &[]).await.headers["x-cache"],
            "MISS"
        );
        let reused = fixture.get("/backend-no-cache", &[]).await;
        assert_eq!(reused.headers["x-cache"], "HIT");
        assert_eq!(reused.headers["x-cache-reason"], "cache_hit");
        assert_eq!(
            origin.requests.load(Ordering::Relaxed),
            1,
            "configured fallback TTL avoids origin revalidation"
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn only_if_cached_stale_grace_never_background_refreshes_origin() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, true)).await;
        assert_eq!(fixture.get("/grace", &[]).await.headers["x-cache"], "MISS");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let stale = fixture
            .get("/grace", &[("cache-control", "only-if-cached")])
            .await;
        assert_eq!(stale.status, StatusCode::OK);
        assert_eq!(stale.headers["x-cache"], "HIT");
        assert_eq!(
            stale.headers["x-cache-reason"],
            "cache_stale_while_revalidate"
        );
        let cache_status = cache_chain(&stale.headers);
        let last = cache_status.last().unwrap();
        let freshness = last
            .strip_prefix("RustProxy; hit; ttl=")
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        assert!(
            freshness <= 0,
            "expired response must not claim positive freshness"
        );
        assert!(last.ends_with("; detail=\"cache_stale_while_revalidate\""));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            origin.requests.load(Ordering::Relaxed),
            1,
            "only-if-cached must not start async validation"
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn web_server_only_if_cached_on_miss_never_reads_origin() {
        let directory = TempDir::new().unwrap();
        let fixture = Fixture::new(web_config(&directory, true)).await;
        let miss = fixture
            .get("/style.css", &[("cache-control", "only-if-cached")])
            .await;
        assert_eq!(miss.status, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(
            fixture.get("/style.css", &[]).await.headers["x-cache"],
            "MISS"
        );
        let hit = fixture
            .get("/style.css", &[("cache-control", "only-if-cached")])
            .await;
        assert_eq!(hit.headers["x-cache"], "HIT");
        let bypass = fixture
            .get(
                "/style.css",
                &[("cache-control", "no-store, only-if-cached")],
            )
            .await;
        assert_eq!(
            bypass.status,
            StatusCode::GATEWAY_TIMEOUT,
            "uncacheable only-if-cached must not read the Web Server file"
        );
        let reload = fixture
            .get("/style.css", &[("cache-control", "no-cache")])
            .await;
        assert_eq!(reload.headers["x-cache-reason"], "cache_hit");
        fixture.stop().await;
    }

    #[tokio::test]
    async fn proxy_cache_enabled_concurrent_fill_stays_single_flight() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, true)).await;
        let mut requests = tokio::task::JoinSet::new();
        for _ in 0..12 {
            let app = fixture.app.clone();
            requests
                .spawn(async move { send(app, Method::GET, "/slow", &[], Body::empty()).await });
        }
        while let Some(result) = requests.join_next().await {
            let response = result.unwrap();
            assert_eq!(response.status, StatusCode::OK);
            assert_eq!(response.body, "origin-default");
        }
        assert_eq!(origin.requests.load(Ordering::Relaxed), 1);
        assert_eq!(fixture.app.metrics.completed.load(Ordering::Relaxed), 12);
        assert_eq!(fixture.app.metrics.active.load(Ordering::Relaxed), 0);
        assert_cache_outcomes(&fixture, 11, 1, 0, 0);
        fixture.stop().await;
    }
    #[tokio::test]
    async fn cache_outcomes_include_capacity_rejections_once() {
        let origin = origin().await;
        let fixture = Fixture::new(config_for(origin.addr, true)).await;
        let slots = fixture.app.inflight.clone();
        let permit: Vec<_> = std::iter::from_fn(|| slots.take()).collect();
        assert_eq!(
            fixture.get("/", &[]).await.status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_cache_outcomes(&fixture, 0, 0, 0, 1);
        drop(permit);
        assert_eq!(fixture.get("/", &[]).await.status, StatusCode::OK);
        assert_cache_outcomes(&fixture, 0, 1, 0, 1);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn location_rate_limit_applies_only_to_its_location_and_stacks_with_vhost_limit() {
        let directory = TempDir::new().unwrap();
        std::fs::write(directory.path().join("other.css"), CSS).unwrap();
        let mut config = web_config(&directory, false);
        let source = config.vhosts[0].source.clone();
        config.vhosts[0].routes = vec![crate::vhost::PathRoute {
            id: "styles".into(),
            path_prefix: "/style.css".into(),
            source,
            rate_limit: crate::rate_limit::Settings {
                enabled: true,
                requests: 1,
                burst: 0,
                window_seconds: 3600,
                ..Default::default()
            },
            ..Default::default()
        }];
        let fixture = Fixture::new(config).await;
        assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);
        assert_eq!(
            fixture.get("/style.css", &[]).await.status,
            StatusCode::TOO_MANY_REQUESTS
        );
        // The same client is still served on the Vhost's other paths.
        assert_eq!(fixture.get("/other.css", &[]).await.status, StatusCode::OK);
        assert_eq!(fixture.get("/other.css", &[]).await.status, StatusCode::OK);
        fixture.stop().await;
    }

    fn deny_all_acl() -> crate::acl::Acl {
        crate::acl::Acl {
            default: crate::acl::Action::Deny,
            rules: Vec::new(),
        }
    }

    #[tokio::test]
    async fn vhost_security_bypass_skips_vhost_limits_but_not_global_policy() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, false);
        config.vhosts[0].content_type_policy = crate::vhost::ContentTypePolicy {
            enabled: true,
            blocked: vec!["multipart/form-data".into()],
        };
        config.vhosts[0].rate_limit.enabled = true;
        config.vhosts[0].rate_limit.requests = 1;
        config.vhosts[0].rate_limit.burst = 0;
        config.vhosts[0].rate_limit.window_seconds = 3600;
        let fixture = Fixture::new(config).await;
        let multipart = [("content-type", "multipart/form-data; boundary=x")];
        assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);
        assert_eq!(
            fixture.get("/style.css", &[]).await.status,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            fixture.get("/style.css", &multipart).await.status,
            StatusCode::FORBIDDEN
        );

        fixture
            .change(|config| {
                let vhost = &mut config.vhosts[0];
                vhost.security_bypass_cidrs = vec![" 192.0.2.0/24 ".into()];
                vhost.acl = Some(deny_all_acl());
                vhost.method_policy = crate::vhost::MethodPolicy {
                    mode: crate::vhost::MethodPolicyMode::Block,
                    methods: vec!["GET".into()],
                };
            })
            .await;
        assert_eq!(
            fixture.app.config.load_full().envelope.config.vhosts[0].security_bypass_cidrs,
            vec!["192.0.2.0/24".to_owned()]
        );
        for _ in 0..3 {
            assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);
        }
        assert_eq!(
            fixture.get("/style.css", &multipart).await.status,
            StatusCode::OK
        );

        fixture
            .change(|config| {
                config.vhosts[0].security_bypass_cidrs = vec!["198.51.100.0/24".into()];
            })
            .await;
        let denied = fixture.get("/style.css", &[]).await;
        assert_eq!(denied.status, StatusCode::METHOD_NOT_ALLOWED);
        fixture
            .change(|config| {
                config.vhosts[0].method_policy = Default::default();
            })
            .await;
        let denied = fixture.get("/style.css", &[]).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);

        fixture
            .change(|config| {
                config.vhosts[0].security_bypass_cidrs = vec!["192.0.2.50".into()];
                config.vhosts[0].acl = None;
            })
            .await;
        assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);
        fixture
            .change(|config| {
                config.global_security.acl = Some(deny_all_acl());
            })
            .await;
        assert_eq!(
            fixture.get("/style.css", &[]).await.status,
            StatusCode::FORBIDDEN
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn vhost_security_bypass_rejects_unsafe_entries() {
        let directory = TempDir::new().unwrap();
        for invalid in [
            vec!["0.0.0.0/0".to_owned()],
            vec!["::/0".to_owned()],
            vec!["not-an-ip".to_owned()],
            vec!["192.0.2.1".to_owned(), "192.0.2.1/32".to_owned()],
            (0..33).map(|i| format!("10.0.{i}.0/24")).collect(),
        ] {
            let mut config = web_config(&directory, false);
            config.vhosts[0].security_bypass_cidrs = invalid.clone();
            let policy = ValidationPolicy {
                tls_addr: None,
                cert_dir: None,
                data_dir: None,
                proxy_addr: "127.0.0.1:8080".parse().unwrap(),
                admin_addr: "127.0.0.1:9090".parse().unwrap(),
            };
            assert!(
                config::compile(config, 0, &policy).is_err(),
                "accepted {invalid:?}"
            );
        }
    }

    #[tokio::test]
    async fn vhost_purge_allowlist_overrides_or_inherits_global_allowlist() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, true);
        config.cache.http_invalidation_allowed_cidrs = Vec::new();
        config.vhosts[0].cache.http_invalidation_allowed_cidrs = Some(vec!["192.0.2.50".into()]);
        let fixture = Fixture::new(config).await;
        let purge = |fixture: &Fixture| {
            let app = fixture.app.clone();
            async move {
                send(
                    app,
                    Method::from_bytes(b"PURGE").unwrap(),
                    "/style.css",
                    &[],
                    Body::empty(),
                )
                .await
                .status
            }
        };
        assert_eq!(purge(&fixture).await, StatusCode::OK);

        fixture
            .change(|config| {
                config.cache.http_invalidation_allowed_cidrs = vec!["192.0.2.0/24".into()];
                config.vhosts[0].cache.http_invalidation_allowed_cidrs = Some(Vec::new());
            })
            .await;
        assert_eq!(purge(&fixture).await, StatusCode::FORBIDDEN);

        fixture
            .change(|config| {
                config.vhosts[0].cache.http_invalidation_allowed_cidrs =
                    Some(vec!["198.51.100.7".into()]);
            })
            .await;
        assert_eq!(purge(&fixture).await, StatusCode::FORBIDDEN);

        fixture
            .change(|config| {
                config.vhosts[0].cache.http_invalidation_allowed_cidrs = None;
            })
            .await;
        assert_eq!(purge(&fixture).await, StatusCode::OK);

        fixture
            .change(|config| {
                config.cache.http_invalidation_allowed_cidrs = Vec::new();
                config.vhosts[0].security_bypass_cidrs = vec!["192.0.2.50".into()];
            })
            .await;
        assert_eq!(purge(&fixture).await, StatusCode::FORBIDDEN);
        fixture.stop().await;
    }

    fn purge_request(app: Arc<App>) -> impl std::future::Future<Output = Received> {
        send(
            app,
            Method::from_bytes(b"PURGE").unwrap(),
            "/style.css",
            &[],
            Body::empty(),
        )
    }

    async fn hold_all_maintenance_slots(app: &Arc<App>) -> Vec<tokio::sync::OwnedSemaphorePermit> {
        let limits = crate::cache::MaintenanceLimits::from_settings(
            &app.config.load().envelope.config.cache,
        );
        let mut held = Vec::new();
        for _ in 0..limits.slots {
            held.push(
                app.cache_invalidation
                    .acquire(crate::cache::MaintenanceLimits {
                        wait: Duration::ZERO,
                        ..limits
                    })
                    .await
                    .unwrap(),
            );
        }
        held
    }

    #[tokio::test]
    async fn ten_parallel_purges_queue_for_busy_slots_instead_of_returning_429() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, true);
        config.cache.http_invalidation_allowed_cidrs = vec!["192.0.2.50".into()];
        config.cache.invalidation_concurrency = 2;
        let fixture = Fixture::new(config).await;
        assert_eq!(fixture.get("/style.css", &[]).await.status, StatusCode::OK);

        let held = hold_all_maintenance_slots(&fixture.app).await;
        let requests: Vec<_> = (0..10)
            .map(|_| tokio::spawn(purge_request(fixture.app.clone())))
            .collect();
        tokio::time::timeout(Duration::from_secs(2), async {
            while fixture.app.cache_invalidation.waiting() < 10 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("all ten PURGE requests should be queued");
        drop(held);
        for request in requests {
            let received = request.await.unwrap();
            assert_eq!(received.status, StatusCode::OK, "{:?}", received.body);
        }
        assert_eq!(fixture.app.cache_invalidation.waiting(), 0);

        let requests: Vec<_> = (0..10)
            .map(|_| tokio::spawn(purge_request(fixture.app.clone())))
            .collect();
        for request in requests {
            assert_eq!(request.await.unwrap().status, StatusCode::OK);
        }
        fixture.stop().await;
    }

    #[tokio::test]
    async fn purge_returns_429_with_retry_after_after_wait_timeout_or_full_queue() {
        let directory = TempDir::new().unwrap();
        let mut config = web_config(&directory, true);
        config.cache.http_invalidation_allowed_cidrs = vec!["192.0.2.50".into()];
        config.cache.invalidation_concurrency = 1;
        config.cache.invalidation_queue_timeout_ms = 100;
        let fixture = Fixture::new(config).await;
        let held = hold_all_maintenance_slots(&fixture.app).await;

        let started = std::time::Instant::now();
        let received = purge_request(fixture.app.clone()).await;
        assert_eq!(received.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(started.elapsed() >= Duration::from_millis(90));
        assert_eq!(
            received.headers.get(http::header::RETRY_AFTER).unwrap(),
            "1"
        );

        fixture
            .change(|config| {
                config.cache.invalidation_queue_max = 0;
                config.cache.invalidation_queue_timeout_ms = 5_000;
            })
            .await;
        let started = std::time::Instant::now();
        let received = purge_request(fixture.app.clone()).await;
        assert_eq!(received.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            received.headers.get(http::header::RETRY_AFTER).unwrap(),
            "5"
        );

        drop(held);
        assert_eq!(
            purge_request(fixture.app.clone()).await.status,
            StatusCode::OK
        );
        assert_eq!(fixture.app.cache_invalidation.waiting(), 0);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn default_ttl_and_grace_serve_a_stale_404_while_it_is_refreshed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicU64::new(0));
        let seen = requests.clone();
        let app = Router::new().fallback(move || {
            let number = seen.fetch_add(1, Ordering::Relaxed) + 1;
            async move { (StatusCode::NOT_FOUND, format!("missing {number}")) }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let mut config = config_for(addr, true);
        config.cache.default_ttl_seconds = 1;
        config.cache.cacheable_statuses = vec![200, 404];
        let fixture = Fixture::new(config).await;

        assert_eq!(fixture.get("/none", &[]).await.headers["x-cache"], "MISS");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let stale = fixture.get("/none", &[]).await;
        assert_eq!(stale.status, StatusCode::NOT_FOUND);
        assert_eq!(stale.body, Bytes::from_static(b"missing 1"));
        assert_eq!(stale.headers["x-cache-reason"], "cache_stale_while_revalidate");
        for _ in 0..100 {
            let next = fixture.get("/none", &[("cache-control", "only-if-cached")]).await;
            assert_eq!(next.status, StatusCode::NOT_FOUND);
            if next.body != stale.body {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(requests.load(Ordering::Relaxed) >= 2, "grace starts a background refresh");
        let refreshed = fixture.get("/none", &[("cache-control", "only-if-cached")]).await;
        assert_eq!(refreshed.body, Bytes::from_static(b"missing 2"));
        task.abort();
        fixture.stop().await;
    }

    #[tokio::test]
    async fn listed_non_200_statuses_hit_and_tag_purge_clears_them() {
        use std::collections::HashMap;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let counts = Arc::new(std::sync::Mutex::new(HashMap::<String, u64>::new()));
        let seen = counts.clone();
        let app = Router::new().fallback(move |request: Request| {
            let seen = seen.clone();
            async move {
                let path = request.uri().path().to_owned();
                *seen.lock().unwrap().entry(path.clone()).or_default() += 1;
                let mut response = Response::new(Body::from(format!("body {path}")));
                let headers = response.headers_mut();
                headers.insert("content-type", HeaderValue::from_static("text/plain"));
                headers.insert("etag", HeaderValue::from_static("\"v1\""));
                match path.as_str() {
                    "/moved" => {
                        *response.status_mut() = StatusCode::MOVED_PERMANENTLY;
                        let headers = response.headers_mut();
                        headers.insert("location", HeaderValue::from_static("/new"));
                        headers.insert("cache-control", HeaderValue::from_static("public, max-age=86400, s-maxage=600"));
                        headers.insert("surrogate-key", HeaderValue::from_static("page:moved home"));
                    }
                    "/gone" => {
                        *response.status_mut() = StatusCode::NOT_FOUND;
                        response.headers_mut().insert("cache-control", HeaderValue::from_static("public, s-maxage=600"));
                    }
                    "/bare404" => {
                        *response.status_mut() = StatusCode::NOT_FOUND;
                        response.headers_mut().insert("cache-control", HeaderValue::from_static("public"));
                    }
                    "/found" => {
                        *response.status_mut() = StatusCode::FOUND;
                        response.headers_mut().insert("location", HeaderValue::from_static("/other"));
                    }
                    "/teapot" => {
                        *response.status_mut() = StatusCode::GONE;
                        response.headers_mut().insert("cache-control", HeaderValue::from_static("public, s-maxage=600"));
                    }
                    _ => {
                        response.headers_mut().insert("cache-control", HeaderValue::from_static("public, s-maxage=600"));
                        response.headers_mut().insert("cache-tags", HeaderValue::from_static("home"));
                    }
                }
                response
            }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let mut config = config_for(addr, true);
        config.cache.default_ttl_seconds = 300;
        config.cache.cacheable_statuses = vec![200, 301, 302, 404];
        config.cache.http_invalidation_allowed_cidrs = vec!["192.0.2.50".into()];
        let fixture = Fixture::new(config).await;
        let count = |path: &str| counts.lock().unwrap().get(path).copied().unwrap_or(0);

        for _ in 0..2 {
            let moved = fixture.get("/moved", &[("if-none-match", "\"v1\""), ("range", "bytes=0-1")]).await;
            assert_eq!(moved.status, StatusCode::MOVED_PERMANENTLY);
            assert_eq!(moved.headers["location"], "/new");
            assert_eq!(moved.body, Bytes::from_static(b"body /moved"));
            assert!(!moved.headers.contains_key(crate::cache::CACHED_STATUS_HEADER));
            assert_eq!(fixture.get("/gone", &[]).await.status, StatusCode::NOT_FOUND);
            assert_eq!(fixture.get("/bare404", &[]).await.status, StatusCode::NOT_FOUND);
            assert_eq!(fixture.get("/found", &[]).await.status, StatusCode::FOUND);
            assert_eq!(fixture.get("/teapot", &[]).await.status, StatusCode::GONE);
            assert_eq!(fixture.get("/page", &[]).await.status, StatusCode::OK);
        }
        assert_eq!(count("/moved"), 1, "301 with s-maxage is a HIT");
        assert_eq!(count("/gone"), 1, "404 with s-maxage is a HIT");
        assert_eq!(count("/bare404"), 1, "404 without explicit freshness gets the default TTL");
        assert_eq!(count("/found"), 2, "302 without explicit freshness is not stored");
        assert_eq!(count("/teapot"), 2, "410 is not in cacheable_statuses");
        assert_eq!(count("/page"), 1);

        let purge = send(
            fixture.app.clone(),
            Method::from_bytes(b"PURGE").unwrap(),
            "/",
            &[("xkey-purge", "page:moved")],
            Body::empty(),
        )
        .await;
        assert_eq!(purge.status, StatusCode::OK);
        let answer: serde_json::Value = serde_json::from_slice(&purge.body).unwrap();
        assert_eq!(answer["affected_entries"], 1);
        assert_eq!(fixture.get("/moved", &[]).await.status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(fixture.get("/page", &[]).await.status, StatusCode::OK);
        assert_eq!(count("/moved"), 2, "tag purge removed the 301");
        assert_eq!(count("/page"), 1, "other tags stay cached");

        let purge = send(
            fixture.app.clone(),
            Method::from_bytes(b"PURGE").unwrap(),
            "/anything",
            &[("surrogate-key", "home")],
            Body::empty(),
        )
        .await;
        let answer: serde_json::Value = serde_json::from_slice(&purge.body).unwrap();
        assert_eq!(answer["affected_entries"], 2, "home tag from Surrogate-Key and Cache-Tags");
        fixture.get("/page", &[]).await;
        assert_eq!(count("/page"), 2);
        task.abort();
        fixture.stop().await;
    }

    #[tokio::test]
    async fn stored_compression_fills_once_and_negotiates_every_client() {
        use crate::compression::{decode_bytes, encode_bytes, AppliedEncoding, StoreEncoding};
        let mut page = String::new();
        for index in 0..300 {
            page.push_str(&format!("<li>stored compression end-to-end row {index}</li>\n"));
        }
        let page = Bytes::from(page);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicU64::new(0));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let (count, seen_inner, body) = (requests.clone(), seen.clone(), page.clone());
        let app = Router::new().fallback(move |request: Request| {
            let (count, seen, body) = (count.clone(), seen_inner.clone(), body.clone());
            async move {
                count.fetch_add(1, Ordering::Relaxed);
                let accept = request
                    .headers()
                    .get("accept-encoding")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                seen.lock().unwrap().push(accept.clone());
                let gzip = accept.contains("gzip");
                let payload = if gzip {
                    Bytes::from(encode_bytes(&body, AppliedEncoding::Gzip, 6).unwrap())
                } else {
                    body
                };
                let mut response = Response::new(Body::from(payload));
                let headers = response.headers_mut();
                headers.insert("cache-control", HeaderValue::from_static("public, max-age=600"));
                headers.insert("content-type", HeaderValue::from_static("text/html; charset=utf-8"));
                headers.insert("vary", HeaderValue::from_static("Accept-Encoding"));
                headers.insert("etag", HeaderValue::from_static("\"page-v1\""));
                if gzip {
                    headers.insert("content-encoding", HeaderValue::from_static("gzip"));
                }
                response
            }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let mut config = config_for(addr, true);
        config.cache.store_compression = StoreEncoding::Br;
        let fixture = Fixture::new(config).await;
        let decode = |received: &Received| -> Vec<u8> {
            match received.headers.get("content-encoding").map(|v| v.to_str().unwrap()) {
                None => received.body.to_vec(),
                Some("gzip") => decode_bytes(&received.body, AppliedEncoding::Gzip, 1 << 24).unwrap(),
                Some("br") => decode_bytes(&received.body, AppliedEncoding::Brotli, 1 << 24).unwrap(),
                Some("zstd") => decode_bytes(&received.body, AppliedEncoding::Zstd, 1 << 24).unwrap(),
                Some(other) => panic!("unexpected encoding {other}"),
            }
        };

        let miss = fixture.get("/page", &[("accept-encoding", "gzip, br")]).await;
        assert_eq!(miss.status, StatusCode::OK);
        assert_eq!(miss.headers["x-cache"], "MISS");
        assert_eq!(decode(&miss), page.to_vec());
        assert_eq!(seen.lock().unwrap().as_slice(), [String::new()]);

        let mut stored = None;
        for _ in 0..200 {
            let hit = fixture.get("/page", &[("accept-encoding", "br")]).await;
            if hit.headers["x-cache"] == "HIT" {
                stored = Some(hit);
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let br = stored.expect("stored compressed object");
        assert_eq!(br.headers["content-encoding"], "br");
        assert!(br.body.len() < page.len() / 4);
        assert_eq!(decode(&br), page.to_vec());
        assert!(br
            .headers
            .get_all("vary")
            .iter()
            .any(|value| value.to_str().unwrap().to_ascii_lowercase().contains("accept-encoding")));
        assert!(!br.headers.contains_key(crate::compression::STORED_ENCODING_HEADER));

        let identity = fixture.get("/page", &[]).await;
        assert_eq!(identity.headers["x-cache"], "HIT");
        assert!(!identity.headers.contains_key("content-encoding"));
        assert_eq!(identity.body, page);
        assert_eq!(
            identity.headers["content-length"].to_str().unwrap(),
            page.len().to_string()
        );

        let gzip = fixture.get("/page", &[("accept-encoding", "gzip")]).await;
        assert_eq!(gzip.headers["x-cache"], "HIT");
        assert_eq!(gzip.headers["content-encoding"], "gzip");
        assert_eq!(decode(&gzip), page.to_vec());

        let ranged = fixture
            .get("/page", &[("accept-encoding", "br"), ("range", "bytes=0-3")])
            .await;
        assert_eq!(ranged.status, StatusCode::PARTIAL_CONTENT);
        assert!(!ranged.headers.contains_key("content-encoding"));
        assert_eq!(ranged.body, page.slice(..4));

        assert_eq!(requests.load(Ordering::Relaxed), 1);
        let view = fixture.app.cache.view();
        assert_eq!(view.store_encoded, 1);
        assert!(view.hit_decoded >= 2);
        assert!(view.hit_encoded_passthrough >= 1);
        assert!(fixture.app.cache.prometheus().contains("store_encoded_total"));
        let scopes = fixture.app.cache.scope_totals();
        assert_eq!(scopes.len(), 1);
        let scope = scopes.values().next().unwrap();
        assert_eq!(scope.store_encoded, 1);
        assert!(scope.store_saved_bytes > 0);
        assert!(scope.hit_decoded >= 2);
        assert!(scope.hit_encoded_passthrough >= 1);
        let domains = fixture.app.cache.domain_totals();
        let domain = domains.values().flat_map(std::collections::BTreeMap::values).next().unwrap();
        assert_eq!(domain.store_encoded, 1);
        assert!(domain.hit_decoded >= 2);
        task.abort();
        fixture.stop().await;
    }
}
