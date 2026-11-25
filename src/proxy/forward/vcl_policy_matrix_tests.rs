mod vcl_policy_matrix_tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
    };
    use serde_json::{json, Value};
    use std::{net::SocketAddr, time::SystemTime};
    use tempfile::TempDir;
    use tower::ServiceExt;

    struct Fixture {
        app: Arc<App>,
        _directory: TempDir,
    }
    struct Received {
        status: StatusCode,
        headers: HeaderMap,
        body: Bytes,
    }
    impl Received {
        fn header(&self, name: &str) -> &str {
            self.headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
        }
        fn cache(&self) -> &str {
            self.header("x-cache")
        }
        fn body(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
        fn ttl(&self) -> i64 {
            self.headers
                .get_all("cache-status")
                .iter()
                .filter_map(|value| value.to_str().ok())
                .find(|value| value.starts_with("RustProxy;"))
                .and_then(|value| {
                    value
                        .split(';')
                        .find_map(|part| part.trim().strip_prefix("ttl="))
                })
                .and_then(|value| value.parse().ok())
                .expect("RustProxy Cache-Status ttl")
        }
    }
    impl Fixture {
        async fn new(config: Config) -> Self {
            let directory = TempDir::new().unwrap();
            let validation = ValidationPolicy {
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
            let snapshot = config::compile(config, 0, &validation).unwrap();
            let app = App::new(
                store,
                snapshot,
                validation,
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
        async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Received {
            let mut request = Request::builder()
                .uri(path)
                .header(HOST, "localhost")
                .header(USER_AGENT, "vcl-policy-matrix/1.0")
                .body(Body::empty())
                .unwrap();
            for (name, value) in headers {
                request.headers_mut().insert(
                    http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    HeaderValue::from_str(value).unwrap(),
                );
            }
            request
                .extensions_mut()
                .insert(PeerAddr("192.0.2.80:40000".parse().unwrap()));
            request
                .extensions_mut()
                .insert(LocalAddr("127.0.0.1:8080".parse().unwrap()));
            let response = router(self.app.clone()).oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            Received {
                status: parts.status,
                headers: parts.headers,
                body: body.collect().await.unwrap().to_bytes(),
            }
        }
        async fn stop(self) {
            self.app.shutdown.cancel();
            self.app.tunnels.close();
            self.app.tunnels.wait().await;
            self.app.store.close().await;
        }
    }

    struct Origin {
        addr: SocketAddr,
        received: Arc<Mutex<Vec<HeaderMap>>>,
        task: tokio::task::JoinHandle<()>,
    }
    impl Origin {
        fn count(&self) -> usize {
            self.received.lock().unwrap().len()
        }
        fn last(&self) -> HeaderMap {
            self.received.lock().unwrap().last().unwrap().clone()
        }
    }
    impl Drop for Origin {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    async fn origin() -> Origin {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let requests = received.clone();
        let app = Router::new().fallback(move |request: Request| {
            let requests = requests.clone();
            async move {
                requests.lock().unwrap().push(request.headers().clone());
                let field = |name: &str| {
                    request
                        .headers()
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("-")
                };
                let revalidated = field("if-none-match") == "\"matrix-v1\"";
                let static_css = matches!(request.uri().path(), "/public.css" | "/locked.css");
                let body = if revalidated {
                    String::new()
                } else if static_css {
                    "body { color: red; }".to_owned()
                } else {
                    format!(
                        "cookie={}|authorization={}|device={}|owner={}|url={}",
                        field("cookie"),
                        field("authorization"),
                        field("x-device"),
                        field("x-owner"),
                        request.uri()
                    )
                };
                let mut response = Response::new(Body::from(body));
                if revalidated {
                    *response.status_mut() = StatusCode::NOT_MODIFIED;
                }
                response.headers_mut().insert(
                    "cache-control",
                    HeaderValue::from_static(if request.uri().path() == "/private" {
                        "private, no-store"
                    } else {
                        "public, max-age=600"
                    }),
                );
                response.headers_mut().insert(
                    "date",
                    HeaderValue::from_str(&httpdate::fmt_http_date(SystemTime::now())).unwrap(),
                );
                response.headers_mut().insert(
                    "content-type",
                    HeaderValue::from_static(if static_css { "text/css" } else { "text/plain" }),
                );
                response
                    .headers_mut()
                    .insert("etag", HeaderValue::from_static("\"matrix-v1\""));
                response
                    .headers_mut()
                    .insert("x-backend-owner", HeaderValue::from_static("origin"));
                if request.uri().path() == "/block" {
                    response
                        .headers_mut()
                        .insert("x-policy-block", HeaderValue::from_static("yes"));
                }
                for (input, output) in [
                    ("x-owner", "x-echo-owner"),
                    ("x-device", "x-echo-device"),
                    ("x-later", "x-echo-later"),
                    ("x-global", "x-echo-global"),
                ] {
                    if let Some(value) = request.headers().get(input) {
                        response.headers_mut().insert(output, value.clone());
                    }
                }
                response
            }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Origin {
            addr,
            received,
            task,
        }
    }

    fn vcl(source: &str) -> Vec<crate::cache::Rule> {
        if source.trim().is_empty() {
            return Vec::new();
        }
        let imported = crate::cache::import_vcl(source).unwrap();
        assert!(
            imported.warnings.is_empty(),
            "unexpected VCL warnings: {:?}",
            imported.warnings
        );
        imported.rules
    }
    fn policy(config: &mut Config, id: &str, stage: &str, when: Value, actions: Value) {
        config.policy.rules.push(
            serde_json::from_value(json!({
                "id": id, "stage": stage, "when": when, "actions": actions
            }))
            .unwrap(),
        );
    }
    fn base(addr: SocketAddr, global: &str, local: &str, with_policy: bool) -> Config {
        let mut config = config::demo_config(addr);
        config.cache.rules = vcl(global);
        config.vhosts[0].cache.rules = vcl(local);
        config.cache.expose_status = true;
        config.cache.expose_cache_status = true;
        config.cache.expose_only_hits = false;
        config.cache.static_ignore_cookies = false;
        config.cache.varnish_grace_seconds = 0;
        config.cache.collapse_enabled = false;
        if with_policy {
            policy(
                &mut config,
                "matrix-active",
                "after_response",
                json!({"all":[]}),
                json!([{"type":"set_header","name":"X-Policy-Active","value":"yes"}]),
            );
        }
        config
    }
    fn assert_policy(response: &Received, enabled: bool) {
        assert_eq!(
            response.header("x-policy-active"),
            if enabled { "yes" } else { "" }
        );
    }
    fn force(config: &mut Config, path: &str) {
        config.vhosts[0].cache.unsafe_force.enabled = true;
        config.vhosts[0].cache.unsafe_force.targets = vec![path.to_owned()];
    }

    #[tokio::test]
    async fn imported_mutating_branches_keep_selection_across_recv_backend_and_hit_delivery() {
        const LOCAL: &str = r#"
            sub vcl_recv {
                if (req.http.X-State == "before") {
                    set req.http.X-State = "after";
                    if (req.http.X-Flag) {
                        unset req.http.X-Flag;
                        if (!req.http.X-Flag) { set req.http.X-Nested = "yes"; }
                        set req.http.X-Tail = "yes";
                    }
                } else { set req.http.X-Wrong = "yes"; }
                if (req.http.X-State == "after") { set req.http.X-Next = "yes"; }
                return(hash);
            }
            sub vcl_backend_response {
                if (beresp.http.X-Backend-Owner == "origin") {
                    set beresp.http.X-Backend-Owner = "after";
                    if (beresp.http.X-Backend-Owner == "after") { set beresp.http.X-Backend-Nested = "yes"; }
                    set beresp.http.X-Backend-Tail = "yes";
                } else { set beresp.http.X-Backend-Wrong = "yes"; }
            }
            sub vcl_deliver {
                set resp.http.X-Deliver-State = "before";
                if (resp.http.X-Deliver-State == "before") {
                    set resp.http.X-Deliver-State = "after";
                    set resp.http.X-Deliver-Flag = "yes";
                    if (resp.http.X-Deliver-Flag) {
                        unset resp.http.X-Deliver-Flag;
                        if (!resp.http.X-Deliver-Flag) { set resp.http.X-Deliver-Nested = "yes"; }
                        set resp.http.X-Deliver-Tail = "yes";
                    }
                } else { set resp.http.X-Deliver-Wrong = "yes"; }
                if (resp.http.X-Deliver-State == "after") { set resp.http.X-Deliver-Next = "yes"; }
            }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let fixture = Fixture::new(base(origin.addr, "", LOCAL, enabled)).await;
            for expected in ["MISS", "HIT", "HIT"] {
                let result = fixture
                    .get(
                        "/mutable-branches",
                        &[("x-state", "before"), ("x-flag", "yes")],
                    )
                    .await;
                assert_eq!(result.cache(), expected);
                assert_eq!(result.header("x-backend-owner"), "after");
                assert_eq!(result.header("x-backend-nested"), "yes");
                assert_eq!(result.header("x-backend-tail"), "yes");
                assert_eq!(result.header("x-backend-wrong"), "");
                assert_eq!(result.header("x-deliver-state"), "after");
                assert_eq!(result.header("x-deliver-nested"), "yes");
                assert_eq!(result.header("x-deliver-tail"), "yes");
                assert_eq!(result.header("x-deliver-next"), "yes");
                assert_eq!(result.header("x-deliver-flag"), "");
                assert_eq!(result.header("x-deliver-wrong"), "");
                assert_policy(&result, enabled);
                assert_eq!(origin.count(), 1);
                let forwarded = origin.last();
                assert_eq!(forwarded["x-state"], "after");
                assert_eq!(forwarded["x-nested"], "yes");
                assert_eq!(forwarded["x-tail"], "yes");
                assert_eq!(forwarded["x-next"], "yes");
                assert!(!forwarded.contains_key("x-flag"));
                assert!(!forwarded.contains_key("x-wrong"));
            }
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn local_vcl_owns_conflicting_request_backend_and_deliver_headers() {
        const GLOBAL: &str = r#"
            sub vcl_recv { set req.http.X-Owner = "global"; set req.http.X-Global = "ran"; }
            sub vcl_backend_response { unset beresp.http.X-Backend-Owner; }
            sub vcl_deliver { unset resp.http.X-Deliver-Owner; }
        "#;
        const LOCAL: &str = r#"
            sub vcl_recv { set req.http.X-Owner = "local"; }
            sub vcl_backend_response { set beresp.http.X-Backend-Owner = "local"; }
            sub vcl_deliver { set resp.http.X-Deliver-Owner = "local"; }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(origin.addr, GLOBAL, LOCAL, enabled);
            if enabled {
                policy(
                    &mut config,
                    "before-vcl",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"set_header","name":"X-Owner","value":"policy-before"}]),
                );
                policy(
                    &mut config,
                    "after-beresp",
                    "backend_response",
                    json!({"fetch":"res.fhdr(X-Backend-Owner)","operator":"equals","values":["local"]}),
                    json!([{"type":"set_header","name":"X-Policy-Backend","value":"saw-local"}]),
                );
                policy(
                    &mut config,
                    "after-deliver",
                    "deliver",
                    json!({"fetch":"res.fhdr(X-Deliver-Owner)","operator":"equals","values":["local"]}),
                    json!([{"type":"set_header","name":"X-Policy-Deliver","value":"saw-local"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for expected_cache in ["MISS", "HIT"] {
                let result = fixture.get("/headers", &[]).await;
                assert_eq!(result.cache(), expected_cache);
                assert_eq!(result.header("x-echo-owner"), "local");
                assert_eq!(result.header("x-echo-global"), "ran");
                assert_eq!(result.header("x-backend-owner"), "local");
                assert_eq!(result.header("x-deliver-owner"), "local");
                assert_eq!(
                    result.header("x-policy-backend"),
                    if enabled { "saw-local" } else { "" }
                );
                assert_eq!(
                    result.header("x-policy-deliver"),
                    if enabled { "saw-local" } else { "" }
                );
                assert_policy(&result, enabled);
            }
            assert_eq!(origin.count(), 1);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn local_ttl_and_zero_grace_override_global_and_http_policy_defaults() {
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(
                origin.addr,
                "sub vcl_backend_response { set beresp.ttl = 100s; set beresp.grace = 100s; }",
                "sub vcl_backend_response { set beresp.ttl = 2s; set beresp.grace = 0s; }",
                enabled,
            );
            if enabled {
                policy(
                    &mut config,
                    "long-policy-ttl",
                    "backend_response",
                    json!({"all":[]}),
                    json!([{"type":"set_ttl","seconds":999},{"type":"set_grace","seconds":999}]),
                );
            }
            let fixture = Fixture::new(config).await;
            assert_eq!(fixture.get("/short", &[]).await.cache(), "MISS");
            let hit = fixture.get("/short", &[]).await;
            assert_eq!(hit.cache(), "HIT");
            assert!((0..=2).contains(&hit.ttl()));
            tokio::time::sleep(Duration::from_millis(2200)).await;
            let expired = fixture
                .get("/short", &[("cache-control", "only-if-cached")])
                .await;
            assert_eq!(expired.status, StatusCode::GATEWAY_TIMEOUT);
            assert_eq!(
                origin.count(),
                1,
                "only-if-cached must not contact the origin"
            );
            assert_policy(&expired, enabled);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn local_positive_grace_survives_global_and_http_policy_zero() {
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(
                origin.addr,
                "sub vcl_backend_response { set beresp.ttl = 1s; set beresp.grace = 0s; }",
                "sub vcl_backend_response { set beresp.ttl = 1s; set beresp.grace = 30s; }",
                enabled,
            );
            if enabled {
                policy(
                    &mut config,
                    "zero-policy-grace",
                    "backend_response",
                    json!({"all":[]}),
                    json!([{"type":"set_grace","seconds":0}]),
                );
            }
            let fixture = Fixture::new(config).await;
            let first = fixture.get("/grace", &[]).await;
            assert_eq!(first.cache(), "MISS");
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let stale = fixture
                .get("/grace", &[("cache-control", "only-if-cached")])
                .await;
            assert_eq!(stale.status, StatusCode::OK);
            assert_eq!(stale.cache(), "HIT");
            assert_eq!(stale.body, first.body);
            assert_eq!(origin.count(), 1);
            assert_policy(&stale, enabled);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn local_vcl_no_store_beats_global_allow_policy_lookup_and_forced_cache() {
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(
                origin.addr,
                "sub vcl_backend_response { set beresp.uncacheable = false; }",
                r#"sub vcl_backend_response { set beresp.uncacheable = true; }
                   sub vcl_deliver { set resp.http.X-Delivered = "yes"; }"#,
                enabled,
            );
            force(&mut config, "/no-store");
            if enabled {
                policy(
                    &mut config,
                    "try-lookup",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"lookup"}]),
                );
                policy(
                    &mut config,
                    "try-ttl",
                    "backend_response",
                    json!({"all":[]}),
                    json!([{"type":"set_ttl","seconds":600}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for _ in 0..2 {
                let result = fixture.get("/no-store", &[]).await;
                assert_eq!(result.cache(), "MISS");
                assert_eq!(result.header("x-delivered"), "yes");
                assert_policy(&result, enabled);
            }
            assert_eq!(origin.count(), 2);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn local_vcl_allow_overrides_global_no_store_but_not_http_or_origin_no_store() {
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(
                origin.addr,
                "sub vcl_backend_response { set beresp.uncacheable = true; }",
                "sub vcl_backend_response { set beresp.uncacheable = false; }",
                enabled,
            );
            if enabled {
                policy(
                    &mut config,
                    "policy-no-store",
                    "backend_response",
                    json!({"fetch":"res.fhdr(X-Policy-Block)","operator":"equals","values":["yes"]}),
                    json!([{"type":"no_store"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            assert_eq!(fixture.get("/block", &[]).await.cache(), "MISS");
            let second = fixture.get("/block", &[]).await;
            assert_eq!(second.cache(), if enabled { "MISS" } else { "HIT" });
            assert_policy(&second, enabled);
            let before_private = origin.count();
            for _ in 0..2 {
                assert_eq!(fixture.get("/private", &[]).await.cache(), "MISS");
            }
            assert_eq!(
                origin.count(),
                before_private + 2,
                "VCL false must not clear origin no-store"
            );
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn terminal_vcl_pass_skips_hash_and_later_recv_but_keeps_delivery() {
        const LOCAL: &str = r#"
            sub vcl_recv { return(pass); set req.http.X-Later = "unreachable"; }
            sub vcl_hash { hash_data(req.http.X-Device); }
            sub vcl_deliver { set resp.http.X-Delivered = "yes"; }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(
                origin.addr,
                "sub vcl_recv { set req.http.X-Global = \"unreachable\"; }",
                LOCAL,
                enabled,
            );
            force(&mut config, "/pass");
            if enabled {
                policy(
                    &mut config,
                    "try-lookup",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"lookup"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for _ in 0..2 {
                let result = fixture.get("/pass", &[]).await;
                assert_eq!(result.cache(), "BYPASS");
                assert_eq!(result.header("x-cache-reason"), "cache_rule");
                assert_eq!(result.header("x-echo-later"), "");
                assert_eq!(result.header("x-echo-global"), "");
                assert_eq!(result.header("x-delivered"), "yes");
                assert_policy(&result, enabled);
            }
            assert_eq!(origin.count(), 2);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn terminal_hash_uses_vcl_mutated_headers_and_preserves_variants() {
        const LOCAL: &str = r#"
            sub vcl_recv {
                if (req.http.User-Agent ~ "mobile") { set req.http.X-Device = "mobile"; }
                else { set req.http.X-Device = "desktop"; }
                return(hash);
                set req.http.X-Later = "unreachable";
            }
            sub vcl_hash { hash_data(req.http.X-Device); }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(
                origin.addr,
                "sub vcl_recv { set req.http.X-Device = \"global\"; }",
                LOCAL,
                enabled,
            );
            if enabled {
                policy(
                    &mut config,
                    "before-vcl",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"set_header","name":"X-Device","value":"policy-before"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for (agent, device) in [("mobile-browser", "mobile"), ("desktop-browser", "desktop")] {
                for (sent, cached) in [("raw-a", "MISS"), ("raw-b", "HIT")] {
                    let result = fixture
                        .get("/device", &[("user-agent", agent), ("x-device", sent)])
                        .await;
                    assert_eq!(result.cache(), cached);
                    assert_eq!(result.header("x-echo-device"), device);
                    assert!(result.body().contains(&format!("device={device}|")));
                    assert_eq!(result.header("x-echo-later"), "");
                    assert_policy(&result, enabled);
                }
            }
            assert_eq!(
                origin.count(),
                2,
                "normalized values must share only their own hash variant"
            );
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn http_request_classification_is_visible_to_imported_recv_and_hash() {
        const LOCAL: &str = r#"
            sub vcl_recv {
                if (req.http.X-Classification == "policy") { set req.http.X-Device = "policy-route"; }
                else { set req.http.X-Device = "baseline-route"; }
                return(hash);
            }
            sub vcl_hash { hash_data(req.http.X-Device); }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(origin.addr, "", LOCAL, enabled);
            if enabled {
                policy(
                    &mut config,
                    "classify",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"set_header","name":"X-Classification","value":"policy"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for expected_cache in ["MISS", "HIT"] {
                let result = fixture.get("/classification", &[]).await;
                assert_eq!(result.cache(), expected_cache);
                assert_eq!(
                    result.header("x-echo-device"),
                    if enabled {
                        "policy-route"
                    } else {
                        "baseline-route"
                    }
                );
                assert_policy(&result, enabled);
            }
            assert_eq!(origin.count(), 1);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn imported_hash_partitions_cookies_and_respects_strict_mode() {
        const LOCAL: &str =
            "sub vcl_recv { return(hash); } sub vcl_hash { hash_data(req.http.Cookie); }";
        for enabled in [false, true] {
            for compatible in [false, true] {
                let origin = origin().await;
                let mut config = base(origin.addr, "", LOCAL, enabled);
                config.cache.varnish_compatible = compatible;
                if enabled {
                    policy(
                        &mut config,
                        "also-lookup",
                        "request",
                        json!({"all":[]}),
                        json!([{"type":"lookup"}]),
                    );
                }
                let fixture = Fixture::new(config).await;
                for cookie in ["session=alice", "session=bob"] {
                    for expected in ["MISS", "HIT"] {
                        let result = fixture.get("/cookie", &[("cookie", cookie)]).await;
                        assert_eq!(result.cache(), if compatible { expected } else { "BYPASS" });
                        assert!(result.body().contains(&format!("cookie={cookie}|")));
                        if compatible {
                            assert!(crate::cache::varies_on(&result.headers, "cookie"));
                        } else {
                            assert_eq!(result.header("x-cache-reason"), "request_cookie");
                        }
                        assert_policy(&result, enabled);
                    }
                }
                assert_eq!(origin.count(), if compatible { 2 } else { 4 });
                fixture.stop().await;
            }
        }
    }

    #[tokio::test]
    async fn authorization_needs_forced_cache_and_forced_credentials_stay_partitioned() {
        const LOCAL: &str = "sub vcl_recv { return(hash); }";
        let forbidden =
            crate::cache::import_vcl("sub vcl_hash { hash_data(req.http.Authorization); }")
                .unwrap();
        assert!(forbidden
            .warnings
            .iter()
            .any(|warning| warning.contains("Authorization cannot be added")));
        assert!(
            forbidden.rules.is_empty(),
            "rejected Authorization hashing must not create a cache-key rule"
        );
        for enabled in [false, true] {
            for forced in [false, true] {
                let origin = origin().await;
                let mut config = base(origin.addr, "", LOCAL, enabled);
                if forced {
                    force(&mut config, "/auth");
                }
                if enabled {
                    policy(
                        &mut config,
                        "also-lookup",
                        "request",
                        json!({"all":[]}),
                        json!([{"type":"lookup"}]),
                    );
                }
                let fixture = Fixture::new(config).await;
                for authorization in ["Bearer alice-fixture", "Bearer bob-fixture"] {
                    for expected in ["MISS", "HIT"] {
                        let result = fixture
                            .get("/auth", &[("authorization", authorization)])
                            .await;
                        assert_eq!(result.cache(), if forced { expected } else { "BYPASS" });
                        assert!(result
                            .body()
                            .contains(&format!("authorization={authorization}|")));
                        if forced {
                            assert!(crate::cache::varies_on(&result.headers, "authorization"));
                        } else {
                            assert_eq!(result.header("x-cache-reason"), "request_authorization");
                        }
                        assert_policy(&result, enabled);
                    }
                }
                assert_eq!(origin.count(), if forced { 2 } else { 4 });
                if forced {
                    for cookie in ["session=one", "session=two"] {
                        for expected in ["MISS", "HIT"] {
                            let result = fixture
                                .get(
                                    "/auth/combined",
                                    &[
                                        ("authorization", "Bearer alice-fixture"),
                                        ("cookie", cookie),
                                    ],
                                )
                                .await;
                            let representation = result.body();
                            assert!(
                                representation.contains(&format!("cookie={cookie}|")),
                                "wrong credential representation: policy={enabled}, forced={forced}, expected Cookie={cookie:?}, Authorization=Bearer alice-fixture, cache={}, Vary={:?}, body={representation:?}, origin_requests={}",
                                result.cache(),
                                result.headers.get_all("vary").iter().collect::<Vec<_>>(),
                                origin.count()
                            );
                            assert_eq!(
                                result.cache(), expected,
                                "Cookie={cookie:?}, Authorization=Bearer alice-fixture, body={representation:?}"
                            );
                            assert!(crate::cache::varies_on(&result.headers, "cookie"));
                            assert!(crate::cache::varies_on(&result.headers, "authorization"));
                        }
                    }
                    assert_eq!(origin.count(), 4);
                }
                fixture.stop().await;
            }
        }
    }

    #[tokio::test]
    async fn forced_cache_must_not_reuse_auth_only_entry_after_cookie_appears() {
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(origin.addr, "", "sub vcl_recv { return(hash); }", enabled);
            force(&mut config, "/auth");
            if enabled {
                policy(
                    &mut config,
                    "also-lookup",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"lookup"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for authorization in ["Bearer alice-fixture", "Bearer bob-fixture"] {
                let warmup = fixture
                    .get("/auth", &[("authorization", authorization)])
                    .await;
                assert_eq!(warmup.cache(), "MISS");
                assert!(warmup.body().starts_with("cookie=-|"));
            }
            assert_eq!(origin.count(), 2);
            let cookie = "session=one";
            let result = fixture
                .get(
                    "/auth",
                    &[
                        ("authorization", "Bearer alice-fixture"),
                        ("cookie", cookie),
                    ],
                )
                .await;
            let representation = result.body();
            assert!(
                representation.starts_with(&format!("cookie={cookie}|")),
                "wrong credential representation after auth-only warmup: policy={enabled}, expected Cookie={cookie:?}, Authorization=Bearer alice-fixture, cache={}, Vary={:?}, body={representation:?}, origin_requests={}",
                result.cache(),
                result.headers.get_all("vary").iter().collect::<Vec<_>>(),
                origin.count()
            );
            assert_eq!(result.cache(), "MISS");
            assert_eq!(origin.count(), 3);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn forced_cache_separates_absent_empty_and_combined_credentials_through_304() {
        for enabled in [false, true] {
            for compatible in [false, true] {
                let origin = origin().await;
                let mut config = base(origin.addr, "", "sub vcl_recv { return(hash); }", enabled);
                config.cache.varnish_compatible = compatible;
                force(&mut config, "/auth");
                let fixture = Fixture::new(config).await;
                let mut cases = Vec::new();
                for cookie in [
                    None,
                    Some("session="),
                    Some("session=one"),
                    Some("session=two"),
                ] {
                    for authorization in [None, Some(""), Some("Bearer alice"), Some("Bearer bob")]
                    {
                        let mut headers = Vec::new();
                        if let Some(value) = cookie {
                            headers.push(("cookie", value));
                        }
                        if let Some(value) = authorization {
                            headers.push(("authorization", value));
                        }
                        let prefix = format!(
                            "cookie={}|authorization={}|",
                            cookie.unwrap_or("-"),
                            authorization.unwrap_or("-")
                        );
                        cases.push((headers, prefix));
                    }
                }

                for reverse in [false, true] {
                    let path = if reverse {
                        "/auth/reverse"
                    } else {
                        "/auth/forward"
                    };
                    let indices: Vec<_> = if reverse {
                        (0..cases.len()).rev().collect()
                    } else {
                        (0..cases.len()).collect()
                    };
                    let before = origin.count();
                    for (filled, &index) in indices.iter().enumerate() {
                        let (headers, prefix) = &cases[index];
                        for expected in ["MISS", "HIT"] {
                            let result = fixture.get(path, headers).await;
                            assert!(result.body().starts_with(prefix), "credentials crossed: compatible={compatible}, policy={enabled}, reverse={reverse}, expected={prefix:?}, actual={:?}", result.body());
                            assert_eq!(result.cache(), expected);
                            assert!(crate::cache::varies_on(&result.headers, "cookie"));
                            assert!(crate::cache::varies_on(&result.headers, "authorization"));
                            assert_policy(&result, enabled);
                        }
                        assert_eq!(origin.count(), before + filled + 1);
                        assert!(
                            !origin.last().contains_key("if-none-match"),
                            "a new credential variant must not use another variant's validator"
                        );
                    }
                    for (headers, prefix) in &cases {
                        let result = fixture.get(path, headers).await;
                        assert_eq!(result.cache(), "HIT");
                        assert!(result.body().starts_with(prefix));
                    }
                    assert_eq!(origin.count(), before + cases.len());

                    for authorization in [None, Some(""), Some("Bearer alice"), Some("Bearer bob")]
                    {
                        let mut headers = vec![("cookie", "")];
                        if let Some(value) = authorization {
                            headers.push(("authorization", value));
                        }
                        let result = fixture.get(path, &headers).await;
                        assert_eq!(result.cache(), "HIT");
                        assert!(result.body().starts_with(&format!(
                            "cookie=-|authorization={}|",
                            authorization.unwrap_or("-")
                        )));
                    }
                    assert_eq!(origin.count(), before + cases.len());

                    for (validated, (headers, prefix)) in cases.iter().enumerate() {
                        let mut refresh = headers.clone();
                        refresh.push(("cache-control", "min-fresh=9999"));
                        let result = fixture.get(path, &refresh).await;
                        assert_eq!(result.cache(), "HIT");
                        assert_eq!(result.header("x-cache-reason"), "cache_revalidated");
                        assert!(result.body().starts_with(prefix));
                        assert!(crate::cache::varies_on(&result.headers, "cookie"));
                        assert!(crate::cache::varies_on(&result.headers, "authorization"));
                        assert_eq!(origin.count(), before + cases.len() + validated + 1);
                        assert_eq!(origin.last()["if-none-match"], "\"matrix-v1\"");
                        let hit = fixture.get(path, headers).await;
                        assert_eq!(hit.cache(), "HIT");
                        assert!(hit.body().starts_with(prefix));
                    }
                }
                fixture.stop().await;
            }
        }
    }

    #[tokio::test]
    async fn vcl_cookie_lookup_separates_absent_empty_and_new_cookie_without_authorization_opt_in()
    {
        for enabled in [false, true] {
            let origin = origin().await;
            let config = base(origin.addr, "", "sub vcl_recv { return(hash); }", enabled);
            let fixture = Fixture::new(config).await;
            for (fills, cookie) in [
                None,
                Some("session="),
                Some("session=one"),
                Some("session=two"),
            ]
            .into_iter()
            .enumerate()
            {
                let headers: Vec<_> = cookie.map(|value| ("cookie", value)).into_iter().collect();
                for expected in ["MISS", "HIT"] {
                    let result = fixture.get("/cookie-lookup", &headers).await;
                    assert_eq!(result.cache(), expected);
                    assert!(result.body().starts_with(&format!(
                        "cookie={}|authorization=-|",
                        cookie.unwrap_or("-")
                    )));
                    assert!(crate::cache::varies_on(&result.headers, "cookie"));
                    assert!(!crate::cache::varies_on(&result.headers, "authorization"));
                }
                assert_eq!(origin.count(), fills + 1);
            }
            for cookie in [
                Some("session=two"),
                Some("session=one"),
                Some("session="),
                None,
            ] {
                let headers: Vec<_> = cookie.map(|value| ("cookie", value)).into_iter().collect();
                let result = fixture.get("/cookie-lookup", &headers).await;
                assert_eq!(result.cache(), "HIT");
                assert!(result
                    .body()
                    .starts_with(&format!("cookie={}|", cookie.unwrap_or("-"))));
            }
            assert_eq!(origin.count(), 4);
            let empty_field = fixture.get("/cookie-lookup", &[("cookie", "")]).await;
            assert_eq!(empty_field.cache(), "HIT");
            assert!(empty_field.body().starts_with("cookie=-|"));
            assert_eq!(origin.count(), 4);
            let authorized = fixture
                .get("/cookie-lookup", &[("authorization", "Bearer alice")])
                .await;
            assert_eq!(authorized.cache(), "BYPASS");
            assert_eq!(authorized.header("x-cache-reason"), "request_authorization");
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn credential_variants_keep_foreground_validation_and_disable_proactive_refresh() {
        const LOCAL: &str = r#"
            sub vcl_recv { return(hash); }
            sub vcl_backend_response { set beresp.ttl = 2s; set beresp.grace = 30s; }
        "#;
        for enabled in [false, true] {
            for forced in [false, true] {
                let origin = origin().await;
                let mut config = base(origin.addr, "", LOCAL, enabled);
                config.cache.proactive_refresh_enabled = true;
                config.cache.proactive_refresh_percent = 100;
                config.cache.proactive_refresh_before_expiry_seconds = 15;
                if forced {
                    force(&mut config, "/credential-refresh");
                }
                let fixture = Fixture::new(config).await;
                let mut headers = vec![("cookie", "session=one")];
                if forced {
                    headers.push(("authorization", "Bearer alice"));
                }
                for expected in ["MISS", "HIT"] {
                    let response = fixture.get("/credential-refresh", &headers).await;
                    assert_eq!(response.cache(), expected);
                    assert!(response.body().starts_with("cookie=session=one|"));
                    assert!(crate::cache::varies_on(&response.headers, "cookie"));
                    assert_eq!(
                        crate::cache::varies_on(&response.headers, "authorization"),
                        forced
                    );
                    assert_policy(&response, enabled);
                    assert_eq!(
                        fixture.app.cache.view().proactive_scheduled,
                        0,
                        "neither fill nor fresh HIT may schedule a background credential refresh"
                    );
                }
                assert_eq!(origin.count(), 1);
                tokio::time::sleep(Duration::from_millis(2200)).await;
                let mut only_cached = headers.clone();
                only_cached.push(("cache-control", "only-if-cached"));
                let stale = fixture.get("/credential-refresh", &only_cached).await;
                assert_eq!(stale.cache(), "HIT");
                assert_eq!(
                    stale.header("x-cache-reason"),
                    "cache_stale_while_revalidate"
                );
                assert!(stale.body().starts_with("cookie=session=one|"));
                assert_eq!(origin.count(), 1, "only-if-cached cannot refresh origin");

                let validated = fixture.get("/credential-refresh", &headers).await;
                assert_eq!(validated.cache(), "HIT");
                assert_eq!(validated.header("x-cache-reason"), "cache_revalidated");
                assert!(validated.body().starts_with("cookie=session=one|"));
                assert!(crate::cache::varies_on(&validated.headers, "cookie"));
                assert_eq!(
                    crate::cache::varies_on(&validated.headers, "authorization"),
                    forced
                );
                assert_eq!(
                    origin.count(),
                    2,
                    "expired credential entry must validate synchronously"
                );
                assert_eq!(origin.last()["cookie"], "session=one");
                if forced {
                    assert_eq!(origin.last()["authorization"], "Bearer alice");
                }
                assert_eq!(origin.last()["if-none-match"], "\"matrix-v1\"");
                let hit = fixture.get("/credential-refresh", &headers).await;
                assert_eq!(hit.cache(), "HIT");
                assert_eq!(origin.count(), 2);
                assert_eq!(fixture.app.cache.view().proactive_scheduled, 0);
                assert_eq!(fixture.app.cache.view().proactive_started, 0);
                fixture.stop().await;
            }
        }
    }

    #[tokio::test]
    async fn imported_selective_cookie_removal_preserves_session_pass_and_origin_headers() {
        const LOCAL: &str = r#"
            sub vcl_recv {
                remove_req_cookies("tracking_*");
                if (req.http.Cookie) { return(pass); }
                return(hash);
            }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(origin.addr, "", LOCAL, enabled);
            if enabled {
                policy(
                    &mut config,
                    "try-lookup",
                    "request",
                    json!({"all":[]}),
                    json!([{"type":"lookup"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for (cookie, expected) in [("tracking_a=one", "MISS"), ("tracking_b=two", "HIT")] {
                let result = fixture.get("/cookies", &[("cookie", cookie)]).await;
                assert_eq!(result.cache(), expected);
                assert!(result.body().starts_with("cookie=-|"));
                assert_policy(&result, enabled);
            }
            assert!(!origin.last().contains_key("cookie"));
            for session in ["session=alice", "session=bob"] {
                let cookies = format!("tracking_a=remove; {session}");
                let result = fixture.get("/cookies", &[("cookie", &cookies)]).await;
                assert_eq!(result.cache(), "BYPASS");
                assert_eq!(result.header("x-cache-reason"), "cache_rule");
                assert!(result.body().starts_with(&format!("cookie={session}|")));
                assert_eq!(origin.last()["cookie"], session);
            }
            assert_eq!(origin.count(), 3);
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn imported_deliver_reads_current_request_on_hits_and_policy_sees_its_result() {
        const LOCAL: &str = r#"
            sub vcl_deliver {
                if (req.http.X-View == "a") { set resp.http.X-View = "view-a"; }
                else { set resp.http.X-View = "view-b"; }
            }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(origin.addr, "", LOCAL, enabled);
            if enabled {
                policy(
                    &mut config,
                    "see-deliver",
                    "deliver",
                    json!({"all":[]}),
                    json!([{"type":"set_header","name":"X-Policy-View","value":"%[res.fhdr(X-View)]"}]),
                );
                policy(
                    &mut config,
                    "final-request",
                    "after_response",
                    json!({"all":[]}),
                    json!([{"type":"set_header","name":"X-Policy-Request","value":"%[req.fhdr(X-View)]"}]),
                );
            }
            let fixture = Fixture::new(config).await;
            for (view, cache, delivered) in [
                ("a", "MISS", "view-a"),
                ("b", "HIT", "view-b"),
                ("a", "HIT", "view-a"),
            ] {
                let result = fixture.get("/deliver", &[("x-view", view)]).await;
                assert_eq!(result.cache(), cache);
                assert_eq!(result.header("x-view"), delivered);
                assert_eq!(
                    result.header("x-policy-view"),
                    if enabled { delivered } else { "" }
                );
                assert_eq!(
                    result.header("x-policy-request"),
                    if enabled { view } else { "" }
                );
                assert_policy(&result, enabled);
            }
            assert_eq!(
                origin.count(),
                1,
                "delivery headers must not fragment or contaminate the stored object"
            );
            fixture.stop().await;
        }
    }

    #[tokio::test]
    async fn conditional_304_preserves_imported_ttl_no_store_and_delivery_with_policy() {
        for enabled in [false, true] {
            for reject_validation_storage in [false, true] {
                let origin = origin().await;
                let local = if reject_validation_storage {
                    r#"
                    sub vcl_backend_response {
                        set beresp.ttl = 120s;
                        if (beresp.status == 304) { set beresp.uncacheable = true; }
                    }
                    sub vcl_deliver { set resp.http.X-Delivered = "yes"; }
                "#
                } else {
                    r#"
                    sub vcl_backend_response { set beresp.ttl = 120s; set beresp.grace = 0s; }
                    sub vcl_deliver { set resp.http.X-Delivered = "yes"; }
                "#
                };
                let mut config = base(
                    origin.addr,
                    "sub vcl_backend_response { set beresp.ttl = 10s; }",
                    local,
                    enabled,
                );

                config.cache.varnish_compatible = false;
                if enabled {
                    policy(
                        &mut config,
                        "policy-long-ttl",
                        "backend_response",
                        json!({"all":[]}),
                        json!([{"type":"set_ttl","seconds":999}]),
                    );
                    policy(
                        &mut config,
                        "final-outcome",
                        "after_response",
                        json!({"all":[]}),
                        json!([{"type":"set_header","name":"X-Policy-Cache","value":"%[cache_status]"}]),
                    );
                }
                let fixture = Fixture::new(config).await;
                let first = fixture.get("/validate", &[]).await;
                assert_eq!(first.cache(), "MISS");
                let validation = fixture
                    .get("/validate", &[("cache-control", "no-cache")])
                    .await;
                assert_eq!(validation.status, StatusCode::OK);
                assert_eq!(validation.cache(), "HIT");
                assert_eq!(validation.body, first.body);
                assert_eq!(validation.header("x-delivered"), "yes");
                assert_eq!(origin.last()["if-none-match"], "\"matrix-v1\"");
                assert_eq!(origin.count(), 2);
                assert_policy(&validation, enabled);
                let next = fixture.get("/validate", &[]).await;
                assert_eq!(
                    next.cache(),
                    if reject_validation_storage {
                        "MISS"
                    } else {
                        "HIT"
                    }
                );
                assert_eq!(
                    origin.count(),
                    if reject_validation_storage { 3 } else { 2 }
                );
                let hit = fixture.get("/validate", &[]).await;
                assert_eq!(hit.cache(), "HIT");
                assert!(
                    (117..=120).contains(&hit.ttl()),
                    "VCL TTL must survive validation: {}",
                    hit.header("cache-status")
                );
                let conditional = fixture
                    .get("/validate", &[("if-none-match", "\"matrix-v1\"")])
                    .await;
                assert_eq!(conditional.status, StatusCode::NOT_MODIFIED);
                assert!(conditional.body.is_empty());
                assert_eq!(conditional.cache(), "HIT");
                assert_eq!(conditional.header("x-delivered"), "yes");
                assert_eq!(
                    conditional.header("x-policy-cache"),
                    if enabled { "HIT" } else { "" }
                );
                assert_eq!(
                    origin.count(),
                    if reject_validation_storage { 3 } else { 2 }
                );
                fixture.stop().await;
            }
        }
    }

    #[tokio::test]
    async fn imported_cookie_pass_relaxes_only_public_static_without_explicit_pass() {
        const LOCAL: &str = r#"
            sub vcl_recv {
                if (req.http.Cookie) { return(cookie_pass); }
                if (req.url ~ "^/locked.css") { return(pass); }
            }
        "#;
        for enabled in [false, true] {
            let origin = origin().await;
            let mut config = base(origin.addr, "", LOCAL, enabled);
            config.cache.static_ignore_cookies = true;
            let fixture = Fixture::new(config).await;
            for (cookie, expected) in [("session=alice", "MISS"), ("session=bob", "HIT")] {
                let result = fixture.get("/public.css", &[("cookie", cookie)]).await;
                assert_eq!(result.cache(), expected);
                assert_eq!(result.body(), "body { color: red; }");
                assert_policy(&result, enabled);
            }
            assert_eq!(origin.count(), 1);
            for cookie in ["session=alice", "session=bob"] {
                let result = fixture.get("/locked.css", &[("cookie", cookie)]).await;
                assert_eq!(
                    result.cache(),
                    "BYPASS",
                    "explicit pass must block static guard relaxation"
                );
            }
            assert_eq!(origin.count(), 3);
            fixture.stop().await;
        }
    }
}
