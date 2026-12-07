use super::*;

#[tokio::test]
async fn certificate_reload_keeps_configuration_revision_stable() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let response = router
        .clone()
        .oneshot(
            request("/api/certificates/reload")
                .method("POST")
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload = json_body(response).await;
    assert_eq!(payload["reloaded"], true);
    assert_eq!(payload["revision"], 0);

    let configuration = router
        .oneshot(
            request("/api/config")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(json_body(configuration).await["revision"], 0);
    store.close().await;
}
#[tokio::test]
async fn manual_certificate_can_be_reloaded_by_id_without_revision_change() {
    let mut config = Config::default();
    config.tls.certificates.push(crate::tls::Certificate {
        issuer: None,
        id: "manual-file".into(),
        covered_hosts: Vec::new(),
        hosts: Vec::new(),
        cert_file: "default.pem".into(),
        key_file: "default.key".into(),
    });
    let (router, store, _dir, secret, csrf) = fixture_with_certificate_storage(config).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let response = router
        .clone()
        .oneshot(
            request("/api/certificates/manual-file/reload")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload = json_body(response).await;
    assert_eq!(payload["certificate_id"], "manual-file");
    assert_eq!(payload["revision"], 0);
    assert_eq!(payload["reloaded"], true);

    let api_token = "c".repeat(64);
    store
        .upsert_certificate_api_credential(
            "file-renewer",
            &crate::auth::secret_hash(&api_token),
            "external file renewal hook",
            false,
            &["manual-file".to_owned()],
            "owner",
        )
        .await
        .unwrap();
    let external = router
        .clone()
        .oneshot(
            request("/api/certificates/manual-file/reload")
                .method("POST")
                .header("authorization", format!("Bearer {api_token}"))
                .header("x-rustproxy-certificate-key", "file-renewer")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(external.status(), StatusCode::OK);
    assert_eq!(json_body(external).await["certificate_id"], "manual-file");
    store.close().await;
}
#[tokio::test]
async fn certificate_api_tokens_are_scoped_commented_and_individually_revocable() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let token = "a".repeat(64);
    let token_two = "b".repeat(64);
    let invalid_key = router
        .clone()
        .oneshot(
            request("/api/certificate-api")
                .method("PUT")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"key_id":"x","token":token,"certificate_ids":["shared-cert"]})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_key.status(), StatusCode::UNPROCESSABLE_ENTITY);

    for (key_id, value, comment) in [
        ("certbot-main", token.as_str(), "production certbot"),
        ("deploy-hook", token_two.as_str(), "secondary deploy hook"),
    ] {
        let rotated = router
            .clone()
            .oneshot(
                request("/api/certificate-api")
                    .method("PUT")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "key_id":key_id,
                            "token":value,
                            "comment":comment,
                            "certificate_ids":[if key_id == "certbot-main" { "shared-cert" } else { "deploy-cert" }],
                            "allow_deploy": key_id == "deploy-hook"
                        }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rotated.status(), StatusCode::OK);
        let rotated = json_body(rotated).await;
        assert_eq!(rotated["configured"], true);
        assert_eq!(rotated["credential"]["key_id"], key_id);
        assert_eq!(rotated["credential"]["comment"], comment);
        assert_eq!(
            rotated["credential"]["allow_deploy"],
            key_id == "deploy-hook"
        );
        assert_eq!(
            rotated["credential"]["certificate_ids"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(rotated["token"], value);
    }

    let status = router
        .clone()
        .oneshot(
            request("/api/certificate-api")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = json_body(status).await;
    assert_eq!(status["configured"], true);
    assert_eq!(status["credentials"].as_array().unwrap().len(), 2);
    assert!(status.get("token").is_none());

    let external = |path: &'static str, key_id: &'static str, value: String| {
        request(path)
            .method("POST")
            .header("authorization", format!("Bearer {value}"))
            .header("x-rustproxy-certificate-key", key_id)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap()
    };
    let response = router
        .clone()
        .oneshot(external(
            "/api/certificates/reload",
            "certbot-main",
            token.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .clone()
        .oneshot(external(
            "/api/certificates/shared-cert/reload",
            "certbot-main",
            token.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = router
        .clone()
        .oneshot(
            request("/api/certificates/deploy")
                .method("POST")
                .header("authorization", format!("Bearer {token}"))
                .header("x-rustproxy-certificate-key", "certbot-main")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .clone()
        .oneshot(external(
            "/api/certificates/deploy-cert/reload",
            "certbot-main",
            token.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .clone()
        .oneshot(external(
            "/api/certificates/deploy-cert/reload",
            "deploy-hook",
            token_two.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = router
        .clone()
        .oneshot(
            request("/api/certificates/deploy")
                .method("POST")
                .header("authorization", format!("Bearer {token_two}"))
                .header("x-rustproxy-certificate-key", "deploy-hook")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"certificate_id":"shared-cert","cert_pem":"bad","key_pem":"bad"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    assert_eq!(
        json_body(response).await,
        json!({"error":"certificate_api.certificate_forbidden"})
    );

    let missing_key = router
        .clone()
        .oneshot(
            request("/api/certificates/reload")
                .method("POST")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_key.status(), StatusCode::UNAUTHORIZED);

    let forbidden_scope = router
        .clone()
        .oneshot(
            request("/api/config")
                .header("authorization", format!("Bearer {token}"))
                .header("x-rustproxy-certificate-key", "certbot-main")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden_scope.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(forbidden_scope).await,
        json!({"error":"certificate_api.invalid_route"})
    );

    let revoked = router
        .clone()
        .oneshot(
            request("/api/certificate-api/certbot-main")
                .method("DELETE")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);
    let response = router
        .clone()
        .oneshot(external(
            "/api/certificates/shared-cert/reload",
            "certbot-main",
            token.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = router
        .clone()
        .oneshot(external(
            "/api/certificates/deploy-cert/reload",
            "deploy-hook",
            token_two.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let revoked_all = router
        .clone()
        .oneshot(
            request("/api/certificate-api")
                .method("DELETE")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_all.status(), StatusCode::OK);
    let response = router
        .oneshot(external(
            "/api/certificates/deploy-cert/reload",
            "deploy-hook",
            token_two,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    store.close().await;
}
#[tokio::test]
async fn certificate_api_settings_read_edit_and_regenerate_without_exposing_existing_token() {
    let (router, store, _dir, secret, csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let existing_token = "C".repeat(64);
    let admin = |method: Method, path: &str, body: serde_json::Value| {
        request(path)
            .method(method)
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let external = |path: &str, token: &str| {
        request(path)
            .method("POST")
            .header("authorization", format!("Bearer {token}"))
            .header("x-rustproxy-certificate-key", "certbot-prod")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap()
    };
    let created = router
        .clone()
        .oneshot(admin(
            Method::PUT,
            "/api/certificate-api",
            json!({
                "key_id": "certbot-prod", "token": existing_token,
                "comment": "first comment", "certificate_ids": ["first-cert"], "allow_deploy": false
            }),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let created = json_body(created).await;
    assert_eq!(created["token"], existing_token);
    let before_hash: String = sqlx::query_scalar(
        "SELECT token_hash FROM certificate_api_credentials WHERE key_id = 'certbot-prod'",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(before_hash, auth::secret_hash(&existing_token));

    let detail = router
        .clone()
        .oneshot(admin(
            Method::GET,
            "/api/certificate-api/certbot-prod",
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(detail.status(), StatusCode::OK);
    let detail = json_body(detail).await;
    assert_eq!(detail["credential"]["comment"], "first comment");
    assert_eq!(
        detail["credential"]["certificate_ids"],
        json!(["first-cert"])
    );
    assert!(detail.get("token").is_none());
    assert!(detail["credential"].get("token").is_none());
    assert!(detail["credential"].get("token_hash").is_none());
    let created_at = detail["credential"]["created_at"].clone();

    let denied = router
        .clone()
        .oneshot(
            request("/api/certificate-api/certbot-prod")
                .header("authorization", format!("Bearer {existing_token}"))
                .header("x-rustproxy-certificate-key", "certbot-prod")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(denied).await,
        json!({"error":"certificate_api.invalid_route"})
    );
    let no_csrf = router
        .clone()
        .oneshot(
            request("/api/certificate-api/certbot-prod/regenerate")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);

    let bad_edit = router.clone().oneshot(admin(
        Method::PATCH, "/api/certificate-api/certbot-prod",
        json!({"comment":"changed", "certificate_ids":["other-cert"], "allow_deploy":true, "token":"should-not-be-accepted"}),
    )).await.unwrap();
    assert!(bad_edit.status().is_client_error());
    let wildcard = router
        .clone()
        .oneshot(admin(
            Method::PATCH,
            "/api/certificate-api/certbot-prod",
            json!({"comment":"changed", "certificate_ids":["*"], "allow_deploy":true}),
        ))
        .await
        .unwrap();
    assert_eq!(wildcard.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let edited = router.clone().oneshot(admin(
        Method::PATCH, "/api/certificate-api/certbot-prod",
        json!({"comment":"updated owner", "certificate_ids":["new-cert", "new-cert"], "allow_deploy":true}),
    )).await.unwrap();
    assert_eq!(edited.status(), StatusCode::OK);
    let edited = json_body(edited).await;
    assert_eq!(edited["credential"]["comment"], "updated owner");
    assert_eq!(edited["credential"]["certificate_ids"], json!(["new-cert"]));
    assert_eq!(edited["credential"]["allow_deploy"], true);
    assert_eq!(edited["credential"]["created_at"], created_at);
    assert!(edited.get("token").is_none());
    let hash_after_edit: String = sqlx::query_scalar(
        "SELECT token_hash FROM certificate_api_credentials WHERE key_id = 'certbot-prod'",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(hash_after_edit, before_hash);
    let allowed = router
        .clone()
        .oneshot(external(
            "/api/certificates/new-cert/reload",
            &existing_token,
        ))
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::NOT_FOUND);
    let old_id = router
        .clone()
        .oneshot(external(
            "/api/certificates/first-cert/reload",
            &existing_token,
        ))
        .await
        .unwrap();
    assert_eq!(old_id.status(), StatusCode::FORBIDDEN);

    let regenerated = router
        .clone()
        .oneshot(admin(
            Method::POST,
            "/api/certificate-api/certbot-prod/regenerate",
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(regenerated.status(), StatusCode::OK);
    let regenerated = json_body(regenerated).await;
    let new_token = regenerated["token"].as_str().unwrap().to_owned();
    assert!(new_token.len() >= 32);
    assert_ne!(new_token, existing_token);
    assert_eq!(regenerated["credential"]["comment"], "updated owner");
    assert_eq!(regenerated["credential"]["allow_deploy"], true);
    assert_eq!(
        regenerated["credential"]["certificate_ids"],
        json!(["new-cert"])
    );
    assert!(regenerated["credential"]["last_used_at"].is_null());
    let raw: String = sqlx::query_scalar(
        "SELECT token_hash FROM certificate_api_credentials WHERE key_id = 'certbot-prod'",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(raw, auth::secret_hash(&new_token));
    assert_ne!(raw, new_token);
    assert_ne!(raw, before_hash);
    assert_eq!(
        router
            .clone()
            .oneshot(external(
                "/api/certificates/new-cert/reload",
                &existing_token,
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        router
            .clone()
            .oneshot(external("/api/certificates/new-cert/reload", &new_token,))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    let after = router
        .clone()
        .oneshot(admin(
            Method::GET,
            "/api/certificate-api/certbot-prod",
            json!({}),
        ))
        .await
        .unwrap();
    let after = json_body(after).await;
    assert!(after.get("token").is_none());
    assert!(after["credential"].get("token").is_none());
    assert!(after["credential"].get("token_hash").is_none());
    let missing = router
        .clone()
        .oneshot(admin(
            Method::POST,
            "/api/certificate-api/missing-key/regenerate",
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM admin_audit WHERE action LIKE 'certificate_api.%' ORDER BY id",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap();
    assert!(audit.iter().any(|entry| entry == "certificate_api.edit"));
    assert!(audit
        .iter()
        .any(|entry| entry == "certificate_api.regenerate"));
    store.close().await;
}
#[tokio::test]
async fn external_certificate_deploy_creates_updates_and_noops() {
    let (router, store, dir, secret, csrf) =
        fixture_with_certificate_storage(Config::default()).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let first = rcgen::generate_simple_self_signed(vec!["app.example.test".into()]).unwrap();
    let first_body = json!({
        "certificate_id": "opnsense-cert",
        "cert_pem": first.cert.pem(),
        "key_pem": first.signing_key.serialize_pem(),
    })
    .to_string();

    let deploy = |body: String| {
        request("/api/certificates/deploy")
            .method("POST")
            .header("content-type", "application/json")
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .body(Body::from(body))
            .unwrap()
    };

    let response = router
        .clone()
        .oneshot(deploy(first_body.clone()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let created = json_body(response).await;
    assert_eq!(created["operation"], "created");
    assert_eq!(created["created"], true);
    assert_eq!(created["changed"], true);
    let first_revision = created["revision"].as_u64().unwrap();
    let first_cert_file = created["cert_file"].as_str().unwrap().to_owned();
    let first_key_file = created["key_file"].as_str().unwrap().to_owned();
    assert!(dir.path().join("certs").join(&first_cert_file).is_file());
    assert!(dir.path().join("certs").join(&first_key_file).is_file());

    let response = router.clone().oneshot(deploy(first_body)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let unchanged = json_body(response).await;
    assert_eq!(unchanged["operation"], "unchanged");
    assert_eq!(unchanged["created"], false);
    assert_eq!(unchanged["changed"], false);
    assert_eq!(unchanged["revision"].as_u64(), Some(first_revision));
    assert_eq!(
        unchanged["cert_file"].as_str(),
        Some(first_cert_file.as_str())
    );
    assert_eq!(
        unchanged["key_file"].as_str(),
        Some(first_key_file.as_str())
    );

    let second = rcgen::generate_simple_self_signed(vec!["app.example.test".into()]).unwrap();
    let second_body = json!({
        "certificate_id": "opnsense-cert",
        "cert_pem": second.cert.pem(),
        "key_pem": second.signing_key.serialize_pem(),
    })
    .to_string();
    let response = router.oneshot(deploy(second_body)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = json_body(response).await;
    assert_eq!(updated["operation"], "updated");
    assert_eq!(updated["created"], false);
    assert_eq!(updated["changed"], true);
    assert!(updated["revision"].as_u64().unwrap() > first_revision);
    assert_ne!(
        updated["cert_file"].as_str(),
        Some(first_cert_file.as_str())
    );
    assert_ne!(updated["key_file"].as_str(), Some(first_key_file.as_str()));
    assert!(!dir.path().join("certs").join(&first_cert_file).exists());
    assert!(!dir.path().join("certs").join(&first_key_file).exists());
    store.close().await;
}
