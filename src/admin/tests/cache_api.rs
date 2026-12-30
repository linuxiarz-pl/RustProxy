use super::*;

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
        router
            .clone()
            .oneshot(cleanup_status)
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    store.close().await;
}
#[tokio::test]
async fn selective_cache_invalidation_api_manages_bans_and_rejects_wide_rules_without_confirmation()
{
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
    assert!(json_body(remove).await["bans"]
        .as_array()
        .unwrap()
        .is_empty());

    let missing = router
        .clone()
        .oneshot(mutate("/api/cache/bans/999999", "DELETE", Body::empty()))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    store.close().await;
}
#[tokio::test]
async fn cache_rule_tester_reports_cookie_guard_relaxation_and_shared_static_guard() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let rules = serde_json::json!([
        {"id": "private", "conditions": [{"field": "path", "operator": "prefix", "values": ["/user/"]}], "actions": [{"type": "pass"}], "stop": true},
        {"id": "sessions", "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}], "actions": [{"type": "cookie_pass"}], "stop": true}
    ]);
    let run = |url: &str, response_headers: serde_json::Value| {
        let body = serde_json::json!({
            "global_rules": rules,
            "request": {"method": "GET", "url": url, "headers": [["Cookie", "session=1"]]},
            "response": {"status": 200, "headers": response_headers}
        });
        request("/api/cache/rules/test")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", csrf.as_str())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let read = |response: axum::response::Response| async move {
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    };
    let public = serde_json::json!([
        ["Cache-Control", "public, max-age=600"],
        ["Content-Type", "text/css"]
    ]);
    let data = read(
        router
            .clone()
            .oneshot(run("https://localhost/assets/app.css?v=2", public.clone()))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(data["request"]["cacheable"], true, "{data}");
    assert_eq!(data["request"]["static_cookie_relaxed"], true);
    assert_eq!(data["request"]["shared_static_check"], true);
    assert_eq!(data["response"]["stored"], true);

    let html = serde_json::json!([
        ["Cache-Control", "public, max-age=600"],
        ["Content-Type", "text/html"]
    ]);
    let data = read(
        router
            .clone()
            .oneshot(run("https://localhost/", html))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(data["request"]["reason"], "cache_rule_cookie");
    assert_eq!(data["request"]["reason_class"], "vcl_cookie_guard");

    let data = read(
        router
            .clone()
            .oneshot(run("https://localhost/user/a.png", public))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(data["request"]["reason"], "cache_rule");
    assert_eq!(data["request"]["reason_class"], "vcl_rule");

    let private = serde_json::json!([["Cache-Control", "private, max-age=600"]]);
    let data = read(
        router
            .clone()
            .oneshot(run("https://localhost/assets/app.css", private))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(data["response"]["stored"], false);
    assert_eq!(data["response"]["reason"], "response_cache_control");
    assert_eq!(data["response"]["reason_class"], "response");
    store.close().await;
}

#[tokio::test]
async fn cache_rules_export_as_vcl_and_import_unchanged() {
    let (router, _store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let post = |path: &str, cookie: Option<&str>, body: serde_json::Value| {
        let mut builder = request(path)
            .method("POST")
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", csrf.as_str())
            .header("content-type", "application/json");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        router
            .clone()
            .oneshot(builder.body(Body::from(body.to_string())).unwrap())
    };
    let export = "/api/cache/rules/export-vcl";
    let rules = serde_json::json!([{
        "id": "account", "name": "Account", "enabled": false, "stage": "request", "match": "all",
        "conditions": [{"field": "path", "operator": "prefix", "values": ["/account"]}],
        "actions": [{"type": "strip_query"}], "stop": true, "vhosts": ["shop"]
    }]);
    let denied = post(export, None, serde_json::json!({"rules": rules}))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let invalid = post(
        export,
        Some(&cookie),
        serde_json::json!({"rules": [{"id": "x", "actions": []}]}),
    )
    .await
    .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let read = |response: axum::response::Response| async move {
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    };
    let written = read(
        post(export, Some(&cookie), serde_json::json!({"rules": rules}))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(written["lossless"], true);
    let back = read(
        post(
            "/api/cache/rules/import-vcl",
            Some(&cookie),
            serde_json::json!({"vcl": written["vcl"]}),
        )
        .await
        .unwrap(),
    )
    .await;
    assert_eq!(back["rules"], rules);
    assert_eq!(back["warnings"], serde_json::json!([]));
}
