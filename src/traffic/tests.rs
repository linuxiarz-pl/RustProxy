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
        counters.record(Sample {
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
        });
        let view = counters.view();
        assert_eq!(view.client_ips.len(), 1);
        assert_eq!(view.client_ips[0].value, "203.0.113.7");
        assert_eq!(view.client_ips[0].count, 1);
    }

    #[tokio::test]
    async fn saturated_analytics_queue_does_not_build_discarded_samples() {
        let analytics = Analytics::start(CancellationToken::new());
        let made = AtomicU64::new(0);
        // No .await until the queue is filled: on this current-thread test
        // runtime the consumer has not removed a sample in the background.
        for _ in 0..(QUEUE_CAPACITY + 5) {
            analytics.push_lazy(|| {
                made.fetch_add(1, Ordering::Relaxed);
                Sample {
                    vhost: "site".into(), route: None, method: "GET".into(),
                    path: "/".into(), client_ip: None, status: 200,
                    duration_ms: 1, request_bytes: 0, response_bytes: 1040,
                    cache: "BYPASS", source: "reverse_proxy",
                    user_agent: None, country: None,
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
}
