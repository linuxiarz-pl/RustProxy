mod tests {
    use super::*;

    #[test]
    fn validation_allows_tcp_and_udp_on_same_port_but_blocks_transport_conflicts() {
        let http = crate::vhost::Listener {
            address: "127.0.0.1:8443".parse().unwrap(),
            tls: true,
            http2: true,
            http2_settings: Some(crate::settings::Http2Connections::default()),
            h2c: false,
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
        assert!(validate(&mut hosts, &[http], "127.0.0.1:9090".parse().unwrap(), None).is_ok());
        hosts[1].listen = "127.0.0.1:8443".parse().unwrap();
        assert!(validate(&mut hosts, &[http], "127.0.0.1:9090".parse().unwrap(), None).is_err());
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
