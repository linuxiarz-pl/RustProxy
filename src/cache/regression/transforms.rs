#[test]
fn transformed_plan_uses_transformed_content_length() {
    let s = settings();
    let origin = plan(
        StatusCode::OK,
        &{
            let mut h = headers("public, max-age=60");
            h.insert("content-length", HeaderValue::from_static("95"));
            h
        },
        &s,
        Duration::ZERO,
    )
    .unwrap();
    let transformed = plan(
        StatusCode::OK,
        &{
            let mut h = headers("public, max-age=60");
            h.insert("content-length", HeaderValue::from_static("76"));
            h
        },
        &s,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(origin.restrict(transformed).expected_length, Some(76));
}
#[tokio::test]
async fn transformed_representation_is_stored_and_reused() {
    let cache = Cache::new(1);
    let cache_settings = settings();
    let request_headers = HeaderMap::new();
    let ticket = ticket(&cache, &request_headers);
    let origin_body = br#"{ "message": "hello" }"#;
    let mut response = Response::new(Body::from(origin_body.as_slice()));
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static("public, max-age=60"),
    );
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static("application/json"));
    response.headers_mut().insert(
        "content-length",
        HeaderValue::from_str(&origin_body.len().to_string()).unwrap(),
    );
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_static("\"origin\""));
    let origin_plan = plan(
        StatusCode::OK,
        response.headers(),
        &cache_settings,
        Duration::ZERO,
    )
    .unwrap();
    let transform_settings = crate::transform::Settings {
        enabled: true,
        json: true,
        ..Default::default()
    };
    let transformed =
        crate::transform::apply(response, "/data.json", &transform_settings, false)
            .await
            .unwrap();
    let transformed_plan = plan(
        StatusCode::OK,
        transformed.headers(),
        &cache_settings,
        Duration::ZERO,
    )
    .unwrap();
    let expected_etag = transformed.headers()["etag"].clone();
    let wrapped = cache.wrap(
        transformed,
        ticket.clone(),
        origin_plan.restrict(transformed_plan),
        &cache_settings,
    );
    let first = wrapped.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&first[..], br#"{"message":"hello"}"#);

    let hit = cache
        .get(&ticket)
        .expect("transformed representation should be cached");
    assert_eq!(hit.response.headers()["etag"], expected_etag);
    assert_eq!(
        hit.response.headers()["content-length"].to_str().unwrap(),
        first.len().to_string()
    );
    let second = hit.response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(second, first);
}
#[tokio::test]
async fn every_enabled_transform_kind_can_fill_and_reuse_the_cached_representation() {
    let cases: [(&str, &str, &[u8], &str); 5] = [
        (
            "/app.js",
            "application/javascript",
            &b"const  value = 1;\n"[..],
            "javascript",
        ),
        (
            "/app.css",
            "text/css",
            &b"body { color: red; }\n"[..],
            "css",
        ),
        (
            "/page.html",
            "text/html",
            &b"<div><!-- drop --><b>x</b></div>"[..],
            "html",
        ),
        (
            "/icon.svg",
            "image/svg+xml",
            &b"<svg><!--drop--><path d=\"M0 0\"/></svg>"[..],
            "svg",
        ),
        (
            "/data.json",
            "application/json",
            &br#"{ "a": 1 }"#[..],
            "json",
        ),
    ];

    for (path, content_type, origin_body, kind) in cases {
        let cache = Cache::new(1);
        let cache_settings = settings();
        let request_headers = HeaderMap::new();
        let ticket = cache
            .ticket(1, "http", "example.test", "app", path, &request_headers)
            .unwrap();
        let mut response = Response::new(Body::from(origin_body));
        response.headers_mut().insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=60"),
        );
        response
            .headers_mut()
            .insert("content-type", HeaderValue::from_str(content_type).unwrap());
        response.headers_mut().insert(
            "content-length",
            HeaderValue::from_str(&origin_body.len().to_string()).unwrap(),
        );
        response
            .headers_mut()
            .insert("etag", HeaderValue::from_static("\"origin\""));
        let origin_plan = plan(
            StatusCode::OK,
            response.headers(),
            &cache_settings,
            Duration::ZERO,
        )
        .unwrap();

        let mut transform_settings = crate::transform::Settings {
            enabled: true,
            javascript: false,
            css: false,
            html: false,
            svg: false,
            json: false,
            ..Default::default()
        };
        match kind {
            "javascript" => transform_settings.javascript = true,
            "css" => transform_settings.css = true,
            "html" => transform_settings.html = true,
            "svg" => transform_settings.svg = true,
            "json" => transform_settings.json = true,
            _ => unreachable!(),
        }
        let transformed = crate::transform::apply(response, path, &transform_settings, false)
            .await
            .unwrap();
        let transformed_plan = plan(
            StatusCode::OK,
            transformed.headers(),
            &cache_settings,
            Duration::ZERO,
        )
        .unwrap();
        let expected_etag = transformed.headers()["etag"].clone();
        let expected_length = transformed.headers()["content-length"].clone();
        let wrapped = cache.wrap(
            transformed,
            ticket.clone(),
            origin_plan.restrict(transformed_plan),
            &cache_settings,
        );
        let first = wrapped.into_body().collect().await.unwrap().to_bytes();
        assert!(!first.is_empty(), "{kind}");
        assert_ne!(
            first.as_ref(),
            origin_body,
            "{kind} should change the chosen fixture"
        );

        let hit = cache
            .get(&ticket)
            .expect("transformed representation should be cached");
        assert_eq!(hit.response.headers()["etag"], expected_etag, "{kind}");
        assert_eq!(
            hit.response.headers()["content-length"],
            expected_length,
            "{kind}"
        );
        let second = hit.response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(second, first, "{kind}");
    }
}
#[tokio::test]
async fn transformed_client_conditionals_use_the_representation_etag_not_the_origin_etag() {
    let transform_settings = crate::transform::Settings {
        enabled: true,
        json: true,
        ..Default::default()
    };
    let body = br#"{ "a": 1 }"#;
    let mut response = Response::new(Body::from(Bytes::from_static(body)));
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static("application/json"));
    response.headers_mut().insert(
        "content-length",
        HeaderValue::from_str(&body.len().to_string()).unwrap(),
    );
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_static("\"origin\""));
    let response = crate::transform::apply(response, "/data.json", &transform_settings, false)
        .await
        .unwrap();
    let representation_etag = response.headers()["etag"].clone();
    assert_ne!(representation_etag, HeaderValue::from_static("\"origin\""));

    let mut request = HeaderMap::new();
    request.insert("if-none-match", representation_etag.clone());
    assert!(conditional_not_modified(&request, response.headers()));
    request.insert("if-none-match", HeaderValue::from_static("\"origin\""));
    assert!(!conditional_not_modified(&request, response.headers()));

    let validators = response
        .extensions()
        .get::<crate::transform::OriginValidators>()
        .unwrap();
    assert_eq!(validators.etag.as_ref().unwrap(), "\"origin\"");
}
#[tokio::test]
async fn transformed_etag_is_never_used_as_an_origin_validator() {
    let cache = Cache::new(1);
    let ticket = ticket(&cache, &HeaderMap::new());
    let settings = settings();
    let modified = HeaderValue::from_static("Mon, 26 Jan 2026 23:11:40 GMT");
    let public_etag = HeaderValue::from_static("\"rustproxy-deadbeef\"");
    let mut response_headers = headers("public, max-age=60");
    response_headers.insert("etag", public_etag.clone());
    response_headers.insert("last-modified", modified.clone());
    let plan = plan(StatusCode::OK, &response_headers, &settings, Duration::ZERO).unwrap();
    let mut response = Response::new(Body::from("transformed"));
    *response.headers_mut() = response_headers;
    response
        .extensions_mut()
        .insert(crate::transform::OriginValidators {
            etag: None,
            last_modified: Some(modified.clone()),
        });
    cache
        .wrap(response, ticket.clone(), plan, &settings)
        .into_body()
        .collect()
        .await
        .unwrap();

    let cached = cache.revalidation(&ticket).expect("stored response");
    assert!(cached.origin_etag.is_none());
    assert_eq!(cached.origin_last_modified.as_ref(), Some(&modified));
    let mut outbound = HeaderMap::new();
    assert!(cached.apply_validators(&mut outbound));
    assert!(!outbound.contains_key("if-none-match"));
    assert_eq!(outbound["if-modified-since"], modified);

    let mut client_conditional = HeaderMap::new();
    client_conditional.insert("if-none-match", public_etag.clone());
    assert!(cached.apply_validators(&mut client_conditional));
    assert!(!client_conditional.contains_key("if-none-match"));
    assert_eq!(client_conditional["if-modified-since"], modified);

    let mut validation = HeaderMap::new();
    validation.insert(
        "cache-control",
        HeaderValue::from_static("public, max-age=60"),
    );
    validation.insert("etag", HeaderValue::from_static("\"origin-new\""));
    validation.insert(
        "last-modified",
        HeaderValue::from_static("Mon, 26 Jan 2026 23:12:40 GMT"),
    );
    let merged = cached.merge_validation_headers(&validation);
    assert_eq!(merged["etag"], public_etag);
}
#[tokio::test]
async fn aged_transformed_css_remains_hot_and_visible_in_dashboard() {
    let cache = Cache::new(1);
    let settings = settings();
    let ticket = ticket(&cache, &HeaderMap::new());
    let original_body = b"body { color: red; margin: 0px; }";
    let mut upstream = Response::new(Body::from(Bytes::from_static(original_body)));
    *upstream.headers_mut() = headers("public, max-age=2592000");
    upstream.headers_mut().insert(
        "date",
        httpdate::fmt_http_date(SystemTime::now()).parse().unwrap(),
    );
    upstream
        .headers_mut()
        .insert("age", HeaderValue::from_static("1553483"));
    upstream
        .headers_mut()
        .insert("content-type", HeaderValue::from_static("text/css"));
    upstream.headers_mut().insert(
        "content-length",
        HeaderValue::from_str(&original_body.len().to_string()).unwrap(),
    );
    upstream
        .headers_mut()
        .insert("etag", HeaderValue::from_static("\"upstream\""));
    let origin_plan = plan(
        StatusCode::OK,
        upstream.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    let transformed = crate::transform::apply(
        upstream,
        "/theme.css",
        &crate::transform::Settings {
            enabled: true,
            css: true,
            ..Default::default()
        },
        false,
    )
    .await
    .unwrap();
    assert!(transformed
        .extensions()
        .get::<crate::transform::Applied>()
        .is_some());
    assert_eq!(transformed.headers()["age"], "1553483");
    let transformed_plan = plan(
        StatusCode::OK,
        transformed.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    let combined = origin_plan.restrict(transformed_plan);
    assert!(combined.remaining_ttl() > 86_000);
    let first = cache
        .wrap(transformed, ticket.clone(), combined, &settings)
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let hit = cache
        .get(&ticket)
        .expect("aged, fresh CSS should be cached after transform");
    assert!(hit.transformed);
    assert!(hit.remaining_ttl >= 86_000);
    assert!(
        hit.response.headers()["age"]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= 1553483
    );
    let second = hit.response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(first, second);
    let dash = cache.dashboard(None, 0, 10);
    assert_eq!(dash.matching_objects, 1);
    assert!(dash.objects[0].transformed);
    assert!(dash.objects[0].age_seconds >= 1_553_483);
    assert!(dash.objects[0].resident_age_seconds < 10);
    assert!(dash.objects[0].remaining_ttl_seconds >= 86_000);
    assert_eq!(dash.objects[0].hits, 1);
}
