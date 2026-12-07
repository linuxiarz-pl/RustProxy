use super::*;

#[tokio::test]
async fn http_policy_endpoints_require_session_and_csrf_and_never_save_drafts() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for (path, body) in [
        (
            "/api/policy/import-haproxy",
            json!({"source":"http-after-response set-header X-Test yes"}),
        ),
        (
            "/api/policy/test",
            json!({"policy":{},"stage":"request","request":{"path":"/"}}),
        ),
    ] {
        let send = |cookie_value: Option<&str>, csrf_value: Option<&str>| {
            let mut builder = request(path)
                .method("POST")
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("content-type", "application/json");
            if let Some(cookie) = cookie_value {
                builder = builder.header("cookie", cookie);
            }
            if let Some(csrf) = csrf_value {
                builder = builder.header("x-csrf-token", csrf);
            }
            builder.body(Body::from(body.to_string())).unwrap()
        };
        let response = router.clone().oneshot(send(None, None)).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        let response = router
            .clone()
            .oneshot(send(Some(&cookie), None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        let response = router
            .clone()
            .oneshot(send(Some(&cookie), Some(&csrf)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert!(!general_api_token_allowed(&Method::POST, path, "rw"));
    }
    let response = router
        .clone()
        .oneshot(
            request("/api/config/policy")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let current = json_body(response).await;
    assert!(current.to_string().contains("\"rules\":[]"), "{current}");
    let stats = router
        .clone()
        .oneshot(request("/api/policy/stats").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(stats.status(), StatusCode::UNAUTHORIZED);
    let stats = router
        .clone()
        .oneshot(
            request("/api/policy/stats")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stats.status(), StatusCode::OK);
    assert!(json_body(stats).await["scopes"].is_array());
    store.close().await;
}

#[test]
fn http_policy_openapi_matches_models_and_private_endpoints() {
    let schema: Value = serde_json::from_str(include_str!("../openapi.json")).unwrap();
    for path in ["/api/policy/import-haproxy", "/api/policy/test"] {
        assert_eq!(
            schema["paths"][path]["post"]["security"],
            json!([{"AdminSession":[]}])
        );
    }
    for name in ["Config", "Vhost", "DockerAssignment"] {
        assert_eq!(
            schema["components"]["schemas"][name]["properties"]["policy"]["$ref"],
            "#/components/schemas/HttpPolicy"
        );
    }
    assert_eq!(schema["info"]["version"], env!("CARGO_PKG_VERSION"));
}
