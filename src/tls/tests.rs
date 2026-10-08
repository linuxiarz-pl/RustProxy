mod tests {
    use super::*;
    #[test]
    fn certificate_removal_requires_prior_unassignment_including_administration() {
        let certificate = Certificate {
            issuer: Some(Issuer {
                provider: "http01".into(),
                environment: "production".into(),
                auto_renew: true,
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
        let dir = tempfile::tempdir().unwrap();
        let generated = rcgen::generate_simple_self_signed(vec![
            "shared.example.test".into(),
            "www.shared.example.test".into(),
        ])
        .unwrap();
        let (cert_file, key_file, covered_hosts) = stage_external_pair(
            dir.path(),
            "shared-cert",
            generated.cert.pem().as_bytes(),
            generated.key_pair.serialize_pem().as_bytes(),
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
        let dir = tempfile::tempdir().unwrap();
        let generated =
            rcgen::generate_simple_self_signed(vec!["reconcile.example.test".into()]).unwrap();
        let certificate = generated.cert.pem();
        let key = generated.key_pair.serialize_pem();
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

    #[cfg(unix)]
    #[test]
    fn external_absolute_paths_follow_certbot_style_symlinks_on_each_reload() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let root = tempfile::tempdir().unwrap();
        let cert_dir = root.path().join("rustproxy-certs");
        fs::create_dir(&cert_dir).unwrap();
        initialize_default(&cert_dir).unwrap();

        let archive = root.path().join("archive/example.test");
        let live = root.path().join("live/example.test");
        fs::create_dir_all(&archive).unwrap();
        fs::create_dir_all(&live).unwrap();

        let first = rcgen::generate_simple_self_signed(vec!["example.test".into()]).unwrap();
        fs::write(archive.join("fullchain1.pem"), first.cert.pem()).unwrap();
        fs::write(archive.join("privkey1.pem"), first.key_pair.serialize_pem()).unwrap();
        fs::set_permissions(archive.join("privkey1.pem"), fs::Permissions::from_mode(0o640)).unwrap();
        symlink("../../archive/example.test/fullchain1.pem", live.join("fullchain.pem")).unwrap();
        symlink("../../archive/example.test/privkey1.pem", live.join("privkey.pem")).unwrap();

        let cert_path = live.join("fullchain.pem").display().to_string();
        let key_path = live.join("privkey.pem").display().to_string();
        assert!(certificate_files_are_external(&cert_path, &key_path).unwrap());
        let settings = Settings {
            default_certificate: Some("letsencrypt".into()),
            certificates: vec![Certificate {
                issuer: None,
                id: "letsencrypt".into(),
                covered_hosts: Vec::new(),
                hosts: vec!["example.test".into()],
                cert_file: cert_path.clone(),
                key_file: key_path.clone(),
            }],
            ..Settings::default()
        };
        assert!(compile(&settings, Some(&cert_dir)).unwrap().is_some());
        assert_eq!(
            certificate_metadata(&cert_dir, &cert_path).unwrap().covered_hosts,
            vec!["example.test"]
        );

        let second = rcgen::generate_simple_self_signed(vec![
            "example.test".into(),
            "www.example.test".into(),
        ])
        .unwrap();
        fs::write(archive.join("fullchain2.pem"), second.cert.pem()).unwrap();
        fs::write(archive.join("privkey2.pem"), second.key_pair.serialize_pem()).unwrap();
        fs::set_permissions(archive.join("privkey2.pem"), fs::Permissions::from_mode(0o640)).unwrap();
        fs::remove_file(live.join("fullchain.pem")).unwrap();
        fs::remove_file(live.join("privkey.pem")).unwrap();
        symlink("../../archive/example.test/fullchain2.pem", live.join("fullchain.pem")).unwrap();
        symlink("../../archive/example.test/privkey2.pem", live.join("privkey.pem")).unwrap();

        assert!(compile(&settings, Some(&cert_dir)).unwrap().is_some());
        assert_eq!(
            certificate_metadata(&cert_dir, &cert_path).unwrap().covered_hosts,
            vec!["example.test", "www.example.test"]
        );
    }
    #[test]
    fn default_is_persistent_and_tls_advertises_both_protocols() {
        let dir = tempfile::tempdir().unwrap();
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
            }
            .validate()
            .is_err());
        }
        if let Some(tls12) = suites.iter().find(|suite| !suite.starts_with("TLS13_")) {
            assert!(ProtocolPolicy {
                tls12: false,
                tls13: true,
                cipher_suites: vec![tls12.clone()],
            }
            .validate()
            .is_err());
        }
        let global = ProtocolPolicy {
            tls12: true,
            tls13: false,
            cipher_suites: vec![],
        };
        assert!(ProtocolPolicy {
            tls12: true,
            tls13: false,
            cipher_suites: vec![]
        }
        .validate_narrower_than(&global)
        .is_ok());
        assert!(ProtocolPolicy::default()
            .validate_narrower_than(&global)
            .is_err());
    }
    #[test]
    fn administration_tls_supports_default_and_selected_certificate() {
        let dir = tempfile::tempdir().unwrap();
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
            b.key_pair.serialize_pem().as_bytes()
        )
        .is_err());
        let dir = tempfile::tempdir().unwrap();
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
    fn named_generation_never_overwrites_keys() {
        let dir = tempfile::tempdir().unwrap();
        generate(dir.path(), "app", vec!["app.localhost".into()]).unwrap();
        let before = fs::read(dir.path().join("app.key")).unwrap();
        assert!(generate(dir.path(), "app", vec!["other.localhost".into()]).is_err());
        assert_eq!(before, fs::read(dir.path().join("app.key")).unwrap());
    }
    #[test]
    fn certificate_hostname_bindings_are_not_artificially_capped() {
        let dir = tempfile::tempdir().unwrap();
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
            pair.key_pair.serialize_pem().as_bytes(),
            hosts,
        )
        .is_ok());
    }
    #[test]
    fn uploads_validate_key_and_names_and_store_only_private_immutable_files() {
        let dir = tempfile::tempdir().unwrap();
        initialize_default(dir.path()).unwrap();
        let pair = rcgen::generate_simple_self_signed(vec![
            "app.localhost".into(),
            "cdn.localhost".into(),
        ])
        .unwrap();
        let pem = pair.cert.pem();
        let key = pair.key_pair.serialize_pem();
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
        let dir = tempfile::tempdir().unwrap();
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
}
