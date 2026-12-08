mod headless_tls_tests {
    use super::*;

    fn startup() -> crate::settings::Listeners {
        crate::settings::Listeners::from_startup(
            "127.0.0.1:8080".parse().unwrap(),
            Some("127.0.0.1:8443".parse().unwrap()),
        )
    }

    fn policy(cert_dir: &std::path::Path) -> ValidationPolicy {
        ValidationPolicy {
            tls_addr: Some("127.0.0.1:8443".parse().unwrap()),
            cert_dir: Some(cert_dir.to_owned()),
            data_dir: None,
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        }
    }

    fn minimal(hosts: &[&str]) -> config::Config {
        let document = serde_json::json!({"vhosts":[{"id":"app","frontend":{"hosts":hosts},
            "backends":[{"id":"a","url":"http://127.0.0.1:9001","allow_private":true}]}]});
        external_config::headless_config(document.to_string().as_bytes(), &startup()).unwrap()
    }

    fn acme(names: &[&[&str]], provider: &str) -> HeadlessAcme {
        HeadlessAcme {
            certificates: names
                .iter()
                .map(|group| group.iter().map(|name| name.to_string()).collect())
                .collect(),
            email: "ops@example.com".into(),
            environment: "production".into(),
            provider: provider.into(),
            certificate_key_type: crate::tls::AcmeCertificateKeyType::EcdsaP256,
            dns_credentials: (provider != "http01")
                .then(|| std::path::PathBuf::from("/etc/rustproxy/dns.ini")),
            propagation_seconds: 60,
            renew_before_days: 30,
            auto: false,
        }
    }

    fn pair(dir: &std::path::Path, name: &str, hosts: &[&str]) {
        crate::tls::generate(dir, name, hosts.iter().map(|h| h.to_string()).collect()).unwrap();
    }

    fn private_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        dir
    }

    #[test]
    fn acme_names_are_normalized_and_validated() {
        assert_eq!(
            parse_headless_acme_names(" Example.COM., www.example.com ,example.com").unwrap(),
            vec!["example.com", "www.example.com"]
        );
        assert_eq!(
            parse_headless_acme_names("*.Example.com,example.com").unwrap(),
            vec!["*.example.com", "example.com"]
        );
        assert!(parse_headless_acme_names("").is_err());
        assert!(parse_headless_acme_names("localhost").is_err());
        assert!(parse_headless_acme_names("192.0.2.1").is_err());
        assert!(parse_headless_acme_names("a.*.example.com").is_err());
        let many: Vec<String> = (0..17).map(|i| format!("h{i}.example.com")).collect();
        assert!(parse_headless_acme_names(&many.join(",")).is_err());
    }

    #[test]
    fn acme_certificate_ids_are_stable_valid_and_order_independent() {
        let a = headless_acme_certificate_id(&["example.com".into(), "www.example.com".into()]);
        let b = headless_acme_certificate_id(&["www.example.com".into(), "example.com".into()]);
        let c = headless_acme_certificate_id(&["example.com".into()]);
        assert!(a.starts_with("hl-acme-"));
        assert_ne!(a, c);
        assert_eq!(&a[..a.len() - 8], "hl-acme-example-com-");
        assert_eq!(&a[a.len() - 8..], &b[b.len() - 8..]);
        let long = headless_acme_certificate_id(&[format!("{}.example.com", "a".repeat(63))]);
        let wildcard = headless_acme_certificate_id(&["*.example.com".into()]);
        for id in [a, b, c, long, wildcard] {
            assert!(crate::config::valid_id(&id), "{id}");
            assert!(crate::tls::safe_name(&id).is_ok(), "{id}");
        }
    }

    #[test]
    fn acme_options_are_checked_before_start() {
        assert!(acme(&[&["example.com", "www.example.com"]], "http01")
            .validate()
            .is_ok());
        let error = acme(&[&["*.example.com"]], "http01")
            .validate()
            .unwrap_err()
            .to_string();
        assert!(error.contains("DNS-01"), "{error}");
        assert!(acme(&[&["*.example.com", "example.com"]], "cloudflare")
            .validate()
            .is_ok());
        let mut missing = acme(&[&["example.com"]], "ovh");
        missing.dns_credentials = None;
        assert!(missing.validate().is_err());
        let mut needless = acme(&[&["example.com"]], "http01");
        needless.dns_credentials = Some("/etc/rustproxy/dns.ini".into());
        assert!(needless.validate().is_err());
        let mut email = acme(&[&["example.com"]], "http01");
        for bad in [
            "",
            "ops",
            "ops@",
            "@example.com",
            "ops@example",
            "o ps@example.com",
        ] {
            email.email = bad.into();
            assert!(email.validate().is_err(), "{bad}");
        }
        assert!(acme(&[&["example.com"], &["example.com"]], "http01")
            .validate()
            .is_err());
        assert!(acme(&[], "http01").validate().is_err());
        let mut auto_only = acme(&[], "http01");
        auto_only.auto = true;
        assert!(auto_only.validate().is_ok());
    }

    #[test]
    fn certificate_files_are_added_with_san_hosts_and_compile() {
        let certs = private_dir();
        let cert_dir = certs.path().join("certs");
        crate::tls::initialize_default(&cert_dir).unwrap();
        let external = private_dir();
        pair(
            external.path(),
            "site",
            &["app.example.com", "www.app.example.com"],
        );
        let tls = HeadlessTls {
            cert_files: vec![(
                external.path().join("site.pem"),
                external.path().join("site.key"),
            )],
            ..Default::default()
        };
        let mut config = minimal(&["app.example.com", "www.app.example.com"]);
        assert_eq!(
            apply_headless_tls(&mut config, &tls, Some(&cert_dir)).unwrap(),
            1
        );
        let certificate = &config.tls.certificates[0];
        assert!(certificate.id.starts_with("hl-file-site-"));
        assert!(certificate.hosts.is_empty());
        assert!(certificate.issuer.is_none());
        let mut again = minimal(&["app.example.com"]);
        apply_headless_tls(&mut again, &tls, Some(&cert_dir)).unwrap();
        assert_eq!(again.tls.certificates[0].id, certificate.id);
        config::compile(config, 1, &policy(&cert_dir)).unwrap();

        let mut duplicate = minimal(&["app.example.com"]);
        duplicate
            .tls
            .certificates
            .push(again.tls.certificates[0].clone());
        assert!(apply_headless_tls(&mut duplicate, &tls, Some(&cert_dir)).is_err());

        let relative = HeadlessTls {
            cert_files: vec![("site.pem".into(), "site.key".into())],
            ..Default::default()
        };
        assert!(apply_headless_tls(&mut minimal(&["*"]), &relative, Some(&cert_dir)).is_err());
    }

    #[test]
    fn certificate_directories_support_certbot_acme_sh_and_flat_layouts() {
        let root = private_dir();
        let live = root.path().join("live");
        std::fs::create_dir(&live).unwrap();
        let scratch = private_dir();
        pair(scratch.path(), "a", &["a.example.com"]);
        let lineage = live.join("a.example.com");
        std::fs::create_dir(&lineage).unwrap();
        std::fs::copy(scratch.path().join("a.pem"), lineage.join("fullchain.pem")).unwrap();
        std::fs::copy(scratch.path().join("a.key"), lineage.join("privkey.pem")).unwrap();
        pair(scratch.path(), "b", &["b.example.com"]);
        let acme_sh = live.join("b.example.com");
        std::fs::create_dir(&acme_sh).unwrap();
        std::fs::copy(scratch.path().join("b.pem"), acme_sh.join("fullchain.cer")).unwrap();
        std::fs::copy(
            scratch.path().join("b.key"),
            acme_sh.join("b.example.com.key"),
        )
        .unwrap();
        pair(scratch.path(), "c", &["c.example.com"]);
        std::fs::copy(scratch.path().join("c.pem"), live.join("c.crt")).unwrap();
        std::fs::copy(scratch.path().join("c.key"), live.join("c.key")).unwrap();
        std::fs::write(live.join("README"), "certbot").unwrap();
        std::fs::write(live.join("lonely.pem"), "x").unwrap();
        std::fs::create_dir(live.join(".hidden")).unwrap();
        std::fs::create_dir(live.join("empty")).unwrap();

        let found = scan_headless_certificate_dir(&live).unwrap();
        let files: Vec<_> = found
            .iter()
            .map(|c| {
                std::path::Path::new(&c.cert_file)
                    .strip_prefix(&live)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            files,
            vec![
                "a.example.com/fullchain.pem",
                "b.example.com/fullchain.cer",
                "c.crt"
            ]
        );
        assert!(found[0].id.starts_with("hl-file-a-example-com-"));

        let single = scan_headless_certificate_dir(&lineage).unwrap();
        assert_eq!(single.len(), 1);
        assert!(single[0].cert_file.ends_with("fullchain.pem"));

        assert!(scan_headless_certificate_dir(std::path::Path::new("live")).is_err());
        assert!(scan_headless_certificate_dir(&root.path().join("missing")).is_err());

        let certs = private_dir();
        let cert_dir = certs.path().join("certs");
        crate::tls::initialize_default(&cert_dir).unwrap();
        let tls = HeadlessTls {
            cert_dirs: vec![live.clone()],
            ..Default::default()
        };
        let mut config = minimal(&["a.example.com", "b.example.com", "c.example.com"]);
        assert_eq!(
            apply_headless_tls(&mut config, &tls, Some(&cert_dir)).unwrap(),
            3
        );
        config::compile(config, 1, &policy(&cert_dir)).unwrap();
    }

    #[test]
    fn issued_acme_certificates_are_added_only_when_the_request_matches() {
        let certs = private_dir();
        let cert_dir = certs.path().join("certs");
        crate::tls::initialize_default(&cert_dir).unwrap();
        pair(&cert_dir, "acme-0123", &["example.com", "www.example.com"]);
        let options = acme(&[&["example.com", "www.example.com"]], "http01");
        let names = options.certificates[0].clone();
        let id = headless_acme_certificate_id(&names);
        let tls = HeadlessTls {
            acme: Some(options.clone()),
            ..Default::default()
        };

        let mut config = minimal(&["example.com"]);
        assert_eq!(
            apply_headless_tls(&mut config, &tls, Some(&cert_dir)).unwrap(),
            0
        );

        let mut state = HeadlessAcmeState::new();
        state.insert(
            id.clone(),
            HeadlessAcmeEntry {
                provider: "http01".into(),
                environment: "production".into(),
                domains: vec!["www.example.com".into(), "example.com".into()],
                cert_file: "acme-0123.pem".into(),
                key_file: "acme-0123.key".into(),
                certificate_key_type: None,
                issued_at: 1,
                auto: false,
            },
        );
        write_headless_acme_state(&cert_dir, &state).unwrap();
        assert_eq!(read_headless_acme_state(&cert_dir).unwrap(), state);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(cert_dir.join(HEADLESS_ACME_STATE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let mut config = minimal(&["example.com", "www.example.com"]);
        assert_eq!(
            apply_headless_tls(&mut config, &tls, Some(&cert_dir)).unwrap(),
            1
        );
        assert_eq!(config.tls.certificates[0].id, id);
        assert_eq!(config.tls.certificates[0].cert_file, "acme-0123.pem");
        config::compile(config, 1, &policy(&cert_dir)).unwrap();

        for changed in [
            HeadlessAcme {
                environment: "staging".into(),
                ..options.clone()
            },
            HeadlessAcme {
                certificates: vec![vec!["example.com".into()]],
                ..options.clone()
            },
        ] {
            let tls = HeadlessTls {
                acme: Some(changed),
                ..Default::default()
            };
            let mut config = minimal(&["example.com"]);
            assert_eq!(
                apply_headless_tls(&mut config, &tls, Some(&cert_dir)).unwrap(),
                0
            );
        }

        std::fs::remove_file(cert_dir.join("acme-0123.key")).unwrap();
        let mut config = minimal(&["example.com"]);
        assert_eq!(
            apply_headless_tls(&mut config, &tls, Some(&cert_dir)).unwrap(),
            0
        );

        std::fs::write(
            cert_dir.join(HEADLESS_ACME_STATE),
            format!(r#"{{"{id}":{{"provider":"http01","environment":"production","domains":["example.com"],"cert_file":"../x.pem","key_file":"acme-1.key"}}}}"#),
        )
        .unwrap();
        assert!(read_headless_acme_state(&cert_dir).is_err());
    }

    #[test]
    fn dns_credentials_use_certbot_ini_names_and_private_files() {
        let dir = private_dir();
        let path = dir.path().join("dns.ini");
        let write = |text: &str, mode: u32| {
            std::fs::write(&path, text).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            #[cfg(not(unix))]
            let _ = mode;
        };
        write(
            "# token\ndns_cloudflare_api_token = abcdefgh12345678\n",
            0o600,
        );
        let fields = headless_dns_credential_fields("cloudflare", &path).unwrap();
        assert_eq!(fields["api_token"], "abcdefgh12345678");

        write(
            "dns_ovh_endpoint = ovh-eu\ndns_ovh_application_key = key12345\ndns_ovh_application_secret = secret123\ndns_ovh_consumer_key = consumer1\n",
            0o600,
        );
        let fields = headless_dns_credential_fields("ovh", &path).unwrap();
        assert_eq!(fields["endpoint"], "ovh-eu");
        assert_eq!(fields["consumer_key"], "consumer1");

        write(
            "dns_rfc2136_server = 192.0.2.53\ndns_rfc2136_port = 5353\ndns_rfc2136_name = keyname.\ndns_rfc2136_secret = c2VjcmV0c2VjcmV0c2VjcmV0\ndns_rfc2136_algorithm = hmac-sha512\ndns_rfc2136_sign_query = true\n",
            0o600,
        );
        let fields = headless_dns_credential_fields("rfc2136", &path).unwrap();
        assert_eq!(fields["dns_server"], "192.0.2.53");
        assert_eq!(fields["dns_port"], 5353);
        assert_eq!(fields["key_name"], "keyname");
        assert_eq!(fields["key_algorithm"], "HMAC-SHA512");
        assert_eq!(fields["sign_query"], true);

        assert!(headless_dns_credential_fields("cloudflare", &path).is_err());
        assert!(headless_dns_credential_fields("http01", &path).is_err());
        #[cfg(unix)]
        {
            write("dns_cloudflare_api_token = abcdefgh12345678\n", 0o644);
            let error = headless_dns_credential_fields("cloudflare", &path)
                .unwrap_err()
                .to_string();
            assert!(error.contains("chmod 600"), "{error}");
        }
    }

    fn options(file: &str, cli: HeadlessOptions) -> anyhow::Result<external_config::HeadlessLoad> {
        let dir = private_dir();
        let path = dir.path().join("config.json");
        std::fs::write(&path, file).unwrap();
        let result = external_config::load_headless_with(Some(&path), &startup(), &cli, None);
        drop(dir);
        result
    }

    #[test]
    fn headless_section_in_the_file_configures_tls_acme_and_watch() {
        let file = r#"{
          "headless": {
            "watch": true,
            "tls": {
              "certificates": [{"cert_file": "certs/app.pem", "key_file": "/etc/ssl/app.key"}],
              "directories": ["live"]
            },
            "acme": {
              "email": "ops@example.com", "agree_tos": true, "staging": true,
              "domains": [["app.example.com", "www.app.example.com"], "api.example.com"],
              "auto": true, "renew_days": 20
            }
          },
          "vhosts": [{"id":"app","frontend":{"hosts":["app.example.com"]},
            "backends":[{"id":"a","url":"http://127.0.0.1:9001","allow_private":true}]}]
        }"#;
        let dir = private_dir();
        std::fs::create_dir(dir.path().join("live")).unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, file).unwrap();
        let load = external_config::load_headless_with(
            Some(&path),
            &startup(),
            &HeadlessOptions::default(),
            None,
        )
        .unwrap();
        assert!(load.watch);
        assert_eq!(load.config.vhosts.len(), 1);
        assert_eq!(load.tls.cert_files[0].0, dir.path().join("certs/app.pem"));
        assert_eq!(
            load.tls.cert_files[0].1,
            std::path::PathBuf::from("/etc/ssl/app.key")
        );
        assert_eq!(load.tls.cert_dirs, vec![dir.path().join("live")]);
        let acme = load.tls.acme.unwrap();
        assert_eq!(acme.environment, "staging");
        assert_eq!(acme.provider, "http01");
        assert!(acme.auto);
        assert_eq!(acme.renew_before_days, 20);
        assert_eq!(
            acme.certificates,
            vec![
                vec![
                    "app.example.com".to_string(),
                    "www.app.example.com".to_string()
                ],
                vec!["api.example.com".to_string()]
            ]
        );
        assert!(external_config::headless_config(file.as_bytes(), &startup()).is_ok());
        assert!(options(r#"{"headless":{"unknown":1}}"#, HeadlessOptions::default()).is_err());
        assert!(options(
            r#"{"headless":{"acme":{"domains":["a.example.com"],"agree_tos":true}}}"#,
            HeadlessOptions::default()
        )
        .is_err());
        assert!(options(r#"{}"#, HeadlessOptions::default())
            .unwrap()
            .tls
            .is_empty());
    }

    #[test]
    fn key_curve_setting_changes_headless_profile_identity() {
        let p256 = acme(&[&["example.com"]], "http01");
        let mut p384 = p256.clone();
        p384.certificate_key_type = crate::tls::AcmeCertificateKeyType::EcdsaP384;
        let entry = HeadlessAcmeEntry {
            provider: p256.provider.clone(),
            environment: p256.environment.clone(),
            domains: vec!["example.com".into()],
            cert_file: "acme-x.pem".into(),
            key_file: "acme-x.key".into(),
            issued_at: 1,
            auto: false,
            certificate_key_type: None,
        };
        assert!(entry.matches(&p256, &entry.domains));
        assert!(!entry.matches(&p384, &entry.domains));
        let mut rsa = p256.clone();
        rsa.certificate_key_type = crate::tls::AcmeCertificateKeyType::Rsa2048;
        assert!(!entry.matches(&rsa, &entry.domains));
        let parsed = options(
            r#"{"headless":{"acme":{"domains":["example.com"],"email":"ops@example.com","agree_tos":true,"certificate_key_type":"ecdsa_p384"}}}"#,
            HeadlessOptions::default(),
        ).unwrap().tls.acme.unwrap();
        assert_eq!(
            parsed.certificate_key_type,
            crate::tls::AcmeCertificateKeyType::EcdsaP384
        );
        let parsed_rsa = options(
            r#"{"headless":{"acme":{"domains":["example.com"],"email":"ops@example.com","agree_tos":true,"certificate_key_type":"rsa_2048"}}}"#,
            HeadlessOptions::default(),
        ).unwrap().tls.acme.unwrap();
        assert_eq!(
            parsed_rsa.certificate_key_type,
            crate::tls::AcmeCertificateKeyType::Rsa2048
        );
        assert!(options(
            r#"{"headless":{"acme":{"domains":["example.com"],"email":"ops@example.com","agree_tos":true,"certificate_key_type":"rsa"}}}"#,
            HeadlessOptions::default(),
        ).is_err());
    }

    #[test]
    fn command_line_options_complete_and_override_the_file() {
        let file = r#"{"headless":{"acme":{"email":"file@example.com","agree_tos":true,
            "provider":"cloudflare","dns_credentials":"/etc/rustproxy/cf.ini",
            "domains":["example.com,*.example.com"]}}}"#;
        let cli = HeadlessOptions {
            acme: HeadlessAcmeSettings {
                domains: vec![HeadlessNames::Text("api.example.com".into())],
                email: Some("cli@example.com".into()),
                ..Default::default()
            },
            cert_files: vec![("/a/cert.pem".into(), "/a/key.pem".into())],
            ..Default::default()
        };
        let load = options(file, cli).unwrap();
        let acme = load.tls.acme.unwrap();
        assert_eq!(acme.email, "cli@example.com");
        assert_eq!(acme.provider, "cloudflare");
        assert_eq!(acme.certificates.len(), 2);
        assert_eq!(load.tls.cert_files.len(), 1);
        let cli_only = HeadlessOptions {
            acme: HeadlessAcmeSettings {
                domains: vec![HeadlessNames::Text("api.example.com".into())],
                email: Some("cli@example.com".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(options("{}", cli_only).is_err());
    }

    #[test]
    fn routes_generate_vhosts_without_a_configuration_file() {
        let route = HeadlessRoute::parse(
            "App.example.com, www.app.example.com=http://127.0.0.1:3000,http://127.0.0.1:3001",
        )
        .unwrap();
        assert_eq!(route.hosts, vec!["app.example.com", "www.app.example.com"]);
        assert_eq!(route.backends.len(), 2);
        assert!(route.id().starts_with("route-app-example-com-"));
        assert!(crate::config::valid_id(&route.id()));
        for bad in [
            "app.example.com",
            "=http://127.0.0.1:1",
            "app.example.com=",
            "app.example.com=ftp://x",
            "bad host=http://127.0.0.1:1",
        ] {
            assert!(HeadlessRoute::parse(bad).is_err(), "{bad}");
        }
        let cli = HeadlessOptions {
            routes: vec![
                route,
                HeadlessRoute::parse("*=http://127.0.0.1:4000").unwrap(),
            ],
            force_https: true,
            ..Default::default()
        };
        let load = external_config::load_headless_with(None, &startup(), &cli, None).unwrap();
        assert_eq!(load.config.vhosts.len(), 2);
        let vhost = &load.config.vhosts[0];
        assert!(vhost.force_ssl && vhost.websockets && vhost.forward_client_ip);
        assert_eq!(vhost.frontend.listener_ids.len(), 2);
        let certs = private_dir();
        let cert_dir = certs.path().join("certs");
        crate::tls::initialize_default(&cert_dir).unwrap();
        let compiled = config::compile(load.config, 1, &policy(&cert_dir));
        assert!(compiled.is_ok(), "{:?}", compiled.err());
        let id = cli.routes[0].id();
        let file = format!(
            r#"{{"vhosts":[{{"id":"{id}","frontend":{{"hosts":["x.example.com"]}},"backends":[{{"id":"a","url":"http://127.0.0.1:9001","allow_private":true}}]}}]}}"#
        );
        assert!(options(&file, cli).is_err());
    }

    #[test]
    fn auto_acme_requests_uncovered_vhost_hosts_only() {
        let certs = private_dir();
        let cert_dir = certs.path().join("certs");
        crate::tls::initialize_default(&cert_dir).unwrap();
        pair(&cert_dir, "covered", &["*.covered.example.com"]);
        let document = serde_json::json!({
            "tls": {"certificates": [{"id":"covered","hosts":[],"cert_file":"covered.pem","key_file":"covered.key"}]},
            "vhosts": [
                {"id":"a","frontend":{"hosts":["shop.example.com","www.shop.example.com","api.covered.example.com"]},
                 "backends":[{"id":"a","url":"http://127.0.0.1:9001","allow_private":true}]},
                {"id":"b","frontend":{"hosts":["*","10.0.0.1","localhost","*.wild.example.com","listed.example.com"]},
                 "backends":[{"id":"a","url":"http://127.0.0.1:9001","allow_private":true}]},
                {"id":"off","enabled":false,"frontend":{"hosts":["off.example.com"]},
                 "backends":[{"id":"a","url":"http://127.0.0.1:9001","allow_private":true}]}
            ],
        });
        let config =
            external_config::headless_config(document.to_string().as_bytes(), &startup()).unwrap();
        let mut options = acme(&[&["listed.example.com"]], "http01");
        options.auto = true;
        let groups = headless_auto_acme_groups(&config, &options, &cert_dir);
        assert_eq!(
            groups,
            vec![vec![
                "shop.example.com".to_string(),
                "www.shop.example.com".to_string()
            ]]
        );
        let mut dns = acme(&[&["listed.example.com"]], "cloudflare");
        dns.auto = true;
        let groups = headless_auto_acme_groups(&config, &dns, &cert_dir);
        assert_eq!(groups[1], vec!["*.wild.example.com".to_string()]);
        let served = headless_served_hosts(&config);
        assert!(served.contains("shop.example.com") && !served.contains("off.example.com"));
    }

    #[test]
    fn headless_examples_parse() {
        for (name, text) in [
            (
                "headless-minimal",
                include_str!("../../examples/headless-minimal.json"),
            ),
            (
                "headless-logging-loki",
                include_str!("../../examples/headless-logging-loki.json"),
            ),
            (
                "headless-production",
                include_str!("../../examples/headless-production.json"),
            ),
            (
                "headless-https-files",
                include_str!("../../examples/headless-https-files.json"),
            ),
            (
                "headless-acme",
                include_str!("../../examples/headless-acme.json"),
            ),
            (
                "headless-acme-wildcard-dns",
                include_str!("../../examples/headless-acme-wildcard-dns.json"),
            ),
        ] {
            let config = external_config::headless_config(text.as_bytes(), &startup());
            assert!(config.is_ok(), "{name}: {:?}", config.err());
            let value: serde_json::Value = serde_json::from_str(text).unwrap();
            if let Some(section) = value.get("headless") {
                let settings: HeadlessFileSettings =
                    serde_json::from_value(section.clone()).unwrap();
                let tls = HeadlessOptions::default()
                    .resolve(&settings, std::path::Path::new("/etc/rustproxy"));
                assert!(tls.is_ok(), "{name}: {:?}", tls.err());
            }
        }
    }
}
