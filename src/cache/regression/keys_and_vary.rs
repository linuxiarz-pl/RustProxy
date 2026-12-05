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
#[test]
fn vary_keys_normalize_only_known_equivalent_header_values() {
    fn keyed(name: &str, fields: &[&str]) -> Key {
        let mut request = HeaderMap::new();
        let header_name = http::HeaderName::from_bytes(name.as_bytes()).unwrap();
        for field in fields {
            request.append(header_name.clone(), HeaderValue::from_str(field).unwrap());
        }
        variant_key(&[0x52; 32], &[name.to_owned()], &request)
    }

    assert_eq!(
        keyed("accept-language", &["en,pl;q=0.5"]),
        keyed("accept-language", &["EN ; q=1.0", " PL ; Q=0.500"])
    );
    assert_eq!(
        keyed("accept-encoding", &["GZIP ; q=1, BR;q=0.800"]),
        keyed("accept-encoding", &["gzip", "br;q=0.8"])
    );
    assert_eq!(
        keyed("accept-charset", &["UTF-8, iso-8859-1;q=0.8"]),
        keyed("accept-charset", &["utf-8;q=1.000", "ISO-8859-1 ;q=0.80"])
    );
    assert_eq!(
        keyed("accept", &["TEXT/HTML ;level=One, application/json"]),
        keyed("accept", &["text/html;level=One", "application/json"])
    );
    assert_eq!(
        keyed("accept", &["text/plain;profile=\"a,b\", application/json"]),
        keyed(
            "accept",
            &["text/plain;profile=\"a,b\"", "application/json"]
        )
    );
    assert_eq!(
        keyed("if-none-match", &["\"tag,a\", W/\"tag-b\""]),
        keyed("if-none-match", &["\"tag,a\"", "W/\"tag-b\""])
    );

    assert_ne!(
        keyed("accept-language", &["en,pl"]),
        keyed("accept-language", &["pl,en"])
    );
    assert_ne!(
        keyed("accept-encoding", &["gzip;q=0.5"]),
        keyed("accept-encoding", &["gzip;q=0.6"])
    );
    assert_ne!(
        keyed("accept", &["text/plain;profile=Case"]),
        keyed("accept", &["text/plain;profile=case"])
    );
    assert_ne!(
        keyed("accept", &["text/plain;profile=\"a, b\""]),
        keyed("accept", &["text/plain;profile=\"a,b\""])
    );
    assert_ne!(
        keyed("x-custom", &["foo, bar"]),
        keyed("x-custom", &["foo,bar"])
    );
    assert_eq!(
        keyed("x-custom", &["  token "]),
        keyed("x-custom", &["token"])
    );
    assert_ne!(
        keyed("x-custom", &["foo", "bar"]),
        keyed("x-custom", &["foo,bar"])
    );
    assert_ne!(
        keyed("user-agent", &["Agent"]),
        keyed("user-agent", &["agent"])
    );
    assert_ne!(
        keyed("cookie", &["session=one; theme=dark"]),
        keyed("cookie", &["session=two; theme=dark"])
    );
    assert_ne!(keyed("user-agent", &[]), keyed("user-agent", &[""]));
    assert_ne!(
        keyed("accept-encoding", &["gzip;q=invalid"]),
        keyed("accept-encoding", &["gzip"])
    );
    assert_ne!(
        keyed("accept-encoding", &["gzip;q=1000"]),
        keyed("accept-encoding", &["gzip"])
    );
    assert_ne!(
        keyed("accept-language", &["en;q=1000"]),
        keyed("accept-language", &["en"])
    );
}
#[tokio::test]
async fn hot_vary_hit_uses_semantic_header_normalization() {
    let cache = Cache::new(1);
    let settings = settings();
    let mut original = HeaderMap::new();
    original.insert("accept-language", "en,pl;q=0.5".parse().unwrap());
    original.insert("user-agent", "AgentOne".parse().unwrap());
    let original_ticket = ticket(&cache, &original);

    let mut response = Response::new(Body::from("public-variant"));
    *response.headers_mut() = headers("public, max-age=60");
    response.headers_mut().insert(
        "vary",
        HeaderValue::from_static("Accept-Language, User-Agent"),
    );
    let policy = plan(
        StatusCode::OK,
        response.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    cache
        .wrap(response, original_ticket.clone(), policy, &settings)
        .into_body()
        .collect()
        .await
        .unwrap();

    let mut equivalent = HeaderMap::new();
    equivalent.append("accept-language", HeaderValue::from_static("EN"));
    equivalent.append("accept-language", HeaderValue::from_static("PL;q=0.500"));
    equivalent.insert("user-agent", HeaderValue::from_static("AgentOne"));
    let equivalent_ticket = ticket(&cache, &equivalent);
    assert_eq!(original_ticket.key, equivalent_ticket.key);
    let hit = cache
        .get(&equivalent_ticket)
        .expect("semantically equivalent Vary HIT");
    assert_eq!(
        hit.response.into_body().collect().await.unwrap().to_bytes(),
        Bytes::from_static(b"public-variant")
    );

    let mut different = equivalent.clone();
    different.insert("user-agent", HeaderValue::from_static("AgentTwo"));
    assert!(cache.get(&ticket(&cache, &different)).is_none());
    different.insert("user-agent", HeaderValue::from_static("AgentOne"));
    different.insert("accept-language", HeaderValue::from_static("de"));
    assert!(cache.get(&ticket(&cache, &different)).is_none());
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
    let origin_plan =
        plan(StatusCode::OK, &origin_headers, &s, Duration::ZERO).expect("origin plan");

    let mut transformed_headers = headers("public, max-age=60");
    transformed_headers.insert("content-length", HeaderValue::from_static("7"));
    let transformed_plan = plan(StatusCode::OK, &transformed_headers, &s, Duration::ZERO)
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
    origin_headers.insert("vary", HeaderValue::from_static("Accept-Encoding, X-Theme"));
    let origin_plan =
        plan(StatusCode::OK, &origin_headers, &s, Duration::ZERO).expect("origin plan");
    let mut transformed_headers = headers("public, max-age=60");
    transformed_headers.insert("vary", HeaderValue::from_static("X-Theme"));
    let transformed_plan = plan(StatusCode::OK, &transformed_headers, &s, Duration::ZERO)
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
#[test]
fn varnish_primary_hash_uses_host_and_url_not_unrelated_request_headers() {
    let cache = Cache::new(1);
    let mut a = HeaderMap::new();
    a.append("user-agent", "browser-a".parse().unwrap());
    a.append("sec-ch-ua", "brand-a".parse().unwrap());
    let mut b = HeaderMap::new();
    b.append("user-agent", "browser-b".parse().unwrap());
    b.append("x-forwarded-for", "192.0.2.8".parse().unwrap());
    let base = cache
        .ticket(
            1,
            "http",
            "Example.Test",
            "pool/member-a",
            "/asset.js?x=1",
            &a,
        )
        .unwrap();
    let other_member = cache
        .ticket(
            1,
            "http",
            "example.test",
            "pool/member-b",
            "/asset.js?x=1",
            &b,
        )
        .unwrap();
    assert_eq!(base.key, other_member.key);
    let other_url = cache
        .ticket(
            1,
            "http",
            "example.test",
            "pool/member-b",
            "/asset.js?x=2",
            &b,
        )
        .unwrap();
    assert_ne!(base.key, other_url.key);
    let explicit_port = cache
        .ticket(
            1,
            "http",
            "example.test:8080",
            "pool/member-a",
            "/asset.js?x=1",
            &a,
        )
        .unwrap();
    assert_ne!(base.key, explicit_port.key);
}
