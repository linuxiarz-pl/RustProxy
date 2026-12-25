mod tests {
    use super::*;

    #[test]
    fn stream_tls_accepts_explicit_and_default_certificate() {
        let explicit: StreamTls = serde_json::from_str(r#"{"certificate_id":"site"}"#).unwrap();
        assert_eq!(explicit.certificate_id.as_deref(), Some("site"));
        let default: StreamTls = serde_json::from_str("{}").unwrap();
        assert_eq!(default.certificate_id, None);
        assert_eq!(serde_json::to_string(&default).unwrap(), "{}");
        let mut hosts = vec![Host {
            id: "tls".into(),
            upstream: "10.0.0.5:22".parse().unwrap(),
            tls: Some(default),
            ..Default::default()
        }];
        let admin = "127.0.0.1:9090".parse().unwrap();
        validate(&mut hosts, &crate::settings::Listeners::default(), &[], admin, None).unwrap();
        hosts[0].tls = Some(StreamTls { certificate_id: Some("bad id".into()) });
        assert!(validate(&mut hosts, &crate::settings::Listeners::default(), &[], admin, None).is_err());
    }

    fn named_listener(id: &str, address: &str, mode: crate::settings::ListenerMode) -> crate::settings::NamedListener {
        crate::settings::NamedListener {
            id: id.into(),
            name: id.into(),
            scope: crate::settings::ListenerScope::Public,
            mode,
            enabled: true,
            binding: crate::vhost::Listener {
                address: address.parse().unwrap(),
                tls: false,
                http2: false,
                http2_settings: None,
                h2c: false,
                proxy_protocol: false,
                http3: None,
            },
            additional_addresses: Vec::new(),
        }
    }

    #[test]
    fn stream_listener_reference_supplies_listen_address() {
        use crate::settings::ListenerMode;
        let named = crate::settings::Listeners {
            endpoints: vec![
                named_listener("ssh", "0.0.0.0:2222", ListenerMode::Stream),
                named_listener("web", "0.0.0.0:8080", ListenerMode::Http),
            ],
        };
        assert!(named.endpoints[0].bindings().is_empty(), "stream listeners must never bind as HTTP");
        let admin = "127.0.0.1:9090".parse().unwrap();
        let mut hosts = vec![Host {
            id: "ssh".into(),
            listener_id: Some("ssh".into()),
            listen: "127.0.0.1:1".parse().unwrap(),
            upstream: "10.0.0.5:22".parse().unwrap(),
            ..Default::default()
        }];
        validate(&mut hosts, &named, &[], admin, None).unwrap();
        assert_eq!(hosts[0].listen, "0.0.0.0:2222".parse().unwrap());

        hosts[0].listener_id = Some("web".into());
        let error = validate(&mut hosts, &named, &[], admin, None).unwrap_err().to_string();
        assert!(error.contains("HTTP/HTTPS listener"), "{error}");

        hosts[0].listener_id = Some("missing".into());
        assert!(validate(&mut hosts, &named, &[], admin, None).is_err());

        let http = named.endpoints[1].binding;
        let clash = crate::settings::Listeners {
            endpoints: vec![named_listener("ssh", "0.0.0.0:8080", ListenerMode::Stream)],
        };
        hosts[0].listener_id = None;
        assert!(validate(&mut hosts, &clash, &[http], admin, None).is_err());
    }

    #[test]
    fn validation_allows_tcp_and_udp_on_same_port_but_blocks_transport_conflicts() {
        let http = crate::vhost::Listener {
            address: "127.0.0.1:8443".parse().unwrap(),
            tls: true,
            http2: true,
            http2_settings: Some(crate::settings::Http2Connections::default()),
            h2c: false,
            proxy_protocol: false,
            http3: Some(crate::http3::Settings::default()),
        };
        let mut hosts = vec![
            Host {
                id: "dns-tcp".into(),
                protocol: Protocol::Tcp,
                listen: "127.0.0.1:5353".parse().unwrap(),
                upstream: "127.0.0.2:53".parse().unwrap(),
                ..Default::default()
            },
            Host {
                id: "dns-udp".into(),
                protocol: Protocol::Udp,
                listen: "127.0.0.1:5353".parse().unwrap(),
                upstream: "127.0.0.2:53".parse().unwrap(),
                ..Default::default()
            },
        ];
        assert!(validate(&mut hosts, &crate::settings::Listeners::default(), &[http], "127.0.0.1:9090".parse().unwrap(), None).is_ok());
        hosts[1].listen = "127.0.0.1:8443".parse().unwrap();
        assert!(validate(&mut hosts, &crate::settings::Listeners::default(), &[http], "127.0.0.1:9090".parse().unwrap(), None).is_err());
    }

    #[test]
    fn active_session_guard_balances_gauge_and_completion() {
        let metrics = Arc::new(Metrics::default());
        {
            let _session = ActiveSession::begin(metrics.clone());
            assert_eq!(metrics.active.load(Ordering::Relaxed), 1);
            assert_eq!(metrics.sessions_completed.load(Ordering::Relaxed), 0);
        }
        assert_eq!(metrics.active.load(Ordering::Relaxed), 0);
        assert_eq!(metrics.sessions_completed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn metrics_view_reports_l4_counters() {
        let metrics = Metrics::default();
        metrics.sessions_total.store(7, Ordering::Relaxed);
        metrics.active.store(2, Ordering::Relaxed);
        metrics.bytes_in.store(1024, Ordering::Relaxed);
        metrics.bytes_out.store(2048, Ordering::Relaxed);
        metrics.errors.store(1, Ordering::Relaxed);
        let view = metrics.view();
        assert_eq!(view.sessions_total, 7);
        assert_eq!(view.active, 2);
        assert_eq!(view.bytes_in, 1024);
        assert_eq!(view.bytes_out, 2048);
        assert_eq!(view.errors, 1);
    }
}

#[cfg(test)]
mod pool_regression {
    use super::*;

    fn backend(id: &str, port: u16) -> Backend {
        Backend {
            id: id.into(),
            address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            ..Backend::default()
        }
    }
    fn host_with_pool(protocol: Protocol) -> Host {
        Host {
            id: "pool-test".into(),
            protocol,
            listen: "127.0.0.1:19001".parse().unwrap(),
            upstream: "127.0.0.1:19002".parse().unwrap(),
            backends: vec![backend("node-a", 19002), backend("node-b", 19003)],
            ..Host::default()
        }
    }

    #[test]
    fn legacy_upstream_remains_a_single_backend() {
        let host: Host = serde_json::from_value(serde_json::json!({
            "id": "legacy", "protocol": "tcp", "listen": "127.0.0.1:19001",
            "upstream": "127.0.0.1:19002"
        }))
        .unwrap();
        assert!(host.backends.is_empty());
        assert_eq!(host.effective_backends().len(), 1);
        assert_eq!(host.effective_backends()[0].id, "primary");
        assert_eq!(host.effective_backends()[0].address, host.upstream);
        let mut hosts = vec![host];
        validate(&mut hosts, &crate::settings::Listeners::default(), &[], "127.0.0.1:9090".parse().unwrap(), None).unwrap();
    }

    #[test]
    fn backend_validation_rejects_duplicate_id_and_listener_loop() {
        let mut hosts = vec![host_with_pool(Protocol::Tcp)];
        hosts[0].backends[1].id = "node-a".into();
        assert!(validate(&mut hosts, &crate::settings::Listeners::default(), &[], "127.0.0.1:9090".parse().unwrap(), None).is_err());
        hosts[0].backends[1].id = "node-b".into();
        hosts[0].backends[1].address = hosts[0].listen;
        assert!(validate(&mut hosts, &crate::settings::Listeners::default(), &[], "127.0.0.1:9090".parse().unwrap(), None).is_err());
    }

    #[test]
    fn weighted_round_robin_respects_sequence() {
        let mut host = host_with_pool(Protocol::Tcp);
        host.backends[0].weight = 2;
        let pool = Pool::new(&host);
        let choices = (0..6)
            .map(|_| pool.choose().unwrap().runtime.id.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            choices,
            ["node-a", "node-a", "node-b", "node-a", "node-a", "node-b"]
        );
    }

    #[test]
    fn least_load_and_draining_and_cap_do_not_leak_leases() {
        let mut host = host_with_pool(Protocol::Udp);
        host.balance = BalanceAlgorithm::LeastSessions;
        let pool = Pool::new(&host);
        let first = pool.choose().unwrap();
        let second = pool.choose().unwrap();
        assert_ne!(first.runtime.id, second.runtime.id);
        assert_eq!(first.runtime.active.load(Ordering::Relaxed), 1);
        drop(first);
        drop(second);
        assert!(pool
            .backends
            .iter()
            .all(|b| b.active.load(Ordering::Relaxed) == 0));

        host.backends[0].drain = true;
        host.backends[1].max_sessions = Some(1);
        let pool = Pool::new(&host);
        let active = pool.choose().unwrap();
        assert_eq!(active.runtime.id, "node-b");
        assert!(pool.choose().is_none());
        drop(active);
        assert!(pool.choose().is_some());
        host.backends[1].enabled = false;
        assert!(Pool::new(&host).choose().is_none());
    }

    #[test]
    fn detailed_metrics_override_does_not_control_routing() {
        let mut host = host_with_pool(Protocol::Tcp);
        let legacy = Pool::new(&host);
        assert!(!legacy.backends[0].detail_enabled);
        assert!(legacy.choose().is_some());
        host.metrics_enabled = Some(true);
        host.backends[1].metrics_enabled = Some(false);
        let with_stream_default = Pool::new(&host);
        assert!(with_stream_default.backends[0].detail_enabled);
        assert!(!with_stream_default.backends[1].detail_enabled);
        host.metrics_enabled = Some(false);
        host.backends[0].metrics_enabled = Some(true);
        let override_pool = Pool::new(&host);
        assert!(override_pool.backends[0].detail_enabled);
        assert!(!override_pool.backends[1].detail_enabled);
        assert!(override_pool.choose().is_some());
    }

    #[test]
    fn tcp_hysteresis_requires_rise_and_fall() {
        let mut host = host_with_pool(Protocol::Tcp);
        host.backends[0].health.mode = HealthMode::TcpConnect;
        let pool = Pool::new(&host);
        let b = &pool.backends[0];
        assert_eq!(b.view().status, "checking");
        record_probe(b, Ok(10));
        assert_eq!(b.view().status, "checking");
        record_probe(b, Ok(12));
        assert_eq!(b.view().status, "healthy");
        record_probe(b, Err("socket unavailable".into()));
        assert_eq!(b.view().health.last_result, Some("failure"));
        assert_eq!(b.view().status, "healthy");
        record_probe(b, Err("socket unavailable".into()));
        assert_eq!(b.view().status, "unhealthy");
        assert!(!b.eligible());
        record_probe(b, Ok(9));
        record_probe(b, Ok(9));
        assert_eq!(b.view().status, "healthy");
        assert_eq!(b.view().health.last_result, Some("success"));
        assert_eq!(
            b.view().health.last_error.as_deref(),
            Some("socket unavailable")
        );
    }

    #[test]
    fn udp_without_verified_reply_is_not_healthy() {
        let mut host = host_with_pool(Protocol::Udp);
        host.backends[0].health.mode = HealthMode::UdpProbe;
        host.backends[0].health.payload_hex = "50494e47".into();
        host.backends[1].health.mode = HealthMode::UdpProbe;
        host.backends[1].health.expect_hex = Some("504f4e47".into());
        host.backends[1].health.payload_hex = "50494e47".into();
        let pool = Pool::new(&host);
        assert_eq!(pool.backends[0].view().status, "unverified");
        assert_eq!(pool.backends[1].view().status, "checking");
        host.backends[0].health.expect_hex = Some("ff".into());
        host.backends[0].health.payload_hex = "".into();
        assert!(host.backends[0].health.validate(Protocol::Udp).is_err());
    }

    #[tokio::test]
    async fn tcp_and_udp_probes_require_real_remote_responses() {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut tcp_config = backend("tcp-probe", tcp.local_addr().unwrap().port());
        tcp_config.health.mode = HealthMode::TcpConnect;
        let tcp_backend = RuntimeBackend::new(tcp_config, false);
        assert!(check_backend(&tcp_backend).await.is_ok());

        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut udp_config = backend("udp-probe", udp.local_addr().unwrap().port());
        udp_config.health.mode = HealthMode::UdpProbe;
        udp_config.health.payload_hex = "50494e47".into();
        udp_config.health.expect_hex = Some("504f4e47".into());
        let udp_backend = RuntimeBackend::new(udp_config, false);
        let task = tokio::spawn(async move {
            let mut recv = [0u8; 32];
            let (n, address) = udp.recv_from(&mut recv).await.unwrap();
            assert_eq!(&recv[..n], b"PING");
            udp.send_to(b"PONG", address).await.unwrap();
        });
        assert!(
            tokio::time::timeout(Duration::from_secs(2), check_backend(&udp_backend))
                .await
                .unwrap()
                .is_ok()
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn tcp_relay_tracks_backend_bytes_and_closes_leases() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (mut conn, _) = upstream.accept().await.unwrap();
            let mut request = [0u8; 4];
            conn.read_exact(&mut request).await.unwrap();
            conn.write_all(&request).await.unwrap();
            conn.shutdown().await.unwrap();
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut host = host_with_pool(Protocol::Tcp);
        host.listen = listener.local_addr().unwrap();
        host.backends = vec![backend("echo", upstream_addr.port())];
        host.metrics_enabled = Some(true);
        let metrics = Arc::new(Metrics::default());
        let stop = CancellationToken::new();
        let task = tokio::spawn(serve_tcp(
            host.clone(),
            listener,
            stop.clone(),
            Duration::from_secs(1),
            metrics.clone(),
            None,
        ));
        let mut client = TcpStream::connect(host.listen).await.unwrap();
        client.write_all(b"PING").await.unwrap();
        client.shutdown().await.unwrap();
        let mut reply = [0u8; 4];
        tokio::time::timeout(Duration::from_secs(2), client.read_exact(&mut reply))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&reply, b"PING");
        upstream_task.await.unwrap();
        drop(client);
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(metrics.bytes_in.load(Ordering::Relaxed), 4);
        assert_eq!(metrics.bytes_out.load(Ordering::Relaxed), 4);
        assert_eq!(metrics.active.load(Ordering::Relaxed), 0);
        let view = metrics.view();
        assert_eq!(view.backends[0].active, 0);
        assert_eq!(view.backends[0].bytes_in, Some(4));
        assert_eq!(view.backends[0].bytes_out, Some(4));
    }

    #[tokio::test]
    async fn tcp_relay_reads_and_sends_proxy_headers() {
        use crate::proxy_protocol::{header, read, Version};
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut host = host_with_pool(Protocol::Tcp);
        host.listen = listener.local_addr().unwrap();
        host.backends = vec![backend("echo", upstream_addr.port())];
        host.accept_proxy_protocol = true;
        host.send_proxy_protocol = Some(Version::V2);
        host.proxy_senders = vec!["127.0.0.0/8".parse().unwrap()];
        let metrics = Arc::new(Metrics::default());
        let stop = CancellationToken::new();
        tokio::spawn(serve_tcp(
            host.clone(),
            listener,
            stop.clone(),
            Duration::from_secs(1),
            metrics.clone(),
            None,
        ));
        let sender: SocketAddr = "192.0.2.7:50000".parse().unwrap();
        let mut client = TcpStream::connect(host.listen).await.unwrap();
        let mut bytes = header(Version::V1, Some((sender, "198.51.100.1:25".parse().unwrap())));
        bytes.extend_from_slice(b"PING");
        client.write_all(&bytes).await.unwrap();
        let (mut conn, _) = upstream.accept().await.unwrap();
        assert_eq!(read(&mut conn).await.unwrap(), Some(sender));
        let mut data = [0u8; 4];
        conn.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"PING");
        // A connection without the header is closed and counted.
        let mut plain = TcpStream::connect(host.listen).await.unwrap();
        plain.write_all(b"EHLO example.test\r\n").await.unwrap();
        let mut rest = Vec::new();
        let _ = plain.read_to_end(&mut rest).await;
        assert!(rest.is_empty());
        assert_eq!(metrics.errors.load(Ordering::Relaxed), 1);
        stop.cancel();
    }

    #[tokio::test]
    async fn udp_session_remains_on_same_backend_and_counts_packets() {
        let one = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let two = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let first_addr = one.local_addr().unwrap();
        let second_addr = two.local_addr().unwrap();
        let first_echo = tokio::spawn(async move {
            let mut buf = [0u8; 32];
            for _ in 0..2 {
                let (_, peer) = one.recv_from(&mut buf).await.unwrap();
                one.send_to(b"A", peer).await.unwrap();
            }
        });
        let second_echo = tokio::spawn(async move {
            let mut buf = [0u8; 32];
            let (_, peer) = two.recv_from(&mut buf).await.unwrap();
            two.send_to(b"B", peer).await.unwrap();
        });
        let listen = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut host = host_with_pool(Protocol::Udp);
        host.listen = listen.local_addr().unwrap();
        host.backends = vec![
            backend("a", first_addr.port()),
            backend("b", second_addr.port()),
        ];
        host.metrics_enabled = Some(true);
        let metrics = Arc::new(Metrics::default());
        let stop = CancellationToken::new();
        let task = tokio::spawn(serve_udp(
            host.clone(),
            listen,
            stop.clone(),
            metrics.clone(),
        ));
        let first_client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let second_client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut result = [0u8; 2];
        for _ in 0..2 {
            first_client.send_to(b"x", host.listen).await.unwrap();
            let (len, _) =
                tokio::time::timeout(Duration::from_secs(2), first_client.recv_from(&mut result))
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(&result[..len], b"A");
        }
        second_client.send_to(b"z", host.listen).await.unwrap();
        let (len, _) =
            tokio::time::timeout(Duration::from_secs(2), second_client.recv_from(&mut result))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(&result[..len], b"B");
        first_echo.await.unwrap();
        second_echo.await.unwrap();
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(metrics.active.load(Ordering::Relaxed), 0);
        assert_eq!(metrics.packets_in.load(Ordering::Relaxed), 3);
        assert_eq!(metrics.packets_out.load(Ordering::Relaxed), 3);
        let views = metrics.view().backends;
        assert_eq!(views[0].packets_in, Some(2));
        assert_eq!(views[1].packets_in, Some(1));
    }
}
