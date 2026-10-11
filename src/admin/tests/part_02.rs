    #[tokio::test]
    async fn login_bundle_is_public_but_cache_mutations_require_session_and_csrf() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let public = request("/assets/login-langs.json")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(public).await.unwrap().status(),
            StatusCode::OK
        );
        let anonymous = request("/api/cache").body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let anonymous = request("/api/traffic").body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let anonymous = request("/api/transform").body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for valid in [false, true] {
            let req = request("/api/cache/purge")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header(
                    "x-csrf-token",
                    if valid { csrf.as_str() } else { "invalid" },
                )
                .body(Body::empty())
                .unwrap();
            let expected = if valid {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            };
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                expected
            );
        }
        let cleanup = request("/api/cache/cold/cleanup")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", "invalid")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"oldest":1,"hits_zero":false}"#))
            .unwrap();
        assert_eq!(
            router.clone().oneshot(cleanup).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let cleanup_status = request("/api/cache/cold/cleanup/1")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(cleanup_status).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        store.close().await;
    }
    #[tokio::test]
    async fn selective_cache_invalidation_api_manages_bans_and_rejects_wide_rules_without_confirmation() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let mutate = |path: &str, method: &str, body: Body| {
            request(path)
                .method(method)
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(body)
                .unwrap()
        };

        let create = router
            .clone()
            .oneshot(mutate(
                "/api/cache/invalidate",
                "POST",
                Body::from(
                    r#"{"operation":"ban","selector":"exact","value":"/asset.js?v=1","host":"example.test","ttl_seconds":60}"#,
                ),
            ))
            .await
            .unwrap();
        assert_eq!(create.status(), StatusCode::OK);
        let created = json_body(create).await;
        let ban_id = created["result"]["ban_id"].as_u64().expect("ban id");
        assert_eq!(created["result"]["status"], "active");
        assert_eq!(created["bans"].as_array().unwrap().len(), 1);

        let list = router
            .clone()
            .oneshot(
                request("/api/cache/bans")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list.status(), StatusCode::OK);
        assert_eq!(json_body(list).await["bans"].as_array().unwrap().len(), 1);

        let wide = router
            .clone()
            .oneshot(mutate(
                "/api/cache/invalidate",
                "POST",
                Body::from(r#"{"operation":"purge","selector":"regex","value":".*"}"#),
            ))
            .await
            .unwrap();
        assert_eq!(wide.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let remove = router
            .clone()
            .oneshot(mutate(
                &format!("/api/cache/bans/{ban_id}"),
                "DELETE",
                Body::empty(),
            ))
            .await
            .unwrap();
        assert_eq!(remove.status(), StatusCode::OK);
        assert!(json_body(remove).await["bans"].as_array().unwrap().is_empty());

        let missing = router
            .clone()
            .oneshot(mutate(
                "/api/cache/bans/999999",
                "DELETE",
                Body::empty(),
            ))
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        store.close().await;
    }

    #[tokio::test]
    async fn section_updates_are_revisioned_and_do_not_require_full_config_payloads() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let logging = Config::default().logging;
        let body = serde_json::to_vec(&json!({
            "expected_revision": 0,
            "value": logging,
        }))
        .unwrap();
        let response = router
            .clone()
            .oneshot(
                request("/api/config/logging")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["revision"], 1);

        let http2 = crate::settings::Http2Connections {
            idle_timeout_seconds: 120,
            max_connection_lifetime_seconds: 7_200,
            drain_timeout_seconds: 15,
        };
        let response = router
            .clone()
            .oneshot(
                request("/api/config/http2")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(&json!({"expected_revision":1,"value":http2})).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let updated = json_body(response).await;
        assert_eq!(updated["revision"], 2);
        assert_eq!(updated["config"]["http2"]["max_connection_lifetime_seconds"], 7_200);

        let stale = router
            .clone()
            .oneshot(
                request("/api/config/logging")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"expected_revision":0,"value":Config::default().logging}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);

        let unknown = router
            .clone()
            .oneshot(
                request("/api/config/not-a-section")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(r#"{"expected_revision":2,"value":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        store.close().await;
    }

    #[tokio::test]
    async fn logging_section_persists_error_log_settings_atomically() {
        let (router, store, dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let logging = Config::default().logging;
        let mut error_log = Config::default().error_log;
        error_log.enabled = true;
        error_log.path = "/tmp/rustproxy-error.log".into();

        let response = router
            .clone()
            .oneshot(
                request("/api/config/logging")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "expected_revision": 0,
                            "value": {
                                "logging": logging,
                                "error_log": error_log,
                            },
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let updated = json_body(response).await;
        assert_eq!(updated["revision"], 1);
        assert_eq!(updated["config"]["error_log"]["enabled"], true);
        assert_eq!(updated["config"]["error_log"]["path"], "/tmp/rustproxy-error.log");

        let configuration = router
            .clone()
            .oneshot(
                request("/api/config")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let persisted = json_body(configuration).await;
        assert_eq!(persisted["config"]["error_log"]["enabled"], true);
        assert_eq!(persisted["config"]["error_log"]["path"], "/tmp/rustproxy-error.log");
        drop(router);
        store.close().await;
        let reopened = Store::open(&dir.path().join("db"), &Config::default())
            .await
            .unwrap();
        let persisted = reopened.load().await.unwrap();
        assert_eq!(persisted.revision, 1);
        assert!(persisted.config.error_log.enabled);
        assert_eq!(persisted.config.error_log.path, "/tmp/rustproxy-error.log");
        reopened.close().await;
    }

    #[tokio::test]
    async fn error_log_is_not_a_standalone_configuration_section() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let response = router
            .oneshot(
                request("/api/config/error_log")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(r#"{"expected_revision":0,"value":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        store.close().await;
    }

    #[tokio::test]
    async fn default_pages_section_accepts_the_standard_value_payload() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let pages = Config::default().pages;
        let response = router
            .clone()
            .oneshot(
                request("/api/config/pages")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "expected_revision": 0,
                            "value": pages,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["revision"], 1);
        store.close().await;
    }

    #[tokio::test]
    async fn panel_subpage_routes_survive_browser_refresh() {
        let (router, store, _dir, secret, _) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for path in [
            "/overview",
            "/vhosts",
            "/web-server",
            "/docker-vhosts",
            "/redirects",
            "/404-hosts",
            "/streams",
            "/acl-profiles",
            "/configuration",
            "/tls",
            "/traffic",
            "/cache",
            "/transform",
            "/logging",
            "/logs",
            "/settings",
        ] {
            let public = router
                .clone()
                .oneshot(request(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(public.status(), StatusCode::OK, "anonymous {path}");
            let public_body = axum::body::to_bytes(public.into_body(), 100_000)
                .await
                .unwrap();
            assert!(std::str::from_utf8(&public_body)
                .unwrap()
                .contains(&format!("/assets/login_{}.js", super::asset_build_id())));

            let private = router
                .clone()
                .oneshot(
                    request(path)
                        .header("cookie", &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(private.status(), StatusCode::OK, "authenticated {path}");
            let private_body = axum::body::to_bytes(private.into_body(), 2 * 1024 * 1024)
                .await
                .unwrap();
            assert!(std::str::from_utf8(&private_body)
                .unwrap()
                .contains(&format!("/assets/app_{}.js", super::asset_build_id())));
        }
        store.close().await;
    }
