mod tests {
    use super::*;
    #[test]
    fn secure_defaults_and_paths() {
        let mut settings = Settings::default();
        assert!(!settings.enabled);
        assert!(settings.include_traffic);
        settings.validate().unwrap();
        settings.enabled = true;
        settings.listen = "0.0.0.0:9191".parse().unwrap();
        assert!(settings.validate().is_ok());
        settings.bearer_token_env = Some("RUST_PROXY_METRICS_TOKEN".into());
        settings.validate().unwrap();
        settings.bearer_token_env = None;
        settings.allow_trusted_network_without_token = true;
        settings.allowed_cidrs = vec!["10.20.30.0/24".into()];
        settings.validate().unwrap();
        settings.allowed_cidrs = vec!["0.0.0.0/0".into()];
        assert!(settings.validate().is_err());
        settings.allowed_cidrs = vec!["10.20.30.0/24".into()];
        for path in [
            "metrics",
            "/metrics?secret=x",
            "/../metrics",
            "/m\nTYPE fake gauge",
        ] {
            settings.path = path.into();
            assert!(settings.validate().is_err());
        }
    }
    #[test]
    fn traffic_labels_are_bounded() {
        assert!(safe_country("PL"));
        assert!(!safe_country("pl"));
        assert!(!safe_country("POL"));
        assert!(safe_traffic_state(
            "web_server",
            &["web_server", "reverse_proxy"]
        ));
        assert!(!safe_traffic_state(
            "attacker-value",
            &["web_server", "reverse_proxy"]
        ));
    }

    #[test]
    fn escaping_and_grouping() {
        assert_eq!(escaped("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        let mut f = Families::default();
        f.add("x", "gauge", "Test.", "a=\"1\"", 1);
        f.add("x", "gauge", "Test.", "a=\"2\"", 2);
        let mut text = String::new();
        f.finish(&mut text);
        assert_eq!(text.matches("# TYPE x").count(), 1);
        assert!(text.ends_with('\n'));
    }

    #[tokio::test]
    async fn json_exporter_enforces_peer_bearer_and_exact_path() {
        use crate::{
            auth,
            config::{self, Config, ValidationPolicy},
            db::Store,
        };
        use axum::body::Body;
        use http::Request;
        use std::{sync::Arc, time::Duration};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.prometheus.enabled = true;
        let policy = ValidationPolicy {
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        };
        let store = Store::open(&dir.path().join("db"), &config).await.unwrap();
        store
            .initialize_admin("owner", "unused-test-hash", "test")
            .await
            .unwrap();
        let auth = auth::Auth::new(store.clone(), dir.path().to_path_buf())
            .await
            .unwrap();
        let snapshot = config::compile(config, 0, &policy).unwrap();
        let state = App::new(
            store.clone(),
            snapshot,
            policy,
            auth,
            10,
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(300),
        );
        let token = "test-secret-1234567890-abcdefghijklmnopqrstuvwxyz";
        state
            .prometheus_token_hash
            .store(Some(Arc::new(auth::secret_hash(token))));
        let router = router(state, None);
        let make = |path: &str, peer: Option<&str>, bearer: Option<&str>| {
            let mut builder = Request::builder().uri(path);
            if let Some(peer) = peer {
                builder = builder.extension(PeerAddr(peer.parse().unwrap()));
            }
            if let Some(bearer) = bearer {
                builder = builder.header("authorization", format!("Bearer {bearer}"));
            }
            builder.body(Body::empty()).unwrap()
        };
        for (path, peer, bearer, expected) in [
            ("/metrics.json", None, Some(token), StatusCode::FORBIDDEN),
            (
                "/metrics.json",
                Some("203.0.113.1:5555"),
                Some(token),
                StatusCode::FORBIDDEN,
            ),
            (
                "/metrics.json",
                Some("127.0.0.1:5555"),
                None,
                StatusCode::UNAUTHORIZED,
            ),
            (
                "/metrics.json",
                Some("127.0.0.1:5555"),
                Some("invalid"),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "/metrics.json?no=1",
                Some("127.0.0.1:5555"),
                Some(token),
                StatusCode::NOT_FOUND,
            ),
            (
                "/metrics.json/",
                Some("127.0.0.1:5555"),
                Some(token),
                StatusCode::NOT_FOUND,
            ),
            (
                "/metrics.summary.json",
                None,
                Some(token),
                StatusCode::FORBIDDEN,
            ),
            (
                "/metrics.summary.json",
                Some("127.0.0.1:5555"),
                None,
                StatusCode::UNAUTHORIZED,
            ),
            (
                "/metrics.summary.json?any=1",
                Some("127.0.0.1:5555"),
                Some(token),
                StatusCode::NOT_FOUND,
            ),
            (
                "/metrics.summary.json/",
                Some("127.0.0.1:5555"),
                Some(token),
                StatusCode::NOT_FOUND,
            ),
        ] {
            let response = router
                .clone()
                .oneshot(make(path, peer, bearer))
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{path} {peer:?}");
        }
        let response = router
            .clone()
            .oneshot(make("/metrics.json", Some("127.0.0.1:5555"), Some(token)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json"));
        let bytes = axum::body::to_bytes(response.into_body(), 8_000_000)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["vhosts"]["total"], 0);
        assert!(body["requests"]["total"].is_number());
        assert!(body["prometheus"]["samples"]["rust_proxy_requests_total"].is_array());
        let response = router
            .clone()
            .oneshot(make(
                "/metrics.summary.json",
                Some("127.0.0.1:5555"),
                Some(token),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 1_000_000)
            .await
            .unwrap();
        let summary: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(summary["vhosts"]["total"], 0);
        assert!(summary["traffic"]["bytes_total"].is_number());
        assert!(summary.get("prometheus").is_none());
        let response = router
            .oneshot(make("/metrics", Some("127.0.0.1:5555"), Some(token)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        store.close().await;
    }

    #[test]
    fn certificate_expiry_is_read_from_installed_certificate_files() {
        let dir = tempfile::tempdir().unwrap();
        let generated = rcgen::generate_simple_self_signed(vec!["expiry.localhost".into()]).unwrap();
        std::fs::write(dir.path().join("site.pem"), generated.cert.pem()).unwrap();
        let values = read_certificate_expiry(
            Some(dir.path()),
            &[("site".into(), "site.pem".into()), ("missing".into(), "missing.pem".into())],
        );
        assert!(values.get("site").is_some_and(|not_after| *not_after > 0));
        assert!(!values.contains_key("missing"));
        assert!(read_certificate_expiry(None, &[("site".into(), "site.pem".into())]).is_empty());
    }
}
