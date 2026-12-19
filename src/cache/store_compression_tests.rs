mod store_compression_tests {
    use super::*;
    use crate::compression::{
        accepts, content_encoding, decode_bytes, encode_bytes, negotiate_cached, AppliedEncoding,
        CachedRepresentation, StoreEncoding,
    };
    use http_body_util::BodyExt;

    fn page() -> String {
        let mut text = String::from("<!doctype html><html><body>");
        for index in 0..400 {
            text.push_str(&format!("<p class=\"row\">RustProxy stored compression row {index}</p>"));
        }
        text.push_str("</body></html>");
        text
    }

    fn accept(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if !value.is_empty() {
            headers.insert(
                ::http::header::ACCEPT_ENCODING,
                HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }

    fn ticket(cache: &Cache, target: &str, request: &HeaderMap) -> Ticket {
        cache
            .ticket(51, "http", "store.example", "origin", target, request)
            .unwrap()
    }

    fn settings(mode: StoreEncoding) -> Settings {
        Settings {
            enabled: true,
            store_compression: mode,
            ..Settings::default()
        }
    }

    async fn fill(
        cache: &Arc<Cache>,
        ticket: Ticket,
        settings: &Settings,
        overrides: &ResponseOverrides,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Response {
        let mut response = Response::new(Body::from(body));
        response.headers_mut().insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=120"),
        );
        for (name, value) in headers {
            response.headers_mut().append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        let plan = plan_with(
            StatusCode::OK,
            response.headers(),
            settings,
            Duration::ZERO,
            overrides,
        )
        .unwrap();
        let response = cache.wrap_with_fill(response, ticket, plan, settings, None);
        let (parts, body) = response.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        Response::from_parts(parts, Body::from(bytes))
    }

    async fn wait_hit(cache: &Cache, ticket: &Ticket, settings: &Settings) -> Hit {
        for _ in 0..200 {
            if let Some(hit) = cache.get_tiered(ticket, settings).await {
                return hit;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("cache entry was not stored");
    }

    async fn body_of(response: Response) -> Vec<u8> {
        response.into_body().collect().await.unwrap().to_bytes().to_vec()
    }

    #[test]
    fn accept_encoding_negotiation_honours_quality_and_wildcards() {
        assert!(accepts(&accept("gzip, br"), Some(AppliedEncoding::Gzip)));
        assert!(accepts(&accept("gzip;q=0.5, br"), Some(AppliedEncoding::Gzip)));
        assert!(!accepts(&accept("gzip;q=0, br"), Some(AppliedEncoding::Gzip)));
        assert!(accepts(&accept("*"), Some(AppliedEncoding::Zstd)));
        assert!(!accepts(&accept("*;q=0, gzip"), Some(AppliedEncoding::Zstd)));
        assert!(accepts(&accept("x-gzip"), Some(AppliedEncoding::Gzip)));
        assert!(!accepts(&accept(""), Some(AppliedEncoding::Gzip)));
        assert!(accepts(&accept(""), None));
        assert!(accepts(&accept("gzip"), None));
        assert!(!accepts(&accept("identity;q=0, gzip"), None));
        assert!(!accepts(&accept("*;q=0"), None));
    }

    #[test]
    fn content_encoding_rejects_unknown_and_stacked_codings() {
        let mut headers = HeaderMap::new();
        assert_eq!(content_encoding(&headers), Ok(None));
        headers.insert("content-encoding", HeaderValue::from_static("br"));
        assert_eq!(content_encoding(&headers), Ok(Some(AppliedEncoding::Brotli)));
        headers.insert("content-encoding", HeaderValue::from_static("gzip, br"));
        assert!(content_encoding(&headers).is_err());
        headers.insert("content-encoding", HeaderValue::from_static("compress"));
        assert!(content_encoding(&headers).is_err());
    }

    #[test]
    fn codecs_round_trip_and_respect_decode_limits() {
        let text = page().into_bytes();
        for codec in [
            AppliedEncoding::Gzip,
            AppliedEncoding::Brotli,
            AppliedEncoding::Zstd,
            AppliedEncoding::Deflate,
        ] {
            let encoded = encode_bytes(&text, codec, 6).unwrap();
            assert!(encoded.len() < text.len() / 4, "{codec:?}");
            assert_eq!(decode_bytes(&encoded, codec, text.len()).unwrap(), text);
            assert!(decode_bytes(&encoded, codec, text.len() - 1).is_err());
        }
    }

    #[test]
    fn store_level_validation_follows_the_codec() {
        let mut settings = settings(StoreEncoding::Gzip);
        settings.store_compression_level = 9;
        assert!(settings.validate().is_ok());
        settings.store_compression_level = 11;
        assert!(settings.validate().is_err());
        settings.store_compression = StoreEncoding::Br;
        assert!(settings.validate().is_ok());
        settings.store_compression = StoreEncoding::Zstd;
        settings.store_compression_level = 19;
        assert!(settings.validate().is_ok());
        settings.store_compression_level = 20;
        assert!(settings.validate().is_err());
    }

    #[test]
    fn vhost_override_selects_mode_and_level() {
        let global = settings(StoreEncoding::Off);
        let overrides = Overrides {
            store_compression: Some(StoreEncoding::Zstd),
            store_compression_level: Some(12),
            ..Overrides::default()
        };
        let resolved = overrides.resolve(&global).unwrap();
        assert_eq!(resolved.store_compression, StoreEncoding::Zstd);
        assert_eq!(resolved.store_compression_level, 12);
        let inherited = Overrides::default().resolve(&settings(StoreEncoding::Br)).unwrap();
        assert_eq!(inherited.store_compression, StoreEncoding::Br);
    }

    #[test]
    fn settings_round_trip_as_snake_case_json() {
        let value = serde_json::to_value(settings(StoreEncoding::Identity)).unwrap();
        assert_eq!(value["store_compression"], "identity");
        assert!(value.get("store_compression_level").is_none());
        let off = serde_json::to_value(Settings::default()).unwrap();
        assert!(off.get("store_compression").is_none());
        let parsed: Settings =
            serde_json::from_value(serde_json::json!({"store_compression": "br"})).unwrap();
        assert_eq!(parsed.store_compression, StoreEncoding::Br);
        assert_eq!(Settings::default().store_compression, StoreEncoding::Off);
    }

    #[test]
    fn vcl_do_gzip_and_do_gunzip_import_as_store_compression() {
        for (source, expected) in [
            ("set beresp.do_gzip = true;", StoreEncoding::Gzip),
            ("set beresp.do_gzip = false;", StoreEncoding::Off),
            ("set beresp.do_gunzip = true;", StoreEncoding::Identity),
            ("set beresp.do_brotli = true;", StoreEncoding::Br),
        ] {
            let imported =
                import_vcl(&format!("sub vcl_backend_response {{ {source} }}")).unwrap();
            assert!(imported.warnings.is_empty(), "{source}: {:?}", imported.warnings);
            let actions: Vec<_> = imported.rules.iter().flat_map(|rule| rule.actions.clone()).collect();
            assert_eq!(
                actions,
                vec![RuleAction::StoreCompression { encoding: expected }],
                "{source}"
            );
        }
        assert!(import_vcl("sub vcl_backend_response { set beresp.do_gzip = maybe; }").is_err()
            || !import_vcl("sub vcl_backend_response { set beresp.do_gzip = maybe; }")
                .unwrap()
                .warnings
                .is_empty());
    }

    #[test]
    fn response_rule_sets_store_compression_override() {
        let imported = import_vcl(
            r#"sub vcl_backend_response {
                if (beresp.http.Content-Type ~ "text") {
                    set beresp.do_gzip = true;
                }
            }"#,
        )
        .unwrap();
        let rules = CompiledRules::compile("store", &[], &imported.rules, false).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("content-type", HeaderValue::from_static("text/html"));
        let request = RuleRequest {
            method: Method::GET,
            host: "store.example".into(),
            path: "/".into(),
            query: None,
            headers: HeaderMap::new(),
            client_ip: None,
        };
        let outcome = rules.evaluate_response(&request, StatusCode::OK, &headers, false);
        assert_eq!(outcome.overrides.store_compression, Some(StoreEncoding::Gzip));
        headers.insert("content-type", HeaderValue::from_static("image/png"));
        let outcome = rules.evaluate_response(&request, StatusCode::OK, &headers, false);
        assert_eq!(outcome.overrides.store_compression, None);
    }

    #[tokio::test]
    async fn gzip_mode_stores_one_object_for_every_accept_encoding() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Gzip);
        let text = page().into_bytes();
        let first = ticket(&cache, "/page", &accept("br, gzip"));
        let miss = fill(
            &cache,
            first,
            &settings,
            &ResponseOverrides::NONE,
            &[
                ("content-type", "text/html; charset=utf-8"),
                ("vary", "Accept-Encoding"),
                ("etag", "\"v1\""),
            ],
            text.clone(),
        )
        .await;
        assert!(miss.headers().get("content-encoding").is_none());
        assert_eq!(body_of(miss).await, text);

        let identity_client = ticket(&cache, "/page", &accept(""));
        let hit = wait_hit(&cache, &identity_client, &settings).await;
        let headers = hit.response.headers().clone();
        assert_eq!(headers["content-encoding"], "gzip");
        assert_eq!(headers["etag"], "W/\"v1\"");
        assert!(headers.get(crate::compression::STORED_ENCODING_HEADER).is_none());
        assert!(headers
            .get_all("vary")
            .iter()
            .any(|value| value.to_str().unwrap().eq_ignore_ascii_case("accept-encoding")));
        assert!(hit
            .response
            .extensions()
            .get::<CachedRepresentation>()
            .is_some_and(|marker| marker.normalized));
        let stored_len: usize = headers["content-length"].to_str().unwrap().parse().unwrap();
        assert!(stored_len < text.len() / 4);
        assert_eq!(cache.view().store_encoded, 1);
        assert!(cache.view().store_saved_bytes > 0);

        let (decoded, flag) = negotiate_cached(hit.response, &accept(""), 1 << 24).await;
        assert_eq!(flag, Some(true));
        assert!(decoded.headers().get("content-encoding").is_none());
        assert_eq!(
            decoded.headers()["content-length"].to_str().unwrap(),
            text.len().to_string()
        );
        assert_eq!(body_of(decoded).await, text);

        let gzip_client = ticket(&cache, "/page", &accept("gzip, deflate"));
        let hit = wait_hit(&cache, &gzip_client, &settings).await;
        let (passthrough, flag) = negotiate_cached(hit.response, &accept("gzip, deflate"), 1 << 24).await;
        assert_eq!(flag, Some(false));
        assert_eq!(passthrough.headers()["content-encoding"], "gzip");
        let raw = body_of(passthrough).await;
        assert_eq!(raw.len(), stored_len);
        assert_eq!(decode_bytes(&raw, AppliedEncoding::Gzip, 1 << 24).unwrap(), text);
    }

    #[tokio::test]
    async fn identity_mode_decodes_compressed_backend_bodies() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Identity);
        let text = page().into_bytes();
        let gz = encode_bytes(&text, AppliedEncoding::Gzip, 6).unwrap();
        fill(
            &cache,
            ticket(&cache, "/gunzip", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[
                ("content-type", "text/html"),
                ("content-encoding", "gzip"),
                ("vary", "Accept-Encoding"),
                ("etag", "\"gz\""),
            ],
            gz,
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/gunzip", &accept("br")), &settings).await;
        assert!(hit.response.headers().get("content-encoding").is_none());
        assert_eq!(hit.response.headers()["etag"], "W/\"gz\"");
        assert_eq!(cache.view().store_decoded, 1);
        assert_eq!(body_of(hit.response).await, text);
    }

    #[tokio::test]
    async fn brotli_mode_transcodes_backend_gzip() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Br);
        let text = page().into_bytes();
        let gz = encode_bytes(&text, AppliedEncoding::Gzip, 6).unwrap();
        fill(
            &cache,
            ticket(&cache, "/transcode", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[("content-type", "application/json"), ("content-encoding", "gzip")],
            gz,
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/transcode", &accept("br")), &settings).await;
        assert_eq!(hit.response.headers()["content-encoding"], "br");
        let raw = body_of(hit.response).await;
        assert_eq!(decode_bytes(&raw, AppliedEncoding::Brotli, 1 << 24).unwrap(), text);
    }

    #[tokio::test]
    async fn binary_and_no_transform_bodies_stay_unchanged() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Zstd);
        let image = vec![7u8; 8192];
        fill(
            &cache,
            ticket(&cache, "/image.png", &accept("zstd")),
            &settings,
            &ResponseOverrides::NONE,
            &[("content-type", "image/png")],
            image.clone(),
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/image.png", &accept("")), &settings).await;
        assert!(hit.response.headers().get("content-encoding").is_none());
        assert_eq!(body_of(hit.response).await, image);

        let text = page().into_bytes();
        fill(
            &cache,
            ticket(&cache, "/raw", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[
                ("content-type", "text/html"),
                ("cache-control", "no-transform"),
                ("vary", "Accept-Encoding"),
            ],
            text.clone(),
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/raw", &accept("gzip")), &settings).await;
        assert!(hit.response.headers().get("content-encoding").is_none());
        assert!(hit
            .response
            .extensions()
            .get::<CachedRepresentation>()
            .is_some_and(|marker| !marker.normalized));
        assert!(cache.get(&ticket(&cache, "/raw", &accept("br"))).is_none());
        assert_eq!(body_of(hit.response).await, text);
    }

    #[tokio::test]
    async fn off_mode_keeps_previous_vary_behaviour() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Off);
        let text = page().into_bytes();
        fill(
            &cache,
            ticket(&cache, "/off", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[("content-type", "text/html"), ("vary", "Accept-Encoding")],
            text.clone(),
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/off", &accept("gzip")), &settings).await;
        assert!(hit.response.headers().get("content-encoding").is_none());
        assert!(cache.get(&ticket(&cache, "/off", &accept("br"))).is_none());
        assert_eq!(cache.view().store_encoded, 0);
    }

    #[tokio::test]
    async fn response_rule_override_enables_storage_compression() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Off);
        let overrides = ResponseOverrides {
            store_compression: Some(StoreEncoding::Zstd),
            ..ResponseOverrides::NONE
        };
        let text = page().into_bytes();
        fill(
            &cache,
            ticket(&cache, "/rule", &accept("gzip")),
            &settings,
            &overrides,
            &[("content-type", "text/css")],
            text.clone(),
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/rule", &accept("zstd")), &settings).await;
        assert_eq!(hit.response.headers()["content-encoding"], "zstd");
        let raw = body_of(hit.response).await;
        assert_eq!(decode_bytes(&raw, AppliedEncoding::Zstd, 1 << 24).unwrap(), text);
    }

    #[tokio::test]
    async fn byte_ranges_on_compressed_objects_use_the_decoded_body() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Gzip);
        let text = page().into_bytes();
        fill(
            &cache,
            ticket(&cache, "/range", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[("content-type", "text/plain")],
            text.clone(),
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/range", &accept("gzip")), &settings).await;
        let mut request = HeaderMap::new();
        request.insert("range", HeaderValue::from_static("bytes=0-14"));
        let RangeSelection::Single(range) = request_range(&Method::GET, &request) else {
            panic!("expected a single range");
        };
        let ranged = hit.apply_range(range, None).response;
        assert_eq!(ranged.status(), StatusCode::PARTIAL_CONTENT);
        assert!(ranged.headers().get("content-encoding").is_none());
        assert_eq!(
            ranged.headers()["content-range"].to_str().unwrap(),
            format!("bytes 0-14/{}", text.len())
        );
        assert_eq!(body_of(ranged).await, text[..15].to_vec());
    }

    #[tokio::test]
    async fn revalidation_headers_keep_the_stored_representation() {
        let mut cached = HeaderMap::new();
        cached.insert("content-encoding", HeaderValue::from_static("gzip"));
        cached.insert("vary", HeaderValue::from_static("Accept-Encoding"));
        cached.insert(
            crate::compression::STORED_ENCODING_HEADER,
            HeaderValue::from_static("gzip"),
        );
        let mut validation = HeaderMap::new();
        validation.insert("vary", HeaderValue::from_static("Accept-Encoding, Cookie"));
        validation.insert("content-encoding", HeaderValue::from_static("br"));
        validation.insert(
            crate::compression::STORED_ENCODING_HEADER,
            HeaderValue::from_static("identity"),
        );
        let merged = merge_revalidated_headers(&cached, &validation);
        assert_eq!(merged["content-encoding"], "gzip");
        assert_eq!(merged["vary"], "Accept-Encoding");
        assert_eq!(merged[crate::compression::STORED_ENCODING_HEADER], "gzip");
    }

    #[tokio::test]
    async fn backend_supplied_marker_header_is_ignored() {
        let cache = Arc::new(Cache::new(51));
        let settings = settings(StoreEncoding::Off);
        fill(
            &cache,
            ticket(&cache, "/spoof", &HeaderMap::new()),
            &settings,
            &ResponseOverrides::NONE,
            &[
                ("content-type", "text/plain"),
                (crate::compression::STORED_ENCODING_HEADER, "gzip"),
            ],
            b"plain body".to_vec(),
        )
        .await;
        let hit = wait_hit(&cache, &ticket(&cache, "/spoof", &HeaderMap::new()), &settings).await;
        assert!(hit
            .response
            .extensions()
            .get::<CachedRepresentation>()
            .is_some_and(|marker| !marker.normalized));
    }

    #[tokio::test]
    async fn compressed_objects_survive_cold_demotion_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            enabled: true,
            max_entries: 1,
            max_bytes: 256 * 1024,
            max_object_bytes: 64 * 1024,
            cold_enabled: true,
            cold_path: "cache/cold-store-test".into(),
            cold_max_bytes: 2 * 1024 * 1024,
            cold_max_entries: 16,
            store_compression: StoreEncoding::Gzip,
            ..Settings::default()
        };
        settings.validate().unwrap();
        let shutdown = CancellationToken::new();
        let cache = Cache::start(51, Some(dir.path().to_path_buf()), settings.clone(), shutdown.clone());
        let text = page().into_bytes();
        fill(
            &cache,
            ticket(&cache, "/one", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[("content-type", "text/html"), ("vary", "Accept-Encoding")],
            text.clone(),
        )
        .await;
        wait_hit(&cache, &ticket(&cache, "/one", &accept("")), &settings).await;
        fill(
            &cache,
            ticket(&cache, "/two", &accept("gzip")),
            &settings,
            &ResponseOverrides::NONE,
            &[("content-type", "text/html")],
            text.clone(),
        )
        .await;
        for _ in 0..200 {
            if cache.view().cold_entries >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(cache.view().cold_entries >= 1);
        shutdown.cancel();
        drop(cache);

        let restart = CancellationToken::new();
        let restarted = Cache::start(51, Some(dir.path().to_path_buf()), settings.clone(), restart.clone());
        let hit = restarted
            .get_tiered(&ticket(&restarted, "/one", &accept("br")), &settings)
            .await
            .expect("compressed object should be readable from COLD");
        assert_eq!(hit.response.headers()["content-encoding"], "gzip");
        assert!(hit
            .response
            .extensions()
            .get::<CachedRepresentation>()
            .is_some_and(|marker| marker.normalized));
        let (decoded, flag) = negotiate_cached(hit.response, &accept("br"), 1 << 24).await;
        assert_eq!(flag, Some(true));
        assert_eq!(body_of(decoded).await, text);
        restart.cancel();
    }
}
