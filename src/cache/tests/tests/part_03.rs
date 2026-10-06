    #[tokio::test]
    async fn vary_selects_variants_without_fragmenting_the_primary_hash() {
        let cache = Cache::new(1);
        let s = settings();
        let mut en = HeaderMap::new();
        en.insert("accept-language", "en".parse().unwrap());
        let mut pl = en.clone();
        pl.insert("accept-language", "pl".parse().unwrap());
        let en_ticket = ticket(&cache, &en);
        let pl_ticket = ticket(&cache, &pl);
        assert_eq!(en_ticket.key, pl_ticket.key);

        let mut h = headers("max-age=60");
        h.insert("vary", HeaderValue::from_static("Accept-Language"));
        let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
        let mut response = Response::new(Body::from("hello"));
        *response.headers_mut() = h.clone();
        cache
            .wrap(response, en_ticket.clone(), p, &s)
            .into_body()
            .collect()
            .await
            .unwrap();
        assert!(cache.get(&en_ticket).is_some());
        assert!(cache.get(&pl_ticket).is_none());

        let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
        let mut response = Response::new(Body::from("czesc"));
        *response.headers_mut() = h;
        cache
            .wrap(response, pl_ticket.clone(), p, &s)
            .into_body()
            .collect()
            .await
            .unwrap();
        let en_hit = cache.get(&en_ticket).expect("English Vary variant");
        let pl_hit = cache.get(&pl_ticket).expect("Polish Vary variant");
        assert_eq!(
            en_hit
                .response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
            Bytes::from_static(b"hello")
        );
        assert_eq!(
            pl_hit
                .response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
            Bytes::from_static(b"czesc")
        );

        let mut star = headers("max-age=60");
        star.insert("vary", HeaderValue::from_static("*"));
        assert!(plan(StatusCode::OK, &star, &s, Duration::ZERO).is_none());
        for vary in [
            "x-request-id",
            "cache-control",
            "pragma",
            "if-none-match",
            "if-modified-since",
        ] {
            let mut h = headers("max-age=60");
            h.insert("vary", vary.parse().unwrap());
            assert!(
                plan(StatusCode::OK, &h, &s, Duration::ZERO).is_some(),
                "valid Vary field must remain cacheable: {vary}"
            );
        }
    }
    #[tokio::test]
    async fn canonical_identity_drops_accept_encoding_as_a_cache_variant() {
        let cache = Cache::new(1);
        let s = settings();
        let mut gzip = HeaderMap::new();
        gzip.insert("accept-encoding", HeaderValue::from_static("gzip"));
        let mut brotli = HeaderMap::new();
        brotli.insert("accept-encoding", HeaderValue::from_static("br"));
        let gzip_ticket = ticket(&cache, &gzip);
        let brotli_ticket = ticket(&cache, &brotli);

        let mut origin_headers = headers("public, max-age=60");
        origin_headers.insert("vary", HeaderValue::from_static("Accept-Encoding"));
        origin_headers.insert("content-length", HeaderValue::from_static("7"));
        let origin_plan = plan(StatusCode::OK, &origin_headers, &s, Duration::ZERO)
            .expect("origin plan");

        let mut transformed_headers = headers("public, max-age=60");
        transformed_headers.insert("content-length", HeaderValue::from_static("7"));
        let transformed_plan = plan(
            StatusCode::OK,
            &transformed_headers,
            &s,
            Duration::ZERO,
        )
        .expect("transformed plan");
        let cache_plan = origin_plan
            .without_vary("accept-encoding")
            .restrict(transformed_plan);
        assert!(cache_plan.vary.is_empty());

        let mut response = Response::new(Body::from("payload"));
        *response.headers_mut() = transformed_headers;
        cache
            .wrap(response, gzip_ticket.clone(), cache_plan, &s)
            .into_body()
            .collect()
            .await
            .unwrap();

        let hit = cache
            .get(&brotli_ticket)
            .expect("canonical identity must be shared across client encodings");
        assert_eq!(
            hit.response.into_body().collect().await.unwrap().to_bytes(),
            Bytes::from_static(b"payload")
        );
    }

    #[tokio::test]
    async fn canonical_identity_preserves_non_encoding_vary_dimensions() {
        let cache = Cache::new(1);
        let s = settings();
        let mut light = HeaderMap::new();
        light.insert("accept-encoding", HeaderValue::from_static("gzip"));
        light.insert("x-theme", HeaderValue::from_static("light"));
        let mut dark = HeaderMap::new();
        dark.insert("accept-encoding", HeaderValue::from_static("br"));
        dark.insert("x-theme", HeaderValue::from_static("dark"));

        let mut origin_headers = headers("public, max-age=60");
        origin_headers.insert(
            "vary",
            HeaderValue::from_static("Accept-Encoding, X-Theme"),
        );
        let origin_plan = plan(StatusCode::OK, &origin_headers, &s, Duration::ZERO)
            .expect("origin plan");
        let mut transformed_headers = headers("public, max-age=60");
        transformed_headers.insert("vary", HeaderValue::from_static("X-Theme"));
        let transformed_plan = plan(
            StatusCode::OK,
            &transformed_headers,
            &s,
            Duration::ZERO,
        )
        .expect("transformed plan");
        let cache_plan = origin_plan
            .without_vary("accept-encoding")
            .restrict(transformed_plan);
        assert_eq!(cache_plan.vary, vec!["x-theme".to_owned()]);

        let mut response = Response::new(Body::from("light"));
        *response.headers_mut() = transformed_headers;
        cache
            .wrap(response, ticket(&cache, &light), cache_plan, &s)
            .into_body()
            .collect()
            .await
            .unwrap();
        assert!(cache.get(&ticket(&cache, &light)).is_some());
        assert!(cache.get(&ticket(&cache, &dark)).is_none());
    }

    #[tokio::test]
    async fn vary_schema_change_removes_incompatible_fallbacks() {
        let cache = Cache::new(1);
        let s = settings();
        let mut en = HeaderMap::new();
        en.insert("accept-language", HeaderValue::from_static("en"));
        let mut pl = HeaderMap::new();
        pl.insert("accept-language", HeaderValue::from_static("pl"));
        let en_ticket = ticket(&cache, &en);
        let pl_ticket = ticket(&cache, &pl);

        fill(&cache, en_ticket.clone(), "shared-old", &s).await;
        assert!(cache.get(&pl_ticket).is_some());

        let mut varied_headers = headers("max-age=60");
        varied_headers.insert("vary", HeaderValue::from_static("Accept-Language"));
        let varied_plan = plan(StatusCode::OK, &varied_headers, &s, Duration::ZERO).unwrap();
        let mut varied = Response::new(Body::from("english-new"));
        *varied.headers_mut() = varied_headers;
        cache
            .wrap(varied, en_ticket.clone(), varied_plan, &s)
            .into_body()
            .collect()
            .await
            .unwrap();
        assert!(cache.get(&en_ticket).is_some());
        assert!(
            cache.get(&pl_ticket).is_none(),
            "an older no-Vary object must not shadow a newer Vary schema"
        );

        fill(&cache, pl_ticket.clone(), "shared-new", &s).await;
        let hit = cache
            .get(&en_ticket)
            .expect("new no-Vary schema should replace old variants");
        assert_eq!(
            hit.response.into_body().collect().await.unwrap().to_bytes(),
            Bytes::from_static(b"shared-new")
        );
    }

    async fn fill(cache: &Arc<Cache>, ticket: Ticket, data: &'static str, settings: &Settings) {
        let h = headers("max-age=60");
        let p = plan(StatusCode::OK, &h, settings, Duration::ZERO).unwrap();
        let mut r = Response::new(Body::from(data));
        *r.headers_mut() = h;
        cache
            .wrap(r, ticket, p, settings)
            .into_body()
            .collect()
            .await
            .unwrap();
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
        assert!(cache.get(&initial).is_none(), "normal request must not receive stale data");
        assert_eq!(cache.view().entries, 1, "freshness expiry must not physically evict the object");

        let stale = ticket(&cache, &headers("max-stale"));
        let hit = cache.get(&stale).expect("explicit max-stale may reuse retained stale data");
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
        let merged = candidate.merge_validation_headers(&validation);
        let hit = cache
            .publish_revalidated(t.clone(), &candidate, merged, &validation, &s, Duration::ZERO)
            .expect("validated body can be delivered");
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
            .publish_revalidated(t, &candidate, merged, &validation, &s, Duration::from_secs(2))
            .expect("validated object");
        assert!(hit.resident_age_seconds >= 32);
    }

    #[tokio::test]
    async fn complete_body_hit_age_and_purge() {
        let cache = Cache::new(1);
        let t = ticket(&cache, &HeaderMap::new());
        assert!(cache.get(&t).is_none());
        fill(&cache, t.clone(), "payload", &settings()).await;
        let view = cache.view();
        assert_eq!(view.hot_logical_bytes, b"payload".len());
        assert_eq!(view.hot_allocated_bytes, view.resident_bytes);
        assert!(view.hot_allocated_bytes > view.hot_logical_bytes);
        assert!(view.hot_allocated_bytes <= view.hot_limit_bytes);
        let hit = cache.get(&t).unwrap();
        assert_eq!(hit.hits, 1);
        assert!(hit.response.headers().contains_key("age"));
        assert_eq!(
            hit.response.into_body().collect().await.unwrap().to_bytes(),
            Bytes::from_static(b"payload")
        );
        assert_eq!(cache.purge(None), 1);
        assert!(cache.get(&t).is_none());
    }

    #[tokio::test]
    async fn cache_hit_and_dashboard_age_advance_from_storage_clock() {
        let cache = Cache::new(1);
        let t = ticket(&cache, &HeaderMap::new());
        fill(&cache, t.clone(), "payload", &settings()).await;
        {
            let mut store = cache.store.lock().unwrap_or_else(|e| e.into_inner());
            let entry = store.entries.values_mut().next().expect("stored entry");
            entry.received = Instant::now() - Duration::from_secs(5);
        }

        let hit = cache.get(&t).expect("fresh cached response");
        assert!(
            hit.response.headers()["age"]
                .to_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                >= 5
        );
        assert!(cache.dashboard(None, 0, 50).objects[0].age_seconds >= 5);
    }

    #[test]
    fn defaults_enable_static_cookie_boost_for_common_assets() {
        let settings = Settings::default();
        assert!(settings.enabled);
        assert!(settings.static_ignore_cookies);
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
    #[tokio::test]
    async fn purged_inflight_fill_cannot_repopulate() {
        let cache = Cache::new(1);
        let t = ticket(&cache, &HeaderMap::new());
        cache.purge(None);
        fill(&cache, t, "old", &settings()).await;
        assert_eq!(cache.view().entries, 0);
    }
