use super::*;

#[tokio::test]
async fn hardening_blocks_common_probe_paths_and_trace() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.html"), b"ok").unwrap();
    std::fs::write(tmp.path().join(".env"), b"secret").unwrap();
    std::fs::write(tmp.path().join("backup.sql"), b"secret").unwrap();
    std::fs::write(tmp.path().join("public.txt"), b"public").unwrap();
    let mut configured = Service {
        id: "hardened".into(),
        name: "hardened".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec![],
        directory_listing: true,
        hardening: Hardening {
            block_common_attacks: true,
            strip_unnecessary_headers: false,
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    for path in [
        "/.env",
        "/wp-config.php",
        "/vendor/phpunit/phpunit/src/Util/PHP/eval-stdin.php",
        "/backup.sql",
    ] {
        let response = serve_request(&service, &request(Method::GET, path), path).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
    }
    let trace = serve_request(&service, &request(Method::TRACE, "/"), "/").await;
    assert_eq!(trace.status(), StatusCode::FORBIDDEN);
    let listing = serve_request(&service, &request(Method::GET, "/"), "/").await;
    let listing = String::from_utf8_lossy(&listing.into_body().collect().await.unwrap().to_bytes())
        .to_string();
    assert!(listing.contains("public.txt"));
    assert!(!listing.contains(".env"));
    assert!(!listing.contains("backup.sql"));
    let well_known = serve_request(
        &service,
        &request(Method::GET, "/.well-known/missing"),
        "/.well-known/missing",
    )
    .await;
    assert_eq!(well_known.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn hardening_strips_fingerprint_headers_after_source_rules() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.html"), b"ok").unwrap();
    let mut configured = Service {
        id: "headers".into(),
        name: "headers".into(),
        document_root: tmp.path().to_path_buf(),
        response_headers: BTreeMap::from([
            ("server".into(), "Example/1.0".into()),
            ("x-powered-by".into(), "PHP/8.4".into()),
            ("x-custom".into(), "kept".into()),
        ]),
        hardening: Hardening {
            block_common_attacks: false,
            strip_unnecessary_headers: true,
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(
        &service,
        &request(Method::GET, "/index.html"),
        "/index.html",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("server"));
    assert!(!response.headers().contains_key("x-powered-by"));
    assert_eq!(response.headers()["x-custom"], "kept");
}

#[tokio::test]
async fn web_metrics_count_handler_status_method_and_consumed_body_bytes() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("asset.txt"), b"12345").unwrap();
    let service = service(tmp.path(), false);
    let get = serve_request(&service, &request(Method::GET, "/asset.txt"), "/asset.txt").await;
    assert_eq!(get.status(), StatusCode::OK);
    assert_eq!(service.web_metrics.view()["response_bytes"], 0);
    assert_eq!(get.into_body().collect().await.unwrap().to_bytes(), "12345");
    let head = serve_request(&service, &request(Method::HEAD, "/asset.txt"), "/asset.txt").await;
    assert_eq!(head.status(), StatusCode::OK);
    assert!(head
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
    let missing = serve_request(&service, &request(Method::GET, "/missing"), "/missing").await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let missing_bytes = missing
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .len();
    let view = service.web_metrics.view();
    assert_eq!(view["requests"], 3);
    assert_eq!(view["status_2xx"], 2);
    assert_eq!(view["status_4xx"], 1);
    assert_eq!(view["static_requests"], 2);
    assert_eq!(view["other_requests"], 1);
    assert_eq!(view["methods"][0], 2);
    assert_eq!(view["methods"][4], 1);
    assert_eq!(view["selected_status"][0], 2);
    assert_eq!(view["selected_status"][4], 1);
    assert_eq!(view["response_bytes"], 5 + missing_bytes as u64);
    assert_eq!(view["active_headers"], 0);
}

#[test]
fn web_header_gauge_is_released_when_request_scope_exits() {
    let counter = std::sync::atomic::AtomicU64::new(0);
    {
        let _first = crate::web_server::metrics::HeadersInFlight::new(&counter);
        let _second = crate::web_server::metrics::HeadersInFlight::new(&counter);
        assert_eq!(counter.load(std::sync::atomic::Ordering::Relaxed), 2);
    }
    assert_eq!(counter.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn php_metrics_are_separate_from_static_and_record_capacity() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'ok';").unwrap();
    let (address, received) = fastcgi_fixture_record_params().await;
    let service = Service {
        id: "telemetry".into(),
        name: "Telemetry".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{address}"),
            max_concurrent_requests: 2,
            ..Default::default()
        },
        ..Default::default()
    }
    .compile()
    .unwrap();
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "PHP-STATIC-OK"
    );
    received.await.unwrap();
    let web = service.web_metrics.view();
    let php = service.php.as_ref().unwrap();
    assert_eq!(web["requests"], 1);
    assert_eq!(web["php_requests"], 1);
    assert_eq!(web["fastcgi_requests"], 0);
    assert_eq!(web["static_requests"], 0);
    assert_eq!(web["response_bytes"], 13);
    assert_eq!(php.metrics.view()["requests"], 1);
    assert_eq!(php.metrics.view()["response_bytes"], 13);
    assert_eq!(php.max_concurrent, 2);
    assert_eq!(php.permits.available_permits(), 2);
}
