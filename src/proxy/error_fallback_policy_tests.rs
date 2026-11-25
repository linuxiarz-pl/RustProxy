mod error_fallback_policy_tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
    };
    use serde_json::json;
    use std::net::SocketAddr;
    use tempfile::TempDir;
    use tower::ServiceExt;

    struct Fixture {
        app: Arc<App>,
        _directory: TempDir,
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

        async fn get(&self, tenant: &str) -> (StatusCode, HeaderMap, Bytes) {
            let mut request = Request::builder()
                .uri("/recover")
                .header(HOST, "localhost")
                .header(USER_AGENT, "fallback-policy/1.0")
                .header("x-tenant", tenant)
                .body(Body::empty())
                .unwrap();
            request
                .extensions_mut()
                .insert(PeerAddr("192.0.2.60:40000".parse().unwrap()));
            request
                .extensions_mut()
                .insert(LocalAddr("127.0.0.1:8080".parse().unwrap()));
            let response = router(self.app.clone()).oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            (
                parts.status,
                parts.headers,
                body.collect().await.unwrap().to_bytes(),
            )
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
        hits: Arc<AtomicU64>,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Origin {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    async fn origin(failing: bool) -> Origin {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicU64::new(0));
        let counter = hits.clone();
        let app = Router::new().fallback(move |request: Request| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::Relaxed);
                if failing {
                    return (StatusCode::SERVICE_UNAVAILABLE, "primary unavailable")
                        .into_response();
                }
                let tenant = request
                    .headers()
                    .get("x-tenant")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                let mut response = Response::new(Body::from(format!("recovery for {tenant}")));
                response.headers_mut().insert(
                    "cache-control",
                    HeaderValue::from_static("public, max-age=600"),
                );
                response
                    .headers_mut()
                    .insert("content-type", HeaderValue::from_static("text/plain"));
                for name in ["x-policy-request", "x-policy-backend"] {
                    if let Some(value) = request.headers().get(name) {
                        response.headers_mut().insert(name, value.clone());
                    }
                }
                response
            }
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Origin { addr, hits, task }
    }

    fn config(primary: SocketAddr, recovery: SocketAddr) -> Config {
        let mut config = config::demo_config(primary);
        config.cache.expose_status = true;
        config.cache.expose_only_hits = false;
        config.cache.static_ignore_cookies = false;
        config.cache.collapse_enabled = false;
        config.vhosts[0].backends = serde_json::from_value(json!([
            {"id":"primary","url":format!("http://{primary}"),"allow_private":true},
            {"id":"recovery","url":format!("http://{recovery}"),"allow_private":true}
        ]))
        .unwrap();
        config.vhosts[0].routes = serde_json::from_value(json!([
            {"id":"public","path_prefix":"/","backend_id":"primary",
             "error_fallback":{"target":"recovery","statuses":[503]}},
            {"id":"recovery","internal":true,"path_prefix":"/","backend_id":"recovery"}
        ]))
        .unwrap();
        config
    }

    fn late_rules(scope: &str) -> crate::policy::Settings {
        serde_json::from_value(json!({"rules":[
            {"id":"delivery","stage":"deliver","actions":[
                {"type":"append_header","name":"X-Policy-Stages","value":format!("{scope}-deliver")}]},
            {"id":"final","stage":"after_response","actions":[
                {"type":"append_header","name":"X-Policy-Stages","value":format!("{scope}-after")}]}
        ]})).unwrap()
    }

    #[tokio::test]
    async fn internal_fallback_preserves_variables_resets_backend_and_delivers_target_once() {
        let primary = origin(true).await;
        let recovery = origin(false).await;
        let mut config = config(primary.addr, recovery.addr);
        config.policy = late_rules("global");
        config.vhosts[0].policy = late_rules("vhost");
        let mut original = late_rules("original");
        original.rules.insert(
            0,
            serde_json::from_value(json!({
                "id":"classify","stage":"request","actions":[
                    {"type":"set_var","name":"txn.label","value":"original-variable"},
                    {"type":"use_backend","id":"primary"},
                    {"type":"no_store"}]
            }))
            .unwrap(),
        );
        config.vhosts[0].routes[0].policy = original;
        let mut target = late_rules("target");
        for rule in [
            json!({"id":"target-request","stage":"request","actions":[
                {"type":"set_header","name":"X-Policy-Request","value":"%[var(txn.label)]"}]}),
            json!({"id":"target-backend","stage":"backend_request","actions":[
                {"type":"set_header","name":"X-Policy-Backend","value":"%[srv_id]"}]}),
            json!({"id":"target-response","stage":"backend_response","actions":[
                {"type":"set_header","name":"X-Policy-Response","value":"%[location]"}]}),
            json!({"id":"target-context","stage":"after_response","actions":[
                {"type":"set_header","name":"X-Policy-Location","value":"%[location]"}]}),
        ] {
            target.rules.push(serde_json::from_value(rule).unwrap());
        }
        config.vhosts[0].routes[1].policy = target;
        let fixture = Fixture::new(config).await;
        let (status, headers, body) = fixture.get("alice").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_ref(), b"recovery for alice");
        assert_eq!(headers["x-policy-request"], "original-variable");
        assert_eq!(headers["x-policy-backend"], "recovery");
        assert_eq!(headers["x-policy-response"], "recovery");
        assert_eq!(headers["x-policy-location"], "recovery");
        assert_eq!(headers["x-cache-reason"], "http_policy_pass");
        let stages: Vec<_> = headers
            .get_all("x-policy-stages")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(
            stages,
            [
                "global-deliver",
                "vhost-deliver",
                "target-deliver",
                "global-after",
                "vhost-after",
                "target-after"
            ]
        );
        assert_eq!(primary.hits.load(Ordering::Relaxed), 1);
        assert_eq!(recovery.hits.load(Ordering::Relaxed), 1);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn private_original_policy_cannot_enable_shared_cache_on_fallback() {
        let primary = origin(true).await;
        let recovery = origin(false).await;
        let mut config = config(primary.addr, recovery.addr);
        config.vhosts[0].routes[0].policy = serde_json::from_value(json!({"rules":[{
            "id":"private-response","stage":"backend_response","actions":[
                {"type":"set_header","name":"X-Tenant","value":"%[req.fhdr(X-Tenant)]"}]
        }]}))
        .unwrap();
        let fixture = Fixture::new(config).await;
        for tenant in ["alice", "bob"] {
            let (status, headers, body) = fixture.get(tenant).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body.as_ref(), format!("recovery for {tenant}").as_bytes());
            assert_eq!(headers["x-cache"], "BYPASS");
            assert_eq!(headers["x-cache-reason"], "http_policy_no_store");
        }
        assert_eq!(primary.hits.load(Ordering::Relaxed), 2);
        assert_eq!(recovery.hits.load(Ordering::Relaxed), 2);
        fixture.stop().await;
    }
}
