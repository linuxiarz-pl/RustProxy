mod cache_decision_tests {
    use super::*;

    fn rule(json: serde_json::Value) -> Rule {
        serde_json::from_value(json).unwrap()
    }

    fn request(
        method: Method,
        path: &str,
        query: Option<&str>,
        headers: &[(&str, &str)],
    ) -> RuleRequest {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        RuleRequest {
            host: "site.example.test".into(),
            path: path.into(),
            query: query.map(str::to_owned),
            method,
            headers: map,
            client_ip: None,
        }
    }

    fn get(path: &str, headers: &[(&str, &str)]) -> RuleRequest {
        request(Method::GET, path, None, headers)
    }

    fn compile(rules: Vec<Rule>) -> CompiledRules {
        validate_rules(&rules, true).unwrap();
        CompiledRules::compile("site", &[], &rules, false).unwrap()
    }

    fn guard(id: &str) -> Rule {
        rule(
            serde_json::json!({"id": id, "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}], "actions": [{"type": "cookie_pass"}], "stop": true}),
        )
    }

    fn relax(
        rules: &CompiledRules,
        request: &RuleRequest,
        settings: &Settings,
    ) -> Option<StaticCookieRelaxation> {
        let outcome = rules.evaluate_request(request, false);
        static_cookie_guard_relaxation(rules, request, &outcome, settings)
    }

    #[test]
    fn cookie_pass_is_a_distinct_guard_and_needs_a_cookie_condition() {
        let rules = compile(vec![guard("cookies")]);
        let outcome = rules.evaluate_request(&get("/", &[("cookie", "a=1")]), false);
        assert_eq!(outcome.pass.as_deref(), Some("cookies"));
        assert!(outcome.pass_cookie_guard);
        assert_eq!(RuleGate::from_outcome(&outcome), RuleGate::CookieGuard);
        assert!(rules.has_cookie_guards());

        for conditions in [
            serde_json::json!([]),
            serde_json::json!([{"field": "path", "operator": "prefix", "values": ["/"]}]),
            serde_json::json!([{"field": "header", "name": "Cookie", "operator": "exists", "negate": true}]),
        ] {
            let invalid = vec![rule(
                serde_json::json!({"id": "bad", "conditions": conditions, "actions": [{"type": "cookie_pass"}]}),
            )];
            let error = validate_rules(&invalid, true).unwrap_err().to_string();
            assert!(error.contains("cookie_pass needs"), "{error}");
        }
        compile(vec![rule(
            serde_json::json!({"id": "named", "conditions": [{"field": "cookie", "name": "sessionid", "operator": "exists"}], "actions": [{"type": "cookie_pass"}]}),
        )]);
    }

    #[test]
    fn explicit_pass_overrides_and_is_overridden_like_other_routing_actions() {
        let rules = compile(vec![
            guard("cookies"),
            rule(
                serde_json::json!({"id": "admin", "conditions": [{"field": "path", "operator": "prefix", "values": ["/admin"]}], "actions": [{"type": "pass"}]}),
            ),
        ]);
        let outcome = rules.evaluate_request(&get("/admin/app.css", &[("cookie", "s=1")]), false);
        assert!(outcome.pass_cookie_guard);
        let unguarded = rules
            .evaluate_request_without_cookie_guards(&get("/admin/app.css", &[("cookie", "s=1")]));
        assert_eq!(unguarded.pass.as_deref(), Some("admin"));
        assert!(!unguarded.pass_cookie_guard);
    }

    #[test]
    fn relaxation_requires_every_safety_condition() {
        let settings = Settings::default();
        let rules = compile(vec![
            rule(
                serde_json::json!({"id": "private", "conditions": [{"field": "path", "operator": "prefix", "values": ["/private/"]}], "actions": [{"type": "pass"}], "stop": true}),
            ),
            guard("cookies"),
            rule(
                serde_json::json!({"id": "preview", "conditions": [{"field": "cookie", "name": "preview", "operator": "exists"}], "actions": [{"type": "pass"}]}),
            ),
            rule(
                serde_json::json!({"id": "utm", "actions": [{"type": "strip_query", "params": ["utm_*"]}]}),
            ),
        ]);
        let cookie = [("cookie", "SESSabc=1; _ga=2")];
        let asset = request(
            Method::GET,
            "/theme/app.CSS",
            Some("v=3&utm_source=x"),
            &cookie,
        );
        let relaxed = relax(&rules, &asset, &settings).expect("static asset relaxed");
        assert!(relaxed.outcome.pass.is_none());
        assert_eq!(
            relaxed.outcome.rewrite_query(asset.query.as_deref()),
            Some(Some("v=3".into()))
        );
        assert!(relax(
            &rules,
            &request(Method::HEAD, "/app.js", None, &cookie),
            &settings
        )
        .is_some());

        for path in ["/", "/node/1", "/index.php", "/feed.xml"] {
            assert!(
                relax(&rules, &get(path, &cookie), &settings).is_none(),
                "{path}"
            );
        }
        assert!(relax(
            &rules,
            &request(Method::POST, "/app.css", None, &cookie),
            &settings
        )
        .is_none());
        assert!(relax(
            &rules,
            &get(
                "/app.css",
                &[("cookie", "s=1"), ("authorization", "Bearer x")]
            ),
            &settings
        )
        .is_none());
        assert!(relax(&rules, &get("/private/a.png", &cookie), &settings).is_none());
        assert!(relax(
            &rules,
            &get("/app.css", &[("cookie", "preview=1; s=1")]),
            &settings
        )
        .is_none());

        let off = Settings {
            static_ignore_cookies: false,
            ..Settings::default()
        };
        assert!(relax(&rules, &asset, &off).is_none());
        let narrow = Settings {
            static_extensions: vec!["woff2".into()],
            ..Settings::default()
        };
        assert!(relax(&rules, &asset, &narrow).is_none());
    }

    #[test]
    fn relaxation_refuses_resources_bypassed_for_anonymous_clients() {
        let settings = Settings::default();
        let rules = compile(vec![
            guard("cookies"),
            rule(
                serde_json::json!({"id": "consent", "conditions": [{"field": "cookie", "name": "consent", "operator": "exists", "negate": true}], "actions": [{"type": "pass"}]}),
            ),
        ]);
        assert!(relax(
            &rules,
            &get("/app.css", &[("cookie", "consent=1; s=1")]),
            &settings
        )
        .is_none());
    }

    #[test]
    fn explicit_pass_is_never_relaxed() {
        let settings = Settings::default();
        let rules = compile(vec![rule(
            serde_json::json!({"id": "cookies", "conditions": [{"field": "header", "name": "Cookie", "operator": "exists"}], "actions": [{"type": "pass"}], "stop": true}),
        )]);
        let asset = get("/app.css", &[("cookie", "s=1")]);
        let outcome = rules.evaluate_request(&asset, false);
        assert_eq!(RuleGate::from_outcome(&outcome), RuleGate::Pass);
        assert!(static_cookie_guard_relaxation(&rules, &asset, &outcome, &settings).is_none());
    }

    #[test]
    fn request_gate_precedence_is_fixed() {
        let open = GateInput {
            cache_enabled: true,
            ..Default::default()
        };
        assert_eq!(request_gate(open, RuleGate::None), None);
        assert_eq!(request_gate(open, RuleGate::CookieGuardRelaxed), None);
        assert_eq!(request_gate(open, RuleGate::Pass), Some(REASON_VCL_PASS));
        assert_eq!(
            request_gate(open, RuleGate::CookieGuard),
            Some(REASON_VCL_COOKIE_GUARD)
        );
        for (input, reason) in [
            (
                GateInput {
                    admin_control_plane: true,
                    ..open
                },
                "admin_control_plane",
            ),
            (
                GateInput {
                    basic_auth: true,
                    ..open
                },
                "basic_auth",
            ),
            (
                GateInput {
                    auth_provider: Some("oidc"),
                    ..open
                },
                "oidc",
            ),
            (
                GateInput {
                    sticky_cookie: true,
                    ..open
                },
                "sticky_cookie",
            ),
            (
                GateInput {
                    cache_enabled: false,
                    ..open
                },
                "cache_disabled",
            ),
            (
                GateInput {
                    route_disabled: true,
                    ..open
                },
                "route_disabled",
            ),
            (
                GateInput {
                    upgrade: true,
                    ..open
                },
                "request_upgrade",
            ),
        ] {
            for gate in [RuleGate::None, RuleGate::CookieGuardRelaxed, RuleGate::Pass] {
                assert_eq!(request_gate(input, gate), Some(reason));
            }
        }
    }

    #[test]
    fn reason_classes_tell_the_bypass_source_apart() {
        for (reason, class) in [
            ("basic_auth", ReasonClass::Security),
            ("request_authorization", ReasonClass::Security),
            ("tinyauth", ReasonClass::Security),
            ("route_disabled", ReasonClass::Configuration),
            ("cache_rule", ReasonClass::VclRule),
            ("cache_rule_no_store", ReasonClass::VclRule),
            ("cache_rule_cookie", ReasonClass::VclCookieGuard),
            ("request_cookie", ReasonClass::Cookie),
            ("path_excluded", ReasonClass::RequestPolicy),
            ("request_no_cache", ReasonClass::RequestPolicy),
            ("response_set_cookie", ReasonClass::Response),
            ("response_static_not_public", ReasonClass::Response),
            ("cache_miss_static_cookie", ReasonClass::Cache),
        ] {
            assert_eq!(reason_class(reason), class, "{reason}");
        }
    }

    fn response(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }

    #[test]
    fn removed_set_cookie_relaxes_only_the_set_cookie_check() {
        let settings = Settings::default();
        let check = |pairs: &[(&str, &str)]| {
            shared_static_response_reason(StatusCode::OK, &response(pairs), &settings, true)
        };
        let cookie = ("set-cookie", "a=1");
        assert_eq!(
            check(&[cookie, ("cache-control", "public, max-age=60")]),
            None
        );
        for (control, reason) in [
            ("private, max-age=60", "response_cache_control"),
            ("no-store", "response_cache_control"),
            ("max-age=0", "response_static_not_public"),
        ] {
            assert_eq!(
                check(&[cookie, ("cache-control", control)]),
                Some(reason),
                "{control}"
            );
        }
        assert_eq!(
            check(&[
                cookie,
                ("cache-control", "public, max-age=60"),
                ("content-type", "text/html")
            ]),
            Some("response_static_dynamic")
        );
    }

    #[test]
    fn shared_static_guard_requires_an_explicitly_public_reply() {
        let settings = Settings::default();
        let check = |status: u16, pairs: &[(&str, &str)]| {
            shared_static_response_reason(
                StatusCode::from_u16(status).unwrap(),
                &response(pairs),
                &settings,
                false,
            )
        };
        let future = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(600));
        let past = httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(600));
        for ok in [
            vec![("cache-control", "public")],
            vec![("cache-control", "max-age=60")],
            vec![("cache-control", "s-maxage=60")],
            vec![
                ("cache-control", "public, max-age=60"),
                ("vary", "Accept-Encoding, Cookie"),
            ],
            vec![("expires", future.as_str()), ("content-type", "font/woff2")],
            vec![
                ("cache-control", "max-age=60"),
                ("content-type", "text/css; charset=utf-8"),
            ],
        ] {
            assert_eq!(check(200, &ok), None, "{ok:?}");
        }
        for (pairs, status, reason) in [
            (
                vec![("cache-control", "public, max-age=60")],
                404,
                "response_status",
            ),
            (
                vec![("cache-control", "public, max-age=60")],
                206,
                "response_status",
            ),
            (
                vec![
                    ("cache-control", "public, max-age=60"),
                    ("set-cookie", "a=1"),
                ],
                200,
                "response_set_cookie",
            ),
            (
                vec![("cache-control", "private, max-age=60")],
                200,
                "response_cache_control",
            ),
            (
                vec![("cache-control", "no-store")],
                200,
                "response_cache_control",
            ),
            (
                vec![("cache-control", "public, max-age=60"), ("vary", "*")],
                200,
                "response_vary",
            ),
            (
                vec![
                    ("cache-control", "public, max-age=60"),
                    ("vary", "Authorization"),
                ],
                200,
                "response_vary",
            ),
            (
                vec![
                    ("cache-control", "public, max-age=60"),
                    ("content-type", "text/html"),
                ],
                200,
                "response_static_dynamic",
            ),
            (
                vec![
                    ("cache-control", "public, max-age=60"),
                    ("content-type", "application/xhtml+xml"),
                ],
                200,
                "response_static_dynamic",
            ),
            (
                vec![("last-modified", "Mon, 01 Jan 2024 00:00:00 GMT")],
                200,
                "response_static_not_public",
            ),
            (
                vec![("cache-control", "max-age=0")],
                200,
                "response_static_not_public",
            ),
            (
                vec![("cache-control", "max-age=0"), ("expires", future.as_str())],
                200,
                "response_static_not_public",
            ),
            (
                vec![("expires", past.as_str())],
                200,
                "response_static_not_public",
            ),
            (
                vec![("cache-control", "max-age=1, max-age=2")],
                200,
                "response_cache_control_invalid",
            ),
            (
                vec![
                    ("cache-control", "public"),
                    ("surrogate-control", "no-store"),
                ],
                200,
                "response_surrogate_control",
            ),
        ] {
            assert_eq!(check(status, &pairs), Some(reason), "{pairs:?}");
        }
    }

    #[test]
    fn vcl_import_and_rule_json_round_trip_cookie_pass() {
        let imported = import_vcl(
            "vcl 4.1;\nsub vcl_recv {\n  if (req.http.Cookie ~ \"SESS[a-f0-9]+=\") {\n    return (cookie_pass);\n  }\n  if (req.url ~ \"^/admin\") {\n    return (pass);\n  }\n}\n",
        )
        .unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        assert_eq!(
            imported.rules.len(),
            4,
            "two branch entries and two action steps"
        );
        for entry in [0, 2] {
            let marker = &imported.rules[entry];
            assert!(marker.actions.is_empty() && !marker.stop);
            let flow = marker.vcl_flow.as_ref().unwrap();
            assert_eq!(usize::from(flow.index), entry);
            assert_eq!(flow.count, 4);
            assert_eq!(flow.branches.len(), 1);
            assert!(flow.guards.is_empty());
            let step = &imported.rules[entry + 1];
            assert!(step.stop);
            let step_flow = step.vcl_flow.as_ref().unwrap();
            assert!(step_flow.branches.is_empty());
            assert_eq!(
                step_flow.guards,
                vec![VclGuard {
                    entry: entry as u16,
                    branch: 0
                }]
            );
        }
        assert_eq!(imported.rules[1].actions, vec![RuleAction::CookiePass]);
        assert_eq!(imported.rules[3].actions, vec![RuleAction::Pass]);
        let json = serde_json::to_value(&imported.rules[1]).unwrap();
        assert_eq!(json["actions"][0]["type"], "cookie_pass");
        let restored: Vec<Rule> =
            serde_json::from_value(serde_json::to_value(&imported.rules).unwrap()).unwrap();
        assert_eq!(
            restored, imported.rules,
            "roundtrip must preserve control metadata"
        );
        let compiled = compile(restored);
        let session = compiled.evaluate_request(&get("/", &[("cookie", "SESSabc=1")]), false);
        assert!(session.pass.is_some() && session.pass_cookie_guard);
        let admin = compiled.evaluate_request(&get("/admin", &[]), false);
        assert!(admin.pass.is_some() && !admin.pass_cookie_guard);
        assert!(compiled
            .evaluate_request(&get("/", &[]), false)
            .pass
            .is_none());
        let invalid = import_vcl(
            "vcl 4.1;\nsub vcl_recv {\n  if (req.url ~ \"^/x\") { return (cookie_pass); }\n}\n",
        )
        .unwrap();
        assert_eq!(
            invalid.rules.len(),
            1,
            "only the harmless branch entry remains"
        );
        assert!(invalid.rules[0].actions.is_empty() && !invalid.rules[0].stop);
        assert_eq!(
            invalid.rules[0].vcl_flow.as_ref().unwrap().branches.len(),
            1
        );
        let skipped = compile(invalid.rules.clone()).evaluate_request(&get("/x", &[]), false);
        assert!(skipped.pass.is_none() && skipped.matched.is_empty());
        assert!(
            invalid
                .warnings
                .iter()
                .any(|w| w.contains("cookie_pass needs")),
            "{:?}",
            invalid.warnings
        );

        let legacy: Rule =
            serde_json::from_value(serde_json::json!({"id": "x", "actions": [{"type": "pass"}]}))
                .unwrap();
        assert_eq!(legacy.actions, vec![RuleAction::Pass]);
        assert!(legacy.vcl_flow.is_none());
    }

    #[test]
    fn shipped_cdn_and_drupal_examples_relax_only_public_static_candidates() {
        let settings = Settings::default();
        for (vcl, has_private_paths) in [
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/examples/vcl/cdn-technical-cookies.vcl"
                )),
                true,
            ),
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/examples/vcl/drupal6-parent-session-cookies.vcl"
                )),
                false,
            ),
        ] {
            let imported = import_vcl(vcl).unwrap();
            assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
            let rules = compile(imported.rules);
            let session = [("cookie", "session=secret; _ga=1")];
            let page = rules.evaluate_request(&get("/", &session), false);
            assert_eq!(RuleGate::from_outcome(&page), RuleGate::CookieGuard);
            assert!(relax(&rules, &get("/", &session), &settings).is_none());
            assert!(relax(
                &rules,
                &get("/sites/all/themes/x/style.css", &session),
                &settings
            )
            .is_some());

            assert_eq!(
                relax(&rules, &get("/admin/style.css", &session), &settings).is_none(),
                has_private_paths
            );
            assert!(relax(
                &rules,
                &get(
                    "/a.css",
                    &[("cookie", "session=1"), ("authorization", "Basic x")]
                ),
                &settings
            )
            .is_none());
        }
    }
}
