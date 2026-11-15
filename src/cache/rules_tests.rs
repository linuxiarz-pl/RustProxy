mod cache_rules_tests {
    use super::*;

    fn rule(json: serde_json::Value) -> Rule {
        serde_json::from_value(json).unwrap()
    }

    fn request(path: &str, query: Option<&str>, headers: &[(&str, &str)]) -> RuleRequest {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        RuleRequest {
            host: "shop.example.test".into(),
            path: path.into(),
            query: query.map(str::to_owned),
            method: Method::GET,
            headers: map,
            client_ip: Some("10.1.2.3".parse().unwrap()),
        }
    }

    #[test]
    fn extension_values_with_a_leading_dot_or_capitals_match() {
        let global = vec![rule(
            serde_json::json!({"id": "assets", "conditions": [{"field": "extension", "operator": "equals", "values": [".CSS", " .js"]}], "actions": [{"type": "pass"}]}),
        )];
        validate_rules(&global, true).unwrap();
        let rules = CompiledRules::compile("shop", &[], &global, false).unwrap();
        for path in ["/app.css", "/theme/app.CSS", "/bundle.js"] {
            assert_eq!(
                rules.evaluate_request(&request(path, None, &[]), false).pass.as_deref(),
                Some("assets"),
                "{path}"
            );
        }
        assert!(rules
            .evaluate_request(&request("/app.json", None, &[]), false)
            .pass
            .is_none());
    }

    #[test]
    fn request_rules_pass_strip_cookies_query_and_hash() {
        let global = vec![
            rule(
                serde_json::json!({"id": "admin", "conditions": [{"field": "path", "operator": "prefix", "values": ["/wp-admin"]}], "actions": [{"type": "pass"}]}),
            ),
            rule(
                serde_json::json!({"id": "utm", "actions": [{"type": "strip_query", "params": ["utm_*", "fbclid"]}]}),
            ),
            rule(
                serde_json::json!({"id": "cookies", "conditions": [{"field": "extension", "operator": "equals", "values": ["css", "js"]}], "actions": [{"type": "strip_cookies", "keep": ["lang"]}, {"type": "hash_cookie", "name": "lang"}]}),
            ),
        ];
        validate_rules(&global, true).unwrap();
        let rules = CompiledRules::compile("shop", &[], &global, false).unwrap();
        let admin = rules.evaluate_request(&request("/wp-admin/index.php", None, &[]), false);
        assert_eq!(admin.pass.as_deref(), Some("admin"));
        let asset = request(
            "/app.CSS",
            Some("v=1&utm_source=x&fbclid=y"),
            &[("cookie", "sid=1; lang=pl")],
        );
        let outcome = rules.evaluate_request(&asset, false);
        assert!(outcome.pass.is_none());
        assert_eq!(
            outcome.rewrite_query(asset.query.as_deref()),
            Some(Some("v=1".into()))
        );
        let mut headers = asset.headers.clone();
        outcome.rewrite_cookies(&mut headers);
        assert_eq!(headers.get("cookie").unwrap(), "lang=pl");
        assert_eq!(outcome.hash, vec!["c:lang=pl".to_owned()]);
        let only_utm = request("/page", Some("utm_medium=a"), &[]);
        assert_eq!(
            rules
                .evaluate_request(&only_utm, false)
                .rewrite_query(only_utm.query.as_deref()),
            Some(None)
        );
    }

    #[test]
    fn vhost_rules_win_over_global_and_report_the_override() {
        let global = vec![rule(
            serde_json::json!({"id": "ttl", "stage": "response", "actions": [{"type": "ttl", "seconds": 60}]}),
        )];
        let vhost = vec![rule(
            serde_json::json!({"id": "ttl", "stage": "response", "conditions": [{"field": "status", "operator": "equals", "values": ["2xx"]}], "actions": [{"type": "ttl", "seconds": 3600}, {"type": "grace", "seconds": 30}]}),
        )];
        let rules = CompiledRules::compile("shop", &vhost, &global, false).unwrap();
        let outcome = rules.evaluate_response(
            &request("/", None, &[]),
            StatusCode::OK,
            &HeaderMap::new(),
            false,
        );
        assert_eq!(outcome.overrides.ttl, Some(3600));
        assert_eq!(outcome.overrides.grace, Some(30));
        assert_eq!(outcome.overridden.len(), 1);
        assert_eq!(outcome.overridden[0].winner, "vhost:ttl");
        assert_eq!(outcome.overridden[0].ignored, "global:ttl");
        let ignored = CompiledRules::compile("shop", &[], &global, true).unwrap();
        assert!(ignored.is_empty());
        let scoped = vec![rule(
            serde_json::json!({"id": "other", "vhosts": ["blog"], "actions": [{"type": "pass"}]}),
        )];
        assert!(CompiledRules::compile("shop", &[], &scoped, false)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn invalid_rules_are_rejected() {
        for json in [
            serde_json::json!({"id": "x", "actions": [{"type": "ttl", "seconds": 5}]}),
            serde_json::json!({"id": "x", "conditions": [{"field": "status", "operator": "equals", "values": ["200"]}], "actions": [{"type": "pass"}]}),
            serde_json::json!({"id": "x", "stage": "deliver", "actions": [{"type": "set_header", "name": "set-cookie", "value": "a"}]}),
            serde_json::json!({"id": "x", "conditions": [{"field": "path", "operator": "regex", "values": ["("]}], "actions": [{"type": "pass"}]}),
            serde_json::json!({"id": "x", "conditions": [{"field": "header", "operator": "exists"}], "actions": [{"type": "pass"}]}),
            serde_json::json!({"id": "bad id", "actions": [{"type": "pass"}]}),
            serde_json::json!({"id": "x", "actions": []}),
        ] {
            assert!(
                validate_rules(&[rule(json.clone())], true).is_err(),
                "{json}"
            );
        }
        let duplicate = vec![
            rule(serde_json::json!({"id": "a", "actions": [{"type": "pass"}]})),
            rule(serde_json::json!({"id": "a", "actions": [{"type": "pass"}]})),
        ];
        assert!(validate_rules(&duplicate, true).is_err());
    }

    #[test]
    fn response_overrides_force_ttl_and_ignore_cache_control() {
        let settings = Settings::default();
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        assert!(plan(StatusCode::OK, &headers, &settings, Duration::ZERO).is_none());
        let forced = ResponseOverrides {
            ttl: Some(120),
            grace: Some(10),
            ignore_cache_control: true,
            ..ResponseOverrides::NONE
        };
        let planned =
            plan_with(StatusCode::OK, &headers, &settings, Duration::ZERO, &forced).unwrap();
        assert_eq!(planned.ttl(), 120);
        assert_eq!(planned.grace(), 10);
        let no_store = ResponseOverrides {
            no_store: true,
            ..ResponseOverrides::NONE
        };
        let mut public = HeaderMap::new();
        public.insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60"),
        );
        assert!(plan_with(
            StatusCode::OK,
            &public,
            &settings,
            Duration::ZERO,
            &no_store
        )
        .is_none());
        let ttl_only = ResponseOverrides {
            ttl: Some(600),
            ..ResponseOverrides::NONE
        };
        assert_eq!(
            plan_with(
                StatusCode::OK,
                &public,
                &settings,
                Duration::ZERO,
                &ttl_only
            )
            .unwrap()
            .ttl(),
            600
        );
        assert!(plan_with(
            StatusCode::OK,
            &headers,
            &settings,
            Duration::ZERO,
            &ttl_only
        )
        .is_none());
    }

    #[test]
    fn deliver_rules_set_and_remove_headers() {
        let rules = vec![rule(
            serde_json::json!({"id": "debug", "stage": "deliver", "conditions": [{"field": "response_header", "name": "x-cache", "operator": "equals", "values": ["HIT"]}], "actions": [{"type": "set_header", "name": "X-Served", "value": "cache"}, {"type": "remove_header", "name": "server"}]}),
        )];
        let compiled = CompiledRules::compile("", &[], &rules, false).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-cache", HeaderValue::from_static("HIT"));
        headers.insert("server", HeaderValue::from_static("origin"));
        let outcome =
            compiled.evaluate_deliver(&request("/", None, &[]), StatusCode::OK, &headers, false);
        outcome.apply(&mut headers);
        assert_eq!(headers.get("x-served").unwrap(), "cache");
        assert!(headers.get("server").is_none());
    }

    #[test]
    fn default_header_only_fills_missing_headers() {
        let rules = vec![rule(
            serde_json::json!({"id": "defaults", "stage": "deliver", "actions": [{"type": "default_header", "name": "Cache-Control", "value": "public, max-age=60"}, {"type": "default_header", "name": "X-Content-Type-Options", "value": "nosniff"}]}),
        )];
        let compiled = CompiledRules::compile("", &[], &rules, false).unwrap();
        assert!(compiled.has_deliver_rules());
        let mut headers = HeaderMap::new();
        headers.insert("cache-control", HeaderValue::from_static("no-store"));
        let outcome =
            compiled.evaluate_deliver(&request("/", None, &[]), StatusCode::OK, &headers, false);
        outcome.apply(&mut headers);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    }

    #[test]
    fn rule_variant_changes_the_cache_key_only_when_present() {
        let cache = Cache::new(1);
        let headers = HeaderMap::new();
        let plain = cache
            .ticket_scoped_for_config_variant(
                cache_control_revision(&cache),
                1,
                "",
                "https",
                "a.test",
                "r",
                "/x",
                &headers,
                "",
            )
            .unwrap();
        let again = cache
            .ticket_scoped_for_config(
                cache_control_revision(&cache),
                1,
                "",
                "https",
                "a.test",
                "r",
                "/x",
                &headers,
            )
            .unwrap();
        let variant = cache
            .ticket_scoped_for_config_variant(
                cache_control_revision(&cache),
                1,
                "",
                "https",
                "a.test",
                "r",
                "/x",
                &headers,
                "c:lang=pl",
            )
            .unwrap();
        assert_eq!(plain.key, again.key);
        assert_ne!(plain.key, variant.key);
    }

    fn cache_control_revision(cache: &Cache) -> u64 {
        cache.store.lock().unwrap().control_revision
    }

    #[test]
    fn vcl_subset_is_imported_with_warnings() {
        let source = r#"
vcl 4.1;
backend default { .host = "127.0.0.1"; }
sub vcl_recv {
    if (req.url ~ "^/wp-(admin|login)" || req.http.Cookie ~ "wordpress_logged_in") {
        return (pass);
    }
    if (req.method != "GET" && req.method != "HEAD") { return (pass); }
    set req.url = regsuball(req.url, "(\?|&)(utm_[a-z]+|gclid|fbclid)=[^&]+", "\1");
    if (req.url ~ "\.(css|js|png)$") {
        unset req.http.Cookie;
    }
    if (client.ip ~ purgers) { return (purge); }
}
sub vcl_hash { hash_data(req.http.X-Lang); }
sub vcl_backend_response {
    if (beresp.status >= 500) {
        set beresp.ttl = 0s;
        set beresp.uncacheable = true;
    } else {
        set beresp.ttl = 1h;
        set beresp.grace = 6h;
    }
    unset beresp.http.Set-Cookie;
}
sub vcl_deliver {
    set resp.http.X-Cache-Engine = "RustProxy";
    unset resp.http.X-Powered-By;
}
"#;
        let imported = import_vcl(source).unwrap();
        validate_rules(&imported.rules, true).unwrap();
        let actions: Vec<_> = imported
            .rules
            .iter()
            .flat_map(|rule| rule.actions.clone())
            .collect();
        assert!(actions.contains(&RuleAction::Pass));
        assert!(actions.contains(&RuleAction::StripQuery {
            params: vec!["utm_*".into(), "gclid".into(), "fbclid".into()],
            keep_only: false
        }));
        assert!(actions.contains(&RuleAction::StripCookies { keep: vec![] }));
        assert!(actions.contains(&RuleAction::HashHeader {
            name: "X-Lang".into()
        }));
        assert!(actions.contains(&RuleAction::Ttl { seconds: 3600 }));
        assert!(actions.contains(&RuleAction::Grace { seconds: 21600 }));
        assert!(actions.contains(&RuleAction::NoStore));
        assert!(actions.contains(&RuleAction::StripSetCookie));
        assert!(actions.contains(&RuleAction::SetHeader {
            name: "X-Cache-Engine".into(),
            value: "RustProxy".into()
        }));
        assert!(actions.contains(&RuleAction::RemoveHeader {
            name: "X-Powered-By".into()
        }));
        let else_rule = imported
            .rules
            .iter()
            .find(|rule| rule.actions.contains(&RuleAction::Ttl { seconds: 3600 }))
            .unwrap();
        assert!(else_rule.conditions[0].negate);
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("client.ip")));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("backend")));
        assert!(import_vcl("sub vcl_recv { if (").is_err());
        assert!(import_vcl("vcl 4.1;").is_err());
    }
}
