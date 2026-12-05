#[test]
fn defaults_enable_static_cookie_boost_for_common_assets() {
    let settings = Settings::default();
    assert!(settings.enabled);
    assert!(settings.static_ignore_cookies);
    assert!(settings.static_ignore_vary_cookie);
    for path in [
        "/asset.jpg",
        "/asset.jpeg",
        "/asset.png",
        "/app.css",
        "/app.js",
        "/font.woff2",
        "/audio.mp3",
        "/note.txt",
    ] {
        assert!(settings.ignore_cookie_for_path(path), "{path}");
    }
    assert!(!settings.ignore_cookie_for_path("/account"));
    assert!(!settings.ignore_cookie_for_path("/api/profile.json"));
}
#[test]
fn static_cookie_bypass_is_limited_to_configured_extensions() {
    let mut settings = settings();
    settings.static_ignore_cookies = true;
    let mut h = HeaderMap::new();
    h.insert("cookie", HeaderValue::from_static("session=secret"));
    assert_eq!(
        request_reason(&Method::GET, &h, true, "/asset.jpg", false, &settings),
        None
    );
    assert_eq!(
        request_reason(&Method::GET, &h, true, "/account", false, &settings),
        Some("request_cookie")
    );
}
#[test]
fn static_vary_cookie_is_stripped_only_for_explicitly_public_cacheable_assets() {
    let settings = Settings::default();
    let mut h = headers("public, max-age=120");
    h.append("vary", HeaderValue::from_static("Cookie, Accept-Language"));
    h.append("vary", HeaderValue::from_static("X-Theme, cookie"));
    assert!(normalize_static_cookie_vary(
        StatusCode::OK,
        &mut h,
        &settings,
        Duration::ZERO,
        true,
        &ResponseOverrides::NONE,
    ));
    assert_eq!(h["vary"], "Accept-Language, X-Theme");
    assert_eq!(
        plan(StatusCode::OK, &h, &settings, Duration::ZERO)
            .unwrap()
            .vary,
        vec!["accept-language".to_owned(), "x-theme".to_owned()]
    );
    assert!(!normalize_static_cookie_vary(
        StatusCode::OK,
        &mut h,
        &settings,
        Duration::ZERO,
        true,
        &ResponseOverrides::NONE,
    ));
}
#[test]
fn static_vary_cookie_never_overrides_privacy_or_malformed_vary() {
    for (policy, has_cookie, vary) in [
        ("private, max-age=120", false, "Cookie"),
        ("public, no-store, max-age=120", false, "Cookie"),
        ("max-age=120", false, "Cookie"),
        ("public, max-age=120", true, "Cookie"),
        ("public, max-age=120", false, "Cookie, *"),
        ("public, max-age=120", false, "Cookie, Broken Header"),
        ("public", false, "Cookie"),
        ("public, max-age=0", false, "Cookie"),
    ] {
        let settings = Settings::default();
        let mut h = headers(policy);
        h.insert("vary", vary.parse().unwrap());
        if has_cookie {
            h.insert("set-cookie", HeaderValue::from_static("session=secret"));
        }
        let original = h.clone();
        assert!(
            !normalize_static_cookie_vary(
                StatusCode::OK,
                &mut h,
                &settings,
                Duration::ZERO,
                true,
                &ResponseOverrides::NONE,
            ),
            "{policy}, {vary}"
        );
        assert_eq!(h, original, "{policy}, {vary}");
    }
    let mut settings = Settings::default();
    let mut h = headers("public, max-age=120");
    h.insert("vary", HeaderValue::from_static("Cookie"));
    settings.static_ignore_vary_cookie = false;
    assert!(!normalize_static_cookie_vary(
        StatusCode::OK,
        &mut h,
        &settings,
        Duration::ZERO,
        true,
        &ResponseOverrides::NONE,
    ));
    settings.static_ignore_vary_cookie = true;
    assert!(!normalize_static_cookie_vary(
        StatusCode::OK,
        &mut h,
        &settings,
        Duration::ZERO,
        false,
        &ResponseOverrides::NONE,
    ));
    assert!(!normalize_static_cookie_vary(
        StatusCode::NOT_MODIFIED,
        &mut h,
        &settings,
        Duration::ZERO,
        true,
        &ResponseOverrides::NONE,
    ));
    assert_eq!(h["vary"], "Cookie");
}
#[test]
fn static_vary_cookie_requires_freshness_without_revalidation() {
    let settings = Settings::default();
    for (policy, age, needs_validator) in [
        ("public, max-age=120", Some("120"), false),
        ("public, no-cache, max-age=120", None, true),
    ] {
        let mut h = headers(policy);
        h.insert("vary", HeaderValue::from_static("Cookie"));
        if let Some(age) = age {
            h.insert("age", age.parse().unwrap());
        }
        if needs_validator {
            h.insert("etag", HeaderValue::from_static("\"asset\""));
        }
        let original = h.clone();
        assert!(
            !normalize_static_cookie_vary(
                StatusCode::OK,
                &mut h,
                &settings,
                Duration::ZERO,
                true,
                &ResponseOverrides::NONE,
            ),
            "{policy}"
        );
        assert_eq!(h, original, "{policy}");
    }

    let mut settings = Settings::default();
    settings.default_ttl_seconds = 60;
    let mut h = headers("public");
    h.insert("vary", HeaderValue::from_static("Cookie"));
    assert!(normalize_static_cookie_vary(
        StatusCode::OK,
        &mut h,
        &settings,
        Duration::ZERO,
        true,
        &ResponseOverrides::NONE,
    ));
    assert!(!h.contains_key("vary"));
}
#[test]
fn static_vary_cookie_vhost_override_inherits_and_can_disable() {
    let global = Settings::default();
    let mut overrides = Overrides::default();
    assert!(
        overrides
            .resolve(&global)
            .unwrap()
            .static_ignore_vary_cookie
    );
    overrides.static_ignore_vary_cookie = Some(false);
    assert!(
        !overrides
            .resolve(&global)
            .unwrap()
            .static_ignore_vary_cookie
    );
}
