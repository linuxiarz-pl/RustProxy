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
    let settings = Settings {
        memory_preset: Some(MemoryPreset::Recommended),
        cold_preset: Some(ColdPreset::Recommended),
        ..Default::default()
    };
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
    let s = Settings {
        transient_max_bytes: 128 * 1024,
        cold_queue_max_bytes: 64 * 1024,
        ..Default::default()
    };
    let first = cache
        .try_reserve_transient(96 * 1024, &s)
        .expect("first reservation");
    assert!(cache.try_reserve_transient(40 * 1024, &s).is_none());
    assert_eq!(cache.view().transient_bytes, 96 * 1024);
    drop(first);
    assert_eq!(cache.view().transient_bytes, 0);
    assert!(cache.try_reserve_transient(128 * 1024, &s).is_some());
}
#[test]
fn cold_queue_budget_cannot_exceed_transient_budget() {
    let s = Settings {
        transient_max_bytes: 8 * 1024 * 1024,
        cold_queue_max_bytes: 16 * 1024 * 1024,
        ..Default::default()
    };
    assert!(s.validate().is_err());
}
#[cfg(target_pointer_width = "64")]
#[test]
fn cache_limits_allow_explicit_multi_gibibyte_budgets() {
    let mut s = Settings {
        max_bytes: 4usize * 1024 * 1024 * 1024,
        max_object_bytes: 2usize * 1024 * 1024 * 1024,
        transient_max_bytes: 512usize * 1024 * 1024,
        cold_queue_max_bytes: 256usize * 1024 * 1024,
        ..Default::default()
    };
    assert!(s.validate().is_ok());
    s.max_object_bytes = s.max_bytes.saturating_add(1);
    assert!(s.validate().is_err());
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
#[tokio::test]
async fn purged_inflight_fill_cannot_repopulate() {
    let cache = Cache::new(1);
    let t = ticket(&cache, &HeaderMap::new());
    cache.purge(None);
    fill(&cache, t, "old", &settings()).await;
    assert_eq!(cache.view().entries, 0);
}
#[tokio::test]
async fn revision_isolation_and_capacity() {
    let cache = Cache::new(1);
    let s = Settings {
        max_entries: 1,
        ..settings()
    };
    let a = ticket(&cache, &HeaderMap::new());
    fill(&cache, a.clone(), "a", &s).await;
    let h = HeaderMap::new();
    let b = cache
        .ticket(1, "http", "example.test", "app", "/other", &h)
        .unwrap();
    fill(&cache, b.clone(), "b", &s).await;
    assert!(cache.get(&a).is_none());
    assert!(cache.get(&b).is_some());
    assert_eq!(cache.view().evictions, 1);
    cache.purge(Some(2));
    assert!(cache
        .ticket(1, "http", "example.test", "app", "/", &h)
        .is_none());
}
#[tokio::test]
async fn hot_hit_updates_lru_without_replacing_the_entry_or_losing_hit_counter() {
    let cache = Cache::new(1);
    let settings = Settings {
        max_entries: 2,
        ..settings()
    };
    let h = HeaderMap::new();
    let a = cache
        .ticket(1, "http", "example.test", "app", "/a", &h)
        .unwrap();
    let b = cache
        .ticket(1, "http", "example.test", "app", "/b", &h)
        .unwrap();
    let c = cache
        .ticket(1, "http", "example.test", "app", "/c", &h)
        .unwrap();
    fill(&cache, a.clone(), "payload-a", &settings).await;
    fill(&cache, b.clone(), "payload-b", &settings).await;
    assert_eq!(cache.get(&a).unwrap().hits, 1);
    assert_eq!(cache.get(&a).unwrap().hits, 2);
    fill(&cache, c.clone(), "payload-c", &settings).await;
    assert!(
        cache.get(&b).is_none(),
        "the least recently used object is evicted"
    );
    assert_eq!(
        cache.get(&a).unwrap().hits,
        3,
        "HOT hits do not reset on LRU refresh"
    );
    assert_eq!(cache.get(&c).unwrap().hits, 1);
    assert_eq!(cache.view().evictions, 1);
    assert_eq!(cache.view().entries, 2);
}
#[tokio::test]
async fn hot_byte_budget_evicts_before_another_fill_grows() {
    let cache = Cache::new(1);
    let s = Settings {
        max_bytes: 96 * 1024,
        max_object_bytes: 64 * 1024,
        max_entries: 16,
        transient_max_bytes: 128 * 1024,
        cold_queue_max_bytes: 64 * 1024,
        ..settings()
    };
    let headers = HeaderMap::new();
    let first = cache
        .ticket(1, "http", "example.test", "app", "/first", &headers)
        .unwrap();
    let second = cache
        .ticket(1, "http", "example.test", "app", "/second", &headers)
        .unwrap();
    let large: &'static str = Box::leak("f".repeat(60 * 1024).into_boxed_str());
    fill(&cache, first.clone(), large, &s).await;
    assert!(cache.get(&first).is_some());
    let before = cache.view();
    assert!(before.hot_allocated_bytes <= s.max_bytes);

    fill(&cache, second.clone(), "second", &s).await;
    let after = cache.view();
    assert!(after.hot_allocated_bytes <= s.max_bytes);
    assert_eq!(after.fill_bytes_active, 0);
    assert_eq!(after.transient_bytes, 0);
    assert!(
        cache.get(&first).is_none(),
        "LRU entry should make room before the next fill allocation"
    );
    assert!(cache.get(&second).is_some());
    assert!(after.evictions >= 1);
}
#[tokio::test]
async fn dropped_partial_bodies_and_oversize_are_never_cached() {
    let cache = Cache::new(1);
    let t = ticket(&cache, &HeaderMap::new());
    let s = settings();
    let h = headers("max-age=60");
    let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
    let r = Response::new(Body::from("not-consumed"));
    drop(cache.wrap(r, t.clone(), p, &s));
    assert!(cache.get(&t).is_none());
    assert_eq!(cache.view().fills_active, 0);
    let small = Settings {
        max_object_bytes: 2,
        ..s
    };
    let h = headers("max-age=60");
    let p = plan(StatusCode::OK, &h, &small, Duration::ZERO).unwrap();
    let mut response = Response::new(Body::from("oversize"));
    *response.headers_mut() = h;
    let streamed = cache
        .wrap(response, t.clone(), p, &small)
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(streamed, Bytes::from_static(b"oversize"));
    assert!(cache.get(&t).is_none());
    assert_eq!(cache.view().fill_bytes_active, 0);
    assert_eq!(cache.view().transient_bytes, 0);
}
#[tokio::test]
async fn dropped_partial_fill_is_not_published_and_a_later_get_can_fill() {
    use futures_util::stream;
    use http_body_util::StreamBody;

    let cache = Cache::new(1);
    let s = settings();
    let t = ticket(&cache, &HeaderMap::new());
    let frames = vec![
        Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"first-"))),
        Ok(Frame::data(Bytes::from_static(b"second"))),
    ];
    let mut response = Response::new(Body::new(StreamBody::new(stream::iter(frames))));
    *response.headers_mut() = headers("max-age=60");
    response
        .headers_mut()
        .insert("content-length", HeaderValue::from_static("12"));
    let p = plan(StatusCode::OK, response.headers(), &s, Duration::ZERO).unwrap();
    let mut body = cache.wrap(response, t.clone(), p, &s).into_body();
    let first = body
        .frame()
        .await
        .expect("first frame")
        .expect("successful first frame")
        .into_data()
        .expect("data frame");
    assert_eq!(first, Bytes::from_static(b"first-"));
    drop(body);

    assert!(
        cache.get(&t).is_none(),
        "partial body must never become a HIT"
    );
    assert_eq!(cache.view().fills_active, 0);
    assert_eq!(cache.view().rejected_fills, 1);

    fill(&cache, t.clone(), "complete", &s).await;
    let hit = cache
        .get(&t)
        .expect("a later complete GET can fill the cache");
    assert_eq!(
        hit.response.into_body().collect().await.unwrap().to_bytes(),
        Bytes::from_static(b"complete")
    );
}
#[tokio::test]
async fn failed_streams_and_trailers_cannot_publish_entries() {
    use futures_util::stream;
    use http_body_util::StreamBody;
    for fail in [true, false] {
        let cache = Cache::new(1);
        let s = settings();
        let t = ticket(&cache, &HeaderMap::new());
        let frames = vec![
            Ok(Frame::data(Bytes::from_static(b"partial"))),
            if fail {
                Err(std::io::Error::other("broken origin"))
            } else {
                Ok(Frame::trailers(HeaderMap::new()))
            },
        ];
        let mut r = Response::new(Body::new(StreamBody::new(stream::iter(frames))));
        *r.headers_mut() = headers("max-age=60");
        let p = plan(StatusCode::OK, r.headers(), &s, Duration::ZERO).unwrap();
        let result = cache.wrap(r, t.clone(), p, &s).into_body().collect().await;
        assert_eq!(result.is_err(), fail);
        assert!(cache.get(&t).is_none());
        assert_eq!(cache.view().fills_active, 0);
    }
}
#[test]
fn empty_complete_body_is_cached_without_requiring_a_consumer_poll() {
    let cache = Cache::new(1);
    let settings = settings();
    let ticket = ticket(&cache, &HeaderMap::new());
    let mut response = Response::new(Body::empty());
    *response.headers_mut() = headers("public, max-age=600");
    response
        .headers_mut()
        .insert("content-length", HeaderValue::from_static("0"));
    let plan = plan(
        StatusCode::OK,
        response.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    let response = cache.wrap(response, ticket.clone(), plan, &settings);
    assert!(response.body().is_end_stream());
    drop(response);
    assert!(cache.get(&ticket).is_some());
    assert_eq!(cache.view().entries, 1);
    assert_eq!(cache.view().fills_active, 0);
    assert_eq!(cache.view().rejected_fills, 0);
}
#[test]
fn empty_body_with_nonzero_content_length_cannot_publish_a_fill() {
    let cache = Cache::new(1);
    let settings = settings();
    let ticket = ticket(&cache, &HeaderMap::new());
    let mut response = Response::new(Body::empty());
    *response.headers_mut() = headers("public, max-age=600");
    response
        .headers_mut()
        .insert("content-length", HeaderValue::from_static("6"));
    let plan = plan(
        StatusCode::OK,
        response.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    drop(cache.wrap(response, ticket.clone(), plan, &settings));
    assert!(cache.get(&ticket).is_none());
    assert_eq!(cache.view().fills_active, 0);
    assert_eq!(cache.view().rejected_fills, 1);
}
#[test]
fn empty_body_completion_still_obeys_purge_barrier() {
    let cache = Cache::new(1);
    let settings = settings();
    let ticket = ticket(&cache, &HeaderMap::new());
    let mut response = Response::new(Body::empty());
    *response.headers_mut() = headers("public, max-age=600");
    response
        .headers_mut()
        .insert("content-length", HeaderValue::from_static("0"));
    let plan = plan(
        StatusCode::OK,
        response.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    cache.purge(None);
    drop(cache.wrap(response, ticket.clone(), plan, &settings));
    assert!(cache.get(&ticket).is_none());
    assert_eq!(cache.view().entries, 0);
    assert_eq!(cache.view().fills_active, 0);
}
#[tokio::test]
async fn stored_entries_do_not_pin_origin_buffers_or_spare_capacity() {
    let cache = Cache::new(1);
    let s = settings();
    let t = ticket(&cache, &HeaderMap::new());
    let read_buffer = Bytes::from(vec![b'x'; 64 * 1024]);
    let mut h = headers("max-age=60");
    h.insert(
        "x-origin",
        HeaderValue::from_maybe_shared(read_buffer.slice(0..16)).unwrap(),
    );
    h.insert(
        ::http::header::ETAG,
        HeaderValue::from_maybe_shared(read_buffer.slice(16..24)).unwrap(),
    );
    let p = plan(StatusCode::OK, &h, &s, Duration::ZERO).unwrap();
    let mut response = Response::new(Body::from("small body"));
    *response.headers_mut() = h;
    cache
        .wrap(response, t.clone(), p, &s)
        .into_body()
        .collect()
        .await
        .unwrap();
    assert!(cache.get(&t).is_some());
    assert!(
        read_buffer.try_into_mut().is_ok(),
        "cached headers must not keep the origin read buffer alive"
    );
    let store = cache.store.lock().unwrap();
    let entry = store.entries.values().next().expect("stored object");
    assert_eq!(entry.body.len(), 10);
    assert!(entry.body_allocated <= 10 + 10 / 8 + 1);
}
