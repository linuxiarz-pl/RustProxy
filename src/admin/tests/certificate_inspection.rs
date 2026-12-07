use super::*;

#[tokio::test]
async fn certificate_inspection_reads_public_san_without_private_key_or_config_write() {
    let (router, store, dir, secret, csrf) =
        fixture_with_certificate_storage(Config::default()).await;
    let certificate = rcgen::generate_simple_self_signed(vec![
        "www.example.test".into(),
        "*.example.test".into(),
        "example.test".into(),
    ])
    .unwrap();
    std::fs::write(dir.path().join("certs/inspect.pem"), certificate.cert.pem()).unwrap();
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let config_before = json_body(
        router
            .clone()
            .oneshot(
                request("/api/config")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    let response = router
        .clone()
        .oneshot(
            request("/api/certificates/inspect")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"cert_file":"inspect.pem"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({
            "cert_file": "inspect.pem",
            "covered_hosts": ["*.example.test", "example.test", "www.example.test"]
        })
    );
    let config_after = json_body(
        router
            .oneshot(
                request("/api/config")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(config_before["revision"], config_after["revision"]);
    assert_eq!(config_before["config"], config_after["config"]);
    store.close().await;
}

#[tokio::test]
async fn certificate_inspection_rejects_traversal_non_pem_and_unknown_fields() {
    let (router, store, dir, secret, csrf) =
        fixture_with_certificate_storage(Config::default()).await;
    std::fs::write(dir.path().join("certs/not-pem"), b"not a certificate").unwrap();
    std::fs::write(
        dir.path().join("certs/large.pem"),
        vec![b'x'; 128 * 1024 + 1],
    )
    .unwrap();
    for body in [
        json!({"cert_file": "../db"}),
        json!({"cert_file": "not-pem"}),
        json!({"cert_file": "large.pem"}),
        json!({"cert_file": "missing.pem"}),
        json!({"cert_file": ""}),
        json!({"cert_file": "inspect.pem", "key_file": "secret.key"}),
    ] {
        let response = router
            .clone()
            .oneshot(
                request("/api/certificates/inspect")
                    .method("POST")
                    .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
    }
    store.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn certificate_inspection_tracks_external_symlink_and_keeps_trust_checks() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let (router, store, dir, secret, csrf) =
        fixture_with_certificate_storage(Config::default()).await;
    let external = dir.path().join("external");
    std::fs::create_dir(&external).unwrap();
    let first = rcgen::generate_simple_self_signed(vec!["old.example.test".into()]).unwrap();
    let second = rcgen::generate_simple_self_signed(vec!["new.example.test".into()]).unwrap();
    std::fs::write(external.join("cert1.pem"), first.cert.pem()).unwrap();
    std::fs::write(external.join("cert2.pem"), second.cert.pem()).unwrap();
    let configured = external.join("fullchain.pem");
    let inspect = || {
        request("/api/certificates/inspect")
            .method("POST")
            .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(Body::from(json!({"cert_file": configured}).to_string()))
            .unwrap()
    };
    for (filename, expected) in [
        ("cert1.pem", "old.example.test"),
        ("cert2.pem", "new.example.test"),
    ] {
        symlink(filename, &configured).unwrap();
        let response = router.clone().oneshot(inspect()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            json_body(response).await["covered_hosts"],
            json!([expected])
        );
        std::fs::remove_file(&configured).unwrap();
    }
    symlink("cert2.pem", &configured).unwrap();
    std::fs::set_permissions(&external, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert_eq!(
        router.oneshot(inspect()).await.unwrap().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    store.close().await;
}

#[tokio::test]
async fn certificate_inspection_is_not_a_certificate_token_operation() {
    let (router, store, _dir, _, _) = fixture().await;
    let response = router
        .oneshot(
            request("/api/certificates/inspect")
                .method("POST")
                .header("x-rustproxy-certificate-key", "external-hook")
                .header("authorization", "Bearer external-token")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"cert_file":"test.pem"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(response).await,
        json!({"error": "certificate_api.invalid_route"})
    );
    for permission in ["ro", "rw"] {
        assert!(!general_api_token_allowed(
            &Method::POST,
            "/api/certificates/inspect",
            permission
        ));
    }
    store.close().await;
}
