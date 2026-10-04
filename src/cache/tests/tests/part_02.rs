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
                &b"<div><!--drop--><b>x</b></div>"[..],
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
            response.headers_mut().insert(
                "content-type",
                HeaderValue::from_str(content_type).unwrap(),
            );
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
            let transformed = crate::transform::apply(
                response,
                path,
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
            let expected_length = transformed.headers()["content-length"].clone();
            let wrapped = cache.wrap(
                transformed,
                ticket.clone(),
                origin_plan.restrict(transformed_plan),
                &cache_settings,
            );
            let first = wrapped.into_body().collect().await.unwrap().to_bytes();
            assert!(!first.is_empty(), "{kind}");
            assert_ne!(first.as_ref(), origin_body, "{kind} should change the chosen fixture");

            let hit = cache.get(&ticket).expect("transformed representation should be cached");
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

    #[tokio::test]
    async fn transformed_client_conditionals_use_the_representation_etag_not_the_origin_etag() {
        let transform_settings = crate::transform::Settings {
            enabled: true,
            json: true,
            ..Default::default()
        };
        let body = br#"{ "a": 1 }"#;
        let mut response = Response::new(Body::from(body.as_slice()));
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

    #[test]
    fn cache_key_separates_frontend_scheme() {
        let cache = Cache::new(1);
        let headers = HeaderMap::new();
        let http = cache
            .ticket(1, "http", "example.test", "app", "/asset", &headers)
            .unwrap();
        let https = cache
            .ticket(1, "https", "example.test", "app", "/asset", &headers)
            .unwrap();
        assert_ne!(http.key, https.key);
    }

    #[test]
    fn cache_key_ignores_revalidation_headers() {
        let cache = Cache::new(1);
        let base = ticket(&cache, &HeaderMap::new());
        for (name, value) in [
            ("cache-control", "no-cache"),
            ("pragma", "no-cache"),
            ("if-none-match", "\"origin\""),
            ("if-modified-since", "Mon, 26 Jan 2026 23:11:40 GMT"),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
            assert_eq!(base.key, ticket(&cache, &headers).key, "{name}");
        }
    }
    #[test]
    fn cache_memory_defaults_are_bounded_and_sane() {
        let s = Settings::default();
        assert_eq!(s.memory_preset, None);
        assert_eq!(s.cold_preset, None);
        assert_eq!(s.max_bytes, 256 * 1024 * 1024);
        assert_eq!(s.max_object_bytes, 16 * 1024 * 1024);
        assert_eq!(s.transient_max_bytes, 64 * 1024 * 1024);
        assert_eq!(s.cold_queue_max_bytes, 32 * 1024 * 1024);
        assert_eq!(s.hot_eviction_max_objects, 64);
        assert!(s.validate().is_ok());
        assert!(Cache::fill_headroom_bytes(8 * 1024 * 1024) <= 128 * 1024);
        assert!(Cache::fill_headroom_bytes(s.max_bytes) <= 1024 * 1024);
    }

    #[test]
    fn cache_preset_intent_round_trips_with_configuration() {
        let mut settings = Settings::default();
        settings.memory_preset = Some(MemoryPreset::Recommended);
        settings.cold_preset = Some(ColdPreset::Recommended);
        let encoded = serde_json::to_value(&settings).unwrap();
        assert_eq!(encoded["memory_preset"], "recommended");
        assert_eq!(encoded["cold_preset"], "recommended");
        let decoded: Settings = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.memory_preset, Some(MemoryPreset::Recommended));
        assert_eq!(decoded.cold_preset, Some(ColdPreset::Recommended));
    }

    #[test]
    fn transient_budget_is_hard_and_released_with_lease() {
        let cache = Cache::new(1);
        let mut s = Settings::default();
        s.transient_max_bytes = 128 * 1024;
        s.cold_queue_max_bytes = 64 * 1024;
        let first = cache.try_reserve_transient(96 * 1024, &s).expect("first reservation");
        assert!(cache.try_reserve_transient(40 * 1024, &s).is_none());
        assert_eq!(cache.view().transient_bytes, 96 * 1024);
        drop(first);
        assert_eq!(cache.view().transient_bytes, 0);
        assert!(cache.try_reserve_transient(128 * 1024, &s).is_some());
    }

    #[test]
    fn cold_queue_budget_cannot_exceed_transient_budget() {
        let mut s = Settings::default();
        s.transient_max_bytes = 8 * 1024 * 1024;
        s.cold_queue_max_bytes = 16 * 1024 * 1024;
        assert!(s.validate().is_err());
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn cache_limits_allow_explicit_multi_gibibyte_budgets() {
        let mut s = Settings::default();
        s.max_bytes = 4usize * 1024 * 1024 * 1024;
        s.max_object_bytes = 2usize * 1024 * 1024 * 1024;
        s.transient_max_bytes = 512usize * 1024 * 1024;
        s.cold_queue_max_bytes = 256usize * 1024 * 1024;
        assert!(s.validate().is_ok());
        s.max_object_bytes = s.max_bytes.saturating_add(1);
        assert!(s.validate().is_err());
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
            origin_last_modified: Some(HeaderValue::from_static(
                "Mon, 26 Jan 2026 23:11:40 GMT",
            )),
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
    async fn transformed_etag_is_never_used_as_an_origin_validator() {
        let cache = Cache::new(1);
        let ticket = ticket(&cache, &HeaderMap::new());
        let settings = settings();
        let modified = HeaderValue::from_static("Mon, 26 Jan 2026 23:11:40 GMT");
        let public_etag = HeaderValue::from_static("\"rustproxy-deadbeef\"");
        let mut response_headers = headers("public, max-age=60");
        response_headers.insert("etag", public_etag.clone());
        response_headers.insert("last-modified", modified.clone());
        let plan = plan(
            StatusCode::OK,
            &response_headers,
            &settings,
            Duration::ZERO,
        )
        .unwrap();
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
        validation.insert("cache-control", HeaderValue::from_static("public, max-age=60"));
        validation.insert("etag", HeaderValue::from_static("\"origin-new\""));
        validation.insert("last-modified", HeaderValue::from_static("Mon, 26 Jan 2026 23:12:40 GMT"));
        let merged = cached.merge_validation_headers(&validation);
        assert_eq!(merged["etag"], public_etag);
    }
