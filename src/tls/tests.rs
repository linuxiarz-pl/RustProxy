mod tests {
    use super::*;

    #[test]
    fn sni_certificate_id_prefers_bound_names_then_the_narrowest_covering_certificate() {
        let cert = |id: &str, hosts: &[&str], covered: &[&str]| Certificate {
            issuer: None,
            id: id.into(),
            covered_hosts: covered.iter().map(|v| v.to_string()).collect(),
            hosts: hosts.iter().map(|v| v.to_string()).collect(),
            cert_file: format!("{id}.pem"),
            key_file: format!("{id}.key"),
        };
        let certificates = vec![
            cert(
                "wide",
                &[],
                &[
                    "*.apps.example.org",
                    "apps.example.org",
                    "*.example.org",
                    "example.org",
                ],
            ),
            cert("apps", &[], &["*.apps.example.org", "apps.example.org"]),
            cert("bound", &["shop.apps.example.org"], &[]),
        ];
        assert_eq!(
            sni_certificate_id(&certificates, "web.apps.example.org").as_deref(),
            Some("apps")
        );
        assert_eq!(
            sni_certificate_id(&certificates, "SHOP.apps.example.org.").as_deref(),
            Some("bound")
        );
        assert_eq!(
            sni_certificate_id(&certificates, "www.example.org").as_deref(),
            Some("wide")
        );
        assert_eq!(
            sni_certificate_id(&certificates, "a.b.apps.example.org"),
            None
        );
        assert_eq!(sni_certificate_id(&certificates, "example.net"), None);
    }

    fn private_tempdir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        dir
    }

    #[test]
    fn certificate_removal_requires_prior_unassignment_including_administration() {
        let certificate = Certificate {
            issuer: Some(Issuer {
                provider: "http01".into(),
                environment: "production".into(),
                auto_renew: true,
                certificate_key_type: None,
            }),
            id: "managed".into(),
            covered_hosts: Vec::new(),
            hosts: vec!["panel.example.test".into()],
            cert_file: "managed.pem".into(),
            key_file: "managed.key".into(),
        };
        let mut previous = crate::config::Config::default();
        previous.tls.certificates.push(certificate);
        previous.administration.tls = true;
        previous.administration.certificate_id = Some("managed".into());

        let mut removed = previous.clone();
        removed.administration.certificate_id = None;
        removed.tls.certificates.clear();
        assert!(validate_certificate_removals(&previous, &removed).is_err());

        previous.administration.certificate_id = None;
        previous.docker_agents.agents.push(crate::docker::Agent {
            id: "docker1".into(),
            name: "Docker 1".into(),
            certificate_id: Some("managed".into()),
            ..Default::default()
        });
        let mut removed_from_docker = previous.clone();
        removed_from_docker.docker_agents.agents[0].certificate_id = None;
        removed_from_docker.tls.certificates.clear();
        assert!(validate_certificate_removals(&previous, &removed_from_docker).is_err());

        previous.docker_agents.agents[0].certificate_id = None;
        let mut removed_after_unassign = previous.clone();
        removed_after_unassign.tls.certificates.clear();
        assert!(validate_certificate_removals(&previous, &removed_after_unassign).is_ok());
    }

    #[test]
    fn x509_time_parser_handles_utc_and_generalized_time_with_offsets() {
        let (epoch, unix) = x509_time(0x17, b"700101000000Z").unwrap();
        assert_eq!(epoch, "1970-01-01T00:00:00Z");
        assert_eq!(unix, 0);

        let (future, unix) = x509_time(0x18, b"20500101000000+0100").unwrap();
        assert_eq!(future, "2050-01-01T00:00:00+01:00");
        assert_eq!(unix, 2_524_604_400);
        assert!(x509_time(0x17, b"991332000000Z").is_none());
    }

    #[test]
    fn public_certificate_metadata_exposes_san_and_validity_without_private_key() {
        let generated = rcgen::generate_simple_self_signed(vec!["meta.localhost".into()]).unwrap();
        let metadata = certificate_public_metadata(generated.cert.pem().as_bytes()).unwrap();
        assert_eq!(metadata.covered_hosts, vec!["meta.localhost"]);
        assert!(metadata.not_before_unix.is_some());
        assert!(metadata.not_after_unix.is_some());
        assert!(metadata.days_remaining.is_some());
        assert_ne!(metadata.expiry_status, "unknown");
    }

    #[test]
    fn external_pair_stages_generation_and_rolls_back_cleanly() {
        let dir = private_tempdir();
        let generated = rcgen::generate_simple_self_signed(vec![
            "shared.example.test".into(),
            "www.shared.example.test".into(),
        ])
        .unwrap();
        let (cert_file, key_file, covered_hosts) = stage_external_pair(
            dir.path(),
            "shared-cert",
            generated.cert.pem().as_bytes(),
            generated.signing_key.serialize_pem().as_bytes(),
        )
        .unwrap();
        assert!(cert_file.starts_with("external-shared-cert-"));
        assert!(cert_file.ends_with(".pem"));
        assert!(key_file.starts_with("external-shared-cert-"));
        assert!(key_file.ends_with(".key"));
        assert!(dir.path().join(&cert_file).is_file());
        assert!(dir.path().join(&key_file).is_file());
        assert!(covered_hosts.contains(&"shared.example.test".to_string()));
        assert!(covered_hosts.contains(&"www.shared.example.test".to_string()));

        remove_external_pair(dir.path(), &cert_file, &key_file).unwrap();
        assert!(!dir.path().join(cert_file).exists());
        assert!(!dir.path().join(key_file).exists());
    }

    #[test]
    fn external_pair_reconcile_is_idempotent_and_repairs_missing_generation() {
        let dir = private_tempdir();
        let generated =
            rcgen::generate_simple_self_signed(vec!["reconcile.example.test".into()]).unwrap();
        let certificate = generated.cert.pem();
        let key = generated.signing_key.serialize_pem();
        let (cert_file, key_file, _) = stage_external_pair(
            dir.path(),
            "reconcile-cert",
            certificate.as_bytes(),
            key.as_bytes(),
        )
        .unwrap();

        let unchanged = reconcile_external_pair(
            dir.path(),
            "reconcile-cert",
            Some((&cert_file, &key_file)),
            certificate.as_bytes(),
            key.as_bytes(),
        )
        .unwrap();
        assert!(matches!(
            unchanged,
            ExternalPairDeployment::Unchanged { .. }
        ));

        fs::remove_file(dir.path().join(&cert_file)).unwrap();
        let repaired = reconcile_external_pair(
            dir.path(),
            "reconcile-cert",
            Some((&cert_file, &key_file)),
            certificate.as_bytes(),
            key.as_bytes(),
        )
        .unwrap();
        let ExternalPairDeployment::Staged {
            cert_file: repaired_cert,
            key_file: repaired_key,
            ..
        } = repaired
        else {
            panic!("missing generation must be repaired by staging a new pair");
        };
        assert_ne!(repaired_cert, cert_file);
        assert_ne!(repaired_key, key_file);
        assert!(dir.path().join(repaired_cert).is_file());
        assert!(dir.path().join(repaired_key).is_file());
    }

    #[test]
    fn no_path_traversal() {
        for path in [
            "../secret",
            "/etc/passwd",
            "sub/key",
            "sub\\key",
            "",
            "a..b",
        ] {
            assert!(safe_name(path).is_err(), "{path}");
        }
        assert!(safe_name("app-v2.key").is_ok());
        assert!(certificate_files_are_external("app.pem", "app.key").is_ok());
        assert!(certificate_files_are_external("app.pem", "/etc/tls/app.key").is_err());
    }

    include!("external_paths_tests.rs");

    #[test]
    fn default_is_persistent_and_tls_advertises_both_protocols() {
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        let before = fs::read(dir.path().join("default.pem")).unwrap();
        initialize_default(dir.path()).unwrap();
        assert_eq!(before, fs::read(dir.path().join("default.pem")).unwrap());
        let config = compile(&Settings::default(), Some(dir.path()))
            .unwrap()
            .unwrap();
        assert_eq!(
            config.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }
    #[test]
    fn policy_only_configuration_does_not_require_certificate_directory() {
        let settings = Settings {
            policy: ProtocolPolicy {
                tls12: true,
                tls13: false,
                cipher_suites: Vec::new(),
                post_quantum: false,
                secp384r1: None,
                key_exchange_groups: vec![],
                early_data: false,
            },
            ..Settings::default()
        };
        assert!(!settings.is_empty());
        assert!(compile(&settings, None).unwrap().is_none());
    }

    #[test]
    fn protocol_policy_rejects_empty_unknown_and_mismatched_selections() {
        assert!(ProtocolPolicy {
            tls12: false,
            tls13: false,
            cipher_suites: vec![],
            post_quantum: false,
            secp384r1: None,
            key_exchange_groups: vec![],
            early_data: false,
        }
        .validate()
        .is_err());
        assert!(ProtocolPolicy {
            cipher_suites: vec!["NOT_A_RUSTLS_SUITE".into()],
            ..ProtocolPolicy::default()
        }
        .validate()
        .is_err());
        let suites = cipher_suite_names();
        if let Some(tls13) = suites.iter().find(|suite| suite.starts_with("TLS13_")) {
            assert!(ProtocolPolicy {
                tls12: true,
                tls13: false,
                cipher_suites: vec![tls13.clone()],
                post_quantum: false,
                secp384r1: None,
                key_exchange_groups: vec![],
                early_data: false,
            }
            .validate()
            .is_err());
        }
        if let Some(tls12) = suites.iter().find(|suite| !suite.starts_with("TLS13_")) {
            assert!(ProtocolPolicy {
                tls12: false,
                tls13: true,
                cipher_suites: vec![tls12.clone()],
                post_quantum: false,
                secp384r1: None,
                key_exchange_groups: vec![],
                early_data: false,
            }
            .validate()
            .is_err());
        }
        let global = ProtocolPolicy {
            tls12: true,
            tls13: false,
            cipher_suites: vec![],
            post_quantum: false,
            secp384r1: None,
            key_exchange_groups: vec![],
            early_data: false,
        };
        assert!(ProtocolPolicy {
            tls12: true,
            tls13: false,
            cipher_suites: vec![],
            post_quantum: false,
            secp384r1: None,
            key_exchange_groups: vec![],
            early_data: false,
        }
        .validate_narrower_than(&global)
        .is_ok());
        assert!(ProtocolPolicy::default()
            .validate_narrower_than(&global)
            .is_err());
    }
    #[test]
    fn pqc_is_opt_in_and_not_a_cipher_suite() {
        let legacy: ProtocolPolicy = serde_json::from_value(serde_json::json!({
            "tls12": true, "tls13": true, "cipher_suites": []
        }))
        .unwrap();
        assert!(!legacy.post_quantum);
        assert!(serde_json::to_value(&legacy)
            .unwrap()
            .get("post_quantum")
            .is_none());
        let mut pqc = legacy.clone();
        pqc.post_quantum = true;
        assert!(pqc.validate().is_ok());
        let groups = pqc.key_exchange_groups();
        assert_eq!(groups.first().map(String::as_str), Some("X25519MLKEM768"));
        assert!(groups.iter().any(|name| name == "X25519"));
        assert!(!legacy
            .key_exchange_groups()
            .contains(&"X25519MLKEM768".into()));
        assert!(!pqc
            .effective_cipher_suites()
            .iter()
            .any(|suite| suite.contains("MLKEM")));
        assert!(provider_for(&pqc).unwrap().kx_groups.len() > 1);
        assert!(serde_json::to_value(&pqc).unwrap()["post_quantum"] == true);
    }

    #[test]
    fn secp384r1_is_available_for_tls13_with_classical_and_pqc_providers() {
        let mut policy = ProtocolPolicy::default();
        assert!(policy.tls13);
        assert!(
            policy.key_exchange_groups().iter().any(|name| name == "secp384r1"),
            "ring provider must support secp384r1 for TLS 1.3"
        );
        policy.post_quantum = true;
        assert!(
            policy.key_exchange_groups().iter().any(|name| name == "secp384r1"),
            "aws-lc-rs provider must retain secp384r1 as a classic fallback"
        );
    }

    #[test]
    fn secp384r1_is_preferred_by_default_but_can_be_removed() {
        let mut policy: ProtocolPolicy = serde_json::from_value(serde_json::json!({
            "tls12": true, "tls13": true, "cipher_suites": []
        }))
        .unwrap();
        assert_eq!(policy.secp384r1, None); // preserve pre-0.47.4 configs
        assert!(policy.p384_enabled());
        assert_eq!(policy.key_exchange_groups().first().map(String::as_str), Some("secp384r1"));
        policy.secp384r1 = Some(false);
        assert!(!policy.key_exchange_groups().iter().any(|name| name == "secp384r1"));
        assert!(!provider_for(&policy).unwrap().kx_groups.iter().any(|group| group.name() == rustls::NamedGroup::secp384r1));
        assert_eq!(serde_json::to_value(&policy).unwrap()["secp384r1"], false);
        policy.post_quantum = true;
        assert!(!policy.key_exchange_groups().iter().any(|name| name == "secp384r1"));
        assert_eq!(policy.key_exchange_groups().first().map(String::as_str), Some("X25519MLKEM768"));
        policy.secp384r1 = Some(true);
        assert_eq!(policy.key_exchange_groups().get(1).map(String::as_str), Some("secp384r1"));
    }

    #[test]
    fn secp384r1_override_inherits_global_off_unless_explicitly_enabled() {
        let mut global = ProtocolPolicy::default();
        global.secp384r1 = Some(false);
        let legacy_vhost = ProtocolPolicy::default();
        assert!(legacy_vhost.validate_narrower_than(&global).is_ok());
        let inherited = legacy_vhost.with_inherited_p384(&global);
        assert!(!inherited.p384_enabled());
        assert!(!inherited.key_exchange_groups().contains(&"secp384r1".to_owned()));
        let mut vhost = ProtocolPolicy::default();
        vhost.secp384r1 = Some(true);
        assert!(vhost.validate_narrower_than(&global).is_err());
        vhost.secp384r1 = Some(false);
        assert!(vhost.validate_narrower_than(&global).is_ok());
        assert!(vhost.with_inherited_p384(&global) == global.with_inherited_p384(&global));
    }

    #[test]
    fn selectable_classical_groups_filter_real_tls13_and_tls12_crypto_provider() {
        let mut policy = ProtocolPolicy::default();
        policy.key_exchange_groups = vec!["secp384r1".into()];
        assert!(policy.validate().is_ok());
        assert_eq!(policy.key_exchange_groups(), vec!["secp384r1".to_owned()]);
        let provider = provider_for(&policy).unwrap();
        assert_eq!(provider.kx_groups.len(), 1);
        assert_eq!(provider.kx_groups[0].name(), rustls::NamedGroup::secp384r1);
        policy.post_quantum = true;
        assert_eq!(policy.key_exchange_groups(), vec!["X25519MLKEM768".to_owned(), "secp384r1".to_owned()]);
        let provider = provider_for(&policy).unwrap();
        assert_eq!(provider.kx_groups.len(), 2);
        policy.post_quantum = false;
        policy.secp384r1 = Some(false);
        assert!(policy.validate().is_err());
        policy.secp384r1 = Some(true);
        policy.key_exchange_groups = vec!["P521".into()];
        assert!(policy.validate().is_err());
        policy.key_exchange_groups = vec!["secp384r1".into(), "secp384r1".into()];
        assert!(policy.validate().is_err());
    }

    #[test]
    fn vhost_classical_groups_must_be_narrower_than_global_allowlist() {
        let mut global = ProtocolPolicy::default();
        global.key_exchange_groups = vec!["secp384r1".into()];
        let legacy = ProtocolPolicy::default();
        assert!(legacy.validate_narrower_than(&global).is_ok());
        assert_eq!(legacy.with_inherited_p384(&global).key_exchange_groups(), vec!["secp384r1".to_owned()]);
        let mut vhost = ProtocolPolicy::default();
        vhost.key_exchange_groups = vec!["X25519".into()];
        assert!(vhost.validate_narrower_than(&global).is_err());
        vhost.key_exchange_groups = vec!["secp384r1".into()];
        assert!(vhost.validate_narrower_than(&global).is_ok());
    }

    #[test]
    fn pqc_policy_requires_tls13_and_global_permission() {
        let legacy = ProtocolPolicy::default();
        let mut pqc = legacy.clone();
        pqc.post_quantum = true;
        assert!(pqc.validate_narrower_than(&legacy).is_err());
        assert!(legacy.validate_narrower_than(&pqc).is_ok());
        pqc.tls13 = false;
        assert!(pqc.validate().is_err());
        pqc.tls13 = true;
        pqc.cipher_suites = vec!["X25519MLKEM768".into()];
        assert!(pqc.validate().is_err());
    }

    #[test]
    fn pqc_builds_both_tcp_tls_and_quic_configs() {
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        let mut settings = Settings::default();
        settings.policy.post_quantum = true;
        let tls = compile(&settings, Some(dir.path())).unwrap().unwrap();
        assert!(tls.alpn_protocols.contains(&b"h2".to_vec()));
        let h3 = crate::http3::crypto(&tls, &settings.policy);
        assert!(h3.is_ok(), "hybrid HTTP/3 TLS config must build");
        let mut tls12_only = settings.policy.clone();
        tls12_only.tls13 = false;
        assert!(crate::http3::crypto(&tls, &tls12_only).is_err());
    }

    #[test]
    fn strong_only_suites_build_quic_without_aes128() {
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        let mut settings = Settings::default();
        settings.policy.cipher_suites = [
            "TLS13_AES_256_GCM_SHA384",
            "TLS13_CHACHA20_POLY1305_SHA256",
            "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
            "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
        ]
        .map(String::from)
        .to_vec();
        let tls = compile(&settings, Some(dir.path())).unwrap().unwrap();
        assert!(crate::http3::crypto(&tls, &settings.policy).is_ok());
        settings.policy.post_quantum = true;
        assert!(crate::http3::crypto(&tls, &settings.policy).is_ok());
    }

    #[test]
    fn certificate_metadata_reports_the_public_key_algorithm() {
        for (algorithm, expected) in [
            (&rcgen::PKCS_ECDSA_P256_SHA256, "ECDSA P-256"),
            (&rcgen::PKCS_ECDSA_P384_SHA384, "ECDSA P-384"),
            (&rcgen::PKCS_ED25519, "Ed25519"),
        ] {
            let key = rcgen::KeyPair::generate_for(algorithm).unwrap();
            let cert = rcgen::CertificateParams::new(vec!["key.example".into()])
                .unwrap()
                .self_signed(&key)
                .unwrap();
            let metadata = certificate_public_metadata(cert.pem().as_bytes()).unwrap();
            assert_eq!(metadata.key_algorithm.as_deref(), Some(expected));
        }
    }

    #[test]
    fn each_enabled_version_needs_its_own_cipher_suite() {
        let mut policy = ProtocolPolicy {
            cipher_suites: vec!["TLS13_AES_256_GCM_SHA384".into()],
            ..ProtocolPolicy::default()
        };
        let error = policy.validate().unwrap_err().to_string();
        assert!(error.contains("TLS 1.2"), "{error}");
        policy.tls12 = false;
        policy.validate().unwrap();
        policy.cipher_suites = vec!["TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384".into()];
        let error = policy.validate().unwrap_err().to_string();
        assert!(error.contains("TLS 1.3"), "{error}");
    }

    #[test]
    fn administration_tls_supports_default_and_selected_certificate() {
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        generate(dir.path(), "panel", vec!["panel.localhost".into()]).unwrap();
        let settings = Settings {
            certificates: vec![Certificate {
                issuer: None,
                id: "panel".into(),
                covered_hosts: Vec::new(),
                hosts: vec!["panel.localhost".into()],
                cert_file: "panel.pem".into(),
                key_file: "panel.key".into(),
            }],
            ..Settings::default()
        };
        let default_admin = crate::settings::Administration {
            tls: true,
            ..crate::settings::Administration::default()
        };
        assert!(compile_admin(&settings, &default_admin, Some(dir.path()))
            .unwrap()
            .is_some());
        let selected_admin = crate::settings::Administration {
            tls: true,
            certificate_id: Some("panel".into()),
            ..crate::settings::Administration::default()
        };
        assert!(compile_admin(&settings, &selected_admin, Some(dir.path()))
            .unwrap()
            .is_some());
    }
    #[test]
    fn mismatched_key_and_invalid_sni_are_rejected() {
        let a = rcgen::generate_simple_self_signed(vec!["a.localhost".into()]).unwrap();
        let b = rcgen::generate_simple_self_signed(vec!["b.localhost".into()]).unwrap();
        assert!(parse_pair(
            a.cert.pem().as_bytes(),
            b.signing_key.serialize_pem().as_bytes()
        )
        .is_err());
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        generate(dir.path(), "a", vec!["a.localhost".into()]).unwrap();
        let mut settings = Settings {
            default_certificate: None,
            certificates: vec![Certificate {
                issuer: None,
                id: "a".into(),
                covered_hosts: Vec::new(),
                hosts: vec!["b.localhost".into()],
                cert_file: "a.pem".into(),
                key_file: "a.key".into(),
            }],
            ..Settings::default()
        };
        assert!(compile(&settings, Some(dir.path())).is_err());
        settings.certificates[0].hosts = vec!["a.localhost".into()];
        assert!(compile(&settings, Some(dir.path())).is_ok());
        settings.default_certificate = Some("missing".into());
        assert!(compile(&settings, Some(dir.path())).is_err());
    }
    #[test]
    fn sni_wildcards_cover_one_label_and_san_names_are_used_before_the_default() {
        let dir = private_tempdir();
        generate(dir.path(), "parent", vec!["*.h.example.test".into()]).unwrap();
        generate(dir.path(), "apps", vec!["*.apps.h.example.test".into()]).unwrap();
        let parent = Arc::new(load_pair(dir.path(), "parent.pem", "parent.key").unwrap());
        let apps = Arc::new(load_pair(dir.path(), "apps.pem", "apps.key").unwrap());
        let resolver = Resolver {
            names: HashMap::from([("*.h.example.test".to_string(), parent.clone())]),
            covered: HashMap::from([("*.apps.h.example.test".to_string(), apps.clone())]),
            fallback: parent.clone(),
        };
        assert!(Arc::ptr_eq(
            &resolver.named("x.h.example.test").unwrap(),
            &parent
        ));
        assert!(Arc::ptr_eq(
            &resolver.named("x.apps.h.example.test").unwrap(),
            &apps
        ));
        assert!(resolver.named("deep.x.h.example.test").is_none());
        assert_eq!(single_label_wildcard("a.b.c").as_deref(), Some("*.b.c"));
        assert_eq!(single_label_wildcard("a.b"), None);
        let leaf = apps.cert.first().unwrap();
        assert_eq!(
            certificate_der_dns_names(leaf.as_ref()).unwrap(),
            ["*.apps.h.example.test"]
        );
    }
    #[test]
    fn named_generation_never_overwrites_keys() {
        let dir = private_tempdir();
        generate(dir.path(), "app", vec!["app.localhost".into()]).unwrap();
        let before = fs::read(dir.path().join("app.key")).unwrap();
        assert!(generate(dir.path(), "app", vec!["other.localhost".into()]).is_err());
        assert_eq!(before, fs::read(dir.path().join("app.key")).unwrap());
    }
    #[test]
    fn certificate_hostname_bindings_are_not_artificially_capped() {
        let dir = private_tempdir();
        let hosts = (0..40)
            .map(|index| format!("host-{index}.example.test"))
            .collect::<Vec<_>>();
        generate(dir.path(), "many-hosts", hosts.clone()).unwrap();
        let settings = Settings {
            default_certificate: Some("many-hosts".into()),
            certificates: vec![Certificate {
                issuer: None,
                id: "many-hosts".into(),
                covered_hosts: hosts.clone(),
                hosts: hosts.clone(),
                cert_file: "many-hosts.pem".into(),
                key_file: "many-hosts.key".into(),
            }],
            ..Settings::default()
        };
        assert!(compile(&settings, Some(dir.path())).unwrap().is_some());

        let pair = rcgen::generate_simple_self_signed(hosts.clone()).unwrap();
        assert!(upload(
            dir.path(),
            pair.cert.pem().as_bytes(),
            pair.signing_key.serialize_pem().as_bytes(),
            hosts,
        )
        .is_ok());
    }
    #[test]
    fn uploads_validate_key_and_names_and_store_only_private_immutable_files() {
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        let pair = rcgen::generate_simple_self_signed(vec![
            "app.localhost".into(),
            "cdn.localhost".into(),
        ])
        .unwrap();
        let pem = pair.cert.pem();
        let key = pair.signing_key.serialize_pem();
        assert!(upload(
            dir.path(),
            pem.as_bytes(),
            key.as_bytes(),
            vec!["other.localhost".into()]
        )
        .is_err());
        assert!(upload(
            dir.path(),
            pem.as_bytes(),
            b"invalid",
            vec!["app.localhost".into()]
        )
        .is_err());
        let a = upload(
            dir.path(),
            pem.as_bytes(),
            key.as_bytes(),
            vec!["app.localhost".into()],
        )
        .unwrap();
        let b = upload(
            dir.path(),
            pem.as_bytes(),
            key.as_bytes(),
            vec!["app.localhost".into()],
        )
        .unwrap();
        assert_ne!(a.id, b.id);
        assert!(a.hosts.is_empty());
        assert_eq!(a.covered_hosts, ["app.localhost", "cdn.localhost"]);
        assert_eq!(
            fs::read(dir.path().join(&a.key_file)).unwrap(),
            key.as_bytes()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(dir.path().join(&a.key_file))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let inventory = Settings {
            default_certificate: None,
            certificates: vec![a.clone()],
            ..Settings::default()
        };
        assert!(compile(&inventory, Some(dir.path())).is_ok());
        let vhost: crate::vhost::Vhost = serde_json::from_value(serde_json::json!({"id":"app",
            "certificate_id":a.id,"frontend":{"hosts":["app.localhost"],"listener_ids":["https"]},
            "backends":[{"id":"origin","url":"http://127.0.0.1:9001","allow_private":true}]}))
        .unwrap();
        let selected = for_vhosts(&inventory, &[vhost]).unwrap();
        assert_eq!(selected.certificates[0].hosts, ["app.localhost"]);
        assert!(compile(&selected, Some(dir.path())).is_ok());
    }

    #[test]
    fn legacy_certificate_coverage_can_be_read_from_existing_pem() {
        let dir = private_tempdir();
        let pair = rcgen::generate_simple_self_signed(vec![
            "app.example.org".into(),
            "*.example.org".into(),
        ])
        .unwrap();
        fs::write(dir.path().join("legacy.pem"), pair.cert.pem()).unwrap();
        assert_eq!(
            certificate_covered_hosts(dir.path(), "legacy.pem").unwrap(),
            ["*.example.org", "app.example.org"]
        );
        assert!(certificate_covered_hosts(dir.path(), "../legacy.pem").is_err());
    }
    #[test]
    fn mismatched_named_certificate_requires_explicit_per_vhost_consent() {
        let dir = private_tempdir();
        initialize_default(dir.path()).unwrap();
        generate(dir.path(), "named", vec!["right.example.test".into()]).unwrap();
        let settings = Settings {
            certificates: vec![Certificate {
                id: "named".into(),
                issuer: None,
                covered_hosts: vec!["right.example.test".into()],
                hosts: vec![],
                cert_file: "named.pem".into(),
                key_file: "named.key".into(),
            }],
            ..Default::default()
        };
        let mut config = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        config.vhosts[0].certificate_id = Some("named".into());
        config.vhosts[0].frontend.hosts = vec!["other.example.test".into()];
        let blocked = for_vhosts(&settings, &config.vhosts).unwrap();
        assert!(compile(&blocked, Some(dir.path())).is_err());
        assert!(blocked.forced_mismatches.is_empty());
        config.vhosts[0].allow_certificate_mismatch = true;
        let forced = for_vhosts(&settings, &config.vhosts).unwrap();
        assert!(forced
            .forced_mismatches
            .contains(&("named".into(), "other.example.test".into())));
        assert!(compile(&forced, Some(dir.path())).is_ok());
        let saved = serde_json::to_value(&forced).unwrap();
        assert!(saved.get("forced_mismatches").is_none());
        let restored: Settings = serde_json::from_value(saved).unwrap();
        assert!(restored.forced_mismatches.is_empty());
        assert!(compile(&restored, Some(dir.path())).is_err());

        let mut other = config.vhosts[0].clone();
        other.id = "another".into();
        other.frontend.hosts = vec!["third.example.test".into()];
        other.allow_certificate_mismatch = false;
        config.vhosts.push(other);
        let partial = for_vhosts(&settings, &config.vhosts).unwrap();
        assert!(compile(&partial, Some(dir.path())).is_err());
    }
}
