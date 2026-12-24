mod tests {
    use super::*;

    #[test]
    fn top_table_is_bounded() {
        let mut table = TopTable::default();
        for i in 0..1000 {
            table.add(&format!("value-{i}"), 1);
        }
        assert_eq!(table.values.len(), TOP_CAPACITY);
    }

    #[test]
    fn labels_are_truncated_at_utf8_boundaries() {
        let value = "ą".repeat(200);
        let trimmed = truncate(&value, 255);
        assert!(trimmed.len() <= 255);
        assert!(trimmed.is_char_boundary(trimmed.len()));
    }

    #[test]
    fn client_ip_is_exposed_in_the_bounded_top_view() {
        let mut counters = Counters::default();
        counters.record(&(Sample {
            vhost: "site".into(),
            route: None,
            method: "GET".into(),
            path: "/".into(),
            client_ip: Some("203.0.113.7".into()),
            status: 200,
            duration_ms: 2,
            request_bytes: 10,
            response_bytes: 20,
            cache: "MISS",
            source: "web_server",
            user_agent: Some("test-agent".into()),
            country: Some("PL".into()),
        }).facts());
        let view = counters.view();
        assert_eq!(view.client_ips.len(), 1);
        assert_eq!(view.client_ips[0].value, "203.0.113.7");
        assert_eq!(view.client_ips[0].count, 1);
    }

    #[tokio::test]
    async fn saturated_analytics_queue_does_not_build_discarded_samples() {
        let analytics = Analytics::start(CancellationToken::new());
        let made = AtomicU64::new(0);
        for _ in 0..(QUEUE_CAPACITY + 5) {
            analytics.push_lazy(|| {
                made.fetch_add(1, Ordering::Relaxed);
                Sample {
                    vhost: "site".into(),
                    route: None,
                    method: "GET".into(),
                    path: "/".into(),
                    client_ip: None,
                    status: 200,
                    duration_ms: 1,
                    request_bytes: 0,
                    response_bytes: 1040,
                    cache: "BYPASS",
                    source: "reverse_proxy",
                    user_agent: None,
                    country: None,
                }
            });
        }
        assert_eq!(made.load(Ordering::Relaxed), QUEUE_CAPACITY as u64);
        assert_eq!(analytics.dropped.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn prometheus_dimensions_are_fixed_cardinality() {
        assert_eq!(method_family("GET"), "GET");
        assert_eq!(method_family("PURGE"), "OTHER");
        assert_eq!(
            user_agent_family("Mozilla/5.0 Chrome/140.0 Safari/537.36"),
            "chrome"
        );
        assert_eq!(user_agent_family("curl/8.12.1"), "curl");
        assert_eq!(user_agent_family("ExampleBot/1.0"), "bot");
    }
    #[test]
    fn status_top_list_preserves_common_and_extension_family_names() {
        let mut counters = Counters::default();
        for status in [100, 200, 302, 404, 503, 701] {
            counters.record(&(Sample {
                vhost: "test".into(),
                route: None,
                method: "GET".into(),
                path: "/".into(),
                client_ip: None,
                status,
                duration_ms: 1,
                request_bytes: 0,
                response_bytes: 1,
                cache: "BYPASS",
                source: "reverse_proxy",
                user_agent: None,
                country: None,
            }).facts());
        }
        let labels: std::collections::HashSet<_> = counters
            .view()
            .statuses
            .into_iter()
            .map(|entry| entry.value)
            .collect();
        for label in ["1xx", "2xx", "3xx", "4xx", "5xx", "7xx"] {
            assert!(labels.contains(label));
        }
    }

    #[test]
    fn user_agent_matching_is_ascii_case_insensitive_even_with_unicode() {
        for (agent, expected) in [
            ("MOZILLA/5.0 ChRoMe/120.0", "chrome"),
            ("żółw / uSER-BOT", "bot"),
            ("CURL/8.0", "curl"),
            ("wGeT/1.24", "wget"),
            ("Ąęć PYTHON-Requests", "python"),
            ("Mozilla/5.0 EdG/110", "edge"),
            ("Random ∂x/42", "other"),
        ] {
            assert_eq!(user_agent_family(agent), expected);
        }
    }

    #[tokio::test]
    async fn batched_worker_keeps_exact_counts_and_bounded_vhosts() {
        let shutdown = CancellationToken::new();
        let analytics = Analytics::start(shutdown.clone());
        for id in 0..130 {
            analytics.push(Sample {
                vhost: if id % 2 == 0 {
                    "left".into()
                } else {
                    "right".into()
                },
                route: None,
                method: "GET".into(),
                path: "/small".into(),
                client_ip: None,
                status: 200,
                duration_ms: 1,
                request_bytes: 0,
                response_bytes: 1040,
                cache: "BYPASS",
                source: "reverse_proxy",
                user_agent: None,
                country: None,
            });
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while analytics.view(Some("left")).data.requests != 65
                || analytics.view(Some("right")).data.requests != 65
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("analytics should drain two batches");
        let all = analytics.view(None).data;
        assert_eq!(all.requests, 130);
        assert_eq!(all.response_bytes, 130 * 1040);
        assert_eq!(analytics.dropped.load(Ordering::Relaxed), 0);
        assert_eq!(analytics.reset(Some("left")), 1);
        assert_eq!(analytics.view(None).data.requests, 65);
        shutdown.cancel();
    }
}
