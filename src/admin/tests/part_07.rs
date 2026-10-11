    #[tokio::test]
    async fn only_current_build_fingerprinted_javascript_and_css_are_served() {
        let (router, store, _dir, secret, _) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let id = super::asset_build_id();
        for (name, suffix) in [
            ("/assets/app", "js"),
            ("/assets/host404", "js"),
            ("/assets/style", "css"),
            ("/assets/login", "js"),
            ("/docs/init", "js"),
            ("/docs/style", "css"),
            ("/docs/swagger-ui-bundle", "js"),
            ("/docs/swagger-ui", "css"),
        ] {
            let legacy = format!("{name}.{suffix}");
            let wrong = format!("{name}_0000000000000000.{suffix}");
            let current = format!("{name}_{id}.{suffix}");
            for path in [legacy, wrong] {
                let response = router.clone().oneshot(request(&path)
                    .header("cookie", &cookie).body(Body::empty()).unwrap())
                    .await.unwrap();
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            }
            let response = router.clone().oneshot(request(&current)
                .header("cookie", &cookie).body(Body::empty()).unwrap())
                .await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{current}");
        }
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
