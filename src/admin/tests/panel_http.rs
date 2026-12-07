use super::*;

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
        "/metrics-history",
        "/logging",
        "/logs",
        "/settings",
    ] {
        let public = router
            .clone()
            .oneshot(request(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        if path == "/logs" {
            assert_eq!(public.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(json_body(public).await, json!({"error":"auth.required"}));
        } else {
            assert_eq!(public.status(), StatusCode::OK, "anonymous {path}");
            let public_body = axum::body::to_bytes(public.into_body(), 100_000)
                .await
                .unwrap();
            assert!(std::str::from_utf8(&public_body)
                .unwrap()
                .contains(&format!("/assets/login_{}.js", super::asset_build_id())));
        }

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
            let response = router
                .clone()
                .oneshot(
                    request(&path)
                        .header("cookie", &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
        let response = router
            .clone()
            .oneshot(
                request(&current)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{current}");
    }
    store.close().await;
}
#[tokio::test]
async fn modular_panel_css_is_one_embedded_public_asset_with_existing_compression() {
    use std::io::Read;

    let (router, store, _dir, secret, _) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let css = include_str!(concat!(env!("OUT_DIR"), "/panel-style.css"));
    let path = format!("/assets/style_{}.css", super::asset_build_id());
    for authenticated in [false, true] {
        let mut req = request(&path);
        if authenticated {
            req = req.header("cookie", &cookie);
        }
        let response = router
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()["content-type"],
            "text/css; charset=utf-8"
        );
        assert_eq!(response.headers()["vary"], "Accept-Encoding");
        let bytes = axum::body::to_bytes(response.into_body(), css.len() + 1)
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), css.as_bytes());
    }
    let response = router
        .clone()
        .oneshot(
            request(&path)
                .header("accept-encoding", "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-encoding"], "gzip");
    let compressed = axum::body::to_bytes(response.into_body(), css.len() + 1024)
        .await
        .unwrap();
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(compressed.as_ref())
        .read_to_end(&mut decoded)
        .unwrap();
    assert_eq!(decoded.as_slice(), css.as_bytes());

    for path in ["/assets/css/manifest.json", "/assets/css/base.css"] {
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
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    store.close().await;
}
