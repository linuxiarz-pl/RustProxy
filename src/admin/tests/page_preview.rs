use super::*;

#[tokio::test]
async fn page_preview_is_sandboxed_and_reads_only_saved_custom_html() {
    let mut config = config::demo_config("127.0.0.1:9000".parse().unwrap());
    config.not_found_hosts = serde_json::from_value(json!([{
        "id":"custom",
        "frontend":{"hosts":["custom.localhost"],"listener_ids":["http"]},
        "page":{"kind":"html","status":404,"html":"<h1>Saved page</h1><script>alert(1)</script>"}
    }, {
        "id":"parked",
        "frontend":{"hosts":["parked.localhost"],"listener_ids":["http"]},
        "page":{"kind":"cloudflare","status":404}
    }]))
    .unwrap();
    config.pages.unknown_host = Some(crate::pages::Page {
        kind: crate::pages::Kind::Html,
        status: Some(404),
        html: "<p>Global unknown host</p>".into(),
        redirect_to: String::new(),
    });
    config.pages.errors.insert(
        502,
        crate::pages::Page {
            kind: crate::pages::Kind::Html,
            status: None,
            html: "<p>Global 502</p>".into(),
            redirect_to: String::new(),
        },
    );
    let vhost_id = config.vhosts[0].id.clone();
    config.vhosts[0].pages.fallback = Some(crate::pages::Page {
        kind: crate::pages::Kind::Html,
        status: Some(404),
        html: "<p>Vhost fallback</p>".into(),
        redirect_to: String::new(),
    });
    let (router, _store, _dir, secret, _) = fixture_with_config(config).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let get = |path: &str, authenticated: bool| {
        let mut builder = request(path);
        if authenticated {
            builder = builder.header("cookie", &cookie);
        }
        router.clone().oneshot(builder.body(Body::empty()).unwrap())
    };
    let anonymous = get("/api/pages/preview?kind=welcome", false).await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    for path in [
        "/api/pages/preview?kind=welcome",
        "/api/pages/preview?kind=cloudflare&status=410",
        "/api/pages/preview?kind=builtin&status=503",
        "/api/pages/preview?kind=cloudflare_placeholder",
        "/api/pages/preview?kind=html&host=custom&status=404",
    ] {
        let response = get(path, true).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let csp = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        assert!(csp.starts_with("sandbox;"), "{path}: {csp}");
        assert!(!csp.contains("script-src"), "{path}: {csp}");
        assert!(csp.contains("frame-ancestors 'self'"), "{path}: {csp}");
        assert_eq!(response.headers()["x-frame-options"], "SAMEORIGIN");
        assert_eq!(
            response.headers()["cache-control"],
            "private, no-store, no-cache, no-transform"
        );
        let body = axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        assert!(!body.is_empty(), "{path}");
        if path.contains("kind=html") {
            assert!(String::from_utf8_lossy(&body).contains("Saved page"));
        }
    }
    for (path, expected) in [
        (
            "/api/pages/preview?kind=html&slot=unknown_host".to_string(),
            "Global unknown host",
        ),
        (
            "/api/pages/preview?kind=html&slot=error-502&status=502".to_string(),
            "Global 502",
        ),
        (
            format!("/api/pages/preview?kind=html&vhost={vhost_id}&slot=fallback"),
            "Vhost fallback",
        ),
    ] {
        let response = get(&path, true).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert!(response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .starts_with("sandbox;"));
        let body = axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains(expected), "{path}");
    }
    for (path, status) in [
        (
            "/api/pages/preview?kind=html&slot=direct_ip",
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/pages/preview?kind=html&slot=error-404",
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/pages/preview?kind=html&vhost=missing&slot=fallback",
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/pages/preview?kind=html&host=parked",
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/pages/preview?kind=html&host=missing",
            StatusCode::NOT_FOUND,
        ),
        ("/api/pages/preview?kind=html", StatusCode::NOT_FOUND),
        ("/api/pages/preview?kind=bogus", StatusCode::BAD_REQUEST),
        (
            "/api/pages/preview?kind=welcome&status=99",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/pages/preview?kind=welcome&extra=1",
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let response = get(path, true).await.unwrap();
        assert_eq!(response.status(), status, "{path}");
        assert_eq!(response.headers()["x-frame-options"], "DENY", "{path}");
    }
}
