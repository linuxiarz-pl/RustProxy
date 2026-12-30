fn status_settings(statuses: &[u16]) -> Settings {
    Settings {
        cacheable_statuses: statuses.to_vec(),
        ..settings()
    }
}

#[test]
fn cacheable_statuses_default_and_validation() {
    let s = Settings::default();
    assert_eq!(s.cacheable_statuses, vec![200]);
    assert!(s.validate().is_ok());
    assert!(status_settings(&[200, 301, 404, 410]).validate().is_ok());
    for bad in [vec![301], vec![200, 206], vec![200, 304], vec![200, 500], vec![200, 404, 404]] {
        assert!(status_settings(&bad).validate().is_err(), "{bad:?} must be rejected");
    }
    let inherited = Overrides::default().resolve(&status_settings(&[200, 404])).unwrap();
    assert_eq!(inherited.cacheable_statuses, vec![200, 404]);
    let own = Overrides {
        cacheable_statuses: Some(vec![200, 301]),
        ..Default::default()
    }
    .resolve(&status_settings(&[200, 404]))
    .unwrap();
    assert!(own.caches_status(StatusCode::MOVED_PERMANENTLY));
    assert!(!own.caches_status(StatusCode::NOT_FOUND));
    assert!(Overrides {
        cacheable_statuses: Some(vec![200, 503]),
        ..Default::default()
    }
    .resolve(&Settings::default())
    .is_err());
}

#[test]
fn non_200_needs_listed_status_and_explicit_freshness() {
    let allowed = status_settings(&[200, 301, 404]);
    let explicit = headers("public, max-age=0, s-maxage=30");
    assert!(plan(StatusCode::NOT_FOUND, &explicit, &settings(), Duration::ZERO).is_none());
    assert!(plan(StatusCode::NOT_FOUND, &explicit, &allowed, Duration::ZERO).is_some());
    assert!(plan(StatusCode::GONE, &explicit, &allowed, Duration::ZERO).is_none());
    let mut expires = HeaderMap::new();
    expires.insert(
        "expires",
        httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(120)).parse().unwrap(),
    );
    assert!(plan(StatusCode::MOVED_PERMANENTLY, &expires, &allowed, Duration::ZERO).is_some());
    let fallback = Settings {
        default_ttl_seconds: 300,
        ..allowed.clone()
    };
    assert!(plan(StatusCode::NOT_FOUND, &headers("public"), &fallback, Duration::ZERO).is_none());
    assert!(plan(StatusCode::OK, &headers("public"), &fallback, Duration::ZERO).is_some());
    let rule = ResponseOverrides {
        ttl: Some(30),
        ..ResponseOverrides::NONE
    };
    assert!(plan_with(StatusCode::NOT_FOUND, &headers("public"), &allowed, Duration::ZERO, &rule).is_some());
    let mut no_cache = headers("no-cache, max-age=60");
    no_cache.insert("etag", "\"a\"".parse().unwrap());
    assert!(plan(StatusCode::NOT_FOUND, &no_cache, &allowed, Duration::ZERO).is_none());
}

#[test]
fn compatible_mode_gives_non_200_the_default_ttl_and_grace() {
    let every = [200, 203, 204, 300, 301, 302, 307, 308, 404, 405, 410, 414, 451, 501];
    let compatible = Settings {
        varnish_compatible: true,
        default_ttl_seconds: 300,
        varnish_grace_seconds: 45,
        ..status_settings(&every)
    };
    let bare = HeaderMap::new();
    let at = |code: u16, h: &HeaderMap, s: &Settings| {
        plan(StatusCode::from_u16(code).unwrap(), h, s, Duration::ZERO)
    };
    for code in every {
        let expected = [200, 203, 204, 300, 301, 404, 410, 414]
            .contains(&code)
            .then_some((300, 45));
        let actual = at(code, &bare, &compatible).map(|p| (p.ttl(), p.grace()));
        assert_eq!(actual, expected, "{code}");
        let explicit = at(code, &headers("max-age=30"), &compatible).unwrap();
        assert_eq!((explicit.ttl(), explicit.grace()), (30, 45), "{code}");
    }
    let own_window = at(404, &headers("stale-while-revalidate=5"), &compatible).unwrap();
    assert_eq!((own_window.ttl(), own_window.grace()), (300, 5));

    for control in ["no-cache", "no-cache, max-age=60", "no-store", "private"] {
        let mut h = headers(control);
        h.insert("etag", "\"a\"".parse().unwrap());
        assert!(at(404, &h, &compatible).is_none(), "{control}");
    }
    let mut cookie = HeaderMap::new();
    cookie.insert("set-cookie", "a=b".parse().unwrap());
    assert!(at(404, &cookie, &compatible).is_none());

    let forced = ResponseOverrides {
        ignore_cache_control: true,
        ..ResponseOverrides::NONE
    };
    let forced = |status| plan_with(status, &headers("no-cache"), &compatible, Duration::ZERO, &forced);
    assert_eq!(forced(StatusCode::NOT_FOUND).unwrap().ttl(), 300);
    assert!(forced(StatusCode::FOUND).is_none());

    let no_default = Settings { default_ttl_seconds: 0, ..compatible.clone() };
    assert!(at(404, &bare, &no_default).is_none());
    assert!(at(404, &headers("public"), &no_default).is_none());
    let strict = Settings { varnish_compatible: false, ..compatible.clone() };
    assert!(at(404, &headers("public"), &strict).is_none());
    let unlisted = Settings { cacheable_statuses: vec![200], ..compatible };
    assert!(at(404, &bare, &unlisted).is_none());
}

#[tokio::test]
async fn stored_non_200_keeps_status_location_and_skips_range_and_304() {
    let cache = Cache::new(1);
    let s = status_settings(&[200, 301]);
    let t = ticket(&cache, &HeaderMap::new());
    let mut h = headers("public, s-maxage=60");
    h.insert("location", "/new".parse().unwrap());
    h.insert("etag", "\"r1\"".parse().unwrap());
    h.insert(CACHED_STATUS_HEADER, "404".parse().unwrap());
    let p = plan(StatusCode::MOVED_PERMANENTLY, &h, &s, Duration::ZERO).unwrap();
    let mut r = Response::new(Body::from("moved"));
    *r.status_mut() = StatusCode::MOVED_PERMANENTLY;
    *r.headers_mut() = h;
    let delivered = cache.wrap(r, t.clone(), p, &s);
    assert_eq!(delivered.status(), StatusCode::MOVED_PERMANENTLY);
    delivered.into_body().collect().await.unwrap();

    let hit = cache.get(&t).expect("301 with s-maxage is stored");
    assert_eq!(hit.response.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(hit.response.headers()["location"], "/new");
    assert!(!hit.response.headers().contains_key(CACHED_STATUS_HEADER));
    let dashboard = cache.dashboard(None, 0, 10);
    assert_eq!(dashboard.domains.len(), 1);
    assert_eq!(dashboard.domains[0].status_counts.get(&301), Some(&1));
    assert_eq!(dashboard.domains[0].status_counts.get(&200), None);
    let ranged = hit.apply_range(
        ByteRange {
            start: Some(0),
            end: Some(1),
        },
        None,
    );
    assert_eq!(ranged.response.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(
        ranged.response.into_body().collect().await.unwrap().to_bytes(),
        Bytes::from_static(b"moved")
    );

    let cached = cache.revalidation(&t).expect("revalidation view");
    let mut client = HeaderMap::new();
    client.insert("if-none-match", "\"r1\"".parse().unwrap());
    assert!(!conditional_not_modified(&client, &cached.merge_validation_headers(&HeaderMap::new())));
    assert_eq!(cached.response(cached.merge_validation_headers(&HeaderMap::new())).status(), StatusCode::MOVED_PERMANENTLY);
}

#[tokio::test]
async fn unlisted_status_is_not_filled_even_with_a_plan() {
    let cache = Cache::new(1);
    let allowed = status_settings(&[200, 404]);
    let narrow = settings();
    let t = ticket(&cache, &HeaderMap::new());
    let h = headers("public, s-maxage=60");
    let p = plan(StatusCode::NOT_FOUND, &h, &allowed, Duration::ZERO).unwrap();
    let mut r = Response::new(Body::from("missing"));
    *r.status_mut() = StatusCode::NOT_FOUND;
    *r.headers_mut() = h;
    cache.wrap(r, t.clone(), p, &narrow).into_body().collect().await.unwrap();
    assert!(cache.get(&t).is_none());
}

#[test]
fn tags_are_read_from_all_supported_headers() {
    let mut h = HeaderMap::new();
    h.insert("cache-tag", "a, b".parse().unwrap());
    h.insert("cache-tags", "thread:1 forum:2".parse().unwrap());
    h.insert("surrogate-key", "s1 a".parse().unwrap());
    h.insert("xkey", "x/1 bad\u{7f}".parse().unwrap_or_else(|_| "x/1".parse().unwrap()));
    let tags = cache_tags(&h);
    assert_eq!(tags, vec!["a", "b", "thread:1", "forum:2", "s1", "x/1"]);
}

#[tokio::test]
async fn tag_purge_removes_objects_tagged_by_surrogate_key() {
    let cache = Cache::new(1);
    let s = settings();
    let tagged = cache
        .ticket_scoped(1, "app", "https", "forum.test", "/", "/temat/1", &HeaderMap::new())
        .unwrap();
    let other = cache
        .ticket_scoped(1, "app", "https", "www.forum.test", "/", "/temat/2", &HeaderMap::new())
        .unwrap();
    for (ticket, tag) in [(tagged, "thread:1 home"), (other, "thread:2 home")] {
        let mut h = headers("max-age=60");
        h.insert("surrogate-key", tag.parse().unwrap());
        let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
        let mut r = Response::new(Body::from("page"));
        *r.headers_mut() = h;
        cache.wrap(r, ticket, p, &s).into_body().collect().await.unwrap();
    }
    let result = cache
        .invalidate(InvalidationRequest {
            operation: InvalidationOperation::Purge,
            selector: InvalidationSelector::Tag,
            value: "thread:1".into(),
            host: None,
            vhost: Some("app".into()),
            ttl_seconds: None,
            confirm_wide: false,
        })
        .unwrap();
    assert_eq!(result.affected_entries, 1);
    let fresh = |authority: &str, target: &str| {
        cache
            .ticket_scoped(1, "app", "https", authority, "/", target, &HeaderMap::new())
            .unwrap()
    };
    assert!(cache.get(&fresh("forum.test", "/temat/1")).is_none());
    assert!(cache.get(&fresh("www.forum.test", "/temat/2")).is_some());
    let wrong_vhost = cache
        .invalidate(InvalidationRequest {
            operation: InvalidationOperation::Purge,
            selector: InvalidationSelector::Tag,
            value: "home".into(),
            host: None,
            vhost: Some("someone-else".into()),
            ttl_seconds: None,
            confirm_wide: false,
        })
        .unwrap();
    assert_eq!(wrong_vhost.affected_entries, 0);
    assert!(cache.get(&fresh("www.forum.test", "/temat/2")).is_some());
}
