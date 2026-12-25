mod tests {
    use super::*;
    #[test]
    fn requested_defaults_and_infinite_idle_are_valid() {
        let s = Settings::default();
        assert_eq!(
            (
                s.alt_svc_max_age,
                s.max_concurrent_connections,
                s.max_concurrent_bidistream,
                s.max_concurrent_unistream,
                s.max_idle_timeout
            ),
            (3600, 512, 100, 100, 10)
        );
        assert!(s.transport().is_ok());
        assert!(Settings {
            max_idle_timeout: 0,
            ..s
        }
        .transport()
        .is_ok());
    }
    #[test]
    fn keep_alive_is_off_by_default_and_validated() {
        let s = Settings::default();
        assert_eq!(s.keep_alive_interval, 0);
        assert_eq!(s.keep_alive_mode, KeepAliveMode::ActiveRequests);
        assert!(s.idle_close_without_requests().is_none());
        let on = Settings {
            max_idle_timeout: 30,
            keep_alive_interval: 15,
            ..s
        };
        assert!(on.transport().is_ok());
        assert_eq!(
            on.idle_close_without_requests(),
            Some(Duration::from_secs(30))
        );
        assert!(Settings {
            keep_alive_mode: KeepAliveMode::Always,
            ..on
        }
        .idle_close_without_requests()
        .is_none());
        assert!(Settings {
            max_idle_timeout: 10,
            keep_alive_interval: 10,
            ..s
        }
        .validate()
        .is_err());
        let unlimited = Settings {
            max_idle_timeout: 0,
            keep_alive_interval: 20,
            ..s
        };
        assert!(unlimited.validate().is_ok());
        assert!(unlimited.idle_close_without_requests().is_none());
        assert!(Settings {
            keep_alive_interval: 3601,
            max_idle_timeout: 0,
            ..s
        }
        .validate()
        .is_err());
        let json: Settings =
            serde_json::from_str(r#"{"keep_alive_interval":5,"keep_alive_mode":"always"}"#)
                .unwrap();
        assert_eq!(json.keep_alive_mode, KeepAliveMode::Always);
    }
    #[test]
    fn critical_streams_and_resource_limits_are_validated() {
        assert!(Settings {
            max_concurrent_unistream: 2,
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(Settings {
            max_concurrent_connections: 0,
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(Settings {
            max_concurrent_bidistream: 0,
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(Settings {
            udp_receive_buffer_bytes: 1,
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(Settings {
            udp_send_buffer_bytes: 16 * 1024 * 1024 + 1,
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(Settings {
            udp_send_buffer_bytes: 0,
            ..Default::default()
        }
        .validate()
        .is_ok());
    }
    #[test]
    fn alt_svc_uses_latest_committed_lifetime_and_only_bound_udp() {
        let binding = Listener {
            address: "127.0.0.1:8443".parse().unwrap(),
            tls: true,
            http2: true,
            http2_settings: Some(crate::settings::Http2Connections::default()),
            h2c: false,
            proxy_protocol: false,
            http3: Some(Settings::default()),
        };
        let active = [binding];
        let mut h = HeaderMap::new();
        h.insert("alt-svc", "h3=\":9999\"".parse().unwrap());
        advertise(&mut h, Some(binding.address), true, &active, &active, true);
        assert_eq!(h["alt-svc"], "h3=\":8443\"; ma=3600");

        let mut updated = binding;
        updated.http3.as_mut().unwrap().alt_svc_max_age = 19;
        advertise(
            &mut h,
            Some(binding.address),
            true,
            &active,
            &[updated],
            true,
        );
        assert_eq!(h["alt-svc"], "h3=\":8443\"; ma=19");

        advertise(
            &mut h,
            Some(binding.address),
            false,
            &active,
            &[updated],
            true,
        );
        assert!(!h.contains_key("alt-svc"));
        advertise(
            &mut h,
            Some("127.0.0.2:8443".parse().unwrap()),
            true,
            &active,
            &[updated],
            true,
        );
        assert!(!h.contains_key("alt-svc"));

        let mut previously_h2_only = binding;
        previously_h2_only.http3 = None;
        advertise(
            &mut h,
            Some(binding.address),
            true,
            &[previously_h2_only],
            &[updated],
            true,
        );
        assert!(!h.contains_key("alt-svc"));
    }
    #[test]
    fn disabling_h3_withdraws_cached_advertisement() {
        let binding = Listener {
            address: "0.0.0.0:443".parse().unwrap(),
            tls: true,
            http2: true,
            http2_settings: None,
            h2c: false,
            proxy_protocol: false,
            http3: Some(Settings::default()),
        };
        let local = Some("192.0.2.2:443".parse().unwrap());
        let mut h = HeaderMap::new();
        advertise(&mut h, local, true, &[binding], &[binding], false);
        assert_eq!(h["alt-svc"], "clear");
        let mut disabled = binding;
        disabled.http3 = None;
        advertise(&mut h, local, true, &[binding], &[disabled], true);
        assert_eq!(h["alt-svc"], "clear");
        advertise(&mut h, local, true, &[binding], &[], true);
        assert_eq!(h["alt-svc"], "clear");
        withdraw_advertisement(&mut h, local, true, &[binding]);
        assert_eq!(h["alt-svc"], "clear");
        withdraw_advertisement(&mut h, local, false, &[binding]);
        assert!(!h.contains_key("alt-svc"));
    }
    #[test]
    fn h3_hot_changes_do_not_misreport_restart() {
        let active = Listener {
            address: "127.0.0.1:8443".parse().unwrap(),
            tls: true,
            http2: true,
            http2_settings: Some(crate::settings::Http2Connections::default()),
            h2c: false,
            proxy_protocol: false,
            http3: Some(Settings::default()),
        };
        assert!(!listeners_require_restart(&[active], &[active]));
        let mut next = active;
        let h3 = next.http3.as_mut().unwrap();
        h3.alt_svc_max_age = 0;
        h3.max_concurrent_connections = 40;
        h3.max_concurrent_bidistream = 20;
        h3.max_concurrent_unistream = 30;
        h3.max_idle_timeout = 90;
        assert!(!listeners_require_restart(&[active], &[next]));
        next.http3.as_mut().unwrap().max_concurrent_connections = 513;
        assert!(listeners_require_restart(&[active], &[next]));
        next = active;
        next.http3.as_mut().unwrap().udp_receive_buffer_bytes = 8 * 1024 * 1024;
        assert!(listeners_require_restart(&[active], &[next]));
        next = active;
        next.http3.as_mut().unwrap().udp_send_buffer_bytes = 8 * 1024 * 1024;
        assert!(listeners_require_restart(&[active], &[next]));
        next = active;
        next.http3 = None;
        assert!(listeners_require_restart(&[active], &[next]));
        next = active;
        next.address = "127.0.0.1:9443".parse().unwrap();
        assert!(listeners_require_restart(&[active], &[next]));
        next = active;
        next.http2 = false;
        assert!(listeners_require_restart(&[active], &[next]));
        assert!(listeners_require_restart(&[active], &[]));
    }
    #[test]
    fn udp_buffers_keep_legacy_config_compatible() {
        let old = r#"{"alt_svc_max_age":3600,"max_concurrent_connections":512,"max_concurrent_bidistream":100,"max_concurrent_unistream":100,"max_idle_timeout":10}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.udp_receive_buffer_bytes, 4 * 1024 * 1024);
        assert_eq!(settings.udp_send_buffer_bytes, 4 * 1024 * 1024);
        assert_eq!(
            serde_json::from_str::<Settings>(&serde_json::to_string(&settings).unwrap()).unwrap(),
            settings
        );
    }
    #[test]
    fn udp_socket_tuning_produces_readable_socket_options() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        configure_udp_socket(&socket, address, Settings::default());
        let socket = socket2::SockRef::from(&socket);
        assert!(socket.recv_buffer_size().unwrap() > 0);
        assert!(socket.send_buffer_size().unwrap() > 0);
    }
    #[test]
    fn client_cancellation_is_a_stream_event_not_an_http_400() {
        assert!(client_cancelled_code(Code::H3_REQUEST_CANCELLED));
        assert!(client_cancelled_code(Code::H3_NO_ERROR));
        assert!(!client_cancelled_code(Code::H3_MESSAGE_ERROR));
        assert!(!client_cancelled_code(Code::H3_INTERNAL_ERROR));
    }
    #[test]
    fn h3_rejects_http1_connection_specific_headers() {
        for name in ["connection", "transfer-encoding", "upgrade"] {
            let mut h = HeaderMap::new();
            h.insert(name, "anything".parse().unwrap());
            assert!(invalid_headers(&h));
        }
    }
}
