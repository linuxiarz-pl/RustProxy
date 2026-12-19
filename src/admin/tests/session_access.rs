use super::*;

#[tokio::test]
async fn rejects_legacy_token_rebinding_and_cross_origin() {
    let (router, store, _dir, secret, _) = fixture().await;
    let old = request("/api/status")
        .header("authorization", format!("Bearer {}", "a".repeat(64)))
        .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(old).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let evil = Request::builder()
        .uri("/healthz")
        .header("host", "evil.test:9090")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(evil).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let req = request("/api/status")
        .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
        .header("origin", "http://evil.test")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let req = request("/api/status")
        .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.oneshot(req).await.unwrap().status(), StatusCode::OK);
    store.close().await;
}
#[tokio::test]
async fn csrf_required_and_logout_revokes_cookie() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let req = request("/api/auth/logout")
        .method("POST")
        .header("cookie", &cookie)
        .header("origin", "http://127.0.0.1:9090")
        .header("x-rustproxy-request", "1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let req = request("/api/auth/logout")
        .method("POST")
        .header("cookie", &cookie)
        .header("origin", "http://127.0.0.1:9090")
        .header("x-rustproxy-request", "1")
        .header("x-csrf-token", csrf)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(req).await.unwrap().status(),
        StatusCode::OK
    );
    let req = request("/api/status")
        .header("cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    store.close().await;
}
#[tokio::test]
async fn upload_and_scoped_queries_keep_control_plane_guards() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for (path, body) in [
        (
            "/api/certificates/upload",
            r#"{"cert_pem":"test","key_pem":"test","hosts":["app.localhost"]}"#,
        ),
        (
            "/api/certificates/inspect",
            r#"{"cert_file":"example.pem"}"#,
        ),
        (
            "/api/certificates/deploy",
            r#"{"certificate_id":"shared","cert_pem":"test","key_pem":"test"}"#,
        ),
    ] {
        for (authenticated, valid_csrf, expected) in
            [(false, false, 401), (true, false, 403), (true, true, 409)]
        {
            let mut req = request(path)
                .method("POST")
                .header("content-type", "application/json")
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1");
            if authenticated {
                req = req.header("cookie", &cookie);
            }
            if valid_csrf {
                req = req.header("x-csrf-token", &csrf);
            }
            assert_eq!(
                router
                    .clone()
                    .oneshot(req.body(Body::from(body)).unwrap())
                    .await
                    .unwrap()
                    .status()
                    .as_u16(),
                expected
            );
        }
    }
    for (path, expected) in [
        ("/api/logs?vhost=demo&limit=8", 200),
        ("/api/logs?cache=BAD", 400),
        ("/api/file-logs", 200),
        ("/api/file-logs/query?source=all&limit=8", 200),
        ("/api/file-logs/query?limit=0", 400),
        ("/api/traffic", 200),
        ("/api/cache", 200),
        ("/api/transform", 200),
    ] {
        let req = request(path)
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status().as_u16(),
            expected
        );
    }
    let req = request("/api/cache/purge?vhost=missing")
        .method("POST")
        .header("cookie", &cookie)
        .header("origin", "http://127.0.0.1:9090")
        .header("x-rustproxy-request", "1")
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(req).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    store.close().await;
}
#[tokio::test]
async fn acme_and_cache_inspection_require_existing_admin_guards() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for path in ["/api/acme", "/api/cache?offset=0&limit=2"] {
        let req = request(path).body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let req = request(path)
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
    }
    for (authenticated, valid_csrf, expected) in
        [(false, false, 401), (true, false, 403), (true, true, 409)]
    {
        let mut req = request("/api/acme/issue")
            .method("POST")
            .header("content-type", "application/json")
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1");
        if authenticated {
            req = req.header("cookie", &cookie);
        }
        if valid_csrf {
            req = req.header("x-csrf-token", &csrf);
        }
        let response = router
            .clone()
            .oneshot(req.body(Body::from("{}")).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected);
    }
    let req = request("/api/cache?vhost=missing")
        .header("cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(req).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    store.close().await;
}
#[tokio::test]
async fn anonymous_operational_paths_fail_closed_before_extractors() {
    let (router, store, _dir, _, _) = fixture().await;
    for path in [
        "/api/status",
        "/api/acl/dns-status",
        "/api/system-info",
        "/api/config",
        "/api/config/history",
        "/api/backends",
        "/api/docker",
        "/api/traffic",
        "/api/cache?limit=invalid",
        "/api/logs?limit=invalid",
        "/api/live-logs",
        "/api/file-logs",
        "/api/file-logs/query?limit=invalid",
        "/api/certificate-api",
        "/api/preferences",
        "/api/audit",
        "/api/events",
        "/api/certificates",
        "/api/acme",
        "/api/auth/session",
        "/api/metrics",
        "/api/metrics/json",
        "/api/metrics/local/history",
        "/api/metrics/local/entities",
        "/api/metrics/local/entities/summary",
        "/api/metrics/local/catalog",
        "/api/metrics/local/series",
        "/api/metric-views",
        "/metrics",
        "/docs/openapi.json",
        "/docs/content.json",
        "/docs/init.js",
        "/docs/style.css",
        "/docs/swagger-ui-bundle.js",
        "/docs/swagger-ui.css",
        "/docs/licenses.txt",
        "/assets/langs.json",
        "/assets/app.js",
        "/assets/management.js",
        "/assets/drafts.js",
        "/assets/integrations.js",
        "/assets/traffic-panel.js",
        "/assets/cache-panel.js",
        "/assets/transform-panel.js",
        "/assets/vhosts.js",
        "/assets/docker.js",
        "/assets/streams.js",
        "/assets/redirects.js",
        "/assets/host404.js",
        "/assets/settings.js",
        "/assets/file-logs.js",
        "/assets/acme.js",
        "/api/not-a-route",
        "/not-a-route",
    ] {
        let response = router
            .clone()
            .oneshot(request(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            response.headers()["cache-control"],
            "private, no-store, no-cache, no-transform"
        );
        assert!(!response
            .headers()
            .contains_key("access-control-allow-origin"));
        assert!(!response.headers().contains_key("server"));
        assert!(!response.headers().contains_key("x-rustproxy-version"));
        assert_eq!(
            json_body(response).await,
            json!({"error":"auth.required"}),
            "{path}"
        );
    }
    for (path, method) in [
        ("/api/config", "PUT"),
        ("/api/config/cache", "PUT"),
        ("/api/config/history/restore", "POST"),
        ("/api/acme/issue", "POST"),
        ("/api/acme/renew", "POST"),
        ("/api/docker/refresh", "POST"),
        ("/api/config/geoip/update", "POST"),
        ("/api/cache/purge", "POST"),
        ("/api/cache/invalidate", "POST"),
        ("/api/cache/bans", "GET"),
        ("/api/cache/bans/1", "DELETE"),
        ("/api/tunnels", "GET"),
        ("/api/tunnels/1/kill", "POST"),
        ("/api/cache/cold/cleanup", "POST"),
        ("/api/cache/cold/cleanup/1", "GET"),
        ("/api/certificates/upload", "POST"),
        ("/api/certificates/inspect", "POST"),
        ("/api/certificates/deploy", "POST"),
        ("/api/certificates/reload", "POST"),
        ("/api/certificates/manual-file/reload", "POST"),
        ("/api/certificate-api", "PUT"),
        ("/api/certificate-api/certbot-main", "DELETE"),
        ("/api/certificate-api", "DELETE"),
        ("/api/basic-auth/hash", "POST"),
        ("/api/auth/password", "POST"),
        ("/api/auth/logout", "POST"),
        ("/api/auth/logout-all", "POST"),
        ("/api/config", "OPTIONS"),
        ("/api/config", "DELETE"),
        ("/api/auth/login", "GET"),
        ("/api/auth/setup", "GET"),
        ("/healthz", "POST"),
        ("/docs/openapi.json", "HEAD"),
        ("/docs/content.json", "HEAD"),
    ] {
        let response = router
            .clone()
            .oneshot(
                request(path)
                    .method(method)
                    .header("content-type", "application/json")
                    .body(Body::from("malformed secret payload"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        if method != "HEAD" {
            assert_eq!(json_body(response).await, json!({"error":"auth.required"}));
        }
    }
    store.close().await;
}
#[tokio::test]
async fn docs_require_the_same_session_and_do_not_redirect_schema_fetches() {
    let (router, store, _dir, secret, _) = fixture().await;
    for path in ["/docs", "/docs/"] {
        let response = router
            .clone()
            .oneshot(request(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()["location"], "/?next=docs");
    }
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for path in [
        "/",
        "/docs",
        "/docs/",
        "/docs/licenses.txt",
        "/docs/content.json",
        &format!("/assets/app_{}.js", super::asset_build_id()),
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
        assert_eq!(response.headers()["x-frame-options"], "DENY");
        assert_eq!(
            response.headers()["x-rustproxy-version"],
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(
            response.headers()["cache-control"],
            "private, no-store, no-cache, no-transform"
        );
    }
    let response = router
        .clone()
        .oneshot(
            request("/docs/openapi.json")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let spec = json_body(response).await;
    assert_eq!(spec["openapi"], "3.0.3");
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        spec["components"]["securitySchemes"]["AdminSession"]["in"],
        "cookie"
    );
    assert!(spec["paths"].get("/api/config").is_some());
    assert!(spec["paths"].get("/api/config/storage").is_none());
    assert_eq!(
        spec["paths"]["/api/config"]["get"]["responses"]["200"]["content"]["application/json"]
            ["schema"]["$ref"],
        "#/components/schemas/ConfigurationRead"
    );
    assert!(spec["paths"].get("/api/config/history/restore").is_some());
    let response = router
        .clone()
        .oneshot(
            request("/docs/content.json")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let docs = json_body(response).await;
    let documents = docs["documents"].as_array().expect("documentation bundle");
    assert!(documents
        .iter()
        .any(|document| document["path"] == "docs/README.md"));
    assert!(documents
        .iter()
        .any(|document| document["path"] == "docs/WEB_SERVER.md"));
    assert!(documents
        .iter()
        .any(|document| document["path"] == "docs/PHP_FPM.md"));
    assert!(documents
        .iter()
        .any(|document| document["path"] == "docs/SECURITY.md"));
    assert!(documents
        .iter()
        .any(|document| document["path"] == "docs/TROUBLESHOOTING.md"));
    store.close().await;
}
#[tokio::test]
async fn credentials_in_query_or_duplicate_cookies_cannot_authorize() {
    let (router, store, _dir, secret, _) = fixture().await;
    for cookie in [
        String::new(),
        format!("{}=invalid", auth::COOKIE_NAME),
        format!(
            "{}={secret}; {}={secret}",
            auth::COOKIE_NAME,
            auth::COOKIE_NAME
        ),
    ] {
        let path = format!("/api/config?token={secret}&session={secret}");
        let response = router
            .clone()
            .oneshot(
                request(&path)
                    .header("cookie", cookie)
                    .header("authorization", format!("Bearer {secret}"))
                    .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    store.close().await;
}
#[tokio::test]
async fn duplicate_csrf_or_marker_is_rejected_and_session_survives() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for duplicate in ["x-csrf-token", "x-rustproxy-request"] {
        let response = router
            .clone()
            .oneshot(
                request("/api/auth/logout")
                    .method("POST")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header(
                        duplicate,
                        if duplicate == "x-csrf-token" {
                            csrf.as_str()
                        } else {
                            "1"
                        },
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let response = router
        .oneshot(
            request("/api/auth/session")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    store.close().await;
}
#[tokio::test]
async fn malformed_anonymous_json_never_reflects_submitted_values() {
    let (router, store, _dir, _, _) = fixture().await;
    for path in ["/api/auth/login", "/api/auth/setup"] {
        let response = router
            .clone()
            .oneshot(
                request(path)
                    .method("POST")
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"username":{"untrusted":"DO_NOT_REFLECT_ME"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(response).await,
            json!({"error":"auth.invalid_request"})
        );
    }
    store.close().await;
}
#[tokio::test]
async fn cache_system_events_and_static_private_assets_reject_anonymous_requests() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    for path in [
        "/api/status",
        "/api/status?view=live",
        "/api/system-info",
        "/api/config",
        "/api/preferences",
        "/api/dashboard-presets",
        "/api/cache",
        "/api/cache/bans",
        "/api/audit",
        "/api/logs",
        "/api/traffic",
        "/api/events",
        "/api/live-logs",
        "/api/file-logs",
        "/api/certificate-api",
        "/docs/openapi.json",
        "/assets/app.js",
        "/assets/cache-panel.js",
        "/assets/langs.json",
    ] {
        let response = router
            .clone()
            .oneshot(request(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "anonymous GET {path}"
        );
        assert_eq!(response.headers().get("x-frame-options").unwrap(), "DENY");
        assert!(response.headers().get("content-security-policy").is_some());
    }
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for (method, path) in [
        ("POST", "/api/cache/purge"),
        ("POST", "/api/cache/invalidate"),
        ("DELETE", "/api/cache/bans/1"),
        ("PUT", "/api/config/cache"),
        ("PUT", "/api/preferences"),
        ("PUT", "/api/dashboard-presets/example"),
        ("DELETE", "/api/dashboard-presets/example"),
        ("PATCH", "/api/dashboard-presets/example"),
        ("POST", "/api/auth/logout-all"),
    ] {
        let no_session = request(path).method(method).body(Body::empty()).unwrap();
        let response = router.clone().oneshot(no_session).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "anonymous {method} {path}"
        );
        let without_csrf = request(path)
            .method(method)
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(without_csrf).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "CSRF {method} {path}"
        );
    }
    let response = router
        .oneshot(
            request("/api/auth/logout")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    store.close().await;
}

#[tokio::test]
async fn public_document_and_discovery_contain_only_login_information() {
    let (router, store, _dir, _, _) = fixture().await;
    for (path, expected) in [
        ("/healthz", json!({"status":"ok"})),
        ("/api/auth/status", json!({"setup_required":false})),
    ] {
        let response = router
            .clone()
            .oneshot(request(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await, expected);
    }
    let response = router
        .clone()
        .oneshot(request("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 100_000)
        .await
        .unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.contains(&format!("/assets/login_{}.js", super::asset_build_id())));
    for absent in [
        "/assets/app.js",
        "id=\"workspace\"",
        "loginLead",
        "config-editor",
        "version",
    ] {
        assert!(!text.contains(absent), "unexpected public content {absent}");
    }
    let response = router
        .clone()
        .oneshot(
            request("/assets/login-langs.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bundle = json_body(response).await;
    let keys: Vec<String> = serde_json::from_str(include_str!("../web/login-keys.json")).unwrap();
    for language in bundle["languages"].as_array().unwrap() {
        assert!(language["translations"]
            .as_object()
            .unwrap()
            .keys()
            .all(|key| keys.contains(key)));
        assert!(language["translations"].get("cacheTitle").is_none());
    }
    store.close().await;
}
