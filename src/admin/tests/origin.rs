use super::*;

#[test]
fn administration_authority_uses_http2_pseudo_authority_without_legacy_host() {
    let request = Request::builder()
        .version(Version::HTTP_2)
        .uri("https://192.0.2.10:9090/healthz")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        admin_request_authority(&request, true).unwrap(),
        "192.0.2.10:9090"
    );

    let conflicting = Request::builder()
        .version(Version::HTTP_2)
        .uri("https://192.0.2.10:9090/healthz")
        .header(HOST, "panel.example.test:9090")
        .body(Body::empty())
        .unwrap();
    assert!(admin_request_authority(&conflicting, true).is_err());

    let h1_absolute = Request::builder()
        .uri("https://192.0.2.10:9090/healthz")
        .header(HOST, "192.0.2.10:9090")
        .body(Body::empty())
        .unwrap();
    assert!(admin_request_authority(&h1_absolute, true).is_err());
}
#[tokio::test]
async fn administration_https_health_accepts_http2_authority_without_host_header() {
    let (router, _store, _dir, _secret, _csrf) = fixture().await;
    let request = Request::builder()
        .version(Version::HTTP_2)
        .uri("https://127.0.0.1:9090/healthz")
        .extension(Transport { tls: true })
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(request).await.unwrap().status(),
        StatusCode::OK
    );
}
#[test]
fn tls_admin_accepts_dns_without_allowlist_but_keeps_explicit_lists_strict() {
    let wildcard: std::net::SocketAddr = "0.0.0.0:9090".parse().unwrap();
    assert!(admin_host_allowed("127.0.0.1:9090", wildcard, true, &[]));
    assert!(admin_host_allowed("192.0.2.10:9090", wildcard, true, &[]));
    assert!(admin_host_allowed(
        "example.test:9090",
        wildcard,
        true,
        &["example.test".into()]
    ));
    assert!(admin_host_allowed("example.test:9090", wildcard, true, &[]));
    assert!(!admin_host_allowed(
        "example.test:9090",
        wildcard,
        false,
        &[]
    ));
    assert!(!admin_host_allowed("0.0.0.0:9091", wildcard, true, &[]));
    assert!(!admin_host_allowed("0.0.0.0:9090", wildcard, true, &[]));
    assert!(admin_host_allowed("localhost:9090", wildcard, true, &[]));

    let concrete: std::net::SocketAddr = "192.0.2.10:9090".parse().unwrap();
    assert!(admin_host_allowed("localhost:9090", concrete, true, &[]));
    assert!(admin_host_allowed(
        "localhost:9090",
        concrete,
        true,
        &["localhost".into()]
    ));
    assert!(!admin_host_allowed(
        "other.test:9090",
        concrete,
        true,
        &["localhost".into()]
    ));
}
#[test]
fn reverse_proxy_dns_allowlist_uses_external_port_and_keeps_direct_port_available() {
    let wildcard: std::net::SocketAddr = "0.0.0.0:9090".parse().unwrap();
    let allowed = vec!["panel.example.test".to_owned()];
    assert!(admin_host_allowed(
        "panel.example.test",
        wildcard,
        false,
        &allowed
    ));
    assert!(admin_host_allowed(
        "panel.example.test:443",
        wildcard,
        true,
        &allowed
    ));
    assert!(admin_host_allowed(
        "panel.example.test:8443",
        wildcard,
        true,
        &allowed
    ));
    assert!(admin_host_allowed(
        "192.0.2.10:9090",
        wildcard,
        false,
        &allowed
    ));
    assert!(admin_host_allowed(
        "localhost:9090",
        wildcard,
        false,
        &allowed
    ));
    assert!(!admin_host_allowed(
        "192.0.2.10:443",
        wildcard,
        true,
        &allowed
    ));
    assert!(!admin_host_allowed(
        "other.example.test:443",
        wildcard,
        true,
        &allowed
    ));
}
#[test]
fn origin_matching_normalizes_default_ports_without_weakening_host_checks() {
    assert!(admin_origin_matches(
        "https://panel.example.test",
        "https",
        "panel.example.test:443"
    ));
    assert!(admin_origin_matches(
        "https://PANEL.EXAMPLE.TEST:443/",
        "https",
        "panel.example.test"
    ));
    assert!(!admin_origin_matches(
        "https://panel.example.test:8443",
        "https",
        "panel.example.test"
    ));
    assert!(!admin_origin_matches(
        "http://panel.example.test",
        "https",
        "panel.example.test"
    ));
}
#[test]
fn admin_origin_diagnostics_redact_non_origin_values() {
    let mut headers = HeaderMap::new();
    assert_eq!(diagnostic_admin_origin(&headers), "(absent)");
    headers.insert(
        ORIGIN,
        HeaderValue::from_static("https://panel.example.test"),
    );
    assert_eq!(
        diagnostic_admin_origin(&headers),
        "https://panel.example.test"
    );
    headers.insert(
        ORIGIN,
        HeaderValue::from_static("https://user:password@panel.example.test"),
    );
    assert_eq!(diagnostic_admin_origin(&headers), "(invalid)");
    headers.insert(
        ORIGIN,
        HeaderValue::from_static("https://panel.example.test/?token=secret"),
    );
    assert_eq!(diagnostic_admin_origin(&headers), "(invalid)");
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_static("other.example.test"),
    );
    assert_eq!(
        diagnostic_forwarded_header(&headers, "x-forwarded-host", false),
        "(untrusted)"
    );
    assert_eq!(
        diagnostic_forwarded_header(&headers, "x-forwarded-host", true),
        "other.example.test"
    );
}
#[tokio::test]
async fn unauthorized_browser_origins_remain_rejected_for_session_checks() {
    let (router, store, _dir, secret, _) = fixture().await;
    for (origin, fetch_site) in [
        (Some("https://attacker.example"), None),
        (Some("null"), None),
        (None, Some("cross-site")),
    ] {
        let mut request = Request::builder()
            .uri("/api/auth/session")
            .header("host", "127.0.0.1:9090")
            .header("cookie", format!("{}={secret}", auth::COOKIE_NAME));
        if let Some(origin) = origin {
            request = request.header(ORIGIN, origin);
        }
        if let Some(site) = fetch_site {
            request = request.header("sec-fetch-site", site);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    for origin in [None, Some("http://127.0.0.1:9090")] {
        let mut request = Request::builder()
            .uri("/api/auth/session")
            .header("host", "127.0.0.1:9090")
            .header("cookie", format!("{}={secret}", auth::COOKIE_NAME));
        if let Some(origin) = origin {
            request = request.header(ORIGIN, origin);
        }
        assert_eq!(
            router
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
    }
    store.close().await;
}
#[tokio::test]
async fn invalid_origin_on_document_is_visible_but_still_forbidden() {
    let (router, store, _dir, _secret, _) = fixture().await;
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/overview")
                .header("host", "127.0.0.1:9090")
                .header("origin", "null")
                .header("accept", "text/html,application/xhtml+xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains("Could not open the panel"));
    assert!(body.contains("class=\"auth-page\""));
    assert!(body.contains("class=\"login-card\""));
    assert!(body.contains(asset_build_id()));

    let stylesheet = format!("/assets/style_{}.css", asset_build_id());
    let style_response = router
        .oneshot(
            Request::builder()
                .uri(stylesheet)
                .header("host", "127.0.0.1:9090")
                .header("origin", "null")
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(style_response.status(), StatusCode::OK);
    assert!(style_response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("text/css"));
    store.close().await;
}
#[tokio::test]
async fn trusted_https_reverse_proxy_accepts_external_origin_and_refreshes_secure_cookie() {
    let mut config = Config::default();
    config.administration.allowed_hosts = vec!["panel.example.test".into()];
    let (router, store, _dir, secret, _) = fixture_with_config(config).await;
    let response = router
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header("host", "127.0.0.1:9090")
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https")
                .header("origin", "https://panel.example.test")
                .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let refreshed = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(auth::COOKIE_NAME))
        .expect("session cookie refreshed");
    assert!(refreshed.contains("; Secure"));
    store.close().await;
}
#[tokio::test]
async fn https_redirect_router_preserves_authority_path_and_query() {
    let request = Request::builder()
        .uri("/api/status?view=compact")
        .header("host", "panel.example.test:9090")
        .body(Body::empty())
        .unwrap();
    let response = https_redirect_router().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        response.headers().get(http::header::LOCATION).unwrap(),
        "https://panel.example.test:9090/api/status?view=compact"
    );
    assert_eq!(
        response.headers().get(http::header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
}
#[tokio::test]
async fn admin_origin_host_and_fetch_metadata_are_checked_even_with_valid_cookie() {
    let (router, store, _dir, secret, _csrf) = fixture().await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let evil_origin = request("/api/status")
        .header("cookie", &cookie)
        .header("origin", "https://another.example")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(evil_origin).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let mut repeated_host = request("/api/status")
        .header("cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    repeated_host
        .headers_mut()
        .append("host", "other.example".parse().unwrap());
    let response = router.clone().oneshot(repeated_host).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let cross_site = request("/api/status")
        .header("cookie", &cookie)
        .header("sec-fetch-site", "cross-site")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(cross_site).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    store.close().await;
}
#[test]
fn pinned_admin_proxy_proto_is_bounded_and_requires_external_https() {
    let mut headers = HeaderMap::new();
    assert!(pinned_admin_proto_compatible(&headers));
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    assert!(pinned_admin_proto_compatible(&headers));
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https, http"));
    assert!(pinned_admin_proto_compatible(&headers));
    headers.append("x-forwarded-proto", HeaderValue::from_static("http"));
    assert!(pinned_admin_proto_compatible(&headers));
    for bad in [
        "http",
        "http, https",
        "https, ftp",
        "https,",
        ",https",
        "HTTPS",
        "https, http, http, http, http, http, http, http, http",
    ] {
        headers.remove("x-forwarded-proto");
        headers.insert("x-forwarded-proto", HeaderValue::from_str(bad).unwrap());
        assert!(
            !pinned_admin_proto_compatible(&headers),
            "must reject {bad}"
        );
    }
}
#[tokio::test]
async fn pinned_panel_origin_survives_multi_hop_proxy_without_relaxing_csrf() {
    let mut config = Config::default();
    config.administration.public_origin = Some("https://panel.example.test".into());
    let (router, store, _dir, secret, csrf) = fixture_with_config(config).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    let result = router
        .clone()
        .oneshot(
            request("/api/auth/session")
                .header("cookie", &cookie)
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https, http")
                .header("sec-fetch-site", "same-origin")
                .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    let session_cookie = result
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(auth::COOKIE_NAME))
        .unwrap();
    assert!(session_cookie.contains("; Secure"));

    let pinned_host = Request::builder()
        .uri("/api/auth/session")
        .header("host", "panel.example.test")
        .header("cookie", &cookie)
        .header("x-forwarded-host", "panel.example.test")
        .header("x-forwarded-proto", "https, http")
        .extension(PeerAddr("127.0.0.1:45003".parse().unwrap()))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(pinned_host).await.unwrap().status(),
        StatusCode::OK
    );

    let unauthorized = router
        .clone()
        .oneshot(
            request("/api/auth/logout")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "https://panel.example.test")
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https, http")
                .extension(PeerAddr("127.0.0.1:45001".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::FORBIDDEN);
    let authorized = router
        .oneshot(
            request("/api/auth/logout")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "https://panel.example.test")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", csrf)
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https, http")
                .extension(PeerAddr("127.0.0.1:45002".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authorized.status(), StatusCode::OK);
    store.close().await;
}
#[tokio::test]
async fn pinned_panel_origin_rejects_untrusted_proxy_host_and_origin() {
    let mut config = Config::default();
    config.administration.public_origin = Some("https://panel.example.test".into());
    let (router, store, _dir, secret, _) = fixture_with_config(config).await;
    let cookie = format!("{}={secret}", auth::COOKIE_NAME);
    for (xfh, xfp, origin, fetch_site) in [
        (
            "evil.example.test",
            "https, http",
            "https://panel.example.test",
            "same-origin",
        ),
        (
            "other@panel.example.test",
            "https, http",
            "https://panel.example.test",
            "same-origin",
        ),
        (
            "panel.example.test",
            "http",
            "https://panel.example.test",
            "same-origin",
        ),
        (
            "panel.example.test",
            "http, https",
            "https://panel.example.test",
            "same-origin",
        ),
        (
            "panel.example.test",
            "https, http",
            "https://evil.example.test",
            "same-origin",
        ),
        ("panel.example.test", "https, http", "null", "same-origin"),
        (
            "panel.example.test",
            "https, http",
            "https://panel.example.test",
            "cross-site",
        ),
    ] {
        let result = router
            .clone()
            .oneshot(
                request("/api/auth/session")
                    .header("cookie", &cookie)
                    .header("x-forwarded-host", xfh)
                    .header("x-forwarded-proto", xfp)
                    .header("origin", origin)
                    .header("sec-fetch-site", fetch_site)
                    .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            result.status(),
            StatusCode::FORBIDDEN,
            "must reject forwarded-host={xfh}, proto={xfp}, origin={origin}, fetch={fetch_site}"
        );
    }
    let automation = router
        .clone()
        .oneshot(
            request("/api/certificates/deploy")
                .method("POST")
                .header(CERTIFICATE_API_KEY_HEADER, "svc-key")
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https, http")
                .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(automation.status(), StatusCode::FORBIDDEN);

    let untrusted = router
        .clone()
        .oneshot(
            request("/api/auth/session")
                .header("cookie", &cookie)
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https, http")
                .header("origin", "https://panel.example.test")
                .extension(PeerAddr("192.0.2.42:44000".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(untrusted.status(), StatusCode::FORBIDDEN);

    let mut duplicated = request("/api/auth/session")
        .header("cookie", &cookie)
        .header("x-forwarded-host", "panel.example.test")
        .header("x-forwarded-proto", "https, http")
        .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
        .body(Body::empty())
        .unwrap();
    duplicated
        .headers_mut()
        .append("x-forwarded-host", "panel.example.test".parse().unwrap());
    assert_eq!(
        router.clone().oneshot(duplicated).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    store.close().await;
}
#[tokio::test]
async fn without_public_origin_ambiguous_forwarded_proto_stays_forbidden() {
    let mut config = Config::default();
    config.administration.allowed_hosts = vec!["panel.example.test".into()];
    let (router, store, _dir, secret, _) = fixture_with_config(config).await;
    let result = router
        .oneshot(
            request("/api/auth/session")
                .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                .header("x-forwarded-host", "panel.example.test")
                .header("x-forwarded-proto", "https, http")
                .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(result.status(), StatusCode::FORBIDDEN);
    store.close().await;
}
