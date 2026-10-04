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
        fill(&cache, first.clone(), "first", &s).await;
        assert!(cache.get(&first).is_some());
        let before = cache.view();
        assert!(before.hot_allocated_bytes <= s.max_bytes);

        fill(&cache, second.clone(), "second", &s).await;
        let after = cache.view();
        assert!(after.hot_allocated_bytes <= s.max_bytes);
        assert_eq!(after.fill_bytes_active, 0);
        assert_eq!(after.transient_bytes, 0);
        assert!(cache.get(&first).is_none(), "LRU entry should make room before the next fill allocation");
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
        let other_transport = cache
            .ticket(
                1,
                "https",
                "example.test",
                "pool/member-b",
                "/asset.js?x=1",
                &b,
            )
            .unwrap();
        assert_eq!(base.key, other_transport.key);
        let other_url = cache
            .ticket(
                1,
                "https",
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

        assert!(cache.get(&t).is_none(), "partial body must never become a HIT");
        assert_eq!(cache.view().fills_active, 0);
        assert_eq!(cache.view().rejected_fills, 1);

        fill(&cache, t.clone(), "complete", &s).await;
        let hit = cache.get(&t).expect("a later complete GET can fill the cache");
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
