use super::*;

#[tokio::test]
async fn local_metrics_history_is_session_only_and_opt_in() {
    let (router, store, _dir, secret, _) = fixture().await;
    let anon = router
        .clone()
        .oneshot(
            request("/api/metrics/local/history?seconds=60")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let config_response = router
        .clone()
        .oneshot(
            request("/api/config/local-metrics")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(config_response.status(), StatusCode::OK);
    let config = json_body(config_response).await;
    assert_eq!(config["section"], "local-metrics");
    assert_eq!(config["value"]["enabled"], false);
    assert_eq!(config["value"]["retention_hours"], 24);
    assert_eq!(config["value"]["sampling_interval_seconds"], 5);
    assert_eq!(config["value"]["downsampling"], "auto");
    let response = router
        .oneshot(
            request("/api/metrics/local/history?seconds=60")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    store.close().await;
}
#[tokio::test]
async fn local_metrics_history_validates_cursor_and_projection() {
    let mut config = Config::default();
    config.local_metrics.enabled = true;
    let (router, store, _dir, secret, _) = fixture_with_metrics_dir(config, true).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for path in [
        "/api/metrics/local/history?seconds=60&after=-1",
        "/api/metrics/local/history?seconds=60&view=unknown",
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
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    for path in [
        "/api/metrics/local/entities?kind=stream",
        "/api/metrics/local/entities?kind=vhost&id=",
        "/api/metrics/local/entities?kind=vhost&seconds=10",
        "/api/metrics/local/entities/summary?kind=stream",
        "/api/metrics/local/entities/summary?kind=vhost&seconds=10",
        "/api/metrics/local/entities?kind=vhost&id=a&until=0",
        "/api/metrics/local/history?seconds=3600&until=-5",
        "/api/metrics/local/series?paths=%5B%5D",
        "/api/metrics/local/series?paths=metrics",
        "/api/metrics/local/series?paths=%5B%22metrics%22%5D",
        "/api/metrics/local/series?paths=%5B%22%2Fmetrics%2F%2Fx%22%5D",
        "/api/metrics/local/catalog?seconds=10",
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
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    for (path, key) in [
        ("/api/metrics/local/entities?kind=vhost", "ids"),
        ("/api/metrics/local/entities?kind=docker&id=d1&complete=true", "rows"),
        ("/api/metrics/local/entities/summary?kind=web&seconds=3600", "items"),
        ("/api/metrics/local/entities?kind=vhost&id=a&until=1700000000", "rows"),
        ("/api/metrics/local/history?seconds=3600&view=proxy&until=1700000000", "samples"),
        ("/api/metrics/local/catalog?seconds=3600", "paths"),
        ("/api/metrics/local/series?paths=%5B%22%2Fmetrics%2Frequests%22%2C%22%2Fbackend_pools%2F%40a%2Fmembers%2F%230%2Factive%22%5D&until=1700000000", "rows"),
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
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let body = json_body(response).await;
        assert_eq!(body[key], json!([]), "{path}");
        if key == "ids" {
            assert!(body["catalog"].is_array(), "{path}");
        }
    }
    for view in ["full", "overview", "cache", "transform", "system"] {
        let response = router
            .clone()
            .oneshot(
                request(&format!(
                    "/api/metrics/local/history?seconds=60&after=1&view={view}"
                ))
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{view}");
        assert_eq!(json_body(response).await["samples"], json!([]));
    }
    store.close().await;
}
#[tokio::test]
async fn local_metrics_storage_is_session_only_and_available_when_disabled() {
    let (router, store, dir, secret, _) = fixture_with_metrics_dir(Config::default(), true).await;
    let anon = router
        .clone()
        .oneshot(
            request("/api/metrics/local/storage")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let response = router
        .oneshot(
            request("/api/metrics/local/storage")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let storage = json_body(response).await;
    assert_eq!(storage["total_bytes"], 0);
    let expected = std::path::absolute(crate::local_metrics::path(dir.path())).unwrap();
    assert_eq!(
        storage["database_path"],
        expected.to_string_lossy().as_ref()
    );
    assert_eq!(storage["sample_interval_seconds"], 300);
    assert_eq!(storage["samples"], json!([]));
    assert_eq!(storage["oldest_sample_at"], Value::Null);
    store.close().await;
}
#[tokio::test]
async fn enabled_local_metrics_history_reports_missing_data_directory() {
    let mut config = Config::default();
    config.local_metrics.enabled = true;
    let (router, store, _dir, secret, _) = fixture_with_config(config).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let invalid = router
        .clone()
        .oneshot(
            request("/api/metrics/local/history?seconds=99999999")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let unconfigured = router
        .oneshot(
            request("/api/metrics/local/history?seconds=300")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unconfigured.status(), StatusCode::SERVICE_UNAVAILABLE);
    store.close().await;
}
#[tokio::test]
async fn metric_views_can_be_created_edited_and_deleted() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let call = |method: &str, path: &str, body: Option<Value>, token: bool| {
        let mut builder = request(path)
            .method(method)
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("content-type", "application/json");
        if token {
            builder = builder.header("x-csrf-token", &csrf);
        }
        let router = router.clone();
        let request = builder
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        async move { router.oneshot(request).await.unwrap() }
    };
    let view = json!({"name": "Ruch", "metrics": [{"path": "/metrics/requests", "rate": true, "chart": 1}], "range": 86400});
    let anonymous = router
        .clone()
        .oneshot(request("/api/metric-views").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        call("POST", "/api/metric-views", Some(view.clone()), false)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let created = call("POST", "/api/metric-views", Some(view.clone()), true).await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let id = json_body(created).await["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 8);
    assert_eq!(
        call("POST", "/api/metric-views", Some(view.clone()), true)
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let invalid = json!({"name": "Bad", "metrics": [{"path": "metrics"}]});
    assert_eq!(
        call("POST", "/api/metric-views", Some(invalid), true)
            .await
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let second = call(
        "POST",
        "/api/metric-views",
        Some(json!({"name": "CPU", "metrics": [{"path": "/live_system/cpu_percent", "chart": 1}]})),
        true,
    )
    .await;
    assert_eq!(second.status(), StatusCode::CREATED);
    let edited = json!({"name": "Ruch i błędy",
        "metrics": [{"path": "/metrics/requests", "rate": true, "chart": 1}, {"path": "/metrics/errors", "rate": true, "chart": 1}]});
    assert_eq!(
        call(
            "PUT",
            &format!("/api/metric-views/{id}"),
            Some(edited),
            true
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(
            "PUT",
            &format!("/api/metric-views/{id}"),
            Some(json!({"name": "CPU", "metrics": [{"path": "/metrics/requests", "chart": 1}]})),
            true
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    let listing = json_body(call("GET", "/api/metric-views", None, false).await).await;
    assert_eq!(listing.as_array().unwrap().len(), 2);
    let first = listing
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id.as_str())
        .unwrap();
    assert_eq!(first["name"], "Ruch i błędy");
    assert_eq!(first["metrics"][1]["chart"], 1);
    assert_eq!(first["metrics"][1]["path"], "/metrics/errors");
    assert_eq!(first["range"], Value::Null);

    let sixty_four: Vec<_> = (0..64)
        .map(|index| json!({"path": format!("/metrics/metric_{index}"), "rate": false, "chart": index + 1}))
        .collect();
    let full_view = json!({"name": "64 metryki", "metrics": sixty_four});
    assert_eq!(
        call(
            "PUT",
            &format!("/api/metric-views/{id}"),
            Some(full_view.clone()),
            true
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    let saved = json_body(call("GET", "/api/metric-views", None, false).await).await;
    let full = saved
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id.as_str())
        .unwrap();
    assert_eq!(full["metrics"].as_array().unwrap().len(), 64);
    assert_eq!(full["metrics"][63]["chart"], 64);
    let mut sixty_five = full_view;
    sixty_five["metrics"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path": "/metrics/metric_64", "chart": 64}));
    assert_eq!(
        call(
            "PUT",
            &format!("/api/metric-views/{id}"),
            Some(sixty_five),
            true
        )
        .await
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        call("DELETE", &format!("/api/metric-views/{id}"), None, true)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call("DELETE", &format!("/api/metric-views/{id}"), None, true)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call("PUT", "/api/metric-views/../x", Some(view), true)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(store.list_metric_views("owner").await.unwrap().len(), 1);
    store.close().await;
}
