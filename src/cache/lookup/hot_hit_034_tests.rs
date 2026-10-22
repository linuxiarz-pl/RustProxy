mod hot_hit_034_tests {
    use super::*;
    use http_body_util::BodyExt;

    fn settings() -> Settings {
        Settings {
            enabled: true,
            ..Settings::default()
        }
    }

    async fn publish(
        cache: &Arc<Cache>,
        settings: &Settings,
        path: &str,
        body: &'static str,
        transformed: bool,
    ) -> Ticket {
        let ticket = cache
            .ticket_scoped(
                34,
                "app",
                "http",
                "cache.example",
                "origin@127.0.0.1:8080",
                path,
                &HeaderMap::new(),
            )
            .expect("cache ticket");
        let mut response = Response::new(Body::from(body));
        response.headers_mut().insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=31536000"),
        );
        response.headers_mut().insert(
            "etag",
            HeaderValue::from_static("\"cached-representation\""),
        );
        if transformed {
            response.extensions_mut().insert(crate::transform::Applied {
                kind: crate::transform::Kind::Css,
                original_bytes: body.len(),
                transformed_bytes: body.len(),
            });
        }
        let policy = plan(StatusCode::OK, response.headers(), settings, Duration::ZERO)
            .expect("public static object cacheable");
        cache
            .wrap(response, ticket.clone(), policy, settings)
            .into_body()
            .collect()
            .await
            .unwrap();
        ticket
    }

    #[tokio::test]
    async fn hot_hit_headers_are_independent_and_lru_counters_remain_exact() {
        let cache = Cache::new(34);
        let settings = settings();
        let ticket = publish(&cache, &settings, "/theme.css", "body{color:red}", true).await;
        let initial = cache.view();
        let before = cache.dashboard(Some("app"), 0, 10);
        assert_eq!(before.matching_objects, 1);
        assert!(before.objects[0].transformed);

        for i in 1..=500 {
            let hit = cache.get(&ticket).expect("HOT cache hit");
            assert_eq!(hit.hits, i);
            assert!(hit.transformed);
            assert!(hit
                .response
                .extensions()
                .get::<crate::transform::CachedTransformed>()
                .is_some());
            assert_eq!(hit.response.headers()["etag"], "\"cached-representation\"");
            let mut independent = hit.response;
            independent
                .headers_mut()
                .insert("etag", HeaderValue::from_static("\"client-only\""));
            if i == 500 {
                assert_eq!(
                    independent.into_body().collect().await.unwrap().to_bytes(),
                    Bytes::from_static(b"body{color:red}")
                );
            }
        }
        let after = cache.view();
        assert_eq!(after.entries, 1);
        assert_eq!(after.hot_allocated_bytes, initial.hot_allocated_bytes);
        assert_eq!(after.hot_logical_bytes, initial.hot_logical_bytes);
        assert_eq!(after.hits.saturating_sub(initial.hits), 500);
        let store = cache.store.lock().unwrap();
        assert_eq!(store.entries.len(), 1);
        assert_eq!(store.lru.len(), 1);
        assert_eq!(store.variants.len(), 1);
        drop(store);
        let dashboard = cache.dashboard(Some("app"), 0, 10);
        assert_eq!(dashboard.objects[0].hits, 500);
        assert_eq!(dashboard.domains[0].counters.saved_body_bytes, 500 * 15);
        assert_eq!(
            cache.get(&ticket).unwrap().response.headers()["etag"],
            "\"cached-representation\""
        );
    }

    #[tokio::test]
    async fn concurrent_hot_hits_have_unique_monotonic_counts_and_bounded_indexes() {
        let cache = Cache::new(34);
        let ticket = publish(&cache, &settings(), "/shared.css", "cachebody", false).await;
        let workers = 6;
        let per_worker = 300;
        let mut threads = Vec::new();
        for _ in 0..workers {
            let cache = Arc::clone(&cache);
            let ticket = ticket.clone();
            threads.push(std::thread::spawn(move || {
                let mut hits = Vec::with_capacity(per_worker);
                for _ in 0..per_worker {
                    let hit = cache.get(&ticket).expect("concurrent HOT hit");
                    assert_eq!(hit.response.headers()["etag"], "\"cached-representation\"");
                    hits.push(hit.hits);
                }
                hits
            }));
        }
        let mut counts: Vec<_> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect();
        counts.sort_unstable();
        assert_eq!(
            counts,
            (1..=(workers * per_worker) as u64).collect::<Vec<_>>()
        );
        assert_eq!(cache.view().hits, (workers * per_worker) as u64);
        let store = cache.store.lock().unwrap();
        assert_eq!(store.lru.len(), 1);
        assert_eq!(store.entries.len(), 1);
    }

    #[tokio::test]
    async fn hot_lru_eviction_and_ban_are_preserved() {
        let cache = Cache::new(34);
        let settings = Settings {
            max_entries: 2,
            ..settings()
        };
        let a = publish(&cache, &settings, "/a.css", "AAAA", false).await;
        let b = publish(&cache, &settings, "/b.css", "BBBB", false).await;
        assert!(cache.get(&a).is_some(), "A becomes most recently used");
        let c = publish(&cache, &settings, "/c.css", "CCCC", false).await;
        assert!(cache.get(&a).is_some());
        assert!(cache.get(&b).is_none(), "B is least recently used");
        assert!(cache.get(&c).is_some());

        let ban = cache
            .invalidate(InvalidationRequest {
                operation: InvalidationOperation::Ban,
                selector: InvalidationSelector::Exact,
                value: "/a.css".into(),
                host: Some("cache.example".into()),
                vhost: Some("app".into()),
                ttl_seconds: Some(3600),
                confirm_wide: false,
            })
            .unwrap();
        assert_eq!(cache.ban_rule_count.load(Ordering::Acquire), 1);
        assert!(cache.get(&a).is_none(), "BAN must block cached A");
        assert!(cache.remove_ban(ban.ban_id.unwrap()));
        assert_eq!(cache.ban_rule_count.load(Ordering::Acquire), 0);
        assert!(cache.get(&c).is_some(), "unrelated C must remain cached");
    }

    #[tokio::test]
    #[ignore = "manual in-process timing only; NOT HTTP RPS"]
    async fn manual_hot_lookup_microbenchmark() {
        let cache = Cache::new(34);
        let ticket = publish(&cache, &settings(), "/bench.css", "smallbody", true).await;
        for _ in 0..1_000 {
            std::hint::black_box(cache.get(&ticket).unwrap());
        }
        let iterations = 100_000;
        let start = Instant::now();
        for _ in 0..iterations {
            std::hint::black_box(cache.get(&ticket).unwrap());
        }
        let duration = start.elapsed();
        eprintln!(
            "HOT lookup incl. response materialization: {:.1} ns/op ({} hits); NOT network RPS",
            duration.as_secs_f64() * 1e9 / iterations as f64,
            iterations
        );
        assert_eq!(cache.view().hits, iterations + 1_000);
    }

    #[tokio::test]
    async fn stale_object_remains_available_for_explicit_max_stale() {
        let cache = Cache::new(34);
        let ticket = publish(&cache, &settings(), "/old.css", "oldbody", false).await;
        {
            let mut store = cache.store.lock().unwrap();
            store.entries.values_mut().next().unwrap().received =
                Instant::now() - Duration::from_secs(700_000);
        }
        assert!(
            cache.get(&ticket).is_none(),
            "expired freshness is not an unconditional HIT"
        );
        assert_eq!(
            cache.view().entries,
            1,
            "stale representation must survive for revalidation"
        );
        let mut stale_ticket = ticket;
        stale_ticket
            .request_headers
            .insert("cache-control", HeaderValue::from_static("max-stale"));
        assert!(cache.get(&stale_ticket).unwrap().stale);
    }
}
