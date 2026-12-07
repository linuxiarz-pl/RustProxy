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
#[test]
fn cache_transform_and_explorer_keep_responsive_layout_controls() {
    let html = include_str!("web/index.html");
    let css = include_str!(concat!(env!("OUT_DIR"), "/panel-style.css"));
    let explorer = include_str!("web/app/metrics-history-series.js");

    let cache = html
        .split_once("<div class=\"stats-grid cache-stats\">")
        .unwrap()
        .1
        .split_once("</div>")
        .unwrap()
        .0;
    assert_eq!(cache.matches("<article class=\"stat\"").count(), 10);
    assert_eq!(cache.matches("<article class=\"stat\">").count(), 9);
    assert!(cache.contains("id=\"cp-tier-moves\""));
    assert!(cache.contains("id=\"cp-expired\""));
    assert!(cache.contains("id=\"cache-extra-stat\" hidden"));
    assert!(html.contains("id=\"cache-extra-metrics\" type=\"button\""));
    assert!(html.contains("aria-controls=\"cache-extra-stat\" aria-expanded=\"false\""));
    assert!(!html.contains("<details class=\"cache-extra-metrics\""));
    let transform = html
        .split_once("<div class=\"stats-grid cache-stats transform-stats\">")
        .unwrap()
        .1
        .split_once("</div>")
        .unwrap()
        .0;
    assert_eq!(transform.matches("<article class=\"stat\">").count(), 8);
    assert!(html.contains("id=\"mh-selected-panel\""));
    assert!(css.contains(".stats-grid.cache-stats{display: grid;grid-template-columns: repeat(auto-fit, minmax(min(100%, 190px), 1fr));}"));
    assert!(css.contains("#panel-cache>.stats-grid.cache-stats.cache-ten-columns{grid-template-columns: repeat(10, minmax(0, 1fr));}"));
    assert!(css.contains("grid-template-columns: repeat(auto-fit, minmax(min(100%, max(160px, calc(11.1111% - var(--ui-gap)))), 1fr));"));
    assert!(css.contains("#panel-cache>.stats-grid.cache-stats>.stat[hidden]{display: none;}"));
    assert!(css.contains("#panel-cache>.cache-extra-toggle[hidden]{display: none;}"));
    let cache_script = include_str!("web/cache-panel.js");
    assert!(cache_script.contains("new ResizeObserver(syncExtraMetric).observe(grid)"));
    assert!(cache_script.contains(
        "ninthMetric.getBoundingClientRect().top - firstMetric.getBoundingClientRect().top"
    ));
    assert!(cache_script.contains("const tenFit = width >= 10 * tileMin + 9 * gap"));
    assert!(cache_script.contains("grid.classList.toggle(\"cache-ten-columns\", tenFit)"));
    assert!(cache_script.contains("const expanded = autoShow || manuallyExpanded"));
    assert!(cache_script.contains("extraMetric.hidden = !expanded"));
    assert!(cache_script.contains("extraMetricsToggle.hidden = autoShow"));
    assert!(css.contains(".mh-selected-panel"));
    assert!(explorer.contains("maxSelected = 64"));
    assert!(explorer.contains("selectedOpen: state.selectedOpen"));
}

#[test]
fn logging_format_scope_switch_aligns_with_the_select_control() {
    let html = include_str!("web/index.html");
    let css = include_str!(concat!(env!("OUT_DIR"), "/panel-style.css"));
    assert!(html.contains("class=\"field-grid logging-format-scope-grid\""));
    assert!(html.contains("id=\"log-format-override-wrap\" hidden"));
    assert!(css.contains("#logging-settings-card .logging-format-scope-grid>label:first-child{"));
    assert!(css.contains("grid-row: auto;"));
    assert!(css.contains("#logging-settings-card .logging-format-scope-grid>#log-format-override-wrap{"));
    assert!(css.contains("align-self: end;min-height: var(--ui-field-min-height);margin: 0 !important;"));
    assert!(css.contains(
        "#logging-settings-card .logging-format-scope-grid,\n  .acl-policy-custom-controls"
    ));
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
    let keys: Vec<String> = serde_json::from_str(include_str!("web/login-keys.json")).unwrap();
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
    });
    config.pages.errors.insert(
        502,
        crate::pages::Page {
            kind: crate::pages::Kind::Html,
            status: None,
            html: "<p>Global 502</p>".into(),
        },
    );
    let vhost_id = config.vhosts[0].id.clone();
    config.vhosts[0].pages.fallback = Some(crate::pages::Page {
        kind: crate::pages::Kind::Html,
        status: Some(404),
        html: "<p>Vhost fallback</p>".into(),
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
