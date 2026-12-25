mod tests {
    use super::*;
    fn policy() -> ValidationPolicy {
        ValidationPolicy {
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        }
    }
    fn config_with_large_responses(count: usize) -> Config {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].routes = (0..count)
            .map(|index| crate::vhost::PathRoute {
                id: format!("large-{index}"),
                path_prefix: format!("/large-{index}"),
                response: Some(crate::vhost::LocationResponse {
                    body: "x".repeat(60_000),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect();
        config
    }

    #[test]
    fn catch_all_host_serves_unmatched_names_after_exact_and_wildcard_hosts() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        let mut catch_all = config.vhosts[0].clone();
        catch_all.id = "catch-all".into();
        catch_all.frontend.hosts = vec![" * ".into()];
        config.vhosts.push(catch_all);
        let snapshot = compile(config, 1, &policy()).unwrap();
        let local = "127.0.0.1:8080".parse().unwrap();
        let vhost = |host: &str| snapshot.frontend(host, local, false).map(|f| f.id.clone());
        assert_eq!(vhost("localhost").as_deref(), Some("demo"));
        assert_eq!(vhost("demo.localhost").as_deref(), Some("demo"));
        for host in ["192.168.1.50", "app.example.org", "intranet"] {
            assert_eq!(vhost(host).as_deref(), Some("catch-all"), "{host}");
            assert!(snapshot.select_on(host, "/", local, false).is_some());
        }
    }

    #[test]
    fn catch_all_host_is_only_valid_alone() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].frontend.hosts = vec!["*.*".into()];
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.vhosts[0].frontend.hosts = vec!["*".into(), "*".into()];
        assert!(compile(config, 1, &policy()).is_err());
    }

    #[test]
    fn configuration_above_legacy_limit_compiles() {
        let config = config_with_large_responses(5);
        let bytes = serde_json::to_vec(&config).unwrap().len();
        assert!(bytes > 262_144);
        assert!(bytes <= MAX_CONFIG_BYTES);
        assert!(compile(config, 1, &policy()).is_ok());
    }

    #[test]
    fn configuration_above_new_limit_is_rejected() {
        let config = config_with_large_responses(36);
        assert!(serde_json::to_vec(&config).unwrap().len() > MAX_CONFIG_BYTES);
        let error = match compile(config, 1, &policy()) {
            Ok(_) => panic!("oversized configuration should be rejected"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("configuration too large"));
    }

    #[test]
    fn route_handles_reuse_snapshot_ownership_without_cloning_compiled_routes() {
        let snapshot =
            compile(demo_config("127.0.0.1:9000".parse().unwrap()), 1, &policy()).unwrap();
        let local = "127.0.0.1:8080".parse().unwrap();
        let first = snapshot
            .select_on_arc("localhost", "/", local, false)
            .unwrap();
        let second = snapshot
            .select_on_arc("localhost", "/child", local, false)
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(first, second));
        let legacy = snapshot.select_on("localhost", "/", local, false).unwrap();
        assert!(std::ptr::eq(first.as_ref(), legacy));
        assert!(snapshot
            .select_on_arc("not-this-host", "/", local, false)
            .is_none());
    }

    #[test]
    fn optional_forward_auth_providers_preserve_legacy_vhost_configuration() {
        let config = demo_config("127.0.0.1:9000".parse().unwrap());
        let encoded = serde_json::to_value(&config.vhosts[0]).unwrap();
        let mut legacy = encoded.as_object().unwrap().clone();
        legacy.remove("authelia");
        legacy.remove("authentik");
        legacy.remove("oidc");
        legacy.remove("authentication");
        let restored: crate::vhost::Vhost = serde_json::from_value(legacy.into()).unwrap();
        assert!(!restored.authelia.enabled);
        assert!(!restored.authentik.enabled);
        assert!(!restored.oidc.enabled);
    }

    #[test]
    fn forward_auth_selection_must_be_mutually_exclusive() {
        for (left, right) in [
            ("tinyauth", "authelia"),
            ("authelia", "authentik"),
            ("authentik", "basic"),
            ("oidc", "tinyauth"),
        ] {
            let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
            let host = &mut config.vhosts[0];
            for enabled in [left, right] {
                match enabled {
                    "tinyauth" => host.tinyauth.enabled = true,
                    "authelia" => host.authelia.enabled = true,
                    "authentik" => host.authentik.enabled = true,
                    "oidc" => host.oidc.enabled = true,
                    "basic" => host.basic_auth.enabled = true,
                    _ => unreachable!(),
                }
            }
            assert!(
                host.validate().is_err(),
                "combination {left} and {right} must be refused"
            );
        }
    }

    #[test]
    fn explicit_authentication_selection_roundtrips_and_legacy_remains_supported() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        let mut host = config.vhosts.remove(0);
        assert!(host.authentication.is_none());
        host.authentication = Some(crate::auth_provider::Choice {
            provider: crate::auth_provider::IdentityProvider::Authelia,
            method: crate::auth_provider::IntegrationMethod::Oidc,
        });
        host.oidc.enabled = true;
        host.oidc.issuer_url = "https://auth.example.com".into();
        host.oidc.client_id = "app".into();
        host.oidc.client_secret = "client-secret".into();
        host.oidc.session_secret = "a-unique-testing-session-secret-32-bytes".into();
        host.oidc.redirect_url = "https://localhost/_rustproxy/oidc/callback".into();
        assert!(host.validate().is_ok());
        let encoded = serde_json::to_value(&host).unwrap();
        assert_eq!(
            encoded["authentication"],
            serde_json::json!({"provider":"authelia","method":"oidc"})
        );
        let mut restored: crate::vhost::Vhost = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(restored.authentication, host.authentication);
        assert!(restored.validate().is_ok());
        let mut legacy = encoded.as_object().unwrap().clone();
        legacy.remove("authentication");
        let mut old: crate::vhost::Vhost = serde_json::from_value(legacy.into()).unwrap();
        assert!(old.authentication.is_none());
        assert!(old.validate().is_ok());
        host.authentication = Some(crate::auth_provider::Choice {
            provider: crate::auth_provider::IdentityProvider::PocketId,
            method: crate::auth_provider::IntegrationMethod::ForwardAuth,
        });
        assert!(host.validate().is_err());
    }

    #[test]
    fn missing_http2_settings_use_release_defaults() {
        let config: Config = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(config.http2, crate::settings::Http2Connections::default());
        config.http2.validate().unwrap();
    }

    #[test]
    fn normalized_unicode_prefix_survives_serialization_and_recompile() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].routes[0].path_prefix = "/caf%C3%A9".into();
        let first = compile(config, 0, &policy()).unwrap();
        let saved = serde_json::to_string(&first.envelope.config).unwrap();
        let second = compile(serde_json::from_str(&saved).unwrap(), 1, &policy()).unwrap();
        assert!(second.select("localhost", "/caf\u{e9}/hello").is_some());
    }
    #[test]
    fn web_server_main_source_needs_no_backend_pool() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.html"), b"hello").unwrap();
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.web_services.push(crate::web_server::Service {
            id: "site".into(),
            name: "Site".into(),
            document_root: tmp.path().to_path_buf(),
            index: vec!["index.html".into()],
            directory_listing: false,
            ..Default::default()
        });
        config.vhosts[0].source = crate::vhost::Source::WebServer {
            web_service_id: "site".into(),
        };
        config.vhosts[0].backends.clear();
        config.vhosts[0].routes.clear();
        let snapshot = compile(config, 1, &policy()).unwrap();
        let route = snapshot.select("localhost", "/").unwrap();
        assert!(matches!(&route.source, CompiledSource::WebServer(_)));
        assert!(route.pool.is_none());
        assert!(route.backend.is_none());
        assert!(snapshot.pools.is_empty());
    }

    #[test]
    fn web_server_and_reverse_proxy_can_share_one_vhost() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.html"), b"hello").unwrap();
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.web_services.push(crate::web_server::Service {
            id: "site".into(),
            name: "Site".into(),
            document_root: tmp.path().to_path_buf(),
            index: vec!["index.html".into()],
            directory_listing: false,
            ..Default::default()
        });
        let host = &mut config.vhosts[0];
        host.source = crate::vhost::Source::WebServer {
            web_service_id: "site".into(),
        };
        host.routes = vec![crate::vhost::PathRoute {
            id: "api".into(),
            path_prefix: "/api".into(),
            source: crate::vhost::Source::ReverseProxy,
            ..Default::default()
        }];
        let snapshot = compile(config, 1, &policy()).unwrap();
        let root = snapshot.select("localhost", "/").unwrap();
        let api = snapshot.select("localhost", "/api/test").unwrap();
        assert!(matches!(&root.source, CompiledSource::WebServer(_)));
        assert!(matches!(&api.source, CompiledSource::ReverseProxy));
        assert!(api.pool.is_some());
        assert!(api.backend.is_some());
    }

    /// Older releases reject unknown fields, so a rollback needs a configuration without the
    /// settings that are not used.
    #[test]
    fn unused_new_settings_are_not_written() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.web_services.push(Default::default());
        config.streams.push(Default::default());
        config.listeners = crate::settings::Listeners::from_startup(
            "127.0.0.1:80".parse().unwrap(),
            Some("127.0.0.1:443".parse().unwrap()),
        );
        let text = serde_json::to_string(&config).unwrap();
        assert!(!text.contains("proxy_protocol") && !text.contains("file_cache"), "{text}");
    }

    #[test]
    fn one_web_service_can_be_reused_by_multiple_vhosts() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.html"), b"shared").unwrap();
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.web_services.push(crate::web_server::Service {
            id: "shared-site".into(),
            name: "Shared site".into(),
            document_root: tmp.path().to_path_buf(),
            index: vec!["index.html".into()],
            directory_listing: false,
            ..Default::default()
        });
        let first = &mut config.vhosts[0];
        first.source = crate::vhost::Source::WebServer {
            web_service_id: "shared-site".into(),
        };
        first.backends.clear();
        first.routes.clear();

        let mut second = first.clone();
        second.id = "shared-second".into();
        second.frontend.hosts = vec!["second.localhost".into()];
        config.vhosts.push(second);

        let snapshot = compile(config, 1, &policy()).unwrap();
        let first_route = snapshot.select("localhost", "/").unwrap();
        let second_route = snapshot.select("second.localhost", "/").unwrap();
        assert!(
            matches!(&first_route.source, CompiledSource::WebServer(service) if service.id == "shared-site")
        );
        assert!(
            matches!(&second_route.source, CompiledSource::WebServer(service) if service.id == "shared-site")
        );
    }

    #[test]
    fn unknown_web_service_reference_is_rejected() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].source = crate::vhost::Source::WebServer {
            web_service_id: "missing".into(),
        };
        let error = compile(config, 1, &policy()).unwrap_err().to_string();
        assert!(error.contains("unknown Web Service"), "{error}");
    }

    #[test]
    fn missing_source_fields_remain_reverse_proxy_for_old_configs() {
        let source: crate::vhost::Source =
            serde_json::from_value(serde_json::json!({"type":"reverse_proxy"})).unwrap();
        assert_eq!(source, crate::vhost::Source::ReverseProxy);
        let route: crate::vhost::PathRoute =
            serde_json::from_value(serde_json::json!({"id":"legacy"})).unwrap();
        assert_eq!(route.source, crate::vhost::Source::ReverseProxy);
    }

    #[test]
    fn host_normalization() {
        assert_eq!(request_host("EXAMPLE.com.:8080").unwrap(), "example.com");
        assert_eq!(request_host("example.com:65535").unwrap(), "example.com");
        assert_eq!(request_host("[::1]").unwrap(), "::1");
        assert_eq!(request_host("[::1]:8080").unwrap(), "::1");
        assert_eq!(request_host("a:").unwrap(), "a");
        assert_eq!(request_host("[::1]:").unwrap(), "::1");
        for invalid in [
            "",
            "a..b",
            "*.test",
            "a/b",
            "user@host",
            "-bad.test",
            "a:99999",
            "a:0",
            "a:abc",
            "[::1]:99999",
            "[::1]:0",
            "[::1]suffix",
            "[::1]suffix:80",
        ] {
            assert!(request_host(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn wildcard_host_patterns_are_normalized_and_exact_hosts_win() {
        assert_eq!(
            normalize_host_pattern("*.Example.TEST.").unwrap(),
            "*.example.test"
        );
        for invalid in ["*", "foo.*.test", "*.com", "*.*.example.test"] {
            assert!(normalize_host_pattern(invalid).is_err(), "{invalid}");
        }

        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].id = "wildcard".into();
        c.vhosts[0].frontend.hosts = vec!["*.example.test".into()];
        let mut exact = c.vhosts[0].clone();
        exact.id = "exact".into();
        exact.frontend.hosts = vec!["api.example.test".into()];
        c.vhosts.push(exact);
        let snapshot = compile(c, 1, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        assert_eq!(
            snapshot
                .select_on("api.example.test", "/", local, false)
                .unwrap()
                .id,
            "exact/main"
        );
        assert_eq!(
            snapshot
                .select_on("www.example.test", "/", local, false)
                .unwrap()
                .id,
            "wildcard/main"
        );
    }
    #[test]
    fn logging_vhost_resolution_reuses_router_host_precedence() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].id = "wildcard".into();
        config.vhosts[0].frontend.hosts = vec!["*.example.test".into()];
        let mut exact = config.vhosts[0].clone();
        exact.id = "exact".into();
        exact.frontend.hosts = vec!["api.example.test".into()];
        config.vhosts.push(exact);
        let snapshot = compile(config, 1, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();

        let routed = snapshot
            .resolve_logging_vhost(
                local,
                false,
                Some("wildcard"),
                Some("api.example.test"),
                None,
                None,
            )
            .unwrap();
        assert_eq!(routed.vhost, "wildcard");
        assert_eq!(routed.matched_by, "router");

        let exact = snapshot
            .resolve_logging_vhost(
                local,
                false,
                None,
                Some("API.EXAMPLE.TEST:8080"),
                None,
                None,
            )
            .unwrap();
        assert_eq!(exact.vhost, "exact");
        assert_eq!(exact.matched_by, "authority");

        let wildcard = snapshot
            .resolve_logging_vhost(
                local,
                false,
                None,
                None,
                Some("www.example.test:8080"),
                None,
            )
            .unwrap();
        assert_eq!(wildcard.vhost, "wildcard");
        assert_eq!(wildcard.matched_by, "host");

        let sni = snapshot
            .resolve_logging_vhost(local, false, None, None, None, Some("api.example.test"))
            .unwrap();
        assert_eq!(sni.vhost, "exact");
        assert_eq!(sni.matched_by, "sni");

        assert!(snapshot
            .resolve_logging_vhost(local, false, None, None, None, Some("unknown.test"))
            .is_none());
        assert!(snapshot
            .resolve_logging_vhost(local, false, None, None, None, None)
            .is_none());
    }

    #[test]
    fn reusable_acl_profile_reference_is_compiled_and_unknown_reference_fails() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.acl_profiles = serde_json::from_value(serde_json::json!([{
            "id":"office", "name":"Office",
            "acl":{"default":"deny","rules":[{"network":"10.0.0.0/8","action":"allow"}]},
            "country_access":{"mode":"block","countries":["RU"]}
        }]))
        .unwrap();
        c.vhosts[0].acl_profile_id = Some("office".into());
        let snapshot = compile(c.clone(), 1, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let frontend = snapshot.frontend("localhost", local, false).unwrap();
        assert_eq!(frontend.acl_profile_id.as_deref(), Some("office"));
        assert!(frontend
            .profile_acl
            .as_ref()
            .unwrap()
            .allows("10.2.3.4".parse().unwrap()));
        assert!(!frontend
            .profile_acl
            .as_ref()
            .unwrap()
            .allows("192.0.2.1".parse().unwrap()));
        assert!(!frontend.profile_country_access.allows(Some("RU")));

        c.vhosts[0].acl_profile_id = Some("missing".into());
        assert!(compile(c, 2, &policy()).is_err());
    }

    #[test]
    fn rfc8441_is_advertised_only_on_opted_in_h2_capable_listener() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].websockets = true;
        c.vhosts[0].websocket_rfc8441 = true;
        let error = compile(c.clone(), 1, &policy()).unwrap_err().to_string();
        assert!(error.contains("HTTP/2-capable listener"), "{error}");

        c.listeners.endpoints[0].binding.h2c = true;
        let snapshot = compile(c.clone(), 2, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        assert!(snapshot.websocket_rfc8441_on(local, false));
        assert!(!snapshot.websocket_rfc8441_on(local, true));

        c.vhosts[0].websocket_rfc8441 = false;
        let snapshot = compile(c, 3, &policy()).unwrap();
        assert!(!snapshot.websocket_rfc8441_on(local, false));
    }
    #[test]
    fn force_ssl_requires_plain_http_and_chooses_https_target() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].force_ssl = true;
        let error = compile(c.clone(), 1, &policy()).unwrap_err().to_string();
        assert!(
            error.contains("at least one selected TLS listener"),
            "{error}"
        );

        c.listeners.endpoints.push(crate::settings::NamedListener {
            id: "https-a".into(),
            name: "HTTPS A".into(),
            scope: crate::settings::ListenerScope::Internal,
            mode: crate::settings::ListenerMode::Http,
            enabled: true,
            binding: crate::vhost::Listener {
                address: "127.0.0.1:8443".parse().unwrap(),
                tls: true,
                http2: true,
                http2_settings: Some(crate::settings::Http2Connections::default()),
                h2c: false,
                proxy_protocol: false,
                http3: None,
            },
            additional_addresses: vec![],
        });
        c.listeners.endpoints.push(crate::settings::NamedListener {
            id: "https-b".into(),
            name: "HTTPS B".into(),
            scope: crate::settings::ListenerScope::Internal,
            mode: crate::settings::ListenerMode::Http,
            enabled: true,
            binding: crate::vhost::Listener {
                address: "127.0.0.1:9443".parse().unwrap(),
                tls: true,
                http2: true,
                http2_settings: Some(crate::settings::Http2Connections::default()),
                h2c: false,
                proxy_protocol: false,
                http3: None,
            },
            additional_addresses: vec![],
        });
        c.vhosts[0].frontend.listener_ids = vec!["http".into(), "https-a".into(), "https-b".into()];
        let error = compile(c.clone(), 2, &policy()).unwrap_err().to_string();
        assert!(error.contains("cannot choose an HTTPS target"), "{error}");

        c.listeners
            .endpoints
            .iter_mut()
            .find(|item| item.id == "https-b")
            .unwrap()
            .binding
            .address = "127.0.0.1:443".parse().unwrap();
        let snapshot = compile(c.clone(), 3, &policy()).unwrap();
        let frontend = snapshot
            .frontend("localhost", "127.0.0.1:8080".parse().unwrap(), false)
            .unwrap();
        assert_eq!(frontend.https_redirect_port, Some(443));

        c.vhosts[0].frontend.listener_ids = vec!["https-a".into(), "https-b".into()];
        let error = compile(c, 4, &policy()).unwrap_err().to_string();
        assert!(error.contains("plain HTTP listener"), "{error}");
    }
    #[test]
    fn preserve_host_is_valid_with_every_upstream_protocol() {
        for protocol in [
            UpstreamProtocol::Http1,
            UpstreamProtocol::Auto,
            UpstreamProtocol::Http2,
            UpstreamProtocol::H2,
        ] {
            let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
            let member = &mut config.vhosts[0].backends[0];
            member.url = "https://10.87.20.2:443".into();
            member.allow_private = true;
            member.preserve_host = true;
            member.protocol = protocol;
            let snapshot = compile(config, 1, &policy()).unwrap();
            assert!(snapshot.pools[0].members[0].backend.preserve_host);
        }
    }

    #[test]
    fn backend_tls_server_name_keeps_network_origin_and_changes_verified_request_name() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].backends[0].url = "https://10.87.20.2:443".into();
        c.vhosts[0].backends[0].allow_private = true;
        c.vhosts[0].backends[0].tls_server_name = Some("Backend.Unitra.Internal.".into());
        let s = compile(c, 1, &policy()).unwrap();
        let backend = &s.pools[0].members[0].backend;
        assert_eq!(backend.origin, "https://10.87.20.2:443");
        assert_eq!(
            backend.request_origin,
            "https://backend.unitra.internal:443"
        );
    }
    #[test]
    fn tls_server_name_is_https_dns_only() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].backends[0].tls_server_name = Some("backend.internal".into());
        assert!(compile(c.clone(), 1, &policy()).is_err());
        c.vhosts[0].backends[0].url = "https://10.87.20.2:443".into();
        c.vhosts[0].backends[0].tls_server_name = Some("10.87.20.2".into());
        assert!(compile(c, 1, &policy()).is_err());
    }
    #[test]
    fn backend_tls_verification_defaults_off_and_can_be_enabled_explicitly() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        assert!(!c.vhosts[0].backends[0].tls_verify);
        assert!(compile(c.clone(), 1, &policy()).is_ok());

        c.vhosts[0].backends[0].url = "https://10.87.20.2:443".into();
        c.vhosts[0].backends[0].allow_private = true;
        c.vhosts[0].backends[0].tls_ca_pem = Some("not a certificate".into());
        assert!(compile(c.clone(), 1, &policy()).is_ok());

        c.vhosts[0].backends[0].tls_verify = true;
        assert!(compile(c, 1, &policy()).is_err());
    }
    #[test]
    fn redirect_hosts_share_listener_routing_without_opening_vhost_routes() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.redirects = serde_json::from_value(serde_json::json!([{
            "id":"legacy","name":"Legacy","frontend":{"hosts":["old.localhost"],"listener_ids":["http"]},
            "rules":[{"id":"root","target":"https://new.localhost/","status_code":308}]
        }])).unwrap();
        let snapshot = compile(c, 1, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let (_host, rule) = snapshot
            .redirect_on("old.localhost", "/a", local, false)
            .unwrap();
        assert_eq!(rule.id, "root");
        assert!(snapshot
            .select_on("old.localhost", "/a", local, false)
            .is_none());
    }

    #[test]
    fn custom_locations_override_but_main_vhost_remains_fallback() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        let mut custom = c.vhosts[0].routes[0].clone();
        custom.id = "test".into();
        custom.path_prefix = "/test".into();
        custom.response = Some(crate::vhost::LocationResponse {
            status: 200,
            content_type: "text/plain".into(),
            body: "ok".into(),
        });
        c.vhosts[0].routes.push(custom);
        let snapshot = compile(c, 1, &policy()).unwrap();

        assert_eq!(
            snapshot.select("localhost", "/test").unwrap().id,
            "demo/test"
        );
        assert_eq!(
            snapshot.select("localhost", "/test/a").unwrap().id,
            "demo/test"
        );
        assert_eq!(snapshot.select("localhost", "/").unwrap().id, "demo/main");
        assert_eq!(
            snapshot.select("localhost", "/abc").unwrap().id,
            "demo/main"
        );
        assert_eq!(
            snapshot.select("localhost", "/static/a.js").unwrap().id,
            "demo/main"
        );
        assert!(snapshot.envelope.config.vhosts[0]
            .routes
            .iter()
            .all(|route| !route.is_legacy_main_fallback()));
    }

    #[test]
    fn deliberate_root_custom_location_can_override_main_fallback() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        let root = &mut c.vhosts[0].routes[0];
        root.response = Some(crate::vhost::LocationResponse {
            status: 204,
            content_type: "text/plain".into(),
            body: String::new(),
        });
        let snapshot = compile(c, 1, &policy()).unwrap();
        assert_eq!(
            snapshot.select("localhost", "/anything").unwrap().id,
            "demo/root"
        );
    }

    #[test]
    fn direct_admin_listener_backend_is_marked_for_guarded_control_plane_use() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.administration.listen = Some("0.0.0.0:9090".parse().unwrap());
        c.administration.tls = true;
        c.vhosts[0].backends[0].url = "https://127.0.0.1:9090".into();
        c.vhosts[0].backends[0].allow_private = true;
        c.vhosts[0].backends[0].accept_local_listener_risk = true;
        let snapshot = compile(c, 1, &policy()).unwrap();
        assert!(snapshot.pools[0].members[0].backend.targets_admin_listener);
    }

    #[test]
    fn backend_diagnostic_flags_compile_to_frontend() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].backend_header = true;
        c.vhosts[0].backend_timing_header = true;
        let snapshot = compile(c, 1, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let frontend = snapshot.frontend("localhost", local, false).unwrap();
        assert!(frontend.backend_header);
        assert!(frontend.backend_timing_header);
    }

    #[test]
    fn path_boundaries() {
        assert!(prefix_matches("/api", "/api"));
        assert!(prefix_matches("/api", "/api/users"));
        assert!(!prefix_matches("/api", "/apix"));
        assert!(prefix_matches("/api/", "/api/"));
        assert!(prefix_matches("/api/", "/api/users"));
        assert!(!prefix_matches("/api/", "/api"));
        assert!(!prefix_matches("/api/", "/apix"));
        assert!(prefix_matches("/", "/anything"));
    }
    #[test]
    fn invalid_per_backend_health_policy_rejected_without_global_override() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].backends[0].health_check = Some(crate::balance::HealthCheck {
            mode: crate::balance::HealthMode::Http,
            interval_ms: 300,
            timeout_ms: 400,
            slow_response_ms: 0,
            ..Default::default()
        });
        assert!(compile(c.clone(), 1, &policy()).is_err());
        c.vhosts[0].backends[0]
            .health_check
            .as_mut()
            .unwrap()
            .timeout_ms = 200;
        assert!(compile(c, 1, &policy()).is_ok());
    }
    #[test]
    fn private_requires_opt_in_and_metadata_always_denied() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        assert!(compile(c.clone(), 1, &policy()).is_ok());
        c.vhosts[0].backends[0].allow_private = false;
        assert!(compile(c.clone(), 1, &policy()).is_err());
        c.vhosts[0].backends[0].allow_private = true;
        for target in [
            "http://169.254.169.254",
            "http://100.100.100.200",
            "http://0.0.0.0",
            "http://127.0.0.1:9090",
            "http://[::ffff:169.254.169.254]",
            "http://[fe80::1]",
            "http://user:pass@127.0.0.1:9000",
        ] {
            c.vhosts[0].backends[0].url = target.into();
            assert!(compile(c.clone(), 1, &policy()).is_err(), "{target}");
        }
        c.vhosts[0].backends[0].url = "http://127.0.0.1:9090".into();
        c.vhosts[0].backends[0].accept_local_listener_risk = true;
        assert!(compile(c.clone(), 1, &policy()).is_ok());
        c.vhosts[0].backends[0].allow_private = false;
        assert!(compile(c, 1, &policy()).is_err());
    }
    #[test]
    fn longest_prefix_and_aliases() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        let mut specific = c.vhosts[0].routes[0].clone();
        specific.id = "api".into();
        specific.path_prefix = "/api".into();
        c.vhosts[0].routes.push(specific);
        let s = compile(c, 7, &policy()).unwrap();
        assert_eq!(s.select("localhost", "/api/x").unwrap().id, "demo/api");
        assert_eq!(s.select("demo.localhost", "/apix").unwrap().id, "demo/main");
        assert!(s.select("unknown", "/").is_none());
        assert_eq!(s.envelope.revision, 7);
    }
    #[test]
    fn nginx_style_location_precedence_exact_priority_regex_prefix() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].routes[0].id = "root".into();

        let mut prefix = c.vhosts[0].routes[0].clone();
        prefix.id = "api-prefix".into();
        prefix.path_prefix = "/api".into();

        let mut regex = c.vhosts[0].routes[0].clone();
        regex.id = "api-regex".into();
        regex.match_type = crate::vhost::PathMatch::Regex;
        regex.path_prefix = r"^/api/v[0-9]+/".into();

        let mut exact = c.vhosts[0].routes[0].clone();
        exact.id = "api-exact".into();
        exact.match_type = crate::vhost::PathMatch::Exact;
        exact.path_prefix = "/api/v1/fixed".into();

        let mut trailing_exact = c.vhosts[0].routes[0].clone();
        trailing_exact.id = "trailing-exact".into();
        trailing_exact.match_type = crate::vhost::PathMatch::Exact;
        trailing_exact.path_prefix = "/trailing/".into();

        c.vhosts[0]
            .routes
            .extend([prefix.clone(), regex, exact, trailing_exact]);
        let snapshot = compile(c.clone(), 1, &policy()).unwrap();
        assert_eq!(
            snapshot.select("localhost", "/api/v1/fixed").unwrap().id,
            "demo/api-exact"
        );
        assert_eq!(
            snapshot.select("localhost", "/api/v2/users").unwrap().id,
            "demo/api-regex"
        );
        assert_eq!(
            snapshot.select("localhost", "/api/plain").unwrap().id,
            "demo/api-prefix"
        );
        assert_eq!(
            snapshot.select("localhost", "/trailing/").unwrap().id,
            "demo/trailing-exact"
        );
        assert_eq!(
            snapshot.select("localhost", "/trailing").unwrap().id,
            "demo/main"
        );

        c.vhosts[0].routes.retain(|route| route.id != "api-prefix");
        prefix.match_type = crate::vhost::PathMatch::PrefixPriority;
        prefix.id = "api-priority".into();
        c.vhosts[0].routes.push(prefix);
        let snapshot = compile(c, 2, &policy()).unwrap();
        assert_eq!(
            snapshot.select("localhost", "/api/v2/users").unwrap().id,
            "demo/api-priority"
        );
    }
    #[test]
    fn location_rewrites_are_normalized_and_regex_captures_expand() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        let route = &mut c.vhosts[0].routes[0];
        route.match_type = crate::vhost::PathMatch::Regex;
        route.path_prefix = r"^/api/v([0-9]+)(/.*)$".into();
        route.rewrite = crate::vhost::PathRewrite {
            mode: crate::vhost::RewriteMode::Regex,
            value: "/service/${1}${2}".into(),
        };
        let snapshot = compile(c, 1, &policy()).unwrap();
        let selected = snapshot.select("localhost", "/api/v42/items").unwrap();
        assert_eq!(
            selected
                .rewritten_path("/api/v42/items")
                .unwrap()
                .as_deref(),
            Some("/service/42/items")
        );
        assert_eq!(
            selected
                .rewritten_path("/api/v42/Ubuntu 14.04 LTS")
                .unwrap()
                .as_deref(),
            Some("/service/42/Ubuntu 14.04 LTS")
        );
    }
    #[test]
    fn web_service_prefix_mount_rewrite_keeps_absolute_script_paths() {
        for prefix in ["/console", "/console/"] {
            let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
            let route = &mut config.vhosts[0].routes[0];
            route.id = "mount".into();
            route.match_type = crate::vhost::PathMatch::Prefix;
            route.path_prefix = prefix.into();
            route.rewrite = crate::vhost::PathRewrite {
                mode: crate::vhost::RewriteMode::StripPrefix,
                value: String::new(),
            };
            let snapshot = compile(config.clone(), 1, &policy()).unwrap();
            let selected = snapshot.select("localhost", "/console/status.php").unwrap();
            assert_eq!(selected.rewritten_path("/console/status.php").unwrap().as_deref(), Some("/status.php"));
            assert_eq!(selected.rewritten_path("/console/").unwrap().as_deref(), Some("/"));
            config.vhosts[0].routes[0].rewrite = crate::vhost::PathRewrite {
                mode: crate::vhost::RewriteMode::ReplacePrefix,
                value: "/internal".into(),
            };
            let snapshot = compile(config, 1, &policy()).unwrap();
            assert_eq!(snapshot.select("localhost", "/console/status.php").unwrap()
                .rewritten_path("/console/status.php").unwrap().as_deref(), Some("/internal/status.php"));
        }
    }

    #[test]
    fn custom_location_response_is_validated() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].routes[0].response = Some(crate::vhost::LocationResponse {
            status: 200,
            content_type: "application/json".into(),
            body: r#"{"ok":true}"#.into(),
        });
        assert!(compile(c.clone(), 1, &policy()).is_ok());
        c.vhosts[0].routes[0].response.as_mut().unwrap().status = 199;
        assert!(compile(c.clone(), 1, &policy()).is_err());
        c.vhosts[0].routes[0].response.as_mut().unwrap().status = 200;
        c.vhosts[0].routes[0]
            .response
            .as_mut()
            .unwrap()
            .content_type = "text/plain\r\nx-bad: 1".into();
        assert!(compile(c, 1, &policy()).is_err());
    }
    #[test]
    fn local_response_hosts_reserve_frontends_and_do_not_require_backends() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.not_found_hosts = serde_json::from_value(serde_json::json!([{
            "id":"missing",
            "name":"Missing site",
            "frontend":{"hosts":["missing.localhost"],"listener_ids":["http"]},
            "page":{"kind":"html","status":404,"html":"<h1>Not found</h1>"}
        }]))
        .unwrap();
        let snapshot = compile(c.clone(), 1, &policy()).unwrap();
        let local: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let host = snapshot
            .not_found_host_on("missing.localhost", local, false)
            .unwrap();
        assert_eq!(host.id, "missing");
        assert_eq!(host.page.status, Some(404));

        c.not_found_hosts[0].frontend.hosts = vec!["localhost".into()];
        assert!(compile(c, 2, &policy()).is_err());
    }

    #[test]
    fn conflicts_are_rejected() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].routes[0].path_prefix = "/api".into();
        let mut duplicate = c.vhosts[0].routes[0].clone();
        duplicate.id = "other".into();
        c.vhosts[0].routes.push(duplicate);
        assert!(compile(c, 0, &policy()).is_err());
    }
    #[test]
    fn invalid_section_is_named_in_the_error_and_non_ascii_server_header_loads() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.server_header.mode = crate::settings::ServerMode::Custom;
        config.server_header.value = "RustProxy 🍆 zażółć".into();
        assert!(compile(config.clone(), 1, &policy()).is_ok());
        config.server_header.value = "bad\r\nx: y".into();
        let error = format!("{:#}", compile(config, 1, &policy()).unwrap_err());
        assert!(error.starts_with("server_header: "), "{error}");
    }

    #[test]
    fn tls12_only_vhost_override_is_valid_without_http3_listener() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].tls_policy = Some(crate::tls::ProtocolPolicy {
            tls12: true,
            tls13: false,
            cipher_suites: vec![],
            post_quantum: false,
            secp384r1: None,
            key_exchange_groups: vec![],
            early_data: false,
        });
        assert!(compile(c, 1, &policy()).is_ok());
    }

    #[test]
    fn early_data_vhost_override_requires_global_opt_in_and_reaches_server_configs() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].tls_policy = Some(crate::tls::ProtocolPolicy {
            early_data: true,
            ..crate::tls::ProtocolPolicy::default()
        });
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.tls.policy.early_data = true;
        let snapshot = compile(config.clone(), 1, &policy()).unwrap();
        if let Some(tls) = &snapshot.tls {
            assert_eq!(tls.max_early_data_size, crate::tls::early::MAX_EARLY_DATA);
            assert!(tls.send_half_rtt_data);
        }
        config.tls.policy.tls13 = false;
        config.tls.policy.tls12 = true;
        assert!(config.tls.policy.validate().is_err());
    }

    #[test]
    fn pqc_vhost_override_requires_global_opt_in_and_can_opt_out() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].tls_policy = Some(crate::tls::ProtocolPolicy {
            post_quantum: true,
            ..crate::tls::ProtocolPolicy::default()
        });
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.tls.policy.post_quantum = true;
        assert!(compile(config.clone(), 1, &policy()).is_ok());
        config.vhosts[0].tls_policy = Some(crate::tls::ProtocolPolicy::default());
        assert!(compile(config.clone(), 1, &policy()).is_ok());
        config.tls.policy.post_quantum = false;
        assert!(compile(config, 1, &policy()).is_ok());
    }

    #[test]
    fn p384_legacy_vhost_override_inherits_global_disabled_setting() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.tls.policy.secp384r1 = Some(false);
        config.vhosts[0].tls_policy = Some(crate::tls::ProtocolPolicy::default());
        assert!(compile(config.clone(), 1, &policy()).is_ok());
        config.vhosts[0].tls_policy.as_mut().unwrap().secp384r1 = Some(true);
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.vhosts[0].tls_policy.as_mut().unwrap().secp384r1 = Some(false);
        assert!(compile(config, 1, &policy()).is_ok());
    }

    #[test]
    fn persisted_remote_administration_requires_tls() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.administration.listen = Some("192.0.2.10:9090".parse().unwrap());
        assert!(compile(c.clone(), 1, &policy()).is_err());
        c.administration.tls = true;
        assert!(compile(c, 1, &policy()).is_ok());
    }
    #[test]
    fn legacy_startup_remote_administration_is_left_to_cli_risk_gate() {
        let mut p = policy();
        p.admin_addr = "0.0.0.0:9090".parse().unwrap();
        let c = demo_config("127.0.0.1:9000".parse().unwrap());
        assert!(c.administration.listen.is_none());
        assert!(compile(c, 1, &p).is_ok());
    }

    #[test]
    fn www_redirect_claims_companion_hostname_and_keeps_first_host_canonical() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts = vec!["example.test".into()];
        c.vhosts[0].www_redirect = true;
        let snapshot = compile(c, 1, &policy()).unwrap();
        assert!(snapshot.select("www.example.test", "/path").is_some());
        let frontend = snapshot
            .frontend("www.example.test", "127.0.0.1:8080".parse().unwrap(), false)
            .unwrap();
        assert_eq!(
            frontend.www_redirect.as_ref(),
            Some(&("www.example.test".into(), "example.test".into()))
        );
    }

    #[test]
    fn multiple_domains_share_vhost_and_selected_canonical_redirect() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts =
            vec!["suba.local".into(), "subb.local".into(), "site.test".into()];
        c.vhosts[0].www_redirect = true;
        c.vhosts[0].www_redirect_target = Some("site.test".into());
        let snapshot = compile(c, 1, &policy()).unwrap();
        for hostname in ["suba.local", "subb.local", "site.test", "www.site.test"] {
            assert!(snapshot.select(hostname, "/same").is_some(), "{hostname}");
        }
        for hostname in ["suba.local", "subb.local", "www.site.test"] {
            let frontend = snapshot
                .frontend(hostname, "127.0.0.1:8080".parse().unwrap(), false)
                .unwrap();
            assert_eq!(
                frontend.www_redirect.as_ref(),
                Some(&("www.site.test".into(), "site.test".into()))
            );
        }
    }

    #[test]
    fn implicit_www_target_is_claimed_and_other_domain_stays_independent() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts = vec!["suba.local".into(), "subb.local".into()];
        c.vhosts[0].www_redirect = true;
        c.vhosts[0].www_redirect_target = Some("www.subb.local".into());
        let snapshot = compile(c, 1, &policy()).unwrap();
        for host in ["suba.local", "subb.local", "www.subb.local"] {
            assert!(snapshot.select(host, "/path").is_some(), "{host}");
        }
        assert!(snapshot.select("www.suba.local", "/path").is_none());
        let frontend = snapshot
            .frontend("subb.local", "127.0.0.1:8080".parse().unwrap(), false)
            .unwrap();
        assert_eq!(
            frontend.www_redirect.as_ref(),
            Some(&(String::from("subb.local"), String::from("www.subb.local")))
        );
    }

    #[test]
    fn selected_www_redirect_target_must_belong_to_vhost() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts = vec!["suba.local".into()];
        c.vhosts[0].www_redirect = true;
        c.vhosts[0].www_redirect_target = Some("elsewhere.local".into());
        assert!(compile(c, 1, &policy()).is_err());
    }

    #[test]
    fn http_health_check_defaults_host_to_first_exact_vhost_dns_name() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts = vec!["app.example.test".into()];
        c.vhosts[0].load_balancing.health_check.mode = crate::balance::HealthMode::Http;
        c.vhosts[0].load_balancing.health_check.host = None;
        let snapshot = compile(c, 1, &policy()).unwrap();
        assert_eq!(
            snapshot.pools[0].settings.health_check.host.as_deref(),
            Some("app.example.test")
        );
    }

    #[test]
    fn per_member_http_health_inherits_vhost_dns_even_when_global_health_is_tcp() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts = vec!["app.example.test".into()];
        c.vhosts[0].load_balancing.health_check.mode = crate::balance::HealthMode::Tcp;
        assert_eq!(
            c.vhosts[0].load_balancing.health_check.mode,
            crate::balance::HealthMode::Tcp
        );
        c.vhosts[0].backends[0].health_check = Some(crate::balance::HealthCheck {
            mode: crate::balance::HealthMode::Http,
            path: "/healthz".into(),
            ..Default::default()
        });
        let snapshot = compile(c, 1, &policy()).unwrap();
        let pool = &snapshot.pools[0];
        assert_eq!(
            pool.settings
                .health_for(&pool.members[0].definition)
                .host
                .as_deref(),
            Some("app.example.test")
        );
    }
    #[test]
    fn explicit_http_health_check_host_override_wins_over_vhost_hostname() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].frontend.hosts = vec!["app.example.test".into()];
        c.vhosts[0].load_balancing.health_check.mode = crate::balance::HealthMode::Http;
        c.vhosts[0].load_balancing.health_check.host = Some("health.example.test".into());
        let snapshot = compile(c, 1, &policy()).unwrap();
        assert_eq!(
            snapshot.pools[0].settings.health_check.host.as_deref(),
            Some("health.example.test")
        );
    }

    #[test]
    fn custom_location_redirect_supports_separate_capture_regex_and_query() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.vhosts[0].routes = vec![crate::vhost::PathRoute {
            id: "archives".into(),
            path_prefix: r"\.(?:tar\.gz|zip?)$".into(),
            match_type: crate::vhost::PathMatch::RegexInsensitive,
            response: None,
            redirect: Some(crate::vhost::LocationRedirect {
                status: 301,
                target: "https://storage.example.test/o/$1".into(),
                rewrite_pattern: Some(r"^/(.*)$".into()),
                preserve_query: true,
            }),
            ..Default::default()
        }];
        let snapshot = compile(c, 1, &policy()).unwrap();
        let route = snapshot.select("localhost", "/repo/file.tar.gz").unwrap();
        let uri: http::Uri = "/repo/file.tar.gz?download=1".parse().unwrap();
        let location = route
            .redirect_location("/repo/file.tar.gz", &uri)
            .unwrap()
            .unwrap();
        assert_eq!(
            location,
            "https://storage.example.test/o/repo/file.tar.gz?download=1"
        );
    }

    #[test]
    fn shared_php_fpm_profile_is_reused_and_detach_restores_local_configuration() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.php"), b"<?php echo 'ok';").unwrap();
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config
            .php_fpm_profiles
            .push(crate::web_server::PhpFpmProfile {
                id: "php-default".into(),
                name: "Default PHP pool".into(),
                php: crate::web_server::Php {
                    enabled: true,
                    endpoint: "tcp:127.0.0.1:9000".into(),
                    ..Default::default()
                },
            });
        let service = crate::web_server::Service {
            id: "site-one".into(),
            name: "Site One".into(),
            document_root: tmp.path().to_path_buf(),
            php_profile_id: Some("php-default".into()),
            php: crate::web_server::Php::default(),
            ..Default::default()
        };
        let mut second = service.clone();
        second.id = "site-two".into();
        second.name = "Site Two".into();
        config.web_services.extend([service, second]);
        config.vhosts[0].source = crate::vhost::Source::WebServer {
            web_service_id: "site-one".into(),
        };
        config.vhosts[0].routes.clear();
        config.vhosts[0].backends.clear();

        let snapshot = compile(config, 1, &policy()).unwrap();
        for id in ["site-one", "site-two"] {
            let compiled = snapshot.web_php_services.get(id).unwrap();
            assert!(
                compiled.php.is_some(),
                "{id} must use the shared FPM profile"
            );
        }
        assert_eq!(snapshot.envelope.config.php_fpm_profiles.len(), 1);
        assert!(!snapshot.envelope.config.web_services[0].php.enabled);
        assert!(!snapshot.envelope.config.web_services[1].php.enabled);

        let serialized = serde_json::to_string(&snapshot.envelope.config).unwrap();
        let mut detached: Config = serde_json::from_str(&serialized).unwrap();
        detached.web_services[0].php_profile_id = None;
        let snapshot = compile(detached, 2, &policy()).unwrap();
        assert!(snapshot
            .web_php_services
            .get("site-one")
            .unwrap()
            .php
            .is_none());
        assert!(snapshot
            .web_php_services
            .get("site-two")
            .unwrap()
            .php
            .is_some());
    }

    #[test]
    fn shared_php_fpm_profile_reference_and_duplicate_ids_are_rejected() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.web_services.push(crate::web_server::Service {
            id: "site".into(),
            name: "Site".into(),
            document_root: tmp.path().to_path_buf(),
            php_profile_id: Some("missing".into()),
            ..Default::default()
        });
        let err = compile(config.clone(), 1, &policy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown PHP-FPM profile"), "{err}");
        config.web_services[0].php_profile_id = None;
        let profile = crate::web_server::PhpFpmProfile {
            id: "duplicate".into(),
            name: "Duplicate".into(),
            php: Default::default(),
        };
        config.php_fpm_profiles = vec![profile.clone(), profile];
        let err = compile(config, 1, &policy()).unwrap_err().to_string();
        assert!(err.contains("duplicate PHP-FPM profile"), "{err}");
    }

    #[test]
    fn stack_host_lookup_keeps_exact_and_most_specific_wildcard_order() {
        let mut checked = Vec::new();
        let found = Snapshot::find_host_pattern("api.eu.example.test", |pattern| {
            checked.push(pattern.to_owned());
            (pattern == "*.example.test").then_some("parent")
        });
        assert_eq!(found, Some("parent"));
        assert_eq!(
            checked,
            vec!["api.eu.example.test", "*.eu.example.test", "*.example.test",]
        );

        checked.clear();
        let found = Snapshot::find_host_pattern("api.eu.example.test", |pattern| {
            checked.push(pattern.to_owned());
            (pattern == "*.eu.example.test").then_some("specific")
        });
        assert_eq!(found, Some("specific"));
        assert_eq!(checked.len(), 2);

        checked.clear();
        let found = Snapshot::find_host_pattern("api.eu.example.test", |pattern| {
            checked.push(pattern.to_owned());
            (pattern == "api.eu.example.test").then_some("exact")
        });
        assert_eq!(found, Some("exact"));
        assert_eq!(checked, vec!["api.eu.example.test"]);

        let no_wildcard_for_tld = Snapshot::find_host_pattern("example.test", |pattern| {
            (pattern == "*.test").then_some("incorrect")
        });
        assert_eq!(no_wildcard_for_tld, None);
    }

    #[test]
    fn internal_routing_uses_host_lookup_without_cross_vhost_dispatch() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].id = "wildcard".into();
        config.vhosts[0].frontend.hosts = vec!["*.example.test".into()];
        config.vhosts[0].routes.push(crate::vhost::PathRoute {
            id: "internal-page".into(),
            internal: true,
            ..Default::default()
        });
        let mut exact = config.vhosts[0].clone();
        exact.id = "exact".into();
        exact.frontend.hosts = vec!["api.example.test".into()];
        exact.routes.retain(|route| !route.internal);
        config.vhosts.push(exact);

        let snapshot = compile(config, 1, &policy()).unwrap();
        let local = "127.0.0.1:8080".parse().unwrap();
        let internal = snapshot
            .select_internal_on_arc(
                "sub.example.test",
                "wildcard",
                "internal-page",
                local,
                false,
            )
            .unwrap();
        assert_eq!(internal.name, "internal-page");
        assert!(internal.internal);
        assert!(snapshot
            .select_internal_on_arc("sub.example.test", "wildcard", "missing", local, false)
            .is_none());
        assert!(snapshot
            .select_internal_on_arc("api.example.test", "exact", "internal-page", local, false)
            .is_none());
        assert!(snapshot
            .select_internal_on_arc("unrelated.test", "wildcard", "internal-page", local, false)
            .is_none());
    }

    #[test]
    fn owned_host_without_internal_route_stops_wildcard_search() {
        let mut visited = Vec::new();
        let match_found = Snapshot::find_host_pattern("api.example.test", |pattern| {
            visited.push(pattern.to_owned());
            if pattern == "api.example.test" {
                Some(None::<&str>)
            } else if pattern == "*.example.test" {
                Some(Some("wrong-fallback"))
            } else {
                None
            }
        })
        .flatten();
        assert_eq!(match_found, None);
        assert_eq!(visited, vec!["api.example.test"]);
    }

    #[test]
    fn stack_host_lookup_preserves_long_internal_host_fallback() {
        let long = format!("a.{}.sub.example.test", "x".repeat(260));
        let mut patterns = Vec::new();
        let found = Snapshot::find_host_pattern(&long, |pattern| {
            patterns.push(pattern.to_owned());
            (pattern == "*.sub.example.test").then_some(true)
        });
        assert_eq!(found, Some(true));
        assert_eq!(
            patterns[1],
            format!("*.{}.sub.example.test", "x".repeat(260))
        );
        assert_eq!(patterns[2], "*.sub.example.test");
    }
    #[test]
    fn multiple_profile_bindings_compile_and_do_not_weaken_inline_acl() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.acl_profiles = serde_json::from_value(serde_json::json!([
        {"id":"office","name":"Office","acl":{"default":"deny","rules":[{"network":"10.0.0.0/8","action":"allow"}]}},
        {"id":"home","name":"Home","acl":{"default":"deny","rules":[{"network":"192.0.2.0/24","action":"allow"}]}}
    ])).unwrap();
        c.vhosts[0].acl_profile_ids = vec!["office".into(), "home".into()];
        c.vhosts[0].acl = Some(crate::acl::Acl {
            default: crate::acl::Action::Deny,
            rules: vec![crate::acl::Rule {
                network: "10.0.0.0/8".into(),
                action: crate::acl::Action::Allow,
            }],
        });
        let snapshot = compile(c.clone(), 1, &policy()).unwrap();
        let frontend = snapshot
            .frontend("localhost", "127.0.0.1:8080".parse().unwrap(), false)
            .unwrap();
        assert_eq!(frontend.profile_policies.len(), 2);
        assert!(crate::acl::allows_profiles_with_country(
            &frontend.profile_policies,
            "192.0.2.5".parse().unwrap(),
            None
        ));
        assert!(!frontend
            .acl
            .as_ref()
            .unwrap()
            .allows("192.0.2.5".parse().unwrap()));

        c.vhosts[0].acl_profile_ids = vec!["office".into(), "unknown".into()];
        assert!(compile(c.clone(), 2, &policy()).is_err());
        c.vhosts[0].acl_profile_ids = vec!["office".into(), "office".into()];
        assert!(compile(c, 3, &policy()).is_err());
    }

    #[test]
    fn old_vhost_profile_field_survives_json_roundtrip() {
        let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
        c.acl_profiles =
            serde_json::from_value(serde_json::json!([{"id":"office","name":"Office"}])).unwrap();
        c.vhosts[0].acl_profile_id = Some("office".into());
        let json = serde_json::to_string(&c).unwrap();
        let decoded: Config = serde_json::from_str(&json).unwrap();
        assert!(decoded.vhosts[0].acl_profile_ids.is_empty());
        let snapshot = compile(decoded, 1, &policy()).unwrap();
        let frontend = snapshot
            .frontend("localhost", "127.0.0.1:8080".parse().unwrap(), false)
            .unwrap();
        assert_eq!(frontend.profile_policies.len(), 1);
        assert_eq!(frontend.acl_profile_id.as_deref(), Some("office"));
    }

    #[test]
    fn old_configuration_retains_user_agent_policy_and_global_security_defaults_off() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "user_agent_blocking": {"enabled":true,"patterns":["bad-bot"]}
        }))
        .unwrap();
        assert_eq!(
            config.global_security.country_access.mode,
            crate::rate_limit::CountryMode::Off
        );
        assert!(config.global_security.acl.is_none());
        assert_eq!(
            config.global_security.method_policy.mode,
            crate::vhost::MethodPolicyMode::Off
        );
        assert!(!config.global_security.content_type_policy.enabled);
        assert!(!config.global_security.rate_limit.enabled);
        assert!(!config.global_security.security_headers.hsts.enabled);
        let snapshot = compile(config, 1, &policy()).unwrap();
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::USER_AGENT,
            http::HeaderValue::from_static("BAD-BOT/2"),
        );
        assert!(snapshot
            .global_security
            .user_agent_blocking
            .blocks(&headers));
        assert!(snapshot
            .envelope
            .config
            .legacy_user_agent_blocking
            .is_none());
        let canonical = serde_json::to_value(&snapshot.envelope.config).unwrap();
        assert!(canonical.get("user_agent_blocking").is_none());
        assert_eq!(
            canonical["global_security"]["user_agent_blocking"]["patterns"][0],
            "bad-bot"
        );
        assert!(snapshot.global_security.country_access.allows(None));
    }

    #[test]
    fn legacy_user_agent_migration_rejects_conflicting_dual_configuration() {
        let old_and_new: Config = serde_json::from_value(serde_json::json!({
            "user_agent_blocking": { "enabled":true,"patterns":["old-crawler"] },
            "global_security": {
                "user_agent_blocking": { "enabled":false,"patterns":[] }
            }
        }))
        .unwrap();
        let err = compile(old_and_new, 1, &policy()).unwrap_err().to_string();
        assert!(err.contains("conflicting legacy"), "{err}");
    }

    #[test]
    fn nested_global_user_agent_policy_survives_json_roundtrip() {
        let mut config = Config::default();
        config.global_security.user_agent_blocking = Some(crate::user_agent::Policy {
            enabled: true,
            patterns: vec!["trusted-test-bot".into()],
        });
        let json = serde_json::to_value(&config).unwrap();
        assert!(json.get("user_agent_blocking").is_none());
        assert!(json["global_security"]["user_agent_blocking"]["enabled"]
            .as_bool()
            .unwrap());
        let restored: Config = serde_json::from_value(json).unwrap();
        let snapshot = compile(restored, 1, &policy()).unwrap();
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::USER_AGENT,
            http::HeaderValue::from_static("trusted-test-bot/1"),
        );
        assert!(snapshot
            .global_security
            .user_agent_blocking
            .blocks(&headers));
    }

    #[test]
    fn global_security_compiles_country_ip_method_mime_rate_and_https_headers() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        let global = &mut config.global_security;
        global.country_access.mode = crate::rate_limit::CountryMode::Block;
        global.country_access.countries = vec!["ru".into()];
        global.acl = Some(crate::acl::Acl {
            default: crate::acl::Action::Allow,
            rules: vec![crate::acl::Rule {
                network: "192.0.2.0/24".into(),
                action: crate::acl::Action::Deny,
            }],
        });
        global.method_policy.mode = crate::vhost::MethodPolicyMode::Block;
        global.method_policy.methods = vec!["trace".into()];
        global.content_type_policy.enabled = true;
        global.content_type_policy.blocked = vec!["application/x-danger".into()];
        global.rate_limit.enabled = true;
        global.security_headers.nosniff = true;
        global.security_headers.hsts.enabled = true;
        global.security_headers.frame_options = crate::security::FrameOptions::Deny;

        let snapshot = compile(config, 2, &policy()).unwrap();
        let rules = &snapshot.global_security;
        assert_eq!(
            snapshot
                .envelope
                .config
                .global_security
                .country_access
                .countries,
            vec!["RU"]
        );
        assert!(!rules.country_access.allows(Some("RU")));
        assert!(rules.country_access.allows(None));
        assert!(!rules
            .acl
            .as_ref()
            .unwrap()
            .allows("192.0.2.2".parse().unwrap()));
        assert!(rules
            .acl
            .as_ref()
            .unwrap()
            .allows("198.51.100.1".parse().unwrap()));
        assert!(!rules.method_policy.allows(&http::Method::TRACE));
        assert!(rules.method_policy.allows(&http::Method::GET));
        assert!(rules.rate_limit.enabled);
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/x-danger; charset=utf-8"),
        );
        assert!(rules.content_type_policy.blocks(&headers));
        headers.clear();
        rules.headers.apply(&mut headers, true);
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
        assert!(headers.contains_key("strict-transport-security"));
        rules.headers.apply(&mut headers, false);
        assert!(!headers.contains_key("strict-transport-security"));
    }

    #[test]
    fn global_security_rejects_invalid_country_method_and_hsts() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.global_security.country_access.mode = crate::rate_limit::CountryMode::Allow;
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.global_security.country_access.countries = vec!["PL".into()];
        config.global_security.method_policy.mode = crate::vhost::MethodPolicyMode::Allow;
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.global_security.method_policy.methods = vec!["GET".into()];
        config.global_security.security_headers.hsts.preload = true;
        assert!(compile(config.clone(), 1, &policy()).is_err());
        config.global_security.security_headers.hsts.enabled = true;
        config
            .global_security
            .security_headers
            .hsts
            .include_subdomains = true;
        assert!(compile(config, 1, &policy()).is_ok());
    }

    #[test]
    fn global_acl_dns_hosts_join_dynamic_resolver_inventory() {
        let mut config = Config::default();
        config.global_security.acl = Some(crate::acl::Acl {
            default: crate::acl::Action::Deny,
            rules: vec![crate::acl::Rule {
                network: "external.example.test".into(),
                action: crate::acl::Action::Allow,
            }],
        });
        assert_eq!(
            crate::acl::dynamic::configured_hostnames(&config).unwrap(),
            vec!["external.example.test".to_string()]
        );
    }

    fn limited_route(requests: u32) -> crate::vhost::PathRoute {
        crate::vhost::PathRoute {
            id: "login".into(),
            path_prefix: "/login".into(),
            rate_limit: crate::rate_limit::Settings {
                enabled: true,
                requests,
                window_seconds: 60,
                burst: 0,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn location_rate_limit_is_compiled_only_for_that_location() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].routes = vec![limited_route(5)];
        let snapshot = compile(config, 1, &policy()).unwrap();
        let login = snapshot.select("localhost", "/login").unwrap();
        let other = snapshot.select("localhost", "/other").unwrap();
        assert!(login.rate_limit.is_active());
        assert_eq!(login.rate_limit.requests, 5);
        assert!(!other.rate_limit.is_active());
    }

    #[test]
    fn location_rate_limit_is_validated_and_survives_json_round_trip() {
        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].routes = vec![limited_route(0)];
        assert!(compile(config, 1, &policy()).is_err());

        let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
        let mut route = limited_route(5);
        route.rate_limit.country_access.mode = crate::rate_limit::CountryMode::Block;
        route.rate_limit.country_access.countries = vec!["PL".into()];
        config.vhosts[0].routes = vec![route];
        assert!(compile(config, 1, &policy()).is_err());

        let json = serde_json::to_value(limited_route(7)).unwrap();
        assert_eq!(json["rate_limit"]["requests"], 7);
        let restored: crate::vhost::PathRoute = serde_json::from_value(json).unwrap();
        assert!(restored.rate_limit.enabled && restored.rate_limit.requests == 7);
        // Old configurations without the field and default limits stay compact.
        let plain = serde_json::to_value(crate::vhost::PathRoute::default()).unwrap();
        assert!(plain.get("rate_limit").is_none());
        let old: crate::vhost::PathRoute = serde_json::from_value(plain).unwrap();
        assert!(old.rate_limit.is_default());
    }

    #[test]
    fn root_location_with_rate_limit_is_not_dropped_as_legacy_fallback() {
        let mut route = crate::vhost::PathRoute::default();
        assert!(route.is_legacy_main_fallback());
        route.rate_limit.enabled = true;
        assert!(!route.is_legacy_main_fallback());
    }
}
