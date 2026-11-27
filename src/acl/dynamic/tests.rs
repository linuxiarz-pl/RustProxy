mod tests {
    use super::*;
    #[test]
    fn validates_names_without_accepting_cidr_lookalikes_or_urls() {
        assert_eq!(
            hostname("My-Office.DDNS.Example.").unwrap(),
            "my-office.ddns.example"
        );
        for bad in [
            "localhost",
            "",
            "*.example.com",
            "http://ddns.example",
            "1.2.3.999",
            "foo..example",
            "-x.example",
            "a_.example",
            "a.example/24",
        ] {
            assert!(hostname(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn resolver_expiry_fails_closed_and_address_sets_are_exact() {
        let name = "test-dynamic-unique.example";
        let ip: IpAddr = "198.51.100.4".parse().unwrap();
        let entry = Addresses {
            ips: vec![ip],
            valid_until: Instant::now() + Duration::from_secs(1),
        };
        assert!(entry.valid_until > Instant::now());
        let mut cache = HashMap::new();
        cache.insert(name.to_owned(), entry);
        CACHE.store(Arc::new(cache));
        assert!(matches(name, ip));
        assert!(!matches(name, "198.51.100.5".parse().unwrap()));
        let mut expired = HashMap::new();
        expired.insert(
            name.to_owned(),
            Addresses {
                ips: vec![ip],
                valid_until: Instant::now() - Duration::from_secs(1),
            },
        );
        CACHE.store(Arc::new(expired));
        assert!(!matches(name, ip));
        let new_ip: IpAddr = "2001:db8::8".parse().unwrap();
        let mut rotated = HashMap::new();
        rotated.insert(
            name.to_owned(),
            Addresses {
                ips: vec![new_ip],
                valid_until: Instant::now() + Duration::from_secs(10),
            },
        );
        CACHE.store(Arc::new(rotated));
        assert!(matches(name, new_ip));
        assert!(!matches(name, ip));
        CACHE.store(Arc::new(HashMap::new()));
        assert!(!matches(name, new_ip));
    }

    #[test]
    fn invalid_dns_answers_do_not_grant_access() {
        assert!(validate_addresses(Vec::new())
            .unwrap_err()
            .contains("no A/AAAA"));
        let too_many = (1..=33)
            .map(|octet| IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, octet)))
            .collect();
        assert!(validate_addresses(too_many).unwrap_err().contains("limit"));
        assert!(
            validate_addresses(vec!["::ffff:198.51.100.42".parse().unwrap()])
                .unwrap_err()
                .contains("IPv4-mapped")
        );
        let valid = validate_addresses(vec![
            "198.51.100.2".parse().unwrap(),
            "198.51.100.2".parse().unwrap(),
        ])
        .unwrap();
        assert_eq!(valid.ips.len(), 1);
    }

    #[test]
    fn status_reports_pending_success_expiry_and_failure_independently_of_acl_decision() {
        let mut config = Config::default();
        config.global_security.acl = Some(crate::acl::Acl {
            default: crate::acl::Action::Deny,
            rules: vec![crate::acl::Rule {
                network: "My-Home.Example".into(),
                action: crate::acl::Action::Allow,
            }],
        });
        let names = configured_hostnames(&config).unwrap();
        assert_eq!(names, vec!["my-home.example"]);
        let empty_cache: HashMap<String, Addresses> = HashMap::new();
        let empty_diagnostics: HashMap<String, DnsDiagnostic> = HashMap::new();
        let pending = status_for_name(
            names[0].clone(),
            &empty_cache,
            &empty_diagnostics,
            Instant::now(),
        );
        assert_eq!(pending.state, "pending");
        let ip: IpAddr = "192.0.2.10".parse().unwrap();
        let entries = HashMap::from([(
            names[0].clone(),
            Addresses {
                ips: vec![ip],
                valid_until: Instant::now() + Duration::from_secs(120),
            },
        )]);
        let diagnostics = HashMap::from([(
            names[0].clone(),
            DnsDiagnostic {
                checked_unix_ms: 123,
                error: None,
            },
        )]);
        let resolved = status_for_name(names[0].clone(), &entries, &diagnostics, Instant::now());
        assert_eq!(resolved.state, "resolved");
        assert_eq!(resolved.addresses, vec![ip]);
        let expired = status_for_name(
            names[0].clone(),
            &entries,
            &diagnostics,
            Instant::now() + Duration::from_secs(121),
        );
        assert_eq!(expired.state, "expired");
        assert!(expired.addresses.is_empty());
        let failure = HashMap::from([(
            names[0].clone(),
            DnsDiagnostic {
                checked_unix_ms: 456,
                error: Some("NXDOMAIN".into()),
            },
        )]);
        let failed = status_for_name(names[0].clone(), &empty_cache, &failure, Instant::now());
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.error.as_deref(), Some("NXDOMAIN"));
    }
}
