mod tests {
    use super::*;
    #[test]
    fn deny_overrides_allow_and_cidr_boundaries_hold() {
        let acl = Acl {
            default: Action::Deny,
            rules: vec![
                Rule {
                    network: "10.0.0.0/8".into(),
                    action: Action::Allow,
                },
                Rule {
                    network: "10.2.0.0/16".into(),
                    action: Action::Deny,
                },
            ],
        }
        .compile()
        .unwrap();
        assert!(acl.allows("10.1.0.1".parse().unwrap()));
        assert!(!acl.allows("10.2.3.4".parse().unwrap()));
        assert!(!acl.allows("11.0.0.1".parse().unwrap()));
        assert!(acl.allows("::ffff:10.1.0.1".parse().unwrap()));
    }
    #[test]
    fn ipv6_and_invalid_networks() {
        let acl = Acl {
            default: Action::Deny,
            rules: vec![Rule {
                network: "fd00::/8".into(),
                action: Action::Allow,
            }],
        }
        .compile()
        .unwrap();
        assert!(acl.allows("fd00::1".parse().unwrap()));
        assert!(!acl.allows("fe00::1".parse().unwrap()));
        let bad = Acl {
            default: Action::Allow,
            rules: vec![Rule {
                network: "not-cidr".into(),
                action: Action::Allow,
            }],
        };
        assert!(bad.compile().is_err());
    }
    #[test]
    fn plain_host_addresses_are_valid_acl_rules() {
        let acl = Acl {
            default: Action::Deny,
            rules: vec![
                Rule { network: "203.0.113.7".into(), action: Action::Allow },
                Rule { network: "2001:db8::7".into(), action: Action::Allow },
            ],
        }
        .compile()
        .unwrap();
        assert!(acl.allows("203.0.113.7".parse().unwrap()));
        assert!(!acl.allows("203.0.113.8".parse().unwrap()));
        assert!(acl.allows("2001:db8::7".parse().unwrap()));
        assert!(!acl.allows("2001:db8::8".parse().unwrap()));
    }

    #[test]
    fn dynamic_dns_allow_is_fail_closed_until_resolved_and_old_cidrs_still_work() {
        let acl = Acl {
            default: Action::Deny,
            rules: vec![
                Rule { network: "Office.DDNS.Example".into(), action: Action::Allow },
                Rule { network: "192.0.2.0/24".into(), action: Action::Allow },
                Rule { network: "192.0.2.99".into(), action: Action::Deny },
            ],
        }.compile().unwrap();
        assert!(!acl.allows("198.51.100.25".parse().unwrap()));
        assert!(acl.allows("192.0.2.42".parse().unwrap()));
        assert!(!acl.allows("192.0.2.99".parse().unwrap()));
        for rejected in ["example.com/24", "*.example.com", "https://example.com", "foo..example.org"] {
            assert!(Acl {
                default: Action::Deny,
                rules: vec![Rule { network: rejected.into(), action: Action::Allow }],
            }.compile().is_err(), "{rejected}");
        }
        assert!(Acl {
            default: Action::Allow,
            rules: vec![Rule { network: "example.ddns.net".into(), action: Action::Deny }],
        }.compile().is_err());
    }
    #[test]
    fn configured_dns_names_are_deduplicated_across_acl_scopes() {
        let mut config = crate::config::Config::default();
        config.acl_profiles.push(crate::config::AclProfile {
            id: "home".into(),
            name: "Home".into(),
            acl: Some(Acl { default: Action::Deny, rules: vec![
                Rule { network: "Home.DDNS.Example".into(), action: Action::Allow },
            ] }),
            ..Default::default()
        });
        config.host_policies.push(crate::config::HostPolicy {
            hosts: vec!["example.org".into()],
            acl: Acl { default: Action::Deny, rules: vec![
                Rule { network: "home.ddns.example".into(), action: Action::Allow },
                Rule { network: "office.ddns.example".into(), action: Action::Allow },
            ] },
        });
        let hosts = crate::acl::dynamic::configured_hostnames(&config).unwrap();
        assert_eq!(hosts, vec!["home.ddns.example", "office.ddns.example"]);
    }
    #[test]
    fn country_allow_and_ip_allow_are_alternatives_inside_one_scope() {
        let acl = Acl {
            default: Action::Deny,
            rules: vec![
                Rule { network: "10.0.0.0/8".into(), action: Action::Allow },
                Rule { network: "10.66.0.0/16".into(), action: Action::Deny },
            ],
        }
        .compile()
        .unwrap();
        let countries = crate::rate_limit::CountryAccess {
            mode: crate::rate_limit::CountryMode::Allow,
            countries: vec!["PL".into(), "DE".into()],
        };

        assert!(allows_with_country(
            Some(&acl),
            &countries,
            "10.1.2.3".parse().unwrap(),
            None,
        ));
        assert!(allows_with_country(
            Some(&acl),
            &countries,
            "198.51.100.10".parse().unwrap(),
            Some("PL"),
        ));
        assert!(!allows_with_country(
            Some(&acl),
            &countries,
            "198.51.100.10".parse().unwrap(),
            Some("US"),
        ));
        assert!(!allows_with_country(
            Some(&acl),
            &countries,
            "10.66.1.2".parse().unwrap(),
            Some("PL"),
        ));
    }

    #[test]
    fn country_block_and_ip_deny_are_alternatives_inside_one_scope() {
        let acl = Acl {
            default: Action::Allow,
            rules: vec![Rule { network: "203.0.113.7".into(), action: Action::Deny }],
        }
        .compile()
        .unwrap();
        let countries = crate::rate_limit::CountryAccess {
            mode: crate::rate_limit::CountryMode::Block,
            countries: vec!["CN".into()],
        };

        assert!(!allows_with_country(
            Some(&acl),
            &countries,
            "198.51.100.10".parse().unwrap(),
            Some("CN"),
        ));
        assert!(!allows_with_country(
            Some(&acl),
            &countries,
            "203.0.113.7".parse().unwrap(),
            Some("PL"),
        ));
        assert!(allows_with_country(
            Some(&acl),
            &countries,
            "198.51.100.10".parse().unwrap(),
            Some("PL"),
        ));
    }

    #[test]
    fn country_allow_still_restricts_an_ip_default_allow_policy() {
        let acl = Acl { default: Action::Allow, rules: Vec::new() }.compile().unwrap();
        let countries = crate::rate_limit::CountryAccess {
            mode: crate::rate_limit::CountryMode::Allow,
            countries: vec!["PL".into()],
        };
        assert!(allows_with_country(
            Some(&acl),
            &countries,
            "198.51.100.10".parse().unwrap(),
            Some("PL"),
        ));
        assert!(!allows_with_country(
            Some(&acl),
            &countries,
            "198.51.100.10".parse().unwrap(),
            Some("DE"),
        ));
    }
    #[test]
    fn repeated_slashes_are_normalized_for_routing() {
        assert_eq!(
            routing_path("/static/js//events.js").unwrap(),
            "/static/js/events.js"
        );
        for (path, expected) in [
            ("/x%2Fy", "/x/y"),
            ("/x%2fy", "/x/y"),
            ("/x%2F%2Fy", "/x/y"),
            ("/x//y", "/x/y"),
            ("/%2Ffoo", "/foo"),
        ] {
            assert_eq!(routing_path(path).unwrap(), expected, "{path}");
        }
        for path in [
            "/%2e%2e/secret",
            "/a/%2E%2E/b",
            "/x%2F..%2Fy",
            "/x%2F%2E%2E%2Fy",
            "/a%5cb",
            "/%5Cadmin",
            "/%25admin",
            "/%3Fadmin",
            "/%23admin",
            "/%3Badmin",
            "/bad%",
            "/bad%2",
            "/%00",
        ] {
            assert!(routing_path(path).is_err(), "{path}");
        }
        assert_eq!(routing_path("//admin///users").unwrap(), "/admin/users");
    }
    #[test]
    fn decoded_rewrite_paths_keep_encoded_spaces_but_reject_ambiguity() {
        assert!(validate_decoded_routing_path("/Ubuntu 14.04 LTS/").is_ok());
        for path in ["/a/../b", "/a%2fb", "/a;b", "/a?b", "/a\\b"] {
            assert!(validate_decoded_routing_path(path).is_err(), "{path}");
        }
    }
    #[test]
    fn paths_cannot_escape_a_restricted_prefix() {
        assert_eq!(routing_path("/%61dmin/users").unwrap(), "/admin/users");
        assert_eq!(routing_path("/caf%C3%A9").unwrap(), "/caf\u{e9}");
        assert_eq!(
            routing_path("/Ubuntu%2014.04%20LTS/").unwrap(),
            "/Ubuntu 14.04 LTS/"
        );
        assert_eq!(
            routing_path("/static/js//events.js").unwrap(),
            "/static/js/events.js"
        );
        assert_eq!(routing_path("//admin///users").unwrap(), "/admin/users");
        assert_eq!(routing_path("/%2fadmin").unwrap(), "/admin");
        for path in [
            "/api/../admin",
            "/api/%2e%2e/admin",
            "/api%2F..%2Fadmin",
            "/api%2F%2E%2E%2Fadmin",
            "/%5cadmin",
            "/%2561dmin",
            "/%00",
            "/%ff",
            "/%q0",
            "/a\\b",
            "/admin;session=x",
            "/admin%3buser=x",
        ] {
            assert!(routing_path(path).is_err(), "{path}");
        }
    }

    #[test]
    fn borrowed_route_path_matches_original_validator_for_safe_and_unsafe_targets() {
        use std::borrow::Cow;
        for value in ["/", "/a/b", "/static/app.js", "/café", "/admin/%61", "/a//b", "/%2e%2e/a", "/..", "/a;secret", "/x%2Fy", "/%00", "/a b", "/bad%", "/a\\b", "not-absolute"] {
            let original = routing_path(value);
            let borrowed = routing_path_view(value);
            assert_eq!(original.is_ok(), borrowed.is_ok(), "{value}");
            if let (Ok(normalized), Ok(view)) = (original, borrowed) {
                assert_eq!(normalized, view.as_ref(), "{value}");
            }
        }
        assert!(matches!(routing_path_view("/foo/bar").unwrap(), Cow::Borrowed(_)));
        assert!(matches!(routing_path_view("/foo//bar").unwrap(), Cow::Owned(_)));
        assert!(matches!(routing_path_view("/%61").unwrap(), Cow::Owned(_)));
        assert!(routing_path_view(&format!("/{}", "x".repeat(8192))).is_err());
    }
    fn profile(default: Action, rules: &[(&str, Action)], mode: crate::rate_limit::CountryMode, countries: &[&str]) -> ProfileAccess {
        ProfileAccess {
            acl: Some(Acl {
                default,
                rules: rules.iter().map(|(network, action)| Rule {
                    network: (*network).into(), action: *action,
                }).collect(),
            }.compile().unwrap()),
            countries: crate::rate_limit::CountryAccess {
                mode,
                countries: countries.iter().map(|s| (*s).into()).collect(),
            },
        }
    }

    #[test]
    fn two_acl_profiles_union_explicit_allow_but_retain_default_deny() {
        use crate::rate_limit::CountryMode::Off;
        let profiles = vec![
            profile(Action::Deny, &[("10.0.0.0/8", Action::Allow)], Off, &[]),
            profile(Action::Deny, &[("192.0.2.0/24", Action::Allow)], Off, &[]),
        ];
        assert!(allows_profiles_with_country(&profiles, "10.1.2.3".parse().unwrap(), None));
        assert!(allows_profiles_with_country(&profiles, "192.0.2.1".parse().unwrap(), None));
        assert!(!allows_profiles_with_country(&profiles, "203.0.113.9".parse().unwrap(), None));
    }

    #[test]
    fn explicit_deny_has_priority_over_any_matching_allow() {
        use crate::rate_limit::CountryMode::Off;
        let profiles = vec![
            profile(Action::Allow, &[("0.0.0.0/0", Action::Allow)], Off, &[]),
            profile(Action::Deny, &[("198.51.100.0/24", Action::Deny)], Off, &[]),
        ];
        assert!(!allows_profiles_with_country(&profiles, "198.51.100.5".parse().unwrap(), Some("PL")));
        assert!(allows_profiles_with_country(&profiles, "203.0.113.5".parse().unwrap(), Some("PL")));
        let conflicting = vec![
            profiles[0].clone(),
            profile(Action::Deny, &[("0.0.0.0/0", Action::Deny)], Off, &[]),
        ];
        assert!(!allows_profiles_with_country(&conflicting, "203.0.113.5".parse().unwrap(), None));
    }

    #[test]
    fn country_block_wins_across_profiles_and_geo_allow_merges_with_ip_allow() {
        use crate::rate_limit::CountryMode::{Allow, Block};
        let profiles = vec![
            profile(Action::Deny, &[("10.0.0.0/8", Action::Allow)], Allow, &["PL"]),
            profile(Action::Deny, &[], Block, &["CN"]),
        ];
        assert!(allows_profiles_with_country(&profiles, "203.0.113.7".parse().unwrap(), Some("pl")));
        assert!(allows_profiles_with_country(&profiles, "10.2.3.4".parse().unwrap(), Some("US")));
        assert!(!allows_profiles_with_country(&profiles, "10.2.3.4".parse().unwrap(), Some("CN")));
        assert!(!allows_profiles_with_country(&profiles, "203.0.113.7".parse().unwrap(), Some("US")));
    }

    #[test]
    fn defaults_require_consensus_and_inline_restrictions_still_deny() {
        use crate::rate_limit::CountryMode::Off;
        let profiles = vec![profile(Action::Allow, &[], Off, &[]), profile(Action::Deny, &[], Off, &[])];
        let peer = "203.0.113.5".parse().unwrap();
        assert!(!allows_profiles_with_country(&profiles, peer, None));
        let all_allow = vec![profile(Action::Allow, &[], Off, &[]), profile(Action::Allow, &[], Off, &[])];
        assert!(allows_profiles_with_country(&all_allow, peer, None));
        let inline = Acl { default: Action::Deny, rules: vec![] }.compile().unwrap();
        assert!(!(allows_profiles_with_country(&all_allow, peer, None) && inline.allows(peer)));
        assert!(allows_profiles_with_country(&[], peer, None));
    }

    #[test]
    fn singular_profile_keeps_legacy_behavior_and_ids_validate() {
        use crate::rate_limit::CountryMode::Allow;
        let single = profile(Action::Allow, &[], Allow, &["DE"]);
        for country in [None, Some("DE"), Some("PL")] {
            for peer in ["10.1.2.3", "203.0.113.5"] {
                let peer = peer.parse().unwrap();
                assert_eq!(
                    allows_profiles_with_country(std::slice::from_ref(&single), peer, country),
                    allows_with_country(single.acl.as_ref(), &single.countries, peer, country),
                );
            }
        }
        assert!(validate_profile_ids(Some("old"), &["new".into()]).is_ok());
        assert!(validate_profile_ids(Some("same"), &["same".into()]).is_err());
        assert!(validate_profile_ids(None, &vec!["id".into(); 2]).is_err());
        assert!(validate_profile_ids(Some("old"), &(0..8).map(|v| format!("profile{v}")).collect::<Vec<_>>()).is_err());
    }

    #[test]
    fn percent_encoded_spaces_are_valid_request_paths() {
        assert_eq!(
            routing_path("/Ubuntu%2014.04%20LTS/").unwrap(),
            "/Ubuntu 14.04 LTS/"
        );
    }

}
