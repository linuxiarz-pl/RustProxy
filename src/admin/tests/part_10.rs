    #[tokio::test]
    async fn cache_system_events_and_static_private_assets_reject_anonymous_requests() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        for path in [
            "/api/status", "/api/status?view=live", "/api/system-info", "/api/config",
            "/api/preferences", "/api/cache", "/api/cache/bans", "/api/audit",
            "/api/logs", "/api/traffic", "/api/events", "/api/live-logs",
            "/api/file-logs", "/api/certificate-api", "/docs/openapi.json",
            "/assets/app.js", "/assets/cache-panel.js", "/assets/langs.json",
        ] {
            let response = router.clone().oneshot(request(path).body(Body::empty()).unwrap())
                .await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "anonymous GET {path}");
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
            ("POST", "/api/auth/logout-all"),
        ] {
            let no_session = request(path).method(method).body(Body::empty()).unwrap();
            let response = router.clone().oneshot(no_session).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "anonymous {method} {path}");
            let without_csrf = request(path).method(method)
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .body(Body::empty()).unwrap();
            let response = router.clone().oneshot(without_csrf).await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "CSRF {method} {path}");
        }
        // The valid session and CSRF continue to work for a benign mutation,
        // proving the failed requests above did not revoke the cookie.
        let response = router.oneshot(request("/api/auth/logout")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", &csrf)
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        store.close().await;
    }

    #[tokio::test]
    async fn admin_origin_host_and_fetch_metadata_are_checked_even_with_valid_cookie() {
        let (router, store, _dir, secret, _csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let evil_origin = request("/api/status").header("cookie", &cookie)
            .header("origin", "https://another.example")
            .body(Body::empty()).unwrap();
        let response = router.clone().oneshot(evil_origin).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut repeated_host = request("/api/status").header("cookie", &cookie)
            .body(Body::empty()).unwrap();
        repeated_host.headers_mut().append("host", "other.example".parse().unwrap());
        let response = router.clone().oneshot(repeated_host).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let cross_site = request("/api/status").header("cookie", &cookie)
            .header("sec-fetch-site", "cross-site").body(Body::empty()).unwrap();
        let response = router.clone().oneshot(cross_site).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        store.close().await;
    }
