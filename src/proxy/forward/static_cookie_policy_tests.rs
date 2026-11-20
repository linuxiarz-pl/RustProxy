// End-to-end regression tests for the static-asset Cookie policy and the
// central cache decision (cache::request_gate / static_cookie_guard_relaxation
// / shared_static_response_reason). They drive the real proxy router against
// an in-process origin and inspect X-Cache, X-Cache-Reason, Cache-Status and
// the number of origin requests.
mod static_cookie_policy_tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
    };
    use std::collections::HashMap as Map;
    use std::net::SocketAddr;
    use std::sync::Mutex as StdMutex;
    use std::time::SystemTime;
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
        fn cache(&self) -> &str {
            self.headers
                .get("x-cache")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
        }
        fn reason(&self) -> &str {
            self.headers
                .get("x-cache-reason")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
        }
        fn body(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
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

        async fn request(&self, method: Method, path: &str, headers: &[(&str, &str)]) -> Received {
            let mut builder = Request::builder()
                .method(method)
                .uri(path)
                .header(HOST, "localhost")
                .header(USER_AGENT, "static-cookie-policy/1.0");
            for (name, value) in headers {
                builder = builder.header(*name, *value);
            }
            let mut request = builder.body(Body::empty()).unwrap();
            request
                .extensions_mut()
                .insert(PeerAddr("192.0.2.60:40000".parse().unwrap()));
            request
                .extensions_mut()
                .insert(LocalAddr("127.0.0.1:8080".parse().unwrap()));
            let response = router(self.app.clone()).oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            Received {
                status: parts.status,
                headers: parts.headers,
                body,
            }
        }

        async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Received {
            self.request(Method::GET, path, headers).await
        }

        async fn change(&self, edit: impl FnOnce(&mut Config)) {
            let current = self.app.config.load_full();
            let mut config = current.envelope.config.clone();
            edit(&mut config);
            self.app
                .update(crate::config::Update {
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

    struct Origin {
        addr: SocketAddr,
        hits: Arc<StdMutex<Map<String, u64>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Origin {
        fn count(&self, path: &str) -> u64 {
            *self.hits.lock().unwrap().get(path).unwrap_or(&0)
        }
    }

    impl Drop for Origin {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// Origin with one behaviour per path. Bodies of *private* resources embed
    /// the request Cookie, so any cross-user leak is visible in assertions.
    async fn start_origin() -> Origin {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits: Arc<StdMutex<Map<String, u64>>> = Arc::default();
        let counter = hits.clone();
        let app = Router::new().fallback(move |request: Request| {
            let counter = counter.clone();
            async move {
                let path = request.uri().path().to_owned();
                *counter.lock().unwrap().entry(path.clone()).or_default() += 1;
                let cookie = request
                    .headers()
                    .get("cookie")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let gzip = request
                    .headers()
                    .get("accept-encoding")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.contains("gzip"));
                let now = SystemTime::now();
                let mut headers: Vec<(&str, String)> = vec![
                    ("date", httpdate::fmt_http_date(now)),
                    ("etag", "\"v1\"".into()),
                ];
                let mut status = StatusCode::OK;
                let body: String;
                match path.as_str() {
                    "/assets/app.css" | "/assets/auth.css" | "/assets/explicit.css" => {
                        headers.push(("content-type", "text/css".into()));
                        headers.push(("cache-control", "public, max-age=600".into()));
                        headers.push(("vary", "Accept-Encoding".into()));
                        body = "body{color:red}".into();
                    }
                    "/assets/drupal.js" => {
                        // Typical web-server static reply: max-age without public.
                        headers.push(("content-type", "application/javascript".into()));
                        headers.push(("cache-control", "max-age=1209600".into()));
                        body = "Drupal.behaviors={};".into();
                    }
                    "/fonts/site.woff2" => {
                        headers.push(("content-type", "font/woff2".into()));
                        headers.push((
                            "expires",
                            httpdate::fmt_http_date(now + Duration::from_secs(3600)),
                        ));
                        body = "wOF2-font".into();
                    }
                    "/assets/vary.css" => {
                        headers.push(("content-type", "text/css".into()));
                        headers.push(("cache-control", "public, max-age=600".into()));
                        headers.push(("vary", "Cookie, Accept-Encoding".into()));
                        if gzip {
                            headers.push(("content-encoding", "gzip".into()));
                            body = "gzip-css".into();
                        } else {
                            body = "plain-css".into();
                        }
                    }
                    "/user/avatar.png" => {
                        // Private route: session required by the application.
                        match &cookie {
                            Some(cookie) => {
                                headers.push(("content-type", "image/png".into()));
                                headers.push(("cache-control", "public, max-age=600".into()));
                                body = format!("avatar-of[{cookie}]");
                            }
                            None => {
                                status = StatusCode::FORBIDDEN;
                                body = "forbidden".into();
                            }
                        }
                    }
                    "/assets/private.png" => {
                        headers.push(("content-type", "image/png".into()));
                        headers.push(("cache-control", "private, max-age=600".into()));
                        body = format!("private-png[{}]", cookie.as_deref().unwrap_or("-"));
                    }
                    "/assets/set-cookie.css" => {
                        headers.push(("content-type", "text/css".into()));
                        headers.push(("cache-control", "public, max-age=600".into()));
                        headers.push(("set-cookie", "SESSrefresh=1; Path=/".into()));
                        body = format!("refresh[{}]", cookie.as_deref().unwrap_or("-"));
                    }
                    "/assets/fallback.js" => {
                        // SPA fallback: HTML (personalised) under a .js name.
                        headers.push(("content-type", "text/html; charset=utf-8".into()));
                        headers.push(("cache-control", "public, max-age=600".into()));
                        body = format!("<html>hello [{}]</html>", cookie.as_deref().unwrap_or("-"));
                    }
                    "/assets/nofresh.css" => {
                        headers.push(("content-type", "text/css".into()));
                        headers.push(("last-modified", "Mon, 01 Jan 2024 00:00:00 GMT".into()));
                        body = format!("nofresh[{}]", cookie.as_deref().unwrap_or("-"));
                    }
                    _ => {
                        headers.push(("content-type", "text/html; charset=utf-8".into()));
                        headers.push(("cache-control", "public, max-age=600".into()));
                        body = format!("<p>page for [{}]</p>", cookie.as_deref().unwrap_or("-"));
                    }
                }
                let mut response = Response::new(Body::from(body));
                *response.status_mut() = status;
                for (name, value) in headers {
                    response
                        .headers_mut()
                        .append(name, HeaderValue::from_str(&value).unwrap());
                }
                response
            }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Origin { addr, hits, task }
    }

    fn rule(value: serde_json::Value) -> crate::cache::Rule {
        serde_json::from_value(value).unwrap()
    }

    /// The security and session templates as shipped in 0.39.2 (cookie
    /// guards use cookie_pass, everything else an explicit pass).
    fn shipped_rules() -> Vec<crate::cache::Rule> {
        vec![
            rule(
                serde_json::json!({"id": "methods", "conditions": [{"field": "method", "operator": "equals", "values": ["GET", "HEAD"], "negate": true}], "actions": [{"type": "pass"}], "stop": true}),
            ),
            rule(
                serde_json::json!({"id": "auth", "conditions": [{"field": "header", "name": "Authorization", "operator": "exists"}], "actions": [{"type": "pass"}], "stop": true}),
            ),
            rule(
                serde_json::json!({"id": "private-routes", "conditions": [{"field": "path", "operator": "regex", "values": ["^/(?:user|account|admin)(?:/|[?]|$)"]}], "actions": [{"type": "pass"}], "stop": true}),
            ),
            rule(
                serde_json::json!({"id": "drupal", "conditions": [{"field": "header", "name": "Cookie", "operator": "regex", "values": ["(?:^|;[ \\t]*)(?:S?SESS[a-fA-F0-9]+)="]}], "actions": [{"type": "cookie_pass"}], "stop": true}),
            ),
            rule(
                serde_json::json!({"id": "remaining-cookies", "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}], "actions": [{"type": "cookie_pass"}], "stop": true}),
            ),
        ]
    }

    fn test_config(origin: SocketAddr, rules: Vec<crate::cache::Rule>) -> Config {
        let mut config = config::demo_config(origin);
        config.cache.enabled = true;
        config.cache.expose_status = true;
        config.cache.expose_hits = true;
        config.cache.expose_cache_status = true;
        config.cache.expose_only_hits = false;
        config.cache.static_ignore_cookies = true;
        config.cache.static_ignore_vary_cookie = true;
        config.cache.collapse_enabled = false;
        config.cache.rules = rules;
        config
    }

    const SESSION: &str = "session=abc123";
    const DRUPAL6: &str = "SESS0123456789abcdef0123456789abcd=u7k2p; has_js=1";

    #[tokio::test]
    async fn public_css_without_and_with_session_cookie_reaches_hit() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;

        // Anonymous: MISS -> HIT.
        let first = fixture.get("/assets/app.css", &[]).await;
        assert_eq!((first.cache(), first.reason()), ("MISS", "cache_miss"));
        let second = fixture.get("/assets/app.css", &[]).await;
        assert_eq!(second.cache(), "HIT");

        // Logged-in on a different public asset: MISS (guard relaxed) -> HIT.
        let logged = fixture
            .get("/assets/auth.css", &[("cookie", SESSION)])
            .await;
        assert_eq!(logged.status, StatusCode::OK);
        assert_eq!(
            (logged.cache(), logged.reason()),
            ("MISS", crate::cache::REASON_MISS_STATIC_COOKIE)
        );
        let again = fixture
            .get("/assets/auth.css", &[("cookie", SESSION)])
            .await;
        assert_eq!(again.cache(), "HIT");
        // The same object is shared with anonymous clients and other users.
        let anonymous = fixture.get("/assets/auth.css", &[]).await;
        assert_eq!(anonymous.cache(), "HIT");
        let other = fixture
            .get("/assets/auth.css", &[("cookie", "session=zzz; theme=dark")])
            .await;
        assert_eq!(other.cache(), "HIT");
        assert_eq!(origin.count("/assets/auth.css"), 1);
        // Anonymous fill is reused by a logged-in client too.
        let logged_app = fixture.get("/assets/app.css", &[("cookie", SESSION)]).await;
        assert_eq!(logged_app.cache(), "HIT");
        assert_eq!(origin.count("/assets/app.css"), 1);
        assert!(logged_app
            .headers
            .get_all("cache-status")
            .iter()
            .any(|v| v.to_str().unwrap().starts_with("RustProxy; hit")));
        fixture.stop().await;
    }

    #[tokio::test]
    async fn drupal6_session_js_with_query_string_reaches_hit() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        let first = fixture
            .get("/assets/drupal.js?v=7.1", &[("cookie", DRUPAL6)])
            .await;
        assert_eq!(
            (first.cache(), first.reason()),
            ("MISS", crate::cache::REASON_MISS_STATIC_COOKIE)
        );
        let second = fixture
            .get("/assets/drupal.js?v=7.1", &[("cookie", DRUPAL6)])
            .await;
        assert_eq!(second.cache(), "HIT");
        // Query string is part of the key: another version is a new object.
        let other_version = fixture
            .get("/assets/drupal.js?v=7.2", &[("cookie", DRUPAL6)])
            .await;
        assert_eq!(other_version.cache(), "MISS");
        assert_eq!(origin.count("/assets/drupal.js"), 2);
        // Drupal HTML for the same session is still bypassed by the guard.
        let page = fixture.get("/node/1", &[("cookie", DRUPAL6)]).await;
        assert_eq!(
            (page.cache(), page.reason()),
            ("BYPASS", crate::cache::REASON_VCL_COOKIE_GUARD)
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn font_with_different_cookies_shares_one_entry_using_expires() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        for (index, cookie) in ["session=a", "session=b; _ga=1", DRUPAL6, "x=1"]
            .into_iter()
            .enumerate()
        {
            let response = fixture
                .get("/fonts/site.woff2", &[("cookie", cookie)])
                .await;
            assert_eq!(
                response.cache(),
                if index == 0 { "MISS" } else { "HIT" },
                "{cookie}"
            );
        }
        assert_eq!(origin.count("/fonts/site.woff2"), 1);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn vary_cookie_static_is_shared_only_with_vary_option_and_keeps_encoding_variants() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        let gzip = [("accept-encoding", "gzip")];
        let anon_gzip = fixture.get("/assets/vary.css", &gzip).await;
        assert_eq!(anon_gzip.cache(), "MISS");
        assert_eq!(anon_gzip.headers["content-encoding"], "gzip");
        assert!(!crate::cache::varies_on(&anon_gzip.headers, "cookie"));
        assert!(crate::cache::varies_on(
            &anon_gzip.headers,
            "accept-encoding"
        ));
        let logged_gzip = fixture
            .get(
                "/assets/vary.css",
                &[("accept-encoding", "gzip"), ("cookie", SESSION)],
            )
            .await;
        assert_eq!(logged_gzip.cache(), "HIT");
        assert_eq!(logged_gzip.body(), "gzip-css");
        // A different Accept-Encoding is a different variant ...
        let logged_plain = fixture
            .get(
                "/assets/vary.css",
                &[("accept-encoding", "identity"), ("cookie", "session=other")],
            )
            .await;
        assert_eq!(logged_plain.cache(), "MISS");
        assert_eq!(logged_plain.body(), "plain-css");
        // ... and that variant is shared with anonymous identity clients.
        let anon_plain = fixture
            .get("/assets/vary.css", &[("accept-encoding", "identity")])
            .await;
        assert_eq!(anon_plain.cache(), "HIT");
        assert_eq!(anon_plain.body(), "plain-css");
        assert_eq!(origin.count("/assets/vary.css"), 2);
        fixture.stop().await;

        // Without the Vary: Cookie option nothing with Vary: Cookie is stored.
        let origin = start_origin().await;
        let mut config = test_config(origin.addr, shipped_rules());
        config.cache.static_ignore_vary_cookie = false;
        let fixture = Fixture::new(config).await;
        for _ in 0..2 {
            let response = fixture
                .get(
                    "/assets/vary.css",
                    &[("accept-encoding", "gzip"), ("cookie", SESSION)],
                )
                .await;
            assert_eq!(
                (response.cache(), response.reason()),
                ("MISS", "response_vary_cookie")
            );
            assert!(crate::cache::varies_on(&response.headers, "cookie"));
        }
        assert_eq!(origin.count("/assets/vary.css"), 2);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn logged_in_html_and_private_routes_stay_bypassed() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        for _ in 0..2 {
            let page = fixture.get("/", &[("cookie", SESSION)]).await;
            assert_eq!(
                (page.cache(), page.reason()),
                ("BYPASS", crate::cache::REASON_VCL_COOKIE_GUARD)
            );
            assert_eq!(page.body(), format!("<p>page for [{SESSION}]</p>"));
            // A private-route image is protected by an explicit pass, which the
            // static policy must never relax, even with a public-looking reply.
            let avatar = fixture
                .get("/user/avatar.png", &[("cookie", SESSION)])
                .await;
            assert_eq!((avatar.cache(), avatar.reason()), ("BYPASS", "cache_rule"));
            assert_eq!(avatar.body(), format!("avatar-of[{SESSION}]"));
        }
        let anonymous = fixture.get("/user/avatar.png", &[]).await;
        assert_eq!(anonymous.status, StatusCode::FORBIDDEN);
        assert!(!anonymous.body().contains(SESSION));
        assert_eq!(origin.count("/"), 2);
        assert_eq!(origin.count("/user/avatar.png"), 3);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn authorization_is_an_absolute_bypass_for_static_assets() {
        let origin = start_origin().await;
        // With the shipped Authorization rule ...
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        let response = fixture
            .get(
                "/assets/app.css",
                &[("authorization", "Bearer t"), ("cookie", SESSION)],
            )
            .await;
        assert_eq!(
            (response.cache(), response.reason()),
            ("BYPASS", "cache_rule")
        );
        fixture.stop().await;
        // ... and without any rules (built-in policy).
        let fixture = Fixture::new(test_config(origin.addr, Vec::new())).await;
        for headers in [
            vec![("authorization", "Bearer t")],
            vec![("authorization", "Bearer t"), ("cookie", SESSION)],
        ] {
            let response = fixture.get("/assets/app.css", &headers).await;
            assert_eq!(
                (response.cache(), response.reason()),
                ("BYPASS", "request_authorization")
            );
        }
        assert_eq!(origin.count("/assets/app.css"), 3);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn private_set_cookie_dynamic_and_unproven_statics_are_not_shared() {
        let origin = start_origin().await;
        let mut rules = shipped_rules();
        // Operator response rules must not turn a private Cookie-bearing fill
        // into a shared object.
        rules.push(rule(serde_json::json!({"id": "force-png", "stage": "response", "conditions": [{"field": "path", "operator": "prefix", "values": ["/assets/private.png"]}], "actions": [{"type": "ignore_cache_control"}, {"type": "ttl", "seconds": 600}]})));
        rules.push(rule(serde_json::json!({"id": "strip-sc", "stage": "response", "conditions": [{"field": "path", "operator": "prefix", "values": ["/assets/set-cookie.css"]}], "actions": [{"type": "strip_set_cookie"}]})));
        let fixture = Fixture::new(test_config(origin.addr, rules)).await;
        for (path, reason) in [
            ("/assets/private.png", "response_cache_control"),
            ("/assets/set-cookie.css", "response_set_cookie"),
            ("/assets/fallback.js", "response_static_dynamic"),
            ("/assets/nofresh.css", "response_static_not_public"),
        ] {
            let logged = fixture.get(path, &[("cookie", SESSION)]).await;
            assert_eq!(
                (logged.cache(), logged.reason()),
                ("MISS", reason),
                "{path}"
            );
            assert!(logged.body().contains(SESSION), "{path}");
            // The next client must reach the origin and never see that body.
            let anonymous = fixture.get(path, &[]).await;
            assert_ne!(anonymous.cache(), "HIT", "{path}");
            assert!(!anonymous.body().contains(SESSION), "{path}");
            let other = fixture.get(path, &[("cookie", "session=other")]).await;
            assert!(!other.body().contains(SESSION), "{path}");
        }
        fixture.stop().await;
    }

    #[tokio::test]
    async fn explicit_vcl_pass_keeps_its_semantics() {
        let origin = start_origin().await;
        // 0.39.1 template shape: a plain pass on any Cookie.
        let legacy = vec![rule(
            serde_json::json!({"id": "any-cookie", "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}], "actions": [{"type": "pass"}], "stop": true}),
        )];
        let fixture = Fixture::new(test_config(origin.addr, legacy)).await;
        for _ in 0..2 {
            let logged = fixture
                .get("/assets/explicit.css", &[("cookie", SESSION)])
                .await;
            assert_eq!((logged.cache(), logged.reason()), ("BYPASS", "cache_rule"));
        }
        assert_eq!(
            fixture.get("/assets/explicit.css", &[]).await.cache(),
            "MISS"
        );
        assert_eq!(
            fixture.get("/assets/explicit.css", &[]).await.cache(),
            "HIT"
        );
        // The anonymous object is still not served to the explicitly passed client.
        let logged = fixture
            .get("/assets/explicit.css", &[("cookie", SESSION)])
            .await;
        assert_eq!(logged.cache(), "BYPASS");
        assert_eq!(origin.count("/assets/explicit.css"), 4);
        fixture.stop().await;

        // An explicit pass placed after a terminal Cookie guard still applies.
        let origin = start_origin().await;
        let mut rules = vec![rule(
            serde_json::json!({"id": "any-cookie", "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}], "actions": [{"type": "cookie_pass"}], "stop": true}),
        )];
        rules.push(rule(serde_json::json!({"id": "preview", "conditions": [{"field": "cookie", "name": "preview", "operator": "exists"}], "actions": [{"type": "pass"}]})));
        let fixture = Fixture::new(test_config(origin.addr, rules)).await;
        for _ in 0..2 {
            let preview = fixture
                .get(
                    "/assets/explicit.css",
                    &[("cookie", "preview=1; session=a")],
                )
                .await;
            assert_eq!(preview.cache(), "BYPASS");
        }
        let session = fixture
            .get("/assets/explicit.css", &[("cookie", "session=a")])
            .await;
        assert_eq!(session.cache(), "MISS");
        assert_eq!(origin.count("/assets/explicit.css"), 3);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn get_and_head_share_the_same_static_cookie_decision() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        let mut anonymous = Vec::new();
        let mut logged = Vec::new();
        for method in [Method::HEAD, Method::GET, Method::HEAD] {
            // A HEAD miss is filled from an upstream GET whose body is stored
            // in the background; let both fills settle before the next step.
            tokio::time::sleep(Duration::from_millis(150)).await;
            anonymous.push(
                fixture
                    .request(method.clone(), "/assets/app.css", &[])
                    .await
                    .cache()
                    .to_owned(),
            );
            logged.push(
                fixture
                    .request(method, "/assets/auth.css", &[("cookie", SESSION)])
                    .await
                    .cache()
                    .to_owned(),
            );
        }
        assert_eq!(anonymous, logged);
        assert_eq!(logged, ["MISS", "HIT", "HIT"]);
        // GET-filled object answers a logged HEAD and vice versa.
        let head = fixture
            .request(Method::HEAD, "/assets/app.css", &[("cookie", DRUPAL6)])
            .await;
        assert_eq!(head.cache(), "HIT");
        assert!(head.body.is_empty());
        assert_eq!(
            origin.count("/assets/app.css"),
            origin.count("/assets/auth.css")
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn disabled_static_cookie_options_keep_previous_behaviour() {
        let origin = start_origin().await;
        let mut config = test_config(origin.addr, shipped_rules());
        config.cache.static_ignore_cookies = false;
        config.cache.static_ignore_vary_cookie = false;
        let fixture = Fixture::new(config).await;
        for _ in 0..2 {
            let logged = fixture.get("/assets/app.css", &[("cookie", SESSION)]).await;
            assert_eq!(
                (logged.cache(), logged.reason()),
                ("BYPASS", crate::cache::REASON_VCL_COOKIE_GUARD)
            );
        }
        assert_eq!(origin.count("/assets/app.css"), 2);
        fixture.stop().await;

        // Without rules, the built-in Cookie policy still bypasses.
        let origin = start_origin().await;
        let mut config = test_config(origin.addr, Vec::new());
        config.cache.static_ignore_cookies = false;
        let fixture = Fixture::new(config).await;
        let logged = fixture.get("/assets/app.css", &[("cookie", SESSION)]).await;
        assert_eq!(
            (logged.cache(), logged.reason()),
            ("BYPASS", "request_cookie")
        );
        fixture.stop().await;
    }

    #[tokio::test]
    async fn cache_tuning_saves_keep_objects_but_policy_saves_purge() {
        let origin = start_origin().await;
        let fixture = Fixture::new(test_config(origin.addr, shipped_rules())).await;
        assert_eq!(fixture.get("/assets/app.css", &[]).await.cache(), "MISS");
        assert_eq!(
            fixture
                .get("/assets/auth.css", &[("cookie", SESSION)])
                .await
                .cache(),
            "MISS"
        );
        fixture
            .change(|config| {
                config.cache.max_entries = 2048;
                config.cache.max_bytes *= 2;
                config.cache.collapse_enabled = true;
                config.cache.stale_if_error_statuses = vec![503];
                config.cache.proactive_refresh_enabled = true;
                config.cache.hot_auto_trim_after_seconds = 600;
            })
            .await;
        assert_eq!(fixture.get("/assets/app.css", &[]).await.cache(), "HIT");
        assert_eq!(
            fixture
                .get("/assets/auth.css", &[("cookie", SESSION)])
                .await
                .cache(),
            "HIT"
        );
        // A lowered entry limit evicts instead of purging.
        fixture.change(|config| config.cache.max_entries = 1).await;
        let kept = [
            fixture.get("/assets/app.css", &[]).await.cache().to_owned(),
            fixture
                .get("/assets/auth.css", &[])
                .await
                .cache()
                .to_owned(),
        ];
        assert!(kept.iter().filter(|c| *c == "HIT").count() <= 1, "{kept:?}");
        fixture
            .change(|config| config.cache.max_entries = 4096)
            .await;
        assert_eq!(fixture.get("/fonts/site.woff2", &[]).await.cache(), "MISS");
        assert_eq!(fixture.get("/fonts/site.woff2", &[]).await.cache(), "HIT");
        // Representation/privacy changes still purge.
        fixture
            .change(|config| config.cache.default_ttl_seconds = 30)
            .await;
        assert_eq!(fixture.get("/fonts/site.woff2", &[]).await.cache(), "MISS");
        fixture
            .change(|config| config.cache.static_ignore_vary_cookie = false)
            .await;
        assert_eq!(fixture.get("/fonts/site.woff2", &[]).await.cache(), "MISS");
        fixture.stop().await;
    }
}
