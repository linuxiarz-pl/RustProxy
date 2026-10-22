mod tests {
    use super::*;

    fn observation(service: Service, addresses: Vec<HostAddress>) -> BTreeMap<String, Observation> {
        let inventory = Inventory {
            agent_version: "0.22.3".into(),
            hostname: "node1".into(),
            public_ip: "10.2.3.4".into(),
            public_ip_source: "route".into(),
            certificate_sha256: String::new(),
            addresses,
            observed_at: "now".into(),
            services: vec![service],
        };
        let mut observed = BTreeMap::new();
        observed.insert(
            "node1".into(),
            Observation {
                agent_id: "node1".into(),
                ok: true,
                checked_at_unix_ms: 1,
                error: None,
                inventory: Some(inventory),
            },
        );
        observed
    }

    fn service() -> Service {
        Service {
            key: "container:app:8080/tcp".into(),
            technical_name: "app-8080".into(),
            container_id: "abc".into(),
            container_name: "app".into(),
            image: "demo".into(),
            private_port: 8080,
            protocol: "tcp".into(),
            bindings: vec![Binding {
                bind_ip: "0.0.0.0".into(),
                public_port: 18080,
            }],
            public_port: 0,
            bind_ip: String::new(),
        }
    }

    #[test]
    fn docker_protocol_flags_default_on_but_can_be_disabled_and_round_trip() {
        let legacy: Assignment = serde_json::from_value(serde_json::json!({
            "service_key": "container:app:8080/tcp", "hostname": "app"
        }))
        .unwrap();
        assert!(legacy.http2_enabled && legacy.http3_enabled);
        let mut configured = legacy;
        configured.http2_enabled = false;
        configured.http3_enabled = false;
        let serialized = serde_json::to_value(&configured).unwrap();
        assert_eq!(serialized["http2_enabled"], false);
        assert_eq!(serialized["http3_enabled"], false);
        let restored: Assignment = serde_json::from_value(serialized).unwrap();
        assert!(!restored.http2_enabled && !restored.http3_enabled);
    }

    #[test]
    fn docker_frontend_protocols_are_per_publication_and_do_not_change_acl() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            acl_profile_id: Some("office".into()),
            assignments: vec![
                Assignment {
                    service_key: "container:app:8080/tcp".into(),
                    hostname: "app".into(),
                    http2_enabled: false,
                    http3_enabled: false,
                    ..Default::default()
                },
                Assignment {
                    service_key: "container:second:8080/tcp".into(),
                    hostname: "second".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let result = effective_config(desired, &observation(service(), vec![])).unwrap();
        assert_eq!(result.vhosts.len(), 2);
        let first = &result.vhosts[0];
        assert!(!first.http2_enabled && !first.http3_enabled);
        assert!(first.websockets);
        assert_eq!(first.acl_profile_id.as_deref(), Some("office"));
        let other = &result.vhosts[1];
        assert!(other.http2_enabled && other.http3_enabled);
        assert_eq!(other.acl_profile_id.as_deref(), Some("office"));
    }

    #[test]
    fn generated_vhost_supports_base_domain_custom_domain_aliases_and_selected_ip() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            tls_fingerprint_sha256: None,
            base_domain: "docker1.lab.local".into(),
            poll_interval_seconds: 30,
            certificate_id: Some("docker-cert".into()),
            acl_profile_id: None,
            acl_profile_ids: Vec::new(),
            default_target_ip: None,
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app1".into(),
                aliases: vec!["app-alt".into(), "myapp.example.com".into()],
                target_ip: Some("10.2.3.5".parse().unwrap()),
                force_ssl: Some(true),
                websockets: false,
                cache_enabled: true,
                ..Default::default()
            }],
            enabled: true,
        });
        desired.docker_agents.agents[0].acl_profile_id = Some("office".into());
        let observed = observation(
            service(),
            vec![
                HostAddress {
                    ip: "10.2.3.4".into(),
                    source: "interface".into(),
                    interface: "eno1".into(),
                    scope: "private".into(),
                },
                HostAddress {
                    ip: "10.2.3.5".into(),
                    source: "interface".into(),
                    interface: "eno2".into(),
                    scope: "private".into(),
                },
            ],
        );
        let effective = effective_config(desired, &observed).unwrap();
        assert_eq!(effective.vhosts.len(), 1);
        assert_eq!(
            effective.vhosts[0].frontend.hosts,
            vec![
                "app1.docker1.lab.local",
                "app-alt.docker1.lab.local",
                "myapp.example.com"
            ]
        );
        assert_eq!(effective.vhosts[0].backends[0].url, "http://10.2.3.5:18080");
        assert_eq!(
            effective.vhosts[0].certificate_id.as_deref(),
            Some("docker-cert")
        );
        assert!(effective.vhosts[0].force_ssl);
        assert!(!effective.vhosts[0].websockets);
        assert!(effective.vhosts[0].cache.enabled.unwrap_or(false));
        assert_eq!(
            effective.vhosts[0].acl_profile_id.as_deref(),
            Some("office")
        );
        assert_eq!(
            effective.vhosts[0].load_balancing.health_check.mode,
            crate::balance::HealthMode::Tcp
        );
        assert!(!effective.vhosts[0].load_balancing.passive_health.enabled);
    }

    #[test]
    fn docker_alias_count_is_not_artificially_capped() {
        let assignment = Assignment {
            hostname: "app".into(),
            aliases: (0..40).map(|index| format!("alias-{index}")).collect(),
            ..Default::default()
        };
        let hosts = assignment_hosts(&assignment, "docker.example.test").unwrap();
        assert_eq!(hosts.len(), 41);
        assert_eq!(hosts[0], "app.docker.example.test");
        assert_eq!(hosts[40], "alias-39.docker.example.test");
    }

    #[test]
    fn generated_vhost_inherits_global_server_header_policy() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.server_header = crate::settings::ServerHeader {
            mode: crate::settings::ServerMode::Custom,
            value: "RustProxy".into(),
        };
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let observed = observation(
            service(),
            vec![HostAddress {
                ip: "10.2.3.4".into(),
                source: "interface".into(),
                interface: "eno1".into(),
                scope: "private".into(),
            }],
        );
        let effective = effective_config(desired, &observed).unwrap();
        assert!(effective.vhosts[0].server_header.is_none());

        let policy = crate::config::ValidationPolicy {
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
        };
        let snapshot = crate::config::compile(effective, 0, &policy).unwrap();
        let frontend = snapshot
            .frontend(
                "app.docker1.lab.local",
                "127.0.0.1:8080".parse().unwrap(),
                false,
            )
            .unwrap();
        assert!(matches!(
            frontend.server_header.mode,
            crate::settings::ServerMode::Custom
        ));
        assert_eq!(frontend.server_header.value, "RustProxy");
    }

    #[test]
    fn legacy_assignment_defaults_keep_redirect_off_websockets_on_and_cache_off() {
        let assignment: Assignment = serde_json::from_value(serde_json::json!({
            "service_key": "container:app:8080/tcp",
            "hostname": "app"
        }))
        .unwrap();
        assert_eq!(assignment.force_ssl, None);
        assert!(assignment.websockets);
        assert!(assignment.http2_enabled);
        assert!(assignment.http3_enabled);
        assert!(!assignment.cache_enabled);
        assert_eq!(assignment.compression_enabled, None);
        assert_eq!(assignment.compression_zstd, None);
        assert_eq!(assignment.compression_br, None);
        assert_eq!(assignment.compression_gzip, None);
        assert_eq!(assignment.compression_deflate, None);
        assert!(!assignment.passive_health.enabled);
    }

    #[test]
    fn published_assignment_stays_routable_as_503_when_service_is_missing() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                compression_enabled: Some(false),
                compression_zstd: Some(false),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut observed = observation(service(), vec![]);
        observed
            .get_mut("node1")
            .unwrap()
            .inventory
            .as_mut()
            .unwrap()
            .services
            .clear();
        let effective = effective_config(desired, &observed).unwrap();
        assert_eq!(effective.vhosts.len(), 1);
        assert!(effective.vhosts[0].backends.is_empty());
        assert!(effective.vhosts[0].transient_unavailable);
        assert_eq!(effective.vhosts[0].compression.enabled, Some(false));
        assert_eq!(effective.vhosts[0].compression.zstd, None);

        let policy = crate::config::ValidationPolicy {
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
        };
        let snapshot = crate::config::compile(effective, 0, &policy).unwrap();
        let route = snapshot
            .select_on(
                "app.docker1.lab.local",
                "/",
                "127.0.0.1:8080".parse().unwrap(),
                false,
            )
            .unwrap();
        assert!(route.unavailable);
        assert!(route.pool.is_none());
        assert!(route.backend.is_none());
    }

    #[test]
    fn failed_agent_observation_with_last_inventory_keeps_backend_materialized() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                compression_enabled: Some(true),
                compression_gzip: Some(false),
                compression_br: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut observed = observation(
            service(),
            vec![HostAddress {
                ip: "10.2.3.4".into(),
                source: "interface".into(),
                interface: "eno1".into(),
                scope: "private".into(),
            }],
        );
        let state = observed.get_mut("node1").unwrap();
        state.ok = false;
        state.error = Some("temporary agent outage".into());
        let effective = effective_config(desired, &observed).unwrap();
        assert_eq!(effective.vhosts.len(), 1);
        assert_eq!(effective.vhosts[0].backends.len(), 1);
        assert!(!effective.vhosts[0].transient_unavailable);
        assert_eq!(effective.vhosts[0].compression.enabled, Some(true));
        assert_eq!(effective.vhosts[0].compression.gzip, None);
        assert_eq!(effective.vhosts[0].compression.br, None);
    }

    #[test]
    fn disabling_agent_stops_discovery_but_keeps_published_hostname_as_503() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            enabled: false,
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let observed = observation(
            service(),
            vec![HostAddress {
                ip: "10.2.3.4".into(),
                source: "interface".into(),
                interface: "eno1".into(),
                scope: "private".into(),
            }],
        );
        let effective = effective_config(desired, &observed).unwrap();
        assert_eq!(effective.vhosts.len(), 1);
        assert!(effective.vhosts[0].backends.is_empty());
        assert!(effective.vhosts[0].transient_unavailable);
    }

    #[test]
    fn docker_assignment_propagates_explicit_passive_health_policy() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                passive_health: crate::balance::PassiveHealth {
                    enabled: true,
                    count_http_5xx: false,
                    count_slow_responses: true,
                    fall: Some(4),
                    rise: Some(3),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        });
        let observed = observation(
            service(),
            vec![HostAddress {
                ip: "10.2.3.4".into(),
                source: "interface".into(),
                interface: "eno1".into(),
                scope: "private".into(),
            }],
        );
        let effective = effective_config(desired, &observed).unwrap();
        let passive = &effective.vhosts[0].load_balancing.passive_health;
        assert!(passive.enabled);
        assert!(!passive.count_http_5xx);
        assert!(passive.count_slow_responses);
        assert_eq!(passive.fall, Some(4));
        assert_eq!(passive.rise, Some(3));
    }

    #[test]
    fn docker_assignment_passive_health_survives_serialization_round_trip() {
        let original = Assignment {
            service_key: "container:app:8080/tcp".into(),
            hostname: "app".into(),
            passive_health: crate::balance::PassiveHealth {
                enabled: true,
                count_connect_errors: false,
                count_timeouts: true,
                count_io_errors: false,
                count_http_5xx: true,
                count_slow_responses: true,
                fall: Some(5),
                rise: Some(4),
            },
            ..Default::default()
        };
        let encoded = serde_json::to_value(&original).unwrap();
        let restored: Assignment = serde_json::from_value(encoded).unwrap();
        let passive = restored.passive_health;
        assert!(passive.enabled);
        assert!(!passive.count_connect_errors);
        assert!(passive.count_timeouts);
        assert!(!passive.count_io_errors);
        assert!(passive.count_http_5xx);
        assert!(passive.count_slow_responses);
        assert_eq!(passive.fall, Some(5));
        assert_eq!(passive.rise, Some(4));
    }

    #[test]
    fn force_ssl_assignment_requires_plain_and_tls_listener_pair() {
        let listeners = crate::settings::Listeners::from_startup(
            "127.0.0.1:8080".parse().unwrap(),
            Some("127.0.0.1:8443".parse().unwrap()),
        );
        let agent = Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into(), "https".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                force_ssl: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut valid = Settings {
            agents: vec![agent.clone()],
        };
        valid.validate(&listeners).unwrap();
        let mut invalid = Settings {
            agents: vec![Agent {
                listener_ids: vec!["http".into()],
                ..agent
            }],
        };
        assert!(invalid.validate(&listeners).is_err());
    }

    #[test]
    fn concrete_docker_binding_keeps_its_own_port() {
        let service = Service {
            bindings: vec![
                Binding {
                    bind_ip: "10.2.3.4".into(),
                    public_port: 18080,
                },
                Binding {
                    bind_ip: "10.2.3.5".into(),
                    public_port: 28080,
                },
            ],
            ..service()
        };
        assert_eq!(
            port_for_ip(&service, "10.2.3.4".parse().unwrap()),
            Some(18080)
        );
        assert_eq!(
            port_for_ip(&service, "10.2.3.5".parse().unwrap()),
            Some(28080)
        );
        assert_eq!(port_for_ip(&service, "10.2.3.6".parse().unwrap()), None);
    }

    #[test]
    fn tls_fingerprint_normalizes_common_copy_paste_format() {
        let raw = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";
        let normalized = normalize_fingerprint(raw).unwrap();
        assert_eq!(normalized.len(), 64);
        assert_eq!(normalized, normalized.to_ascii_lowercase());
        assert_eq!(fingerprint_bytes(&normalized).unwrap()[0], 0xaa);
    }

    #[test]
    fn generated_vhost_id_stays_within_config_limit() {
        let id = generated_id(
            "agent-name-that-is-deliberately-far-longer-than-the-config-id-limit",
            "compose:very-long-project:very-long-service:12345/tcp",
        );
        assert!(
            id.len() <= 64,
            "generated Docker vhost id is too long: {id}"
        );
        assert!(
            crate::config::valid_id(&id),
            "generated Docker vhost id is invalid: {id}"
        );
    }
    #[test]
    fn docker_assignments_inherit_or_override_acl_sets_and_force_tls_only_on_consent() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            certificate_id: Some("selected-cert".into()),
            acl_profile_id: Some("legacy".into()),
            acl_profile_ids: vec!["work".into(), "vpn".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                allow_certificate_mismatch: true,
                ..Default::default()
            }],
            ..Default::default()
        });
        let observed = observation(service(), vec![]);
        let inherited = effective_config(desired.clone(), &observed).unwrap();
        assert_eq!(
            inherited.vhosts[0].acl_profile_id.as_deref(),
            Some("legacy")
        );
        assert_eq!(inherited.vhosts[0].acl_profile_ids, vec!["work", "vpn"]);
        assert!(inherited.vhosts[0].allow_certificate_mismatch);
        desired.docker_agents.agents[0].assignments[0].acl_profile_ids =
            vec!["guest".into(), "branch".into()];
        desired.docker_agents.agents[0].assignments[0].allow_certificate_mismatch = false;
        let overridden = effective_config(desired, &observed).unwrap();
        assert_eq!(overridden.vhosts[0].acl_profile_id, None);
        assert_eq!(
            overridden.vhosts[0].acl_profile_ids,
            vec!["guest", "branch"]
        );
        assert!(!overridden.vhosts[0].allow_certificate_mismatch);
    }

    #[test]
    fn older_docker_assignment_json_has_safe_defaults() {
        let assignment: Assignment = serde_json::from_value(serde_json::json!({
            "service_key": "container:app:8080/tcp", "hostname": "app", "acl_profile_id": "legacy"
        }))
        .unwrap();
        assert_eq!(assignment.acl_profile_id.as_deref(), Some("legacy"));
        assert!(assignment.acl_profile_ids.is_empty());
        assert!(!assignment.allow_certificate_mismatch);
    }
}
