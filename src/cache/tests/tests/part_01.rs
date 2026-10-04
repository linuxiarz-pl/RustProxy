    use super::*;
    use http_body_util::BodyExt;
    fn headers(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("cache-control", value.parse().unwrap());
        h
    }
    fn settings() -> Settings {
        Settings {
            enabled: true,
            ..Default::default()
        }
    }
    fn ticket(cache: &Cache, headers: &HeaderMap) -> Ticket {
        cache
            .ticket(1, "http", "example.test", "app", "/", headers)
            .unwrap()
    }
    #[test]
    fn ttl_safety_and_shared_directives() {
        let s = settings();
        for control in [
            "private, max-age=60",
            "no-store, max-age=60",
            "max-age=0",
            "max-age=invalid",
            "max-age=60,max-age=90",
            "public",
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
        assert!(plan(
            StatusCode::OK,
            &headers("max-age=60,s-maxage=0"),
            &s,
            Duration::ZERO
        )
        .is_none());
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
            request_policy(&Method::GET, &single_range, true, "/asset.bin", false, &settings()),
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
            request_policy(&Method::GET, &single_range, true, "/asset.bin", false, &settings()),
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
        assert_eq!(stale_mode(120, 60, 0, false, false, false, &unbounded), Some(false));
        assert_eq!(stale_mode(70, 60, 0, false, false, false, &bounded), Some(false));
        assert_eq!(stale_mode(80, 60, 0, false, false, false, &bounded), None);
        assert_eq!(stale_mode(70, 60, 30, false, false, false, &HeaderMap::new()), Some(true));
        assert_eq!(stale_mode(100, 60, 30, false, false, false, &HeaderMap::new()), None);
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
        assert!(!Revalidation { age: 91, ..base.clone() }.can_stale_if_error());
        assert!(!Revalidation { must_revalidate: true, ..base.clone() }.can_stale_if_error());
        assert!(!Revalidation { proxy_revalidate: true, ..base }.can_stale_if_error());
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
        let transformed = crate::transform::apply(
            response,
            "/data.json",
            &transform_settings,
            false,
        )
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

        let hit = cache.get(&ticket).expect("transformed representation should be cached");
        assert_eq!(hit.response.headers()["etag"], expected_etag);
        assert_eq!(
            hit.response.headers()["content-length"].to_str().unwrap(),
            first.len().to_string()
        );
        let second = hit.response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(second, first);
    }
