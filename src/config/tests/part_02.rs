#[test]
fn path_boundaries() {
    assert!(prefix_matches("/api", "/api"));
    assert!(prefix_matches("/api", "/api/users"));
    assert!(!prefix_matches("/api", "/apix"));
    assert!(prefix_matches("/", "/anything"));
}
#[test]
fn invalid_per_backend_health_policy_rejected_without_global_override() {
    let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
    c.vhosts[0].backends[0].health_check = Some(crate::balance::HealthCheck {
        mode: crate::balance::HealthMode::Http,
        interval_ms: 300,
        timeout_ms: 400,
        ..Default::default()
    });
    assert!(compile(c.clone(), 1, &policy()).is_err());
    c.vhosts[0].backends[0].health_check.as_mut().unwrap().timeout_ms = 200;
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
    let mut duplicate = c.vhosts[0].routes[0].clone();
    duplicate.id = "other".into();
    c.vhosts[0].routes.push(duplicate);
    assert!(compile(c, 0, &policy()).is_err());
}
#[test]
fn tls12_only_vhost_override_is_valid_without_http3_listener() {
    let mut c = demo_config("127.0.0.1:9000".parse().unwrap());
    c.vhosts[0].tls_policy = Some(crate::tls::ProtocolPolicy {
        tls12: true,
        tls13: false,
        cipher_suites: vec![],
    });
    assert!(compile(c, 1, &policy()).is_ok());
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
    c.vhosts[0].frontend.hosts = vec![
        "suba.local".into(), "subb.local".into(), "site.test".into(),
    ];
    c.vhosts[0].www_redirect = true;
    c.vhosts[0].www_redirect_target = Some("site.test".into());
    let snapshot = compile(c, 1, &policy()).unwrap();
    for hostname in ["suba.local", "subb.local", "site.test", "www.site.test"] {
        assert!(snapshot.select(hostname, "/same").is_some(), "{hostname}");
    }
    for hostname in ["suba.local", "subb.local", "www.site.test"] {
        let frontend = snapshot.frontend(hostname, "127.0.0.1:8080".parse().unwrap(), false).unwrap();
        assert_eq!(frontend.www_redirect.as_ref(),
            Some(&("www.site.test".into(), "site.test".into())));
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
    let frontend = snapshot.frontend("subb.local", "127.0.0.1:8080".parse().unwrap(), false).unwrap();
    assert_eq!(frontend.www_redirect.as_ref(),
        Some(&(String::from("subb.local"), String::from("www.subb.local"))));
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
    assert_eq!(c.vhosts[0].load_balancing.health_check.mode, crate::balance::HealthMode::Tcp);
    c.vhosts[0].backends[0].health_check = Some(crate::balance::HealthCheck {
        mode: crate::balance::HealthMode::Http, path: "/healthz".into(), ..Default::default()
    });
    let snapshot = compile(c, 1, &policy()).unwrap();
    let pool = &snapshot.pools[0];
    assert_eq!(pool.settings.health_for(&pool.members[0].definition).host.as_deref(), Some("app.example.test"));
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
