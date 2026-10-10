    #[test]
    fn proactive_refresh_pending_tasks_are_bounded() {
        let cache = Cache::new(22);
        let mut settings = active_settings();
        settings.proactive_refresh_enabled = true;
        settings.proactive_refresh_percent = 100;
        settings.proactive_refresh_max_inflight = 1;
        let mut guards = Vec::new();
        for index in 0..64 {
            let ticket = cache
                .ticket(
                    22,
                    "http",
                    "refresh.example",
                    "origin",
                    &format!("/asset-{index}"),
                    &HeaderMap::new(),
                )
                .unwrap();
            guards.push(
                cache
                    .begin_proactive_schedule(&ticket, &settings)
                    .expect("schedule below pending limit"),
            );
        }
        let overflow = cache
            .ticket(
                22,
                "http",
                "refresh.example",
                "origin",
                "/overflow",
                &HeaderMap::new(),
            )
            .unwrap();
        assert!(cache.begin_proactive_schedule(&overflow, &settings).is_none());
        assert!(cache.view().proactive_skipped > 0);
        drop(guards);
    }

    #[test]
    fn background_revalidation_set_has_a_hard_limit() {
        let cache = Cache::new(22);
        let base = Revalidation {
            headers: HeaderMap::new(),
            body: Bytes::new(),
            body_allocated: 0,
            _transient_leases: Vec::new(),
            hits: 0,
            transformed: false,
            storage_key: [0; 32],
            resident_age_at_lookup: Duration::ZERO,
            skip_compression: false,
            reusable_without_validation: false,
            age: 0,
            ttl: 0,
            stale_if_error: 0,
            must_revalidate: false,
            proxy_revalidate: false,
            origin_etag: None,
            origin_last_modified: None,
        };
        let mut guards = Vec::new();
        for index in 0..BACKGROUND_REVALIDATION_LIMIT {
            let mut cached = base.clone();
            cached.storage_key[0..8].copy_from_slice(&(index as u64).to_be_bytes());
            guards.push(
                cache
                    .begin_background_revalidation(&cached)
                    .expect("revalidation below hard limit"),
            );
        }
        let mut overflow = base;
        overflow.storage_key = [0xff; 32];
        assert!(cache.begin_background_revalidation(&overflow).is_none());
        drop(guards);
    }

    #[tokio::test]
    async fn selective_purge_exact_prefix_tag_cache_key_and_query_are_precise() {
        let cache = Cache::new(22);
        let one = store(
            &cache,
            "app",
            "purge.example",
            "/asset.js?v=1",
            HeaderMap::new(),
            &[("cache-tag", "release:one")],
            "one",
        )
        .await;
        let two = store(
            &cache,
            "app",
            "purge.example",
            "/asset.js?v=2",
            HeaderMap::new(),
            &[("cache-tag", "release:two")],
            "two",
        )
        .await;
        let result = cache
            .invalidate(invalidation(
                InvalidationOperation::Purge,
                InvalidationSelector::Exact,
                "/asset.js?v=1",
                Some("purge.example"),
                Some("app"),
            ))
            .unwrap();
        assert_eq!(result.affected_entries, 1);
        assert!(cache.get(&one).is_none());
        assert!(cache.get(&two).is_some());

        let three = store(
            &cache,
            "app",
            "purge.example",
            "/assets/a.css",
            HeaderMap::new(),
            &[("cache-tag", "release:three")],
            "three",
        )
        .await;
        let four = store(
            &cache,
            "app",
            "purge.example",
            "/assets/b.css",
            HeaderMap::new(),
            &[("cache-tag", "release:four")],
            "four",
        )
        .await;
        assert_eq!(
            cache
                .invalidate(invalidation(
                    InvalidationOperation::Purge,
                    InvalidationSelector::Prefix,
                    "/assets/",
                    Some("purge.example"),
                    Some("app"),
                ))
                .unwrap()
                .affected_entries,
            2
        );
        assert!(cache.get(&three).is_none());
        assert!(cache.get(&four).is_none());

        let tagged = store(
            &cache,
            "app",
            "purge.example",
            "/tagged",
            HeaderMap::new(),
            &[("cache-tag", "release:tagged")],
            "tagged",
        )
        .await;
        assert_eq!(
            cache
                .invalidate(invalidation(
                    InvalidationOperation::Purge,
                    InvalidationSelector::Tag,
                    "release:tagged",
                    Some("purge.example"),
                    Some("app"),
                ))
                .unwrap()
                .affected_entries,
            1
        );
        assert!(cache.get(&tagged).is_none());

        let keyed = store(
            &cache,
            "app",
            "purge.example",
            "/by-key",
            HeaderMap::new(),
            &[],
            "keyed",
        )
        .await;
        let key = key_hex(&keyed.key);
        assert_eq!(
            cache
                .invalidate(invalidation(
                    InvalidationOperation::Purge,
                    InvalidationSelector::CacheKey,
                    &key,
                    Some("purge.example"),
                    Some("app"),
                ))
                .unwrap()
                .affected_entries,
            1
        );
        assert!(cache.get(&keyed).is_none());
    }

    #[tokio::test]
    async fn selective_purge_is_a_barrier_for_a_fill_started_before_the_purge() {
        let cache = Cache::new(22);
        let settings = active_settings();
        let old_ticket = cache
            .ticket_scoped(
                22,
                "app",
                "http",
                "purge.example",
                "origin@127.0.0.1:8080",
                "/late",
                &HeaderMap::new(),
            )
            .unwrap();
        let result = cache
            .invalidate(invalidation(
                InvalidationOperation::Purge,
                InvalidationSelector::Tag,
                "release:late",
                Some("purge.example"),
                Some("app"),
            ))
            .unwrap();
        assert_eq!(result.affected_entries, 0);

        let mut response = Response::new(Body::from("old-fill"));
        response.headers_mut().insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=60"),
        );
        response
            .headers_mut()
            .insert("cache-tag", HeaderValue::from_static("release:late"));
        let plan = plan(
            StatusCode::OK,
            response.headers(),
            &settings,
            Duration::ZERO,
        )
        .unwrap();
        cache
            .wrap(response, old_ticket, plan, &settings)
            .into_body()
            .collect()
            .await
            .unwrap();
        assert_eq!(cache.view().entries, 0, "pre-purge fill must not republish");

        let new_ticket = store(
            &cache,
            "app",
            "purge.example",
            "/late",
            HeaderMap::new(),
            &[("cache-tag", "release:late")],
            "new-fill",
        )
        .await;
        assert!(cache.get(&new_ticket).is_some());
    }

    #[tokio::test]
    async fn purge_of_one_vary_variant_removes_the_whole_variant_family() {
        let cache = Cache::new(22);
        let mut en_headers = HeaderMap::new();
        en_headers.insert("accept-language", HeaderValue::from_static("en"));
        let mut pl_headers = HeaderMap::new();
        pl_headers.insert("accept-language", HeaderValue::from_static("pl"));
        let en = store(
            &cache,
            "app",
            "vary.example",
            "/localized",
            en_headers,
            &[("vary", "Accept-Language"), ("cache-tag", "variant:en")],
            "hello",
        )
        .await;
        let pl = store(
            &cache,
            "app",
            "vary.example",
            "/localized",
            pl_headers,
            &[("vary", "Accept-Language"), ("cache-tag", "variant:pl")],
            "czesc",
        )
        .await;
        let result = cache
            .invalidate(invalidation(
                InvalidationOperation::Purge,
                InvalidationSelector::Tag,
                "variant:en",
                Some("vary.example"),
                Some("app"),
            ))
            .unwrap();
        assert_eq!(result.affected_entries, 2);
        assert!(cache.get(&en).is_none());
        assert!(cache.get(&pl).is_none());
    }

    #[tokio::test]
    async fn ban_is_lazy_blocks_old_object_allows_new_fill_and_can_be_removed() {
        let cache = Cache::new(22);
        let old = store(
            &cache,
            "app",
            "ban.example",
            "/page",
            HeaderMap::new(),
            &[],
            "old",
        )
        .await;
        assert_eq!(cache.view().entries, 1);
        let result = cache
            .invalidate(invalidation(
                InvalidationOperation::Ban,
                InvalidationSelector::Exact,
                "/page",
                Some("ban.example"),
                Some("app"),
            ))
            .unwrap();
        let ban_id = result.ban_id.unwrap();
        assert_eq!(result.affected_entries, 0);
        assert_eq!(cache.view().entries, 1, "BAN must not scan storage eagerly");
        assert!(cache.get(&old).is_none());
        assert_eq!(cache.view().entries, 0);

        tokio::time::sleep(Duration::from_millis(2)).await;
        let fresh = store(
            &cache,
            "app",
            "ban.example",
            "/page",
            HeaderMap::new(),
            &[],
            "fresh",
        )
        .await;
        assert!(cache.get(&fresh).is_some(), "old BAN must not reject newer objects");
        assert_eq!(cache.bans().len(), 1);
        assert!(cache.remove_ban(ban_id));
        assert!(cache.bans().is_empty());
        assert!(!cache.remove_ban(ban_id));
    }

    #[tokio::test]
    async fn regex_and_root_prefix_require_explicit_wide_confirmation() {
        let cache = Cache::new(22);
        store(
            &cache,
            "app",
            "wide.example",
            "/one",
            HeaderMap::new(),
            &[],
            "one",
        )
        .await;
        let regex = invalidation(
            InvalidationOperation::Purge,
            InvalidationSelector::Regex,
            ".*",
            None,
            None,
        );
        assert!(cache.invalidate(regex.clone()).is_err());
        let scoped_regex = invalidation(
            InvalidationOperation::Purge,
            InvalidationSelector::Regex,
            "^/one$",
            Some("wide.example"),
            Some("app"),
        );
        assert!(cache.invalidate(scoped_regex).is_err());
        let mut confirmed = regex;
        confirmed.confirm_wide = true;
        assert_eq!(cache.invalidate(confirmed).unwrap().affected_entries, 1);

        let prefix = invalidation(
            InvalidationOperation::Ban,
            InvalidationSelector::Prefix,
            "/",
            Some("wide.example"),
            Some("app"),
        );
        assert!(cache.invalidate(prefix.clone()).is_err());
        let mut confirmed_prefix = prefix;
        confirmed_prefix.confirm_wide = true;
        assert!(cache.invalidate(confirmed_prefix).unwrap().ban_id.is_some());
    }

    #[tokio::test]
    async fn many_distinct_selective_purges_do_not_retain_tombstones_forever() {
        let cache = Cache::new(22);
        store(
            &cache,
            "app",
            "memory.example",
            "/stable",
            HeaderMap::new(),
            &[],
            "unchanged",
        )
        .await;
        // A production cache may see an unbounded stream of PURGEs for URLs
        // that will never be cached again. The invalidated-key index must
        // not remember all of those removed objects indefinitely.
        for index in 0..512 {
            let target = format!("/unique-{index}");
            let old = store(
                &cache,
                "app",
                "memory.example",
                &target,
                HeaderMap::new(),
                &[],
                "x",
            )
            .await;
            assert!(cache.ticket_current(&old));
            let result = cache
                .invalidate(invalidation(
                    InvalidationOperation::Purge,
                    InvalidationSelector::Exact,
                    &target,
                    Some("memory.example"),
                    Some("app"),
                ))
                .unwrap();
            assert_eq!(result.affected_entries, 1);
            assert!(!cache.ticket_current(&old), "pre-purge ticket must remain stale");
            let state = cache.store.lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                state.key_generations.len() <= 1,
                "key generations must not accumulate for already purged URLs"
            );
        }
        // A new ticket after the invalidation barrier is valid and can fill
        // the same URL again, preserving ordinary cache behavior.
        let new = store(
            &cache,
            "app",
            "memory.example",
            "/unique-0",
            HeaderMap::new(),
            &[],
            "new",
        )
        .await;
        assert!(cache.ticket_current(&new));
        assert!(cache.get(&new).is_some());
        let stable = cache
            .ticket_scoped(
                22,
                "app",
                "http",
                "memory.example",
                "origin@127.0.0.1:8080",
                "/stable",
                &HeaderMap::new(),
            )
            .unwrap();
        assert!(cache.get(&stable).is_some(), "unrelated entries must survive");
    }
