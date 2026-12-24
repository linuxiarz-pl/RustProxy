mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use tokio::sync::Semaphore;
    async fn observation() -> (Arc<Exchange>, Arc<Semaphore>) {
        let slots = Arc::new(Semaphore::new(1));
        let permit = slots.clone().acquire_owned().await.unwrap();
        let metrics = Arc::new(Metrics::default());
        metrics.active.store(1, Ordering::Relaxed);
        let exchange = Arc::new(Exchange {
            vhost_metrics: None,
            vhost: None,
            route: Mutex::new(None),
            routed: Mutex::new(None),
            header_vars: Mutex::new(None),
            log_site: Mutex::new(None),
            source: AtomicU8::new(ExchangeSource::Unresolved as u8),
            cache_effective_enabled: AtomicU8::new(0),
            transform_effective_enabled: AtomicU8::new(0),
            backend: Mutex::new(None),
            id: 1,
            request_id: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            method: "POST".into(),
            host: "localhost".into(),
            path: "/echo".into(),
            http_version: "1.1",
            transport: "h1",
            websocket_bootstrap: None,
            websocket_phase: Mutex::new(None),
            websocket_error: Mutex::new(None),
            h3_reset_code: Mutex::new(None),
            upstream_status: AtomicU16::new(0),
            upstream_error: Mutex::new(None),
            client_ip: Mutex::new(Some("127.0.0.1".into())),
            user_agent: Some("RustProxy-Test/1.0".into()),
            country: Mutex::new(Some("PL".into())),
            started: Instant::now(),
            status: AtomicU16::new(200),
            cache_status: AtomicU16::new(0),
            cache_reason: Mutex::new("not_proxy_response"),
            cache_scope: Mutex::new(None),
            cache_outcome_recorded: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            aborted: AtomicBool::new(false),
            client_body: AtomicU8::new(0),
            abandoned: AtomicBool::new(false),
            request_bytes: AtomicU64::new(0),
            response_bytes: AtomicU64::new(0),
            metrics,
            logs: Arc::new(Logs::default()),
            traffic: crate::traffic::Analytics::start(tokio_util::sync::CancellationToken::new()),
            _permit: permit,
        });
        (exchange, slots)
    }
    #[tokio::test]
    async fn cache_outcome_is_final_and_idempotent() {
        let (exchange, _) = observation().await;
        let metrics = exchange.metrics.clone();
        let cache = crate::cache::Cache::new(1);
        exchange.set_cache_outcome("site", "localhost", 2, "cache_miss");
        exchange.set_cache_outcome("site", "localhost", 1, "cache_hit");
        exchange.finish_cache_outcome(&cache);
        exchange.finish_cache_outcome(&cache);
        drop(exchange);
        let outcomes = metrics.cache_request_outcomes();
        assert_eq!(
            (
                outcomes.hits,
                outcomes.misses,
                outcomes.bypasses,
                outcomes.other
            ),
            (1, 0, 0, 0)
        );
        let totals = cache.scope_totals();
        assert_eq!(totals["site"].hits, 1);
        assert_eq!(totals["site"].misses, 0);
        assert_eq!(metrics.completed_success.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn pre_header_cancellation_discards_provisional_cache_outcome() {
        let (exchange, _) = observation().await;
        let metrics = exchange.metrics.clone();
        exchange.set_cache_outcome("site", "localhost", 2, "cache_miss");
        drop(exchange);
        let outcomes = metrics.cache_request_outcomes();
        assert_eq!(
            (
                outcomes.hits,
                outcomes.misses,
                outcomes.bypasses,
                outcomes.other
            ),
            (0, 0, 0, 1)
        );
    }

    #[tokio::test]
    async fn optimized_empty_request_keeps_exchange_until_response() {
        let (exchange, slots) = observation().await;
        let metrics = exchange.metrics.clone();
        let body =
            super::super::wrap_observed_request(Body::empty(), &exchange, Duration::from_secs(1));
        assert!(body.is_end_stream());
        drop(body);
        assert_eq!(slots.available_permits(), 0);
        drop(exchange);
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(metrics.completed.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn optimized_nonempty_request_still_meters_data_and_holds_capacity() {
        let (exchange, slots) = observation().await;
        let metrics = exchange.metrics.clone();
        let body = super::super::wrap_observed_request(
            Body::from("payload"),
            &exchange,
            Duration::from_secs(1),
        );
        assert!(!body.is_end_stream());
        drop(exchange);
        assert_eq!(slots.available_permits(), 0);
        assert_eq!(body.collect().await.unwrap().to_bytes().len(), 7);
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(metrics.bytes_in.load(Ordering::Relaxed), 7);
    }

    #[tokio::test]
    async fn permit_and_metrics_cover_both_bodies() {
        let (exchange, slots) = observation().await;
        let metrics = exchange.metrics.clone();
        let logs = exchange.logs.clone();
        let input = MeteredBody::new(
            Body::from("in"),
            exchange.clone(),
            Direction::Request,
            Duration::from_secs(1),
        );
        let output = MeteredBody::new(
            Body::from("out"),
            exchange.clone(),
            Direction::Response,
            Duration::from_secs(1),
        );
        drop(exchange);
        assert_eq!(
            input.collect().await.unwrap().to_bytes(),
            Bytes::from_static(b"in")
        );
        assert_eq!(slots.available_permits(), 0);
        assert_eq!(
            output.collect().await.unwrap().to_bytes(),
            Bytes::from_static(b"out")
        );
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(metrics.active.load(Ordering::Relaxed), 0);
        assert_eq!(metrics.bytes_in.load(Ordering::Relaxed), 2);
        assert_eq!(metrics.bytes_out.load(Ordering::Relaxed), 3);
        assert_eq!(metrics.completed.load(Ordering::Relaxed), 1);
        assert_eq!(logs.recent().len(), 1);
    }
    #[tokio::test]
    async fn idle_body_fails_and_releases_capacity() {
        let (exchange, slots) = observation().await;
        let metrics = exchange.metrics.clone();
        let pending = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let output = MeteredBody::new(
            Body::from_stream(pending),
            exchange,
            Direction::Response,
            Duration::from_millis(10),
        );
        assert!(output.collect().await.is_err());
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(metrics.errors.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn ready_and_empty_bodies_keep_accounting_without_timer_allocations() {
        for payload in ["", "ready response"] {
            let (exchange, slots) = observation().await;
            let metrics = exchange.metrics.clone();
            let logs = exchange.logs.clone();
            let mut body = MeteredBody::new(
                Body::from(payload),
                exchange,
                Direction::Response,
                Duration::from_secs(1),
            );
            assert!(body.timer.is_none());
            assert_eq!(slots.available_permits(), 0);
            let mut received = Vec::new();
            while let Some(frame) = body.frame().await {
                received.extend_from_slice(frame.unwrap().data_ref().unwrap());
                assert!(body.timer.is_none());
            }
            assert_eq!(received, payload.as_bytes());
            assert_eq!(slots.available_permits(), 1);
            assert_eq!(metrics.completed.load(Ordering::Relaxed), 1);
            assert_eq!(
                metrics.bytes_out.load(Ordering::Relaxed),
                payload.len() as u64
            );
            assert_eq!(metrics.errors.load(Ordering::Relaxed), 0);
            assert_eq!(logs.recent().len(), 1);
        }
    }

    #[tokio::test]
    async fn delayed_first_poll_does_not_extend_the_original_idle_deadline() {
        let (exchange, slots) = observation().await;
        let metrics = exchange.metrics.clone();
        let pending = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let mut body = MeteredBody::new(
            Body::from_stream(pending),
            exchange,
            Direction::Request,
            Duration::from_secs(1),
        );
        body.deadline = tokio::time::Instant::now() - Duration::from_secs(1);
        assert!(body.timer.is_none());
        let result = tokio::time::timeout(Duration::from_millis(200), body.frame()).await;
        assert!(result.unwrap().unwrap().is_err());
        assert!(body.timer.is_none());
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(metrics.errors.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn progress_resets_a_lazy_timer_and_trailers_pass_unchanged() {
        let (exchange, slots) = observation().await;
        let metrics = exchange.metrics.clone();
        let (sender, receiver) =
            tokio::sync::mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(4);
        let stream = futures_util::stream::unfold(receiver, |mut receiver| async {
            receiver.recv().await.map(|frame| (frame, receiver))
        });
        let mut body = MeteredBody::new(
            Body::new(http_body_util::StreamBody::new(stream)),
            exchange,
            Direction::Response,
            Duration::from_secs(5),
        );
        assert!(futures_util::poll!(body.frame()).is_pending());
        assert!(body.timer.is_some());
        let original_deadline = body.deadline;
        sender
            .send(Ok(Frame::data(Bytes::from_static(b"part"))))
            .await
            .unwrap();
        assert_eq!(
            body.frame().await.unwrap().unwrap().data_ref().unwrap(),
            "part"
        );
        assert!(body.deadline >= original_deadline);
        assert_eq!(body.timer.as_ref().unwrap().deadline(), body.deadline);
        let mut trailers = http::HeaderMap::new();
        trailers.insert("x-checksum", "complete".parse().unwrap());
        sender
            .send(Ok(Frame::trailers(trailers.clone())))
            .await
            .unwrap();
        drop(sender);
        assert_eq!(
            body.frame().await.unwrap().unwrap().trailers_ref(),
            Some(&trailers)
        );
        assert!(body.frame().await.is_none());
        assert!(body.timer.is_none());
        assert_eq!(metrics.bytes_out.load(Ordering::Relaxed), 4);
        assert_eq!(metrics.errors.load(Ordering::Relaxed), 0);
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn request_body_errors_are_classified_by_type_not_text() {
        let io_error = |kind| std::io::Error::new(kind, "x");
        let cases: [(axum::Error, &str); 5] = [
            (axum::Error::new(h2::Error::from(h2::Reason::CANCEL)), "body_error"),
            (axum::Error::new(std::io::Error::other("stream no longer needed")), "body_error"),
            (axum::Error::new(io_error(std::io::ErrorKind::UnexpectedEof)), "cancelled"),
            (axum::Error::new(io_error(std::io::ErrorKind::ConnectionReset)), "cancelled"),
            (
                axum::Error::new(std::io::Error::other(io_error(std::io::ErrorKind::BrokenPipe))),
                "cancelled",
            ),
        ];
        for (error, outcome) in cases {
            let (exchange, slots) = observation().await;
            let logs = exchange.logs.clone();
            let text = error.to_string();
            let inner = Body::from_stream(futures_util::stream::iter([Err::<Bytes, _>(error)]));
            let mut body = MeteredBody::new(
                inner,
                exchange.clone(),
                Direction::Request,
                Duration::from_secs(1),
            );
            assert!(body.frame().await.unwrap().is_err());
            assert!(exchange.client_body_broken());
            drop(body);
            drop(exchange);
            assert_eq!(slots.available_permits(), 1);
            assert_eq!(logs.recent()[0].outcome, outcome, "{text}");
        }
    }

    #[tokio::test]
    async fn cancellation_and_read_errors_keep_their_original_outcomes() {
        for cancel in [true, false] {
            let (exchange, slots) = observation().await;
            let metrics = exchange.metrics.clone();
            let logs = exchange.logs.clone();
            let inner = if cancel {
                Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>())
            } else {
                Body::from_stream(futures_util::stream::once(async {
                    Err::<Bytes, _>(std::io::Error::other("test read error"))
                }))
            };
            let mut body =
                MeteredBody::new(inner, exchange, Direction::Response, Duration::from_secs(1));
            if cancel {
                assert!(futures_util::poll!(body.frame()).is_pending());
                drop(body);
            } else {
                assert!(body.frame().await.unwrap().is_err());
                assert!(body.timer.is_none());
            }
            assert_eq!(slots.available_permits(), 1);
            assert_eq!(metrics.errors.load(Ordering::Relaxed), 1);
            assert_eq!(
                logs.recent()[0].outcome,
                if cancel { "cancelled" } else { "body_error" }
            );
        }
    }

    #[tokio::test]
    async fn response_body_errors_keep_the_underlying_cause_for_the_backend() {
        let cfg = serde_json::from_value(serde_json::json!({
            "listeners":{"endpoints":[{"id":"http","binding":{"address":"127.0.0.1:8080"}}]},
            "vhosts":[{
                "id":"app","frontend":{"hosts":["app.localhost"],"listener_ids":["http"]},
                "backends":[{"id":"only","url":"http://127.0.0.1:9000","allow_private":true}],
                "load_balancing":{"health_check":{"mode":"off"}}
            }]
        }))
        .unwrap();
        let policy = crate::config::ValidationPolicy {
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
        };
        let pool = crate::config::compile(cfg, 0, &policy).unwrap().pools[0].clone();
        let lease = pool
            .select("127.0.0.1".parse().unwrap(), &http::HeaderMap::new(), false)
            .unwrap()
            .lease;
        let (exchange, _slots) = observation().await;
        exchange.attach_backend(&lease);
        let context = lease.request_context().expect("request context for the backend log");
        assert_eq!((context.method.as_str(), context.path.as_str()), ("POST", "/echo"));
        let inner = Body::from_stream(futures_util::stream::once(async {
            Err::<Bytes, _>(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "Connection reset by peer (os error 104)",
            ))
        }));
        let mut body = MeteredBody::new(inner, exchange, Direction::Response, Duration::from_secs(1));
        assert!(body.frame().await.unwrap().is_err());
        let view = pool.view();
        let member = &view["members"][0];
        assert_eq!(member["last_failure_class"], "read_error");
        let detail = member["last_failure_detail"].as_str().unwrap();
        assert!(detail.starts_with("read_error: "), "{detail}");
        assert!(detail.contains("Connection reset by peer"), "{detail}");
    }

    #[tokio::test]
    async fn completion_moves_owned_fields_but_preserves_log_identity() {
        let (exchange, slots) = observation().await;
        let logs = exchange.logs.clone();
        *exchange.route.lock().unwrap() = Some("route-1".into());
        *exchange.client_ip.lock().unwrap() = Some("198.51.100.9".into());
        *exchange.country.lock().unwrap() = Some("DE".into());
        *exchange.upstream_error.lock().unwrap() = Some("upstream closed".into());
        let cache = crate::cache::Cache::new(1);
        exchange.set_cache_outcome("site", "localhost", 3, "cache_disabled");
        exchange.finish_cache_outcome(&cache);
        *exchange.websocket_error.lock().unwrap() = Some("upstream_http_error");
        *exchange.h3_reset_code.lock().unwrap() = Some("h3_general_protocol_error");
        drop(exchange);
        assert_eq!(slots.available_permits(), 1);
        let entries = logs.recent();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].route.as_deref(), Some("route-1"));
        assert_eq!(entries[0].client_ip.as_deref(), Some("198.51.100.9"));
        assert_eq!(entries[0].country.as_deref(), Some("DE"));
        assert_eq!(
            entries[0].upstream_error.as_deref(),
            Some("upstream closed")
        );
        assert_eq!(entries[0].cache_reason, "cache_disabled");
        assert_eq!(entries[0].websocket_error, Some("upstream_http_error"));
        assert_eq!(entries[0].h3_reset_code, Some("h3_general_protocol_error"));
    }

    #[tokio::test]
    async fn atomic_exchange_tags_keep_original_observability_fields() {
        let (exchange, slots) = observation().await;
        let logs = exchange.logs.clone();
        exchange.set_source(ExchangeSource::ReverseProxy);
        exchange.set_cache_enabled(false);
        exchange.set_transform_enabled(true);
        drop(exchange);
        assert_eq!(slots.available_permits(), 1);
        let entries = logs.recent();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].cache_effective_enabled, Some(false));
        assert_eq!(entries[0].transform_effective_enabled, Some(true));
        assert_eq!(entries[0].cache_reason, "not_proxy_response");
        assert_eq!(entries[0].method, "POST");
        assert_eq!(entries[0].host, "localhost");
        assert_eq!(entries[0].path, "/echo");
        assert_eq!(entries[0].request_id.len(), 64);
        assert_eq!(
            ExchangeSource::name(ExchangeSource::ReverseProxy as u8),
            "reverse_proxy"
        );
        assert_eq!(read_effective(0), None);
        assert_eq!(read_effective(1), Some(false));
        assert_eq!(read_effective(2), Some(true));
    }
}
