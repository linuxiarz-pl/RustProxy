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
                rules
                    .evaluate_request(&request(path, None, &[]), false)
                    .pass
                    .as_deref(),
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
    fn varnish_compatible_age_header_wins_over_old_date() {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=0, public, s-maxage=1800, stale-while-revalidate=600"),
        );
        headers.insert(http::header::AGE, HeaderValue::from_static("1412"));
        let old = std::time::SystemTime::now() - Duration::from_secs(54 * 60);
        headers.insert(
            http::header::DATE,
            HeaderValue::from_str(&httpdate::fmt_http_date(old)).unwrap(),
        );
        let compatible = Settings::default();
        assert!(compatible.varnish_compatible);
        let planned = plan(StatusCode::OK, &headers, &compatible, Duration::ZERO).unwrap();
        assert_eq!(planned.remaining_ttl(), 1800 - 1412);
        assert_eq!(planned.grace(), 600);

        let strict = Settings {
            varnish_compatible: false,
            ..Settings::default()
        };
        let planned = plan(StatusCode::OK, &headers, &strict, Duration::ZERO).unwrap();
        assert_eq!(planned.remaining_ttl(), 0);

        headers.remove(http::header::AGE);
        let planned = plan(StatusCode::OK, &headers, &compatible, Duration::ZERO).unwrap();
        assert_eq!(planned.remaining_ttl(), 0);
    }

    #[test]
    fn rule_ttl_counts_from_storage_like_varnish_beresp_ttl() {
        let settings = Settings::default();
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=0, public, s-maxage=1800, stale-while-revalidate=600"),
        );
        headers.insert(http::header::AGE, HeaderValue::from_static("583"));
        let rule = ResponseOverrides {
            ttl: Some(60),
            grace: Some(30),
            ..ResponseOverrides::NONE
        };
        let planned =
            plan_with(StatusCode::OK, &headers, &settings, Duration::ZERO, &rule).unwrap();
        assert_eq!(planned.remaining_ttl(), 60);
        assert_eq!(planned.grace(), 30);

        let origin = plan(StatusCode::OK, &headers, &settings, Duration::ZERO).unwrap();
        assert_eq!(origin.remaining_ttl(), 1800 - 583);

        let capped = Settings {
            max_ttl_seconds: 30,
            ..Settings::default()
        };
        let planned =
            plan_with(StatusCode::OK, &headers, &capped, Duration::ZERO, &rule).unwrap();
        assert_eq!(planned.remaining_ttl(), 30);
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
        let guard = else_rule.vcl_flow.as_ref().unwrap().guards.last().unwrap();
        assert_eq!(guard.branch, 1);
        let entry = imported.rules[usize::from(guard.entry)]
            .vcl_flow
            .as_ref()
            .unwrap();
        assert!(
            entry.branches[1].any[0].is_empty(),
            "else uses the saved branch decision"
        );
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("regsuball(req.url")));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("empty values")));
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

    #[test]
    fn unsupported_vcl_return_does_not_hide_unsupported_condition() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                if (client.ip ~ purgers) { return(purge); }
                if (req.url ~ "^/public") { return(pass); }
            }
        "#,
        )
        .unwrap();
        assert!(
            imported
                .warnings
                .iter()
                .any(|warning| warning.contains("client.ip")),
            "{:?}",
            imported.warnings
        );
        assert!(
            imported
                .warnings
                .iter()
                .any(|warning| warning.contains("return (purge)")),
            "{:?}",
            imported.warnings
        );
        assert_eq!(
            imported
                .rules
                .iter()
                .filter(|rule| !rule.actions.is_empty() || rule.stop)
                .count(),
            1,
            "unsupported VCL must not create executable rules"
        );
        validate_rules(&imported.rules, true).unwrap();
        assert!(imported
            .rules
            .iter()
            .any(|rule| rule.actions.contains(&RuleAction::Pass)));
    }

    #[test]
    fn imported_vcl_cookie_pass_and_hash_stages_obey_terminal_returns() {
        let imported = import_vcl(
            r#"
            vcl 4.1;
            sub vcl_recv {
                if (req.http.Cookie ~ "sid=") { return(pass); }
                if (req.http.Cookie) { return(hash); }
                return(hash);
            }
            sub vcl_hash { hash_data(req.http.Cookie); }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let session = request("/home", None, &[("cookie", "sid=123; lang=pl")]);
        let session_out = compiled.evaluate_request(&session, false);
        assert!(session_out.pass.is_some());
        assert!(session_out.lookup.is_none());
        assert!(
            session_out.hash.is_empty(),
            "vcl_hash cannot run after pass"
        );
        let language = request("/home", None, &[("cookie", "lang=pl")]);
        let out = compiled.evaluate_request(&language, false);
        assert!(out.pass.is_none());
        assert!(out.lookup.is_some());
        assert_eq!(out.hash_variant(), "h:cookie=lang=pl");
        let mut compatible = Settings::default();
        assert_eq!(
            request_policy_with_vcl_cookie(
                &Method::GET,
                &language.headers,
                true,
                "/home",
                false,
                &compatible,
                true
            ),
            RequestPolicy::Use
        );
        assert_eq!(
            request_policy(
                &Method::GET,
                &language.headers,
                true,
                "/home",
                false,
                &compatible
            ),
            RequestPolicy::Bypass("request_cookie")
        );
        compatible.varnish_compatible = false;
        assert_eq!(
            request_policy_with_vcl_cookie(
                &Method::GET,
                &language.headers,
                true,
                "/home",
                false,
                &compatible,
                true
            ),
            RequestPolicy::Bypass("request_cookie")
        );
        let with_authorization = request(
            "/home",
            None,
            &[("cookie", "lang=pl"), ("authorization", "Basic user")],
        );
        compatible.varnish_compatible = true;
        assert_eq!(
            request_policy_with_vcl_cookie(
                &Method::GET,
                &with_authorization.headers,
                true,
                "/home",
                false,
                &compatible,
                true
            ),
            RequestPolicy::Bypass("request_authorization")
        );
    }

    #[test]
    fn imported_vcl_nested_elsif_else_and_earlier_cookie_unset_are_visible() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                if (req.url ~ "^/static") {
                    unset req.http.Cookie;
                    if (req.http.Cookie) { return(pass); }
                    else { return(hash); }
                } elsif (req.url ~ "^/private") { return(pass); }
                else { return(hash); }
            }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let asset = request("/static/index.html", None, &[("cookie", "lang=pl; sid=7")]);
        let matched = compiled.evaluate_request(&asset, false);
        assert!(matched.lookup.is_some());
        assert!(matched.pass.is_none());
        let mut headers = asset.headers.clone();
        matched.rewrite_cookies(&mut headers);
        assert!(!headers.contains_key("cookie"));
        assert!(compiled
            .evaluate_request(&request("/private/a", None, &[]), false)
            .pass
            .is_some());
        assert!(compiled
            .evaluate_request(&request("/other", None, &[]), false)
            .lookup
            .is_some());
    }

    #[test]
    fn imported_backend_header_edits_change_policy_before_cache_admission() {
        let imported = import_vcl(
            r#"
            sub vcl_backend_response {
                unset beresp.http.Cache-Control;
                set beresp.http.Cache-Control = "public, max-age=77";
                if (beresp.http.Cache-Control == "public, max-age=77") {
                    set beresp.ttl = 88s;
                }
            }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let mut response = HeaderMap::new();
        response.insert(
            "cache-control",
            HeaderValue::from_static("private, no-store"),
        );
        let out =
            compiled.evaluate_response(&request("/", None, &[]), StatusCode::OK, &response, false);
        assert_eq!(out.overrides.ttl, Some(88));
        out.overrides.apply_headers(&mut response);
        assert_eq!(response["cache-control"], "public, max-age=77");
        let strict = Settings {
            varnish_compatible: false,
            ..Default::default()
        };
        assert!(plan_with(
            StatusCode::OK,
            &response,
            &strict,
            std::time::Duration::ZERO,
            &out.overrides
        )
        .is_some());
    }

    #[test]
    fn vhost_backend_header_wins_and_subsequent_rule_sees_mutation() {
        let local = vec![
            rule(
                serde_json::json!({"id":"local", "stage":"response", "actions":[{"type":"set_backend_header","name":"Cache-Control","value":"public, max-age=120"}]}),
            ),
            rule(
                serde_json::json!({"id":"local-second", "stage":"response", "conditions":[{"field":"response_header","name":"Cache-Control","operator":"equals","values":["public, max-age=120"]}], "actions":[{"type":"ttl","seconds":125}]}),
            ),
        ];
        let global = vec![rule(
            serde_json::json!({"id":"global", "stage":"response", "actions":[{"type":"remove_backend_header","name":"Cache-Control"}, {"type":"ttl","seconds":5}]}),
        )];
        let compiled = CompiledRules::compile("shop", &local, &global, false).unwrap();
        let original = HeaderMap::new();
        let outcome =
            compiled.evaluate_response(&request("/", None, &[]), StatusCode::OK, &original, false);
        let mut rewritten = original;
        outcome.overrides.apply_headers(&mut rewritten);
        assert_eq!(rewritten["cache-control"], "public, max-age=120");
        assert_eq!(outcome.overrides.ttl, Some(125));
        assert!(outcome
            .overridden
            .iter()
            .any(|entry| entry.ignored == "global:global"));
    }

    #[test]
    fn vhost_delivery_mutations_remain_ordered_and_global_cannot_unset() {
        let local = vec![
            rule(
                serde_json::json!({"id":"first", "stage":"deliver", "actions":[{"type":"set_header","name":"X-Decision","value":"first"}]}),
            ),
            rule(
                serde_json::json!({"id":"second", "stage":"deliver", "conditions":[{"field":"response_header","name":"X-Decision","operator":"equals","values":["first"]}], "actions":[{"type":"remove_header","name":"X-Decision"}, {"type":"default_header","name":"X-Decision","value":"second"}]}),
            ),
        ];
        let global = vec![rule(
            serde_json::json!({"id":"global", "stage":"deliver", "actions":[{"type":"remove_header","name":"X-Decision"}]}),
        )];
        let compiled = CompiledRules::compile("shop", &local, &global, false).unwrap();
        let mut headers = HeaderMap::new();
        let outcome =
            compiled.evaluate_deliver(&request("/", None, &[]), StatusCode::OK, &headers, false);
        outcome.apply(&mut headers);
        assert_eq!(headers["x-decision"], "second");
    }

    #[test]
    fn imported_terminal_deliver_does_not_run_following_rules() {
        let imported = import_vcl(
            r#"
            sub vcl_deliver {
                if (req.url ~ "^/private") { return(deliver); }
                set resp.http.X-Later = "yes";
            }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let mut response = HeaderMap::new();
        compiled
            .evaluate_deliver(
                &request("/private", None, &[]),
                StatusCode::OK,
                &response,
                false,
            )
            .apply(&mut response);
        assert!(!response.contains_key("x-later"));
        compiled
            .evaluate_deliver(
                &request("/public", None, &[]),
                StatusCode::OK,
                &response,
                false,
            )
            .apply(&mut response);
        assert_eq!(response["x-later"], "yes");
    }

    #[test]
    fn vcl_request_header_edits_are_visible_to_later_guards_hash_and_origin() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                set req.http.X-Device = "mobile";
                if (req.http.X-Device == "mobile") {
                    unset req.http.X-Tracking;
                    return(hash);
                }
            }
            sub vcl_hash { hash_data(req.http.X-Device); }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let original = request(
            "/catalog",
            None,
            &[("x-tracking", "secret"), ("cookie", "lang=pl")],
        );
        let outcome = compiled.evaluate_request(&original, false);
        assert!(outcome.pass.is_none());
        assert!(outcome.lookup.is_some());
        assert_eq!(outcome.hash_variant(), "h:x-device=mobile");
        assert_eq!(original.headers.get("x-tracking").unwrap(), "secret");
        let mut forwarded = original.headers.clone();
        outcome.apply_headers(&mut forwarded);
        outcome.rewrite_cookies(&mut forwarded);
        assert_eq!(forwarded["x-device"], "mobile");
        assert!(!forwarded.contains_key("x-tracking"));
        assert_eq!(forwarded["cookie"], "lang=pl");
    }

    #[test]
    fn request_header_overrides_respect_vhost_priority_but_allow_other_globals() {
        let local = vec![rule(serde_json::json!({
            "id": "local-header", "actions": [{"type":"set_request_header", "name":"X-Device", "value":"local"}]
        }))];
        let global = vec![
            rule(serde_json::json!({
                "id": "global-header", "actions": [
                    {"type":"set_request_header", "name":"X-Device", "value":"global"},
                    {"type":"set_request_header", "name":"X-Public-View", "value":"yes"}
                ]
            })),
            rule(serde_json::json!({
                "id": "global-match", "conditions": [{"field":"header", "name":"X-Device", "operator":"equals", "values":["local"]}],
                "actions": [{"type":"hash_header", "name":"X-Public-View"}]
            })),
        ];
        let compiled = CompiledRules::compile("shop", &local, &global, false).unwrap();
        let outcome = compiled.evaluate_request(&request("/", None, &[]), false);
        let mut forwarded = HeaderMap::new();
        outcome.apply_headers(&mut forwarded);
        assert_eq!(forwarded["x-device"], "local");
        assert_eq!(forwarded["x-public-view"], "yes");
        assert_eq!(outcome.hash_variant(), "h:x-public-view=yes");
    }

    #[test]
    fn unsafe_request_edits_are_rejected_without_discarding_valid_neighbors() {
        for name in [
            "Authorization",
            "Cookie",
            "Cache-Control",
            "X-Forwarded-For",
            "If-None-Match",
            "Host",
            "Content-Length",
        ] {
            let rules = vec![rule(serde_json::json!({
                "id": "unsafe", "actions": [{"type":"remove_request_header", "name":name}]
            }))];
            assert!(validate_rules(&rules, true).is_err(), "must protect {name}");
        }
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                set req.http.X-Safe = "one";
                unset req.http.Authorization;
                set req.http.X-Safe = "two";
            }
        "#,
        )
        .unwrap();
        assert_eq!(imported.warnings.len(), 1, "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let outcome =
            compiled.evaluate_request(&request("/", None, &[("authorization", "Bearer x")]), false);
        let mut headers = HeaderMap::new();
        headers.insert("authorization", HeaderValue::from_static("Bearer x"));
        outcome.apply_headers(&mut headers);
        assert_eq!(headers["x-safe"], "two");
        assert_eq!(headers["authorization"], "Bearer x");
    }

    #[test]
    fn uncacheable_false_reverses_only_previous_rule_no_store() {
        let imported = import_vcl(
            r#"
            sub vcl_backend_response {
                set beresp.uncacheable = true;
                set beresp.uncacheable = false;
                set beresp.ttl = 60s;
            }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let mut response = HeaderMap::new();
        response.insert("cache-control", HeaderValue::from_static("max-age=30"));
        let outcome =
            compiled.evaluate_response(&request("/", None, &[]), StatusCode::OK, &response, false);
        assert!(!outcome.overrides.no_store);
        assert_eq!(outcome.overrides.ttl, Some(60));
        let strict = Settings {
            varnish_compatible: false,
            ..Default::default()
        };
        assert!(plan_with(
            StatusCode::OK,
            &response,
            &strict,
            std::time::Duration::ZERO,
            &outcome.overrides
        )
        .is_some());
        response.insert(
            "cache-control",
            HeaderValue::from_static("private, no-store"),
        );
        assert!(plan_with(
            StatusCode::OK,
            &response,
            &strict,
            std::time::Duration::ZERO,
            &outcome.overrides
        )
        .is_none());
        response.remove("cache-control");
        response.insert("set-cookie", HeaderValue::from_static("sid=1"));
        assert!(plan_with(
            StatusCode::OK,
            &response,
            &strict,
            std::time::Duration::ZERO,
            &outcome.overrides
        )
        .is_none());
    }

    #[test]
    fn vhost_allow_store_overrides_global_no_store() {
        let local = vec![rule(
            serde_json::json!({"id":"local-store", "stage":"response", "actions":[{"type":"allow_store"}]}),
        )];
        let global = vec![rule(
            serde_json::json!({"id":"global-store", "stage":"response", "actions":[{"type":"no_store"}]}),
        )];
        let rules = CompiledRules::compile("shop", &local, &global, false).unwrap();
        let outcome = rules.evaluate_response(
            &request("/", None, &[]),
            StatusCode::OK,
            &HeaderMap::new(),
            false,
        );
        assert!(!outcome.overrides.no_store);
        assert!(outcome
            .overridden
            .iter()
            .any(|entry| entry.aspect == "store" && entry.ignored == "global:global-store"));
    }

    #[test]
    fn unsupported_url_regex_is_warned_not_misconverted_to_query_removal() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                set req.url = regsub(req.url, "^/utm_foo", "/other");
                set req.url = regsuball(req.url, "^/utm_foo", "\\1");
                set req.url = regsuball(req.url, "(\\?|&)(utm_foo)=[^&]*", "deleted");
            }
        "#,
        )
        .unwrap();
        assert!(
            imported.rules.is_empty(),
            "unsupported VCL must never strip unrelated query parameters"
        );
        assert_eq!(imported.warnings.len(), 3, "{:?}", imported.warnings);
    }

    #[test]
    fn valid_vcl_import_flushes_long_action_blocks_instead_of_dropping_them() {
        let mut source = String::from("sub vcl_recv {\n");
        for id in 1..=20 {
            source.push_str(&format!("set req.http.X-Rule-{id} = \"ok\";\n"));
        }
        source.push('}');
        let imported = import_vcl(&source).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let rules = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let outcome = rules.evaluate_request(&request("/", None, &[]), false);
        let mut headers = HeaderMap::new();
        outcome.apply_headers(&mut headers);
        assert_eq!(headers["x-rule-1"], "ok");
        assert_eq!(headers["x-rule-20"], "ok");
    }

    #[test]
    fn vcl_builtin_hash_fields_are_already_in_rustproxy_key() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                set req.http.X-Device = "mobile";
                return(hash);
            }
            sub vcl_hash {
                hash_data(req.url);
                hash_data(req.http.Host);
                hash_data(req.http.X-Device);
                return(lookup);
            }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        validate_rules(&imported.rules, true).unwrap();
        let rules = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let outcome = rules.evaluate_request(&request("/catalog", Some("lang=pl"), &[]), false);
        assert!(outcome.lookup.is_some());
        assert!(outcome.pass.is_none());
        assert_eq!(outcome.hash, vec!["h:x-device=mobile"]);
    }

    #[test]
    fn vcl_quoted_strings_support_escaped_quotes_and_backslashes() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                set req.http.X-Note = "quote: \" and slash: \\";
            }
            sub vcl_deliver {
                set resp.http.X-Note = "a \"quote\" and a \\ slash";
            }
        "#,
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let rules = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let mut headers = HeaderMap::new();
        rules
            .evaluate_request(&request("/", None, &[]), false)
            .apply_headers(&mut headers);
        assert_eq!(headers["x-note"], "quote: \" and slash: \\");
        let mut response_headers = HeaderMap::new();
        rules
            .evaluate_deliver(
                &request("/", None, &[]),
                StatusCode::OK,
                &response_headers,
                false,
            )
            .apply(&mut response_headers);
        assert_eq!(response_headers["x-note"], "a \"quote\" and a \\ slash");
    }

    #[test]
    fn malformed_vcl_statements_are_warned_and_do_not_apply_partial_actions() {
        let imported = import_vcl(
            r#"
            sub vcl_recv {
                return(hash, pass);
                hash_data(req.http.X-Should-Not-Hash);
                set req.http.X-Allowed = "yes";
            }
            sub vcl_hash {
                hash_data(req.http.X-Extra, req.http.X-Another);
                hash_data(req.http.X-Allowed);
            }
            sub vcl_backend_response {
                set beresp.ttl = 90s + 20s;
                unset beresp.http.Vary extra;
                set beresp.ttl = 30s;
            }
            sub vcl_deliver {
                set resp.http.X-Bad + "no";
                unset resp.http.Vary extra;
                unset resp.http.X-Trace;
            }
        "#,
        )
        .unwrap();
        assert!(
            imported
                .warnings
                .iter()
                .any(|warning| warning.contains("return requires")),
            "{:?}",
            imported.warnings
        );
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("hash_data is only supported inside")));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("hash_data supports")));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("set beresp requires")));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("unset beresp requires")));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.contains("unset resp requires")));
        validate_rules(&imported.rules, true).unwrap();
        let rules = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();
        let outcome = rules.evaluate_request(&request("/", None, &[]), false);
        assert!(outcome.pass.is_none());
        assert!(outcome.lookup.is_none());
        assert_eq!(outcome.hash, vec!["h:x-allowed=yes"]);
        let response = rules.evaluate_response(
            &request("/", None, &[]),
            StatusCode::OK,
            &HeaderMap::new(),
            false,
        );
        assert_eq!(response.overrides.ttl, Some(30));
        assert!(response.overrides.header_edits.is_empty());
    }

    #[test]
    fn vcl_tokenizer_rejects_unclosed_quotes_and_comments() {
        assert!(import_vcl("sub vcl_recv { set req.http.X-A = \"missing; }").is_err());
        assert!(import_vcl("sub vcl_recv { /* missing */ set req.http.X-A = \"x\"; /*").is_err());
    }

    #[test]
    fn vcl_cdn_template_strips_only_complete_technical_cookie_headers() {
        let vcl = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/vcl/cdn-technical-cookies.vcl"
        ));
        let imported = import_vcl(vcl).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        assert!(!imported.rules.is_empty());
        validate_rules(&imported.rules, true).unwrap();
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();

        for cookie in [
            "__cf_bm=token",
            "cf_clearance=token; _cfuvid=id",
            "_abck=abc; ak_bmsc=def; bm_sz=xyz",
            "__cfseq=token; __cfruid=other; bm_sv=third",
        ] {
            let input = request("/", None, &[("cookie", cookie)]);
            let result = compiled.evaluate_request(&input, false);
            assert!(result.pass.is_none(), "unexpected pass on {cookie}");
            assert!(result.lookup.is_some(), "missing lookup on {cookie}");
            let mut forwarded = input.headers.clone();
            result.rewrite_cookies(&mut forwarded);
            assert!(!forwarded.contains_key(http::header::COOKIE), "{cookie}");
        }
        for cookie in [
            "session=secret",
            "__cf_bm=token; session=secret",
            "session=secret; cf_clearance=token",
            "__cf_bm=token; XSRF-TOKEN=csrf",
            "cf_clearance=token; unknown_cookie=x",
        ] {
            let input = request("/", None, &[("cookie", cookie)]);
            let result = compiled.evaluate_request(&input, false);
            assert!(result.pass.is_some(), "missing pass on {cookie}");
            let mut forwarded = input.headers.clone();
            result.rewrite_cookies(&mut forwarded);
            assert_eq!(forwarded.get(http::header::COOKIE).unwrap(), cookie);
        }

        let split = request(
            "/",
            None,
            &[("cookie", "__cf_bm=token"), ("cookie", "session=secret")],
        );
        let result = compiled.evaluate_request(&split, false);
        assert!(result.pass.is_some());
        assert!(result.strip_cookies.is_none());

        let mut invalid_cookie = request("/", None, &[]);
        invalid_cookie.headers.insert(
            http::header::COOKIE,
            HeaderValue::from_bytes(b"__cf_bm=\xff").unwrap(),
        );
        let result = compiled.evaluate_request(&invalid_cookie, false);
        assert!(result.pass.is_some());
        assert!(result.strip_cookies.is_none());

        for path in [
            "/admin",
            "/admin/settings",
            "/login",
            "/api/profile",
            "/konto",
        ] {
            let input = request(path, None, &[("cookie", "__cf_bm=token")]);
            assert!(
                compiled.evaluate_request(&input, false).pass.is_some(),
                "{path}"
            );
        }
        let input = request("/", None, &[("Authorization", "Bearer test")]);
        assert!(compiled.evaluate_request(&input, false).pass.is_some());
        let mut post = request("/", None, &[]);
        post.method = Method::POST;
        assert!(compiled.evaluate_request(&post, false).pass.is_some());
    }

    #[test]
    fn vcl_parent_cookie_names_run_before_separate_cdn_template_without_losing_sessions() {
        let parent = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/vcl/public-vhost-remove-parent-cookies.vcl"
        ))
        .replace(
            "REPLACE_WITH_VERIFIED_PARENT_COOKIE_NAME",
            "parent_marketing",
        );
        let cdn = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/vcl/cdn-technical-cookies.vcl"
        ));
        let imported_parent = import_vcl(&parent).unwrap();
        assert!(
            imported_parent.warnings.is_empty(),
            "{:?}",
            imported_parent.warnings
        );
        validate_rules(&imported_parent.rules, false).unwrap();
        assert!(imported_parent
            .rules
            .iter()
            .any(|rule| rule.actions.iter().any(
                |action| matches!(action, RuleAction::RemoveNamedCookies { names }
                if names.len() == 1 && names[0] == "parent_marketing")
            )));
        assert!(!imported_parent.rules.iter().any(|rule| rule
            .actions
            .iter()
            .any(|action| matches!(action, RuleAction::Lookup | RuleAction::StripCookies { .. }))));

        let combined = import_vcl(&format!("{parent}\n{cdn}")).unwrap();
        assert!(combined.warnings.is_empty(), "{:?}", combined.warnings);
        validate_rules(&combined.rules, false).unwrap();
        let compiled = CompiledRules::compile("public", &combined.rules, &[], false).unwrap();

        for (cookie, forwarded_cookie, bypass) in [
            ("parent_marketing=1", None, false),
            ("parent_marketing=1; __cf_bm=2", None, false),
            ("__cf_bm=2; parent_marketing=1", None, false),
            (
                "parent_marketing=1; app_session=abc",
                Some("app_session=abc"),
                true,
            ),
            (
                "__cf_bm=2; parent_marketing=1; app_session=abc",
                Some("__cf_bm=2; app_session=abc"),
                true,
            ),
            ("app_session=abc", Some("app_session=abc"), true),
            ("unknown=1", Some("unknown=1"), true),
            ("__cf_bm=2", None, false),
        ] {
            let input = request("/rezerwa/15", None, &[("cookie", cookie)]);
            let outcome = compiled.evaluate_request(&input, false);
            assert_eq!(outcome.pass.is_some(), bypass, "Cookie: {cookie}");
            assert_eq!(outcome.lookup.is_some(), !bypass, "Cookie: {cookie}");
            let mut forwarded = input.headers.clone();
            outcome.rewrite_cookies(&mut forwarded);
            assert_eq!(
                forwarded
                    .get("cookie")
                    .and_then(|value| value.to_str().ok()),
                forwarded_cookie,
                "Cookie: {cookie}"
            );
        }

        let split = request(
            "/rezerwa/15",
            None,
            &[
                ("cookie", "parent_marketing=1"),
                ("cookie", "app_session=abc"),
            ],
        );
        let outcome = compiled.evaluate_request(&split, false);
        assert!(outcome.pass.is_some());
        let mut forwarded = split.headers.clone();
        outcome.rewrite_cookies(&mut forwarded);
        assert_eq!(forwarded.get("cookie").unwrap(), "app_session=abc");

        for malformed in [
            &b"parent_marketing=1; BROKEN"[..],
            &b"parent_marketing=1;"[..],
            &b"parent_marketing =1"[..],
            &b"parent_marketing=1; app_session=\xff"[..],
        ] {
            let mut input = request("/rezerwa/15", None, &[]);
            input.headers.insert(
                http::header::COOKIE,
                HeaderValue::from_bytes(malformed).unwrap(),
            );
            let outcome = compiled.evaluate_request(&input, false);
            assert!(outcome.pass.is_some());
            let mut forwarded = input.headers.clone();
            outcome.rewrite_cookies(&mut forwarded);
            assert_eq!(forwarded.get("cookie"), input.headers.get("cookie"));
        }
        for path in [
            "/admin",
            "/admin/users",
            "/api/orders",
            "/auth/callback",
            "/login",
            "/account",
            "/profile",
            "/checkout",
            "/cart",
            "/konto",
        ] {
            let input = request(path, None, &[("cookie", "parent_marketing=1")]);
            let outcome = compiled.evaluate_request(&input, false);
            assert!(outcome.pass.is_some(), "{path}");
            assert!(outcome.remove_named_cookies.is_empty(), "{path}");
        }
        let with_auth = request(
            "/rezerwa/15",
            None,
            &[
                ("cookie", "parent_marketing=1"),
                ("authorization", "Bearer access"),
            ],
        );
        let outcome = compiled.evaluate_request(&with_auth, false);
        assert!(outcome.pass.is_some());
        assert!(outcome.remove_named_cookies.is_empty());
        for method in [Method::POST, Method::PUT, Method::DELETE] {
            let mut input = request("/rezerwa/15", None, &[("cookie", "parent_marketing=1")]);
            input.method = method;
            let outcome = compiled.evaluate_request(&input, false);
            assert!(outcome.pass.is_some());
            assert!(outcome.remove_named_cookies.is_empty());
        }
        let mut head = request("/rezerwa/15", None, &[("cookie", "parent_marketing=1")]);
        head.method = Method::HEAD;
        let outcome = compiled.evaluate_request(&head, false);
        assert!(outcome.lookup.is_some());
        let mut forwarded = head.headers.clone();
        outcome.rewrite_cookies(&mut forwarded);
        assert!(!forwarded.contains_key(http::header::COOKIE));
    }

    #[test]
    fn google_analytics_and_adsense_visitors_share_a_page_but_sessions_bypass() {
        let google = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/vcl/google-analytics-adsense-cookies.vcl"
        ));
        let mut imported = import_vcl(google).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        // The panel template and the VCL example must list the same cookies.
        let panel = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/admin/web/cache-rules.js"
        ));
        let names = imported
            .rules
            .iter()
            .flat_map(|rule| &rule.actions)
            .find_map(|action| match action {
                RuleAction::RemoveNamedCookies { names } => Some(names.clone()),
                _ => None,
            })
            .unwrap();
        let listed = names
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(panel.contains(&format!("names: [{listed}]")));

        imported.rules.push(rule(serde_json::json!({
            "id": "google-query",
            "conditions": [{"field": "method", "operator": "equals", "values": ["GET", "HEAD"]}],
            "actions": [{"type": "strip_query", "params": ["utm_*", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "gad_*", "srsltid", "_gl", "_ga"]}]
        })));
        imported.rules.push(rule(serde_json::json!({
            "id": "any-cookie",
            "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}],
            "actions": [{"type": "cookie_pass"}],
            "stop": true
        })));
        validate_rules(&imported.rules, true).unwrap();
        let compiled = CompiledRules::compile("shop", &[], &imported.rules, false).unwrap();

        for (cookie, forwarded, bypass) in [
            (
                "_ga=GA1.1.1.2; _ga_AB12CD34=GS2.1.s1$o1; _gid=GA1.2.3.4; _gat_gtag_UA_1_1=1",
                None,
                false,
            ),
            (
                "__gads=ID=1:T=2:S=A; __gpi=UID=1:T=2; __eoi=ID=3; FCCDCF=%5Bnull%5D; FCNEC=%5B%5D",
                None,
                false,
            ),
            ("_gcl_au=1.1.2; _gac_UA-1-1=1.2.x; __utma=1.2", None, false),
            ("_ga=1; PHPSESSID=abc; __gads=2", Some("PHPSESSID=abc"), true),
            ("_gallery=grid", Some("_gallery=grid"), true),
            ("FPID=server", Some("FPID=server"), true),
        ] {
            let input = request("/article", None, &[("cookie", cookie)]);
            let outcome = compiled.evaluate_request(&input, false);
            assert_eq!(outcome.pass.is_some(), bypass, "Cookie: {cookie}");
            let mut headers = input.headers.clone();
            outcome.rewrite_cookies(&mut headers);
            assert_eq!(
                headers.get("cookie").and_then(|value| value.to_str().ok()),
                forwarded,
                "Cookie: {cookie}"
            );
        }

        for (query, expected) in [
            ("utm_source=x&gclid=1&gbraid=2&gad_source=1&gad_campaignid=9", None),
            ("page=2&_gl=1*a&srsltid=b", Some("page=2")),
            ("gclidx=1&glossary=a", Some("gclidx=1&glossary=a")),
        ] {
            let input = request("/article", Some(query), &[]);
            let outcome = compiled.evaluate_request(&input, false);
            let rewritten = outcome
                .rewrite_query(Some(query))
                .unwrap_or_else(|| Some(query.to_owned()));
            assert_eq!(rewritten.as_deref(), expected, "{query}");
        }
        let mut post = request("/article", Some("gclid=1"), &[("cookie", "_ga=1")]);
        post.method = Method::POST;
        let outcome = compiled.evaluate_request(&post, false);
        assert!(outcome.pass.is_some());
        assert!(outcome.remove_named_cookies.is_empty() && outcome.query_edits.is_empty());
    }

    #[test]
    fn selective_cookie_remove_vcl_import_rejects_bad_grammar_and_names() {
        for vcl in [
            "sub vcl_recv { remove_req_cookies(); }",
            "sub vcl_recv { remove_req_cookies(parent); }",
            r#"sub vcl_recv { remove_req_cookies("parent",); }"#,
            r#"sub vcl_recv { remove_req_cookies("parent" "other"); }"#,
        ] {
            let result = import_vcl(vcl).unwrap();
            assert!(!result.warnings.is_empty(), "{vcl}");
            assert!(result.rules.is_empty(), "{vcl}");
        }
        for bad in [
            serde_json::json!({"id": "bad", "actions": [{"type": "remove_named_cookies", "names": []}]}),
            serde_json::json!({"id": "bad", "actions": [{"type": "remove_named_cookies", "names": ["bad;name"]}]}),
        ] {
            assert!(validate_rules(&[rule(bad)], false).is_err());
        }
        let good =
            import_vcl(r#"sub vcl_recv { remove_req_cookies("parent_a", "parent_b"); }"#).unwrap();
        assert!(good.warnings.is_empty());
        validate_rules(&good.rules, false).unwrap();
    }

    #[test]
    fn drupal6_parent_cookie_prefixes_are_removed_without_removing_local_session() {
        let drupal = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/vcl/drupal6-parent-session-cookies.vcl"
        ));
        let cdn = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/vcl/cdn-technical-cookies.vcl"
        ));
        let imported = import_vcl(&format!("{drupal}\n{cdn}")).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        validate_rules(&imported.rules, false).unwrap();
        let compiled = CompiledRules::compile("z", &imported.rules, &[], false).unwrap();

        for (cookie, forwarded, pass) in [
            ("SESSabcdef1234=parent", None, false),
            ("SSESSabcdef1234=parent", None, false),
            ("SESSabcdef1234=parent; _ga_4TEST=x", None, false),
            ("SESSabcdef1234=parent; __cf_bm=cdn", None, false),
            ("__cf_bm=cdn; SESSdifferenthash=parent", None, false),
            (
                "SESSabcdef=parent; session=app",
                Some("SESSabcdef=parent; session=app"),
                true,
            ),
            (
                "session=app; SESSabcdef=parent",
                Some("session=app; SESSabcdef=parent"),
                true,
            ),
            (
                "SESSabcdef=parent; other=unknown",
                Some("other=unknown"),
                true,
            ),
            ("sessionid=abc", Some("sessionid=abc"), true),
            ("sessabcdef=other", Some("sessabcdef=other"), true),
            ("XSESSabcdef=other", Some("XSESSabcdef=other"), true),
            ("SESS=parent", None, false),
        ] {
            let input = request("/rezerwa/15", None, &[("cookie", cookie)]);
            let result = compiled.evaluate_request(&input, false);
            assert_eq!(result.pass.is_some(), pass, "Cookie: {cookie}");
            let mut headers = input.headers.clone();
            result.rewrite_cookies(&mut headers);
            assert_eq!(
                headers.get("cookie").and_then(|v| v.to_str().ok()),
                forwarded,
                "Cookie: {cookie}"
            );
        }

        let separate = request(
            "/rezerwa/15",
            None,
            &[("cookie", "SESSabc=parent"), ("cookie", "session=app")],
        );
        let result = compiled.evaluate_request(&separate, false);
        assert!(result.pass.is_some());
        let mut headers = separate.headers.clone();
        result.rewrite_cookies(&mut headers);
        assert!(headers
            .get_all("cookie")
            .iter()
            .any(|v| v.to_str().ok() == Some("session=app")));

        for path in ["/admin", "/login", "/account", "/api/orders"] {
            let input = request(path, None, &[("cookie", "SESSabcdef=parent")]);
            let result = compiled.evaluate_request(&input, false);
            assert!(result.pass.is_some(), "{path}");
            assert!(result.remove_named_cookies.is_empty(), "{path}");
        }
        let authorized = request(
            "/rezerwa/15",
            None,
            &[
                ("cookie", "SESSabcdef=parent"),
                ("authorization", "Bearer token"),
            ],
        );
        assert!(compiled.evaluate_request(&authorized, false).pass.is_some());

        let mut post = request("/rezerwa/15", None, &[("cookie", "SESSabcdef=parent")]);
        post.method = Method::POST;
        assert!(compiled.evaluate_request(&post, false).pass.is_some());

        let mut malformed = request("/rezerwa/15", None, &[]);
        malformed.headers.insert(
            http::header::COOKIE,
            HeaderValue::from_static("SESSabc=parent; BROKEN"),
        );
        let result = compiled.evaluate_request(&malformed, false);
        assert!(result.pass.is_some());
        let mut forwarded = malformed.headers.clone();
        result.rewrite_cookies(&mut forwarded);
        assert_eq!(forwarded.get("cookie"), malformed.headers.get("cookie"));
    }

    #[test]
    fn cookie_prefix_selectors_reject_unsafe_wildcard_syntax() {
        let vcl = import_vcl(
            r#"sub vcl_recv {
            remove_req_cookies("SESS*", "SSESS*", "_ga");
        }"#,
        )
        .unwrap();
        assert!(vcl.warnings.is_empty());
        validate_rules(&vcl.rules, false).unwrap();

        let literal_dot = import_vcl(
            r#"sub vcl_recv {
            remove_req_cookies("SESS.*");
        }"#,
        )
        .unwrap();
        validate_rules(&literal_dot.rules, false).unwrap();

        for invalid in [
            "*",
            "s*",
            "se*",
            "SE*SS",
            "SESS**",
            "SESS?",
            "SESS[0-9]*",
            "",
        ] {
            let rule_json = serde_json::json!({"id": "invalid", "actions": [
                {"type": "remove_named_cookies", "names": [invalid]}
            ]});
            assert!(
                validate_rules(&[rule(rule_json)], false).is_err(),
                "{invalid}"
            );
        }
    }
}
