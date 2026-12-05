#[test]
fn ttl_safety_and_shared_directives() {
    let s = settings();
    for control in [
        "private, max-age=60",
        "no-store, max-age=60",
        "max-age=invalid",
        "max-age=60,max-age=90",
        "must-understand, max-age=60",
        "max-age=\"60",
        "max-age=60\"",
        "public=invalid,max-age=60",
    ] {
        assert!(
            plan(StatusCode::OK, &headers(control), &s, Duration::ZERO).is_none(),
            "{control}"
        );
    }
    assert!(plan(
        StatusCode::OK,
        &headers("public,max-age=60"),
        &s,
        Duration::ZERO
    )
    .is_some());
    let mut revalidate_headers = headers("no-cache, max-age=60");
    revalidate_headers.insert("etag", HeaderValue::from_static("\"validator\""));
    let revalidate = plan(StatusCode::OK, &revalidate_headers, &s, Duration::ZERO)
        .expect("no-cache with a validator permits storage for validation");
    assert!(revalidate.requires_revalidation);
    assert!(plan(StatusCode::OK, &headers("no-cache"), &s, Duration::ZERO).is_none());
    let mut validator_only = headers("no-cache");
    validator_only.insert("etag", HeaderValue::from_static("\"validator\""));
    assert!(plan(StatusCode::OK, &validator_only, &s, Duration::ZERO).is_some());
    let shared = plan(
        StatusCode::OK,
        &headers("public, max-age=600, s-maxage=30"),
        &s,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(shared.ttl, 30);
    let mut h = headers("max-age=60");
    h.insert("age", "61".parse().unwrap());
    assert!(plan(StatusCode::OK, &h, &s, Duration::ZERO).is_some());
    h.remove("age");
    h.insert("set-cookie", "session=secret".parse().unwrap());
    assert!(plan(StatusCode::OK, &h, &s, Duration::ZERO).is_none());
}
#[tokio::test]
async fn zero_freshness_is_retained_but_never_served_as_an_unconditional_hit() {
    for control in ["max-age=0", "public", "max-age=60,s-maxage=0"] {
        let cache = Cache::new(1);
        let settings = settings();
        let ticket = ticket(&cache, &HeaderMap::new());
        let mut response = Response::new(Body::from("zero-freshness"));
        *response.headers_mut() = headers(control);
        let plan = plan(
            StatusCode::OK,
            response.headers(),
            &settings,
            Duration::ZERO,
        )
        .expect("valid zero freshness is distinct from a no-store response");
        assert_eq!(plan.ttl, 0, "{control}");
        cache
            .wrap(response, ticket.clone(), plan, &settings)
            .into_body()
            .collect()
            .await
            .unwrap();
        assert_eq!(cache.view().entries, 1, "{control}");
        assert!(
            cache.get(&ticket).is_none(),
            "zero-TTL {control} cannot be an unconditional HIT"
        );
    }
}
#[test]
fn request_policy_uses_conditional_cache_and_revalidation() {
    for name in [
        "authorization",
        "cookie",
        "if-match",
        "if-unmodified-since",
        "upgrade",
    ] {
        let mut h = HeaderMap::new();
        h.insert(
            http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            "value".parse().unwrap(),
        );
        assert!(
            !request_cacheable(&Method::GET, &h, true, "/", false, &settings()),
            "{name}"
        );
    }
    for name in ["if-none-match", "if-modified-since"] {
        let mut h = HeaderMap::new();
        h.insert(
            http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            "value".parse().unwrap(),
        );
        assert!(
            request_cacheable(&Method::GET, &h, true, "/", false, &settings()),
            "{name}"
        );
    }
    for (value, reason) in [
        ("no-cache", "request_no_cache"),
        ("max-age=0", "request_max_age"),
    ] {
        let h = headers(value);
        assert_eq!(
            request_policy(&Method::GET, &h, true, "/", false, &settings()),
            RequestPolicy::Revalidate(reason)
        );
    }
    let min_fresh = headers("min-fresh=1");
    assert_eq!(
        request_policy(&Method::GET, &min_fresh, true, "/", false, &settings()),
        RequestPolicy::Use
    );
    let immutable = headers("immutable");
    assert_eq!(
        request_policy(&Method::GET, &immutable, true, "/", false, &settings()),
        RequestPolicy::Use
    );
    let h = headers("no-store");
    assert_eq!(
        request_policy(&Method::GET, &h, true, "/", false, &settings()),
        RequestPolicy::Bypass("request_no_store")
    );
    let mut pragma = HeaderMap::new();
    pragma.insert("pragma", HeaderValue::from_static("no-cache"));
    assert_eq!(
        request_policy(&Method::GET, &pragma, true, "/", false, &settings()),
        RequestPolicy::Revalidate("request_pragma_no_cache")
    );
    assert!(!request_cacheable(
        &Method::POST,
        &HeaderMap::new(),
        true,
        "/",
        false,
        &settings()
    ));
    assert!(!request_cacheable(
        &Method::GET,
        &HeaderMap::new(),
        false,
        "/",
        false,
        &settings()
    ));
    assert!(request_cacheable(
        &Method::GET,
        &HeaderMap::new(),
        true,
        "/",
        false,
        &settings()
    ));
    assert!(request_cacheable(
        &Method::HEAD,
        &HeaderMap::new(),
        true,
        "/",
        false,
        &settings()
    ));
    let mut single_range = HeaderMap::new();
    single_range.insert("range", HeaderValue::from_static("bytes=0-3"));
    assert_eq!(
        request_policy(
            &Method::GET,
            &single_range,
            true,
            "/asset.bin",
            false,
            &settings()
        ),
        RequestPolicy::Use
    );
    assert!(request_cacheable(
        &Method::GET,
        &single_range,
        true,
        "/asset.bin",
        false,
        &settings()
    ));
    single_range.insert("range", HeaderValue::from_static("bytes=0-3,7-9"));
    assert_eq!(
        request_policy(
            &Method::GET,
            &single_range,
            true,
            "/asset.bin",
            false,
            &settings()
        ),
        RequestPolicy::Bypass("request_range_unsupported")
    );
}
#[test]
fn rfc5861_windows_and_revalidation_flags_are_separate_metadata() {
    let s = settings();
    let plan = plan(
        StatusCode::OK,
        &headers("public, max-age=60, stale-while-revalidate=30, stale-if-error=90, must-revalidate, proxy-revalidate"),
        &s,
        Duration::ZERO,
    )
    .expect("revalidation flags must not prevent storage");
    assert_eq!(plan.ttl, 60);
    assert_eq!(plan.stale_while_revalidate, 30);
    assert_eq!(plan.stale_if_error, 90);
    assert!(plan.must_revalidate);
    assert!(plan.proxy_revalidate);
}
#[test]
fn request_max_stale_is_bounded_and_respects_revalidation_flags() {
    let unbounded = headers("max-stale");
    let bounded = headers("max-stale=15");
    assert_eq!(
        stale_mode(120, 60, 0, false, false, false, &unbounded),
        Some(false)
    );
    assert_eq!(
        stale_mode(70, 60, 0, false, false, false, &bounded),
        Some(false)
    );
    assert_eq!(stale_mode(80, 60, 0, false, false, false, &bounded), None);
    assert_eq!(
        stale_mode(70, 60, 30, false, false, false, &HeaderMap::new()),
        Some(true)
    );
    assert_eq!(
        stale_mode(100, 60, 30, false, false, false, &HeaderMap::new()),
        None
    );
    assert_eq!(stale_mode(70, 60, 30, true, false, false, &unbounded), None);
    assert_eq!(stale_mode(70, 60, 30, false, true, false, &unbounded), None);
}
#[test]
fn cache_state_distinguishes_fresh_stale_and_expired() {
    let none = HeaderMap::new();
    assert_eq!(
        cache_state(30, 60, 20, false, false, false, &none),
        CacheState::Fresh
    );
    assert_eq!(
        cache_state(70, 60, 20, false, false, false, &none),
        CacheState::StaleButServable {
            background_revalidate: true
        }
    );
    assert_eq!(
        cache_state(90, 60, 20, false, false, false, &none),
        CacheState::Expired
    );
}
#[test]
fn stale_if_error_is_only_available_inside_its_window() {
    let base = Revalidation {
        headers: HeaderMap::new(),
        body: Bytes::from_static(b"body"),
        body_allocated: 4,
        _transient_leases: Vec::new(),
        hits: 0,
        transformed: false,
        storage_key: [0; 32],
        resident_age_at_lookup: Duration::ZERO,
        skip_compression: false,
        reusable_without_validation: false,
        age: 75,
        ttl: 60,
        stale_if_error: 30,
        must_revalidate: false,
        proxy_revalidate: false,
        origin_etag: None,
        origin_last_modified: None,
    };
    assert!(base.can_stale_if_error());
    assert!(!Revalidation {
        age: 91,
        ..base.clone()
    }
    .can_stale_if_error());
    assert!(!Revalidation {
        must_revalidate: true,
        ..base.clone()
    }
    .can_stale_if_error());
    assert!(!Revalidation {
        proxy_revalidate: true,
        ..base
    }
    .can_stale_if_error());
}
#[test]
fn freshness_expiry_does_not_force_physical_eviction() {
    assert_eq!(retention_deadline(60, 0, 0, false), u64::MAX);
    assert_eq!(retention_deadline(60, 30, 0, false), u64::MAX);
    assert_eq!(retention_deadline(60, 0, 45, false), u64::MAX);
    assert_eq!(retention_deadline(60, 0, 0, true), u64::MAX);
}
#[test]
fn request_max_age_only_revalidates_when_cached_age_exceeds_limit() {
    let fresh = headers("max-age=30");
    assert!(request_freshness_allows(10, 60, &fresh));
    assert!(!request_freshness_allows(31, 60, &fresh));
    assert_eq!(
        request_policy(&Method::GET, &fresh, true, "/", false, &settings()),
        RequestPolicy::Use
    );
    let zero = headers("max-age=0");
    assert_eq!(
        request_policy(&Method::GET, &zero, true, "/", false, &settings()),
        RequestPolicy::Revalidate("request_max_age")
    );
    let constrained_stale = headers("max-age=30, max-stale");
    assert_eq!(
        stale_mode(70, 60, 0, false, false, false, &constrained_stale),
        None
    );
}
#[test]
fn duplicate_and_argument_immutable_do_not_invalidate_cache_control() {
    let duplicate = headers("public, max-age=60, immutable, immutable");
    assert!(plan(StatusCode::OK, &duplicate, &settings(), Duration::ZERO).is_some());
    let argument = headers("public, max-age=60, immutable=ignored");
    assert!(plan(StatusCode::OK, &argument, &settings(), Duration::ZERO).is_some());
}
#[test]
fn no_transform_does_not_disable_shared_storage() {
    let protected = headers("public, max-age=60, no-transform");
    assert!(plan(StatusCode::OK, &protected, &settings(), Duration::ZERO).is_some());
}
#[test]
fn conditional_hit_uses_weak_etag_and_last_modified() {
    let mut response = HeaderMap::new();
    response.insert("etag", HeaderValue::from_static("W/\"abc\""));
    response.insert(
        "last-modified",
        HeaderValue::from_static("Mon, 26 Jan 2026 23:11:40 GMT"),
    );
    let mut request = HeaderMap::new();
    request.insert("if-none-match", HeaderValue::from_static("\"abc\""));
    assert!(conditional_not_modified(&request, &response));
    request.insert("if-none-match", HeaderValue::from_static("\"other\""));
    assert!(!conditional_not_modified(&request, &response));
    request.remove("if-none-match");
    request.insert(
        "if-modified-since",
        HeaderValue::from_static("Tue, 27 Jan 2026 00:00:00 GMT"),
    );
    assert!(conditional_not_modified(&request, &response));
}
#[test]
fn query_strings_remain_distinct_and_bypass_query_is_only_a_request_policy() {
    let cache = Cache::new(1);
    let headers = HeaderMap::new();
    let v1 = cache
        .ticket(1, "http", "example.test", "app", "/file.css?v=1", &headers)
        .unwrap();
    let v2 = cache
        .ticket(1, "http", "example.test", "app", "/file.css?v=2", &headers)
        .unwrap();
    let flag = cache
        .ticket(1, "http", "example.test", "app", "/file.css?F", &headers)
        .unwrap();
    assert_ne!(v1.key, v2.key);
    assert_ne!(v1.key, flag.key);
    assert_ne!(v2.key, flag.key);

    let mut cache_settings = settings();
    assert_eq!(
        request_policy(
            &Method::GET,
            &headers,
            true,
            "/file.css",
            true,
            &cache_settings,
        ),
        RequestPolicy::Use
    );
    cache_settings.bypass_query = true;
    assert_eq!(
        request_policy(
            &Method::GET,
            &headers,
            true,
            "/file.css",
            true,
            &cache_settings,
        ),
        RequestPolicy::Bypass("query_excluded")
    );
}
#[test]
fn revalidation_only_reuses_matching_client_validator() {
    let cached = Revalidation {
        headers: {
            let mut h = HeaderMap::new();
            h.insert("etag", HeaderValue::from_static("W/\"origin\""));
            h.insert(
                "last-modified",
                HeaderValue::from_static("Mon, 26 Jan 2026 23:11:40 GMT"),
            );
            h
        },
        body: Bytes::from_static(b"body"),
        body_allocated: 4,
        _transient_leases: Vec::new(),
        hits: 0,
        transformed: false,
        storage_key: [0; 32],
        resident_age_at_lookup: Duration::ZERO,
        skip_compression: false,
        reusable_without_validation: false,
        age: 61,
        ttl: 60,
        stale_if_error: 30,
        must_revalidate: false,
        proxy_revalidate: false,
        origin_etag: Some(HeaderValue::from_static("W/\"origin\"")),
        origin_last_modified: Some(HeaderValue::from_static("Mon, 26 Jan 2026 23:11:40 GMT")),
    };
    let mut matching = HeaderMap::new();
    matching.insert("if-none-match", HeaderValue::from_static("\"origin\""));
    assert!(cached.apply_validators(&mut matching));
    let mut other = HeaderMap::new();
    other.insert("if-none-match", HeaderValue::from_static("\"other\""));
    assert!(!cached.apply_validators(&mut other));
    assert_eq!(other["if-none-match"], "\"other\"");
    let mut empty = HeaderMap::new();
    assert!(cached.apply_validators(&mut empty));
    assert_eq!(empty["if-none-match"], "W/\"origin\"");
}
#[tokio::test]
async fn max_stale_can_reuse_an_object_after_normal_ttl_expiry() {
    let cache = Cache::new(1);
    let s = settings();
    let initial = ticket(&cache, &HeaderMap::new());
    let response_headers = headers("public, max-age=1");
    let p = plan(StatusCode::OK, &response_headers, &s, Duration::ZERO).unwrap();
    let mut response = Response::new(Body::from("stale-payload"));
    *response.headers_mut() = response_headers;
    cache
        .wrap(response, initial.clone(), p, &s)
        .into_body()
        .collect()
        .await
        .unwrap();
    {
        let mut store = cache.store.lock().unwrap();
        let entry = store.entries.values_mut().next().expect("stored object");
        entry.received = Instant::now() - Duration::from_secs(2);
    }
    assert!(
        cache.get(&initial).is_none(),
        "normal request must not receive stale data"
    );
    assert_eq!(
        cache.view().entries,
        1,
        "freshness expiry must not physically evict the object"
    );

    let stale = ticket(&cache, &headers("max-stale"));
    let hit = cache
        .get(&stale)
        .expect("explicit max-stale may reuse retained stale data");
    assert!(hit.stale);
    assert_eq!(
        hit.response.into_body().collect().await.unwrap().to_bytes(),
        Bytes::from_static(b"stale-payload")
    );
}
#[tokio::test]
async fn response_no_cache_is_stored_only_for_validation() {
    let cache = Cache::new(1);
    let t = ticket(&cache, &HeaderMap::new());
    let s = settings();
    let mut h = headers("no-cache");
    h.insert("etag", HeaderValue::from_static("\"origin\""));
    let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
    assert!(p.requires_revalidation);
    let mut response = Response::new(Body::from("payload"));
    *response.headers_mut() = h;
    cache
        .wrap(response, t.clone(), p, &s)
        .into_body()
        .collect()
        .await
        .unwrap();
    assert!(
        cache.get(&t).is_none(),
        "no-cache must not be reused without validation"
    );
    let candidate = cache.revalidation(&t).expect("stored validator/body");
    assert!(!candidate.reusable_without_validation());
    let mut validation = HeaderMap::new();
    validation.insert("cache-control", HeaderValue::from_static("no-cache"));
    validation.insert("etag", HeaderValue::from_static("\"origin\""));
    let hits_before = cache.view().hits;
    assert!(cache.publish_background_revalidated(
        t.clone(),
        &candidate,
        candidate.merge_validation_headers(&validation),
        &validation,
        &s,
        Duration::ZERO,
    ));
    assert_eq!(
        cache.view().hits,
        hits_before,
        "background 304 is not a client hit"
    );
    let candidate = cache.revalidation(&t).expect("background-validated body");
    let merged = candidate.merge_validation_headers(&validation);
    let hit = cache
        .publish_revalidated(
            t.clone(),
            &candidate,
            merged,
            &validation,
            &s,
            Duration::ZERO,
        )
        .expect("validated body can be delivered");
    assert_eq!(cache.view().hits, hits_before + 1);
    assert_eq!(
        hit.response.into_body().collect().await.unwrap().to_bytes(),
        Bytes::from_static(b"payload")
    );
    assert!(
        cache.get(&t).is_none(),
        "stored no-cache response still requires validation next time"
    );
}
#[tokio::test]
async fn response_overrides_survive_foreground_revalidation() {
    let cache = Cache::new(1);
    let t = ticket(&cache, &HeaderMap::new());
    let s = settings();
    let mut h = headers("public, max-age=600");
    h.insert("etag", HeaderValue::from_static("\"origin\""));
    let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
    let mut response = Response::new(Body::from("payload"));
    *response.headers_mut() = h;
    cache
        .wrap(response, t.clone(), p, &s)
        .into_body()
        .collect()
        .await
        .unwrap();
    let cached = cache.revalidation(&t).expect("cached validator/body");
    let validation = headers("public, max-age=600");
    let overrides = ResponseOverrides {
        ttl: Some(17),
        grace: Some(9),
        ..ResponseOverrides::NONE
    };
    let hit = cache
        .publish_revalidated_with(
            t.clone(),
            &cached,
            cached.merge_validation_headers(&validation),
            &validation,
            &s,
            Duration::ZERO,
            &overrides,
        )
        .expect("validated body");
    assert_eq!(hit.remaining_ttl, 17);
    {
        let store = cache.store.lock().unwrap();
        let entry = store.entries.values().next().unwrap();
        assert_eq!(entry.ttl, 17);
        assert_eq!(entry.stale_while_revalidate, 9);
    }
    let no_store = ResponseOverrides {
        no_store: true,
        ..overrides
    };
    assert!(
        cache
            .publish_revalidated_with(
                t,
                &cached,
                cached.merge_validation_headers(&validation),
                &validation,
                &s,
                Duration::ZERO,
                &no_store,
            )
            .is_none(),
        "no_store must prevent publishing a 304 refresh"
    );
}
#[tokio::test]
async fn resident_age_survives_successful_revalidation() {
    let cache = Cache::new(1);
    let t = ticket(&cache, &HeaderMap::new());
    let s = settings();
    let mut h = headers("no-cache");
    h.insert("etag", HeaderValue::from_static("\"origin\""));
    let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
    let mut response = Response::new(Body::from("payload"));
    *response.headers_mut() = h;
    cache
        .wrap(response, t.clone(), p, &s)
        .into_body()
        .collect()
        .await
        .unwrap();
    {
        let mut store = cache.store.lock().unwrap();
        let entry = store.entries.values_mut().next().expect("stored object");
        entry.resident_age_base = Duration::from_secs(30);
        entry.resident_since = Instant::now();
    }
    let candidate = cache.revalidation(&t).expect("revalidation candidate");
    assert!(candidate.resident_age_at_lookup >= Duration::from_secs(30));
    let mut validation = HeaderMap::new();
    validation.insert(
        "cache-control",
        HeaderValue::from_static("public, max-age=60"),
    );
    validation.insert("etag", HeaderValue::from_static("\"origin\""));
    let merged = candidate.merge_validation_headers(&validation);
    let hit = cache
        .publish_revalidated(
            t,
            &candidate,
            merged,
            &validation,
            &s,
            Duration::from_secs(2),
        )
        .expect("validated object");
    assert!(hit.resident_age_seconds >= 32);
}
#[test]
fn age_uses_corrected_received_age_plus_response_delay_without_rounding_up() {
    let settings = settings();
    let mut h = headers("max-age=120");
    h.insert(
        "date",
        httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(10))
            .parse()
            .unwrap(),
    );
    h.insert("age", HeaderValue::from_static("3"));
    let age_plan = plan(StatusCode::OK, &h, &settings, Duration::from_millis(250)).unwrap();
    assert!(age_plan.initial_age >= Duration::from_secs(10));
    assert!(age_plan.initial_age < Duration::from_secs(12));
    let fresh = plan(
        StatusCode::OK,
        &headers("max-age=60"),
        &settings,
        Duration::from_millis(250),
    )
    .unwrap();
    assert_eq!(fresh.initial_age.as_secs(), 0);
}
#[test]
fn aged_upstream_freshness_caps_remaining_not_total_age() {
    let settings = settings();
    let mut headers = headers("public, max-age=2592000");
    headers.insert(
        "date",
        httpdate::fmt_http_date(SystemTime::now()).parse().unwrap(),
    );
    headers.insert("age", HeaderValue::from_static("1553483"));
    headers.insert("etag", HeaderValue::from_static("\"origin-etag\""));
    let original = plan(StatusCode::OK, &headers, &settings, Duration::ZERO).unwrap();
    assert_eq!(original.initial_age.as_secs(), 1553483);
    assert_eq!(original.remaining_ttl(), settings.max_ttl_seconds);
    assert_eq!(original.ttl, 1553483 + settings.max_ttl_seconds);

    headers.insert("age", HeaderValue::from_static("2591990"));
    let almost_expired = plan(StatusCode::OK, &headers, &settings, Duration::ZERO).unwrap();
    assert_eq!(almost_expired.remaining_ttl(), 10);
    headers.insert("age", HeaderValue::from_static("2592010"));
    assert_eq!(
        plan(StatusCode::OK, &headers, &settings, Duration::ZERO)
            .unwrap()
            .remaining_ttl(),
        0
    );
    headers.insert(
        "cache-control",
        HeaderValue::from_static("public, no-cache, max-age=2592000"),
    );
    assert!(
        plan(StatusCode::OK, &headers, &settings, Duration::ZERO)
            .unwrap()
            .requires_revalidation
    );
    headers.insert(
        "cache-control",
        HeaderValue::from_static("private, max-age=2592000"),
    );
    assert!(plan(StatusCode::OK, &headers, &settings, Duration::ZERO).is_none());
}
#[test]
fn age_uses_rfc9111_max_of_apparent_and_corrected_age() {
    let s = settings();
    let mut h = headers("public, max-age=3600");
    h.insert(
        "date",
        httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(10))
            .parse()
            .unwrap(),
    );
    h.insert("age", HeaderValue::from_static("3"));
    let p = plan(StatusCode::OK, &h, &s, Duration::from_secs(2)).unwrap();
    assert!(p.initial_age < Duration::from_secs(12));
    assert!(p.initial_age >= Duration::from_secs(10));
    h.insert("age", HeaderValue::from_static("40"));
    let p = plan(StatusCode::OK, &h, &s, Duration::from_secs(2)).unwrap();
    assert_eq!(p.initial_age.as_secs(), 42);
}
#[tokio::test]
async fn only_if_cached_can_reuse_a_normal_get() {
    let cache = Cache::new(1);
    let plain = HeaderMap::new();
    fill(&cache, ticket(&cache, &plain), "payload", &settings()).await;
    let only = headers("only-if-cached");
    assert!(request_cacheable(
        &Method::GET,
        &only,
        true,
        "/",
        false,
        &settings()
    ));
    assert!(only_if_cached(&only));
    assert!(cache.get(&ticket(&cache, &only)).is_some());
}
