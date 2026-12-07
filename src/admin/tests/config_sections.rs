use super::*;

#[test]
fn config_section_registry_read_and_replace_are_symmetric() {
    let names = [
        "listeners",
        "docker-agents",
        "http2",
        "pages",
        "cache",
        "transform",
        "forwarding",
        "headers",
        "prometheus",
        "geoip",
        "administration",
        "tls",
        "vhosts",
        "web-services",
        "php-fpm-profiles",
        "redirects",
        "not-found-hosts",
        "streams",
        "acl-profiles",
        "host-policies",
        "response",
        "logging",
        "global-security",
        "alerts",
    ];
    let mut original = Config::default();
    original.global_security.compile().unwrap();
    let expected = serde_json::to_value(&original).unwrap();
    for name in names {
        let section = ConfigSection::from_name(name).expect(name);
        let value = section.read(&original);
        let mut updated = original.clone();
        section.replace(&mut updated, name, value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&updated).unwrap(), expected, "{name}");
        assert_eq!(section.read(&updated), value, "{name}");
    }
    for name in [
        "user-agent-blocking",
        "error_log",
        "history",
        "storage",
        "unknown",
        "tls/nested",
    ] {
        assert!(ConfigSection::from_name(name).is_none(), "{name}");
    }
}
#[tokio::test]
async fn section_get_matches_put_payload_and_rejects_unknown_names() {
    let (router, store, _dir, secret, _csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for name in [
        "listeners",
        "docker-agents",
        "http2",
        "pages",
        "cache",
        "transform",
        "forwarding",
        "headers",
        "prometheus",
        "geoip",
        "administration",
        "tls",
        "vhosts",
        "web-services",
        "php-fpm-profiles",
        "redirects",
        "not-found-hosts",
        "streams",
        "acl-profiles",
        "host-policies",
        "response",
        "logging",
        "global-security",
        "alerts",
    ] {
        let response = router
            .clone()
            .oneshot(
                request(&format!("/api/config/{name}"))
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{name}");
        let data = json_body(response).await;
        assert_eq!(data["section"], name);
        assert_eq!(data["revision"], 0);
        assert!(!data["value"].is_null(), "{name}");
        if name == "logging" {
            assert!(data["value"].get("logging").is_some());
            assert!(data["value"].get("error_log").is_some());
        }
        if name == "response" {
            assert_eq!(data["value"].as_object().unwrap().len(), 3);
        }
        if name == "global-security" {
            assert!(data["value"]["user_agent_blocking"].is_object());
        }
    }
    let unknown = router
        .clone()
        .oneshot(
            request("/api/config/user-agent-blocking")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    store.close().await;
}
#[test]
fn geoip_update_is_scoped_to_settings_for_general_api_tokens() {
    assert!(general_api_token_allowed(
        &Method::GET,
        "/api/config/geoip",
        "ro"
    ));
    assert!(general_api_token_allowed(
        &Method::PUT,
        "/api/config/geoip",
        "rw"
    ));
    assert!(!general_api_token_allowed(
        &Method::PUT,
        "/api/config/geoip",
        "ro"
    ));
    assert!(general_api_token_allowed(
        &Method::POST,
        "/api/config/geoip/update",
        "rw"
    ));
    assert!(!general_api_token_allowed(
        &Method::POST,
        "/api/config/geoip/update",
        "ro"
    ));
    assert!(!general_api_token_allowed(
        &Method::POST,
        "/api/geoip/update",
        "rw"
    ));
    assert!(!general_api_token_allowed(
        &Method::GET,
        "/api/config/geoip/update",
        "rw"
    ));
}
#[tokio::test]
async fn geoip_action_new_path_and_old_path_route_contract() {
    let (router, store, _dir, secret, _csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for (path, expected) in [
        ("/api/config/geoip/update", StatusCode::METHOD_NOT_ALLOWED),
        ("/api/geoip/update", StatusCode::NOT_FOUND),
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
        assert_eq!(response.status(), expected, "{path}");
    }
    store.close().await;
}
#[tokio::test]
async fn vhosts_section_accepts_large_config_and_persists_it() {
    let config = config::demo_config("127.0.0.1:9000".parse().unwrap());
    let (router, store, _dir, secret, csrf) = fixture_with_config(config.clone()).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let mut vhosts = config.vhosts;
    vhosts[0].routes = (0..5)
        .map(|index| crate::vhost::PathRoute {
            id: format!("large-{index}"),
            path_prefix: format!("/large-{index}"),
            response: Some(crate::vhost::LocationResponse {
                body: "x".repeat(60_000),
                ..Default::default()
            }),
            ..Default::default()
        })
        .collect();
    let body = serde_json::to_vec(&json!({"expected_revision": 0, "value": vhosts})).unwrap();
    assert!(body.len() > 262_144);
    let response = router
        .clone()
        .oneshot(
            request("/api/config/vhosts")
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
    let saved = store.load().await.unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.config.vhosts[0].routes.len(), 5);
    let history = store.configuration_revision(1).await.unwrap().unwrap();
    assert_eq!(history.config.vhosts[0].routes.len(), 5);
    store.close().await;
}
#[tokio::test]
async fn section_updates_are_revisioned_and_do_not_require_full_config_payloads() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let logging = Config::default().logging;
    let body = serde_json::to_vec(&json!({
        "expected_revision": 0,
        "value": {"logging": logging, "error_log": Config::default().error_log},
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
    assert_eq!(
        updated["config"]["http2"]["max_connection_lifetime_seconds"],
        7_200
    );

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
                    serde_json::to_vec(&json!({"expected_revision":0,"value":{
                        "logging":Config::default().logging,
                        "error_log":Config::default().error_log
                    }}))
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
async fn global_security_section_saves_rules_and_existing_ua_atomically() {
    let (router, _store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let value = serde_json::json!({
        "country_access": {"mode":"block", "countries":["ru"]},
        "method_policy": {"mode":"block", "methods":["TRACE"]},
        "security_headers": {"nosniff":true},
        "user_agent_blocking": {"enabled":true, "patterns":["bad-bot"]}
    });
    let body = serde_json::to_vec(&json!({"expected_revision":0, "value":value})).unwrap();
    let response = router
        .clone()
        .oneshot(
            request("/api/config/global-security")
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
    let json = json_body(response).await;
    assert_eq!(json["revision"], 1);
    assert_eq!(
        json["config"]["global_security"]["country_access"]["countries"][0],
        "RU"
    );
    assert_eq!(
        json["config"]["global_security"]["security_headers"]["nosniff"],
        true
    );
    assert_eq!(
        json["config"]["global_security"]["user_agent_blocking"]["patterns"][0],
        "bad-bot"
    );
    assert!(json["config"].get("user_agent_blocking").is_none());

    let body = serde_json::to_vec(&json!({
        "expected_revision":1,
        "value": {"method_policy":{"mode":"off","methods":[]}}
    }))
    .unwrap();
    let response = router
        .clone()
        .oneshot(
            request("/api/config/global-security")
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
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let read = router
        .clone()
        .oneshot(
            request("/api/config/global-security")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    let view = json_body(read).await;
    assert_eq!(view["revision"], 1);
    assert_eq!(view["section"], "global-security");
    assert_eq!(
        view["value"]["user_agent_blocking"]["patterns"][0],
        "bad-bot"
    );
    assert!(view.get("config").is_none());
    assert!(view["value"].get("global_security").is_none());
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
    assert_eq!(
        updated["config"]["error_log"]["path"],
        "/tmp/rustproxy-error.log"
    );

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
    assert_eq!(
        persisted["config"]["error_log"]["path"],
        "/tmp/rustproxy-error.log"
    );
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
async fn retained_configuration_revision_can_be_restored_as_a_new_revision() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);

    let mut first = Config::default();
    first.server_header.value = "first".into();
    let response = router
        .clone()
        .oneshot(
            request("/api/config")
                .method("PUT")
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::from(
                    json!({"expected_revision":0,"config":first}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["revision"], 1);

    let mut second = Config::default();
    second.server_header.value = "second".into();
    let response = router
        .clone()
        .oneshot(
            request("/api/config")
                .method("PUT")
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::from(
                    json!({"expected_revision":1,"config":second}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["revision"], 2);

    let response = router
        .clone()
        .oneshot(
            request("/api/config/history/restore")
                .method("POST")
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::from(
                    json!({"revision":1,"expected_revision":2}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let restored = json_body(response).await;
    assert_eq!(restored["revision"], 3);
    assert_eq!(restored["config"]["server_header"]["value"], "first");

    let audit = store.recent_audit().await.unwrap();
    assert_eq!(audit[0].actor, "owner");
    assert_eq!(audit[0].action, "config.restore");
    assert_eq!(audit[0].detail, "source_revision=1 revision=3");
    let detail = store.configuration_revision(3).await.unwrap().unwrap();
    assert_eq!(detail.config.server_header.value, "first");
    assert_eq!(
        detail.previous_config.unwrap().server_header.value,
        "second"
    );
    store.close().await;
}
#[tokio::test]
async fn configuration_get_requires_authentication_and_reports_sqlite_storage() {
    let (router, store, _dir, secret, _) = fixture().await;
    let unauthenticated = router
        .clone()
        .oneshot(request("/api/config").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let response = router
        .clone()
        .oneshot(
            request("/api/config")
                .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload = json_body(response).await;
    assert!(payload["revision"].is_number());
    assert!(payload["config"].is_object());
    assert!(payload["config"].get("storage").is_none());
    assert_eq!(payload["storage"]["mode"], "sqlite");
    assert!(payload["storage"]["config_path"].is_null());
    assert!(payload["storage"]["database_path"].is_null());

    let old_route = router
        .oneshot(
            request("/api/config/storage")
                .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(old_route.status(), StatusCode::NOT_FOUND);
    store.close().await;
}
#[tokio::test]
async fn configuration_get_reports_explicit_json_and_private_sqlite_paths() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config::default();
    let policy = ValidationPolicy {
        tls_addr: None,
        cert_dir: None,
        data_dir: Some(dir.path().to_path_buf()),
        proxy_addr: "127.0.0.1:8080".parse().unwrap(),
        admin_addr: "127.0.0.1:9090".parse().unwrap(),
    };
    let store = Store::open(&dir.path().join("config.sqlite3"), &config)
        .await
        .unwrap();
    store
        .initialize_admin("owner", "unused-test-hash", "test")
        .await
        .unwrap();
    let auth = auth::Auth::new(store.clone(), dir.path().to_path_buf())
        .await
        .unwrap();
    let issued = store
        .create_session(1, "browser", None)
        .await
        .unwrap()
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
    let file = dir.path().join("config.json");
    state.set_config_file(file.clone(), [0u8; 32]).await;

    let response = router(state)
        .oneshot(
            request("/api/config")
                .header("cookie", format!("{}={}", auth::COOKIE_NAME, issued.secret))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload = json_body(response).await;
    assert!(payload["revision"].is_number());
    assert!(payload["config"].is_object());
    assert!(payload["config"].get("storage").is_none());
    assert_eq!(payload["storage"]["mode"], "file");
    assert_eq!(
        payload["storage"]["config_path"],
        file.to_string_lossy().as_ref()
    );
    assert_eq!(
        payload["storage"]["database_path"],
        dir.path().join("config.sqlite3").to_string_lossy().as_ref()
    );
    store.close().await;
}
#[test]
fn storage_metadata_is_exposed_only_through_configuration_get_to_api_tokens() {
    assert!(general_api_token_allowed(&Method::GET, "/api/config", "ro"));
    assert!(general_api_token_allowed(&Method::GET, "/api/config", "rw"));
    assert!(!general_api_token_allowed(
        &Method::GET,
        "/api/config/storage",
        "ro"
    ));
    assert!(!general_api_token_allowed(
        &Method::PUT,
        "/api/config/storage",
        "rw"
    ));
    assert!(!general_api_token_allowed(
        &Method::POST,
        "/api/config/storage",
        "rw"
    ));
}
