mod cli_regressions {
    use super::*;

    #[test]
    fn local_admin_probe_switches_cli_to_https_on_plaintext_redirect() {
        assert_eq!(
            local_admin_scheme_from_probe(StatusCode::OK, None).unwrap(),
            "http"
        );
        assert_eq!(
            local_admin_scheme_from_probe(
                StatusCode::PERMANENT_REDIRECT,
                Some("https://127.0.0.1:9090/healthz"),
            )
            .unwrap(),
            "https"
        );
        assert!(local_admin_scheme_from_probe(
            StatusCode::PERMANENT_REDIRECT,
            Some("http://127.0.0.1:9090/healthz"),
        )
        .is_err());
    }

    #[test]
    fn live_log_filters_are_structured_not_regex_based() {
        let entry = serde_json::json!({
            "id": 7,
            "host": "api.example.test",
            "vhost": "api",
            "backend": "origin-a",
            "route": "users",
            "client_ip": "192.0.2.5",
            "method": "GET",
            "transport": "h2",
            "cache": "MISS",
            "status": 503,
            "duration_ms": 245,
            "path": "/v1/users",
            "upstream_error": "connect timeout"
        });
        let mut filters = LiveLogFilters::default();
        filters.host = Some("api.example.test".into());
        filters.status = Some("5xx".into());
        filters.errors_only = true;
        filters.slow_ms = Some(200);
        assert!(live_log_matches(&entry, &filters));
        filters.backend = Some("origin-b".into());
        assert!(!live_log_matches(&entry, &filters));
        filters.backend = None;
        filters.path_prefix = Some("/admin".into());
        assert!(!live_log_matches(&entry, &filters));
    }

    #[test]
    fn sse_parser_accepts_lf_and_crlf_frames() {
        let mut lf = b"event: log\ndata: {\"id\":1}\n\nrest".to_vec();
        assert_eq!(
            take_sse_event(&mut lf).unwrap(),
            b"event: log\ndata: {\"id\":1}".to_vec()
        );
        assert_eq!(lf, b"rest".to_vec());
        let mut crlf = b"event: gap\r\ndata: {\"dropped\":2}\r\n\r\n".to_vec();
        let event = take_sse_event(&mut crlf).unwrap();
        let event = std::str::from_utf8(&event).unwrap();
        let (kind, data) = parse_sse_event(event);
        assert_eq!(kind, Some("gap"));
        assert_eq!(data.as_deref(), Some("{\"dropped\":2}"));
    }

    #[test]
    fn sse_parser_tolerates_utf8_split_across_transport_frames() {
        let mut buffer = b"event: log\ndata: {\"path\":\"/za".to_vec();
        buffer.extend_from_slice(&[0xc5]);
        assert!(take_sse_event(&mut buffer).is_none());
        buffer.extend_from_slice(&[0xbc]);
        buffer.extend_from_slice(b"olc\"}\n\n");
        let event = take_sse_event(&mut buffer).unwrap();
        let event = std::str::from_utf8(&event).unwrap();
        let (kind, data) = parse_sse_event(event);
        assert_eq!(kind, Some("log"));
        assert_eq!(data.as_deref(), Some("{\"path\":\"/zażolc\"}"));
    }

    #[test]
    fn installed_data_dir_candidates_follow_platform_conventions() {
        let candidates = installed_data_dir_candidates();
        #[cfg(any(
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        assert_eq!(candidates, &["/var/db/rustproxy", "/var/lib/rustproxy"]);
        #[cfg(not(any(
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        assert_eq!(candidates, &["/var/lib/rustproxy", "/var/db/rustproxy"]);
    }

    #[test]
    fn explicit_data_dir_is_never_replaced_by_install_discovery() {
        let configured = PathBuf::from("/custom/rustproxy-private-state");
        assert_eq!(
            resolve_installed_data_dir(configured.clone(), true),
            configured
        );
    }

    #[test]
    fn remote_admin_plain_http_requires_only_allow_flag() {
        let local: SocketAddr = "127.0.0.1:9090".parse().unwrap();
        assert!(!validate_admin_binding(local, false, false).unwrap());

        let wildcard: SocketAddr = "0.0.0.0:9090".parse().unwrap();
        assert!(validate_admin_binding(wildcard, false, true).unwrap());
        assert!(validate_admin_binding(wildcard, false, false).is_err());
        assert!(validate_admin_binding(wildcard, true, false).unwrap());

        let concrete: SocketAddr = "192.0.2.10:9090".parse().unwrap();
        assert!(validate_admin_binding(concrete, false, true).unwrap());
        assert!(validate_admin_binding(concrete, true, false).unwrap());
    }

    #[test]
    fn local_cli_reaches_a_wildcard_administration_listener_through_loopback() {
        for (listen, expected) in [
            ("0.0.0.0:9090", "127.0.0.1:9090"),
            ("[::]:9090", "[::1]:9090"),
            ("127.0.0.1:9090", "127.0.0.1:9090"),
            ("192.0.2.10:9090", "192.0.2.10:9090"),
        ] {
            assert_eq!(
                local_admin_address(listen.parse().unwrap()),
                expected.parse().unwrap()
            );
        }
    }

    fn certificate_der(pem: &str) -> CertificateDer<'static> {
        rustls_pemfile::certs(&mut pem.as_bytes())
            .next()
            .unwrap()
            .unwrap()
    }

    #[test]
    fn local_cli_trusts_the_served_external_administration_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let certs = dir.path().join("certs");
        std::fs::create_dir(&certs).unwrap();
        let generate = |name: &str| {
            rcgen::generate_simple_self_signed(vec![name.to_owned()])
                .unwrap()
                .cert
                .pem()
        };
        let managed = generate("managed.localhost");
        std::fs::write(certs.join("default.pem"), &managed).unwrap();
        let managed = certificate_pin(&certificate_der(&managed));
        // The served certificate is outside data-dir/certs and may already be replaced on disk.
        let external = certificate_der(&generate("panel.example.test"));

        assert_eq!(
            local_admin_certificate_pins(dir.path()).unwrap(),
            vec![managed]
        );

        write_local_admin_pin(dir.path(), &external).unwrap();
        let pins = local_admin_certificate_pins(dir.path()).unwrap();
        assert_eq!(pins.len(), 2);
        assert!(pins.contains(&managed) && pins.contains(&certificate_pin(&external)));

        let next = certificate_der(&generate("panel.example.test"));
        write_local_admin_pin(dir.path(), &next).unwrap();
        let pins = local_admin_certificate_pins(dir.path()).unwrap();
        assert!(pins.contains(&certificate_pin(&next)));
        assert!(!pins.contains(&certificate_pin(&external)));

        std::fs::write(dir.path().join(LOCAL_ADMIN_PIN_FILE), "broken").unwrap();
        assert!(local_admin_certificate_pins(dir.path()).is_err());
    }
}
