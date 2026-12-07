use super::*;

#[tokio::test]
async fn status_exposes_runtime_memory_accounting_and_cold_limits() {
    let (router, store, _dir, secret, _) = fixture().await;
    let response = router
        .oneshot(
            request("/api/status")
                .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(
        body["transform_resources"]["memory_budget_bytes"],
        128 * 1024 * 1024
    );
    assert_eq!(body["transform_resources"]["max_inflight"], 32);
    assert_eq!(
        body["memory_accounting"]["transform_budget_bytes"],
        128 * 1024 * 1024
    );
    assert_eq!(
        body["memory_accounting"]["cache_hot_limit_bytes"],
        256 * 1024 * 1024
    );
    assert_eq!(
        body["cache"]["cold_limit_bytes"],
        4_u64 * 1024 * 1024 * 1024
    );
    assert_eq!(body["cache"]["cold_limit_entries"], 50_000);
    assert_eq!(
        body["memory_accounting"]["non_cache_rss_includes_transform"],
        true
    );
    store.close().await;
}
#[tokio::test]
async fn dns_acl_status_is_authenticated_and_reports_configured_names() {
    let mut config = Config::default();
    config.global_security.acl = Some(crate::acl::Acl {
        default: crate::acl::Action::Deny,
        rules: vec![crate::acl::Rule {
            network: "Home.Example.DDNS.Net".into(),
            action: crate::acl::Action::Allow,
        }],
    });
    let (router, store, _dir, secret, _) = fixture_with_config(config).await;
    let response = router
        .clone()
        .oneshot(
            request("/api/acl/dns-status")
                .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let status = json_body(response).await;
    assert_eq!(status["refresh_seconds"], 60);
    assert_eq!(status["hostnames"][0]["hostname"], "home.example.ddns.net");
    assert_eq!(status["hostnames"][0]["state"], "pending");
    assert!(status["hostnames"][0]["addresses"]
        .as_array()
        .unwrap()
        .is_empty());
    store.close().await;
}
#[tokio::test]
async fn system_info_and_compact_live_status_reuse_existing_admin_session() {
    let (router, store, _dir, secret, _) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let info = router
        .clone()
        .oneshot(
            request("/api/system-info")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(info.status(), StatusCode::OK);
    let info = json_body(info).await;
    assert!(info.get("system").is_some());
    assert!(info.get("runtime").is_some());
    assert!(info.get("memory_accounting").is_some());
    assert!(info.get("config").is_none());
    let live = router
        .clone()
        .oneshot(
            request("/api/status?view=live")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(live.status(), StatusCode::OK);
    let live = json_body(live).await;
    assert!(live.get("metrics").is_some());
    assert!(live["live_system"].get("sampled_at_ms").is_some());
    assert!(live["live_system"].get("process_cpu_percent").is_some());
    assert!(live["live_system"].get("process_rss_bytes").is_some());
    assert!(live["live_system"].get("network_interfaces").is_some());
    assert!(live["live_system"].get("open_fds").is_some());
    assert!(live["live_system"].get("process_threads").is_some());
    assert!(live.get("backend_pools").is_some());
    assert!(live["listeners"].get("active_endpoints").is_some());
    assert!(live.get("system").is_none());
    assert!(live.get("memory_accounting").is_none());
    assert!(live.get("administration").is_none());
    let complete = router
        .clone()
        .oneshot(
            request("/api/status")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(complete.status(), StatusCode::OK);
    assert!(json_body(complete).await.get("system").is_some());
    let invalid = router
        .clone()
        .oneshot(
            request("/api/status?view=unknown")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let bad_sse = router
        .clone()
        .oneshot(
            request("/api/events?interval=4")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_sse.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bad_sse_logs = router
        .oneshot(
            request("/api/events?logs=maybe")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_sse_logs.status(), StatusCode::BAD_REQUEST);
    store.close().await;
}
#[tokio::test]
async fn polling_views_omit_static_configuration_and_reject_unknown_modes() {
    let (router, store, _dir, secret, _) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);

    for (path, omitted, retained) in [
        (
            "/api/cache?view=live",
            &["settings", "vhosts"][..],
            &[
                "revision",
                "metrics",
                "request_outcomes",
                "dashboard",
                "bans",
            ][..],
        ),
        (
            "/api/transform?view=live",
            &["settings", "vhosts"][..],
            &["revision", "resources", "metrics"][..],
        ),
        (
            "/api/traffic?view=live",
            &["vhosts"][..],
            &["revision", "settings", "geoip", "analytics"][..],
        ),
    ] {
        let response = router
            .clone()
            .oneshot(
                request(path)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "GET {path}");
        let value = json_body(response).await;
        for &field in omitted {
            assert!(
                value.get(field).is_none(),
                "{path} unexpectedly contains {field}"
            );
        }
        for &field in retained {
            assert!(value.get(field).is_some(), "{path} is missing {field}");
        }
    }

    for (path, required) in [
        (
            "/api/cache",
            &["settings", "vhosts", "request_outcomes"][..],
        ),
        ("/api/transform", &["settings", "vhosts"][..]),
        ("/api/traffic", &["vhosts"][..]),
    ] {
        let response = router
            .clone()
            .oneshot(
                request(path)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "GET {path}");
        let value = json_body(response).await;
        assert!(value.get("revision").is_some());
        for &field in required {
            assert!(value.get(field).is_some(), "{path} is missing {field}");
        }
    }

    for path in [
        "/api/cache?view=unknown",
        "/api/transform?view=unknown",
        "/api/traffic?view=unknown",
    ] {
        let response = router
            .clone()
            .oneshot(
                request(path)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "GET {path}");
    }
    store.close().await;
}
#[tokio::test]
async fn json_metrics_api_is_authenticated_and_matches_prometheus_families() {
    let (router, store, _dir, secret, _) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let snapshot = router
        .clone()
        .oneshot(
            request("/api/metrics/json")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snapshot.status(), StatusCode::OK);
    assert!(snapshot.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("application/json"));
    let snapshot = json_body(snapshot).await;
    for field in [
        "summary",
        "vhosts",
        "requests",
        "system",
        "cache",
        "backends",
        "web_server",
        "streams",
        "docker",
        "traffic",
        "transform",
        "logging",
        "capacity",
        "prometheus",
    ] {
        assert!(snapshot.get(field).is_some(), "missing: {field}");
    }
    assert_eq!(snapshot["vhosts"]["total"], 0);
    assert_eq!(snapshot["vhosts"]["enabled"], 0);
    assert_eq!(snapshot["vhosts"]["disabled"], 0);
    assert_eq!(snapshot["summary"]["vhosts"]["enabled"], 0);
    assert_eq!(snapshot["summary"]["backends"]["total"], 0);
    assert!(snapshot["summary"]["traffic"]["bytes_total"].is_number());
    assert!(snapshot["prometheus"]["samples"]["rust_proxy_requests_total"].is_array());
    assert_eq!(
        snapshot["prometheus"]["types"]["rust_proxy_requests_total"],
        "counter"
    );
    assert!(general_api_token_allowed(
        &Method::GET,
        "/api/metrics/json",
        "ro"
    ));
    assert!(general_api_token_allowed(
        &Method::GET,
        "/api/metrics/summary",
        "ro"
    ));
    assert!(!general_api_token_allowed(
        &Method::POST,
        "/api/metrics/json",
        "rw"
    ));
    assert!(!general_api_token_allowed(
        &Method::POST,
        "/api/metrics/summary",
        "rw"
    ));
    let summary = router
        .clone()
        .oneshot(
            request("/api/metrics/summary")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(summary.status(), StatusCode::OK);
    assert_eq!(
        summary.headers()["cache-control"],
        "private, no-store, no-cache, no-transform"
    );
    let summary = json_body(summary).await;
    assert!(summary.get("prometheus").is_none());
    assert_eq!(
        summary["vhosts"]["enabled"],
        snapshot["summary"]["vhosts"]["enabled"]
    );
    assert_eq!(
        summary["backends"]["total"],
        snapshot["summary"]["backends"]["total"]
    );
    store.close().await;
}
#[tokio::test]
async fn json_metrics_accepts_ro_bearer_only_from_allowed_peer() {
    let (router, store, _dir, _, _) = fixture().await;
    let token = "T".repeat(64);
    let cidrs = vec!["127.0.0.1/32".to_string()];
    assert!(store
        .create_api_token(
            "api-monitor",
            &auth::secret_hash(&token),
            "ro",
            "monitor test",
            &cidrs,
            "owner"
        )
        .await
        .unwrap());
    let build = |peer: Option<&str>| {
        let mut request =
            request("/api/metrics/json").header("authorization", format!("Bearer {token}"));
        if let Some(peer) = peer {
            request = request.extension(PeerAddr(peer.parse().unwrap()));
        }
        request.body(Body::empty()).unwrap()
    };
    let response = router.clone().oneshot(build(None)).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .clone()
        .oneshot(build(Some("127.0.0.1:12345")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = json_body(response).await;
    assert!(response["prometheus"]["samples"].is_object());
    assert!(response.get("config").is_none());
    let summarize = |peer: Option<&str>| {
        let mut req =
            request("/api/metrics/summary").header("authorization", format!("Bearer {token}"));
        if let Some(peer) = peer {
            req = req.extension(PeerAddr(peer.parse().unwrap()));
        }
        req.body(Body::empty()).unwrap()
    };
    assert_eq!(
        router
            .clone()
            .oneshot(summarize(None))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let summary = router
        .oneshot(summarize(Some("127.0.0.1:12345")))
        .await
        .unwrap();
    assert_eq!(summary.status(), StatusCode::OK);
    let summary = json_body(summary).await;
    assert!(summary["traffic"]["requests_total"].is_number());
    assert!(summary.get("prometheus").is_none());
    store.close().await;
}
