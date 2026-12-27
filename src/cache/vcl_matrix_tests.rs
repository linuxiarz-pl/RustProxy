#[cfg(test)]
mod vcl_matrix_tests {
    use super::*;

    const EXAMPLES: &[(&str, &str)] = &[
        (
            "advanced-set-cookie-removal",
            include_str!("../../examples/vcl/advanced-set-cookie-removal.vcl"),
        ),
        (
            "static-ignore-set-cookie",
            include_str!("../../examples/vcl/static-ignore-set-cookie.vcl"),
        ),
        (
            "static-assets-public",
            include_str!("../../examples/vcl/static-assets-public.vcl"),
        ),
        (
            "public-vhost-remove-parent-cookies",
            include_str!("../../examples/vcl/public-vhost-remove-parent-cookies.vcl"),
        ),
        (
            "google-analytics-adsense-cookies",
            include_str!("../../examples/vcl/google-analytics-adsense-cookies.vcl"),
        ),
        (
            "experiment-variants",
            include_str!("../../examples/vcl/experiment-variants.vcl"),
        ),
        (
            "cdn-technical-cookies",
            include_str!("../../examples/vcl/cdn-technical-cookies.vcl"),
        ),
        (
            "public-vhost-ignore-cookies",
            include_str!("../../examples/vcl/public-vhost-ignore-cookies.vcl"),
        ),
        (
            "headers-and-diagnostics",
            include_str!("../../examples/vcl/headers-and-diagnostics.vcl"),
        ),
        (
            "language-catalog",
            include_str!("../../examples/vcl/language-catalog.vcl"),
        ),
        (
            "tracking-query-restricted",
            include_str!("../../examples/vcl/tracking-query-restricted.vcl"),
        ),
        (
            "private-routes-bypass",
            include_str!("../../examples/vcl/private-routes-bypass.vcl"),
        ),
        (
            "public-json-api",
            include_str!("../../examples/vcl/public-json-api.vcl"),
        ),
        (
            "drupal6-parent-session-cookies",
            include_str!("../../examples/vcl/drupal6-parent-session-cookies.vcl"),
        ),
        (
            "stream-and-errors-no-store",
            include_str!("../../examples/vcl/stream-and-errors-no-store.vcl"),
        ),
        (
            "public-catalog",
            include_str!("../../examples/vcl/public-catalog.vcl"),
        ),
    ];

    fn example(name: &str) -> &'static str {
        EXAMPLES.iter().find(|(id, _)| *id == name).unwrap().1
    }

    fn headers(fields: &[(&str, &str)]) -> HeaderMap {
        let mut result = HeaderMap::new();
        for (name, value) in fields {
            result.append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        result
    }

    fn request(method: Method, target: &str, fields: &[(&str, &str)]) -> RuleRequest {
        let (path, query) = target
            .split_once('?')
            .map(|(path, query)| (path, Some(query.to_owned())))
            .unwrap_or((target, None));
        RuleRequest {
            host: "matrix.example.test".into(),
            path: path.into(),
            query,
            method,
            headers: headers(fields),
            client_ip: Some("192.0.2.40".parse().unwrap()),
        }
    }

    fn compile(source: &str) -> CompiledRules {
        let imported = import_vcl(source).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        CompiledRules::compile("matrix", &[], &imported.rules, false).unwrap()
    }

    fn forwarded(request: &RuleRequest, outcome: &RequestRuleOutcome) -> HeaderMap {
        let mut result = request.headers.clone();
        outcome.apply_headers(&mut result);
        outcome.rewrite_cookies(&mut result);
        result
    }

    #[test]
    fn boolean_precedence_and_de_morgan_truth_tables() {
        type BooleanPredicate = fn(bool, bool, bool) -> bool;
        let expressions: &[(&str, BooleanPredicate)] = &[
            ("req.http.A || req.http.B && req.http.C", |a, b, c| {
                a || b && c
            }),
            ("(req.http.A || req.http.B) && req.http.C", |a, b, c| {
                (a || b) && c
            }),
            ("req.http.A && (req.http.B || !req.http.C)", |a, b, c| {
                a && (b || !c)
            }),
            ("!(req.http.A || req.http.B) && req.http.C", |a, b, c| {
                !(a || b) && c
            }),
            ("!(req.http.A && (req.http.B || req.http.C))", |a, b, c| {
                !(a && (b || c))
            }),
            ("!!req.http.A || !(req.http.B && !req.http.C)", |a, b, c| {
                a || !(b && !c)
            }),
        ];
        for (expression, expected) in expressions {
            let rules = compile(&format!(
                "sub vcl_recv {{ if ({expression}) {{ return(hash); }} else {{ return(pass); }} }}"
            ));
            for mask in 0..8 {
                let present = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0];
                let fields: Vec<_> = ["A", "B", "C"]
                    .into_iter()
                    .zip(present)
                    .filter_map(|(name, present)| present.then_some((name, "")))
                    .collect();
                let outcome = rules.evaluate_request(&request(Method::GET, "/", &fields), false);
                let matches = expected(present[0], present[1], present[2]);
                assert_eq!(
                    outcome.lookup.is_some(),
                    matches,
                    "{expression}, mask {mask}"
                );
                assert_eq!(
                    outcome.pass.is_some(),
                    !matches,
                    "{expression}, mask {mask}"
                );
            }
        }
    }

    #[test]
    fn branch_spelling_variants_choose_the_first_matching_branch() {
        for middle in ["elsif", "elseif", "else if"] {
            let rules = compile(&format!(
                r#"sub vcl_recv {{
                    if (req.http.A) {{ set req.http.X-Choice = "first"; }}
                    {middle} (req.http.B) {{ set req.http.X-Choice = "second"; }}
                    else {{ set req.http.X-Choice = "last"; }}
                }}"#
            ));
            for (fields, expected) in [
                (vec![], "last"),
                (vec![("b", "")], "second"),
                (vec![("a", "")], "first"),
                (vec![("a", "1"), ("b", "1")], "first"),
            ] {
                let req = request(Method::GET, "/", &fields);
                let out = rules.evaluate_request(&req, false);
                assert_eq!(forwarded(&req, &out)["x-choice"], expected, "{middle}");
                assert_eq!(
                    out.header_edits.len(),
                    1,
                    "{middle}: only one branch may execute"
                );
            }
        }
    }

    #[test]
    fn request_text_matching_distinguishes_case_query_and_absence() {
        let cases = [
            (
                r#"req.url == "/catalog?lang=pl""#,
                "/catalog?lang=pl",
                None,
                true,
            ),
            (r#"req.url == "/catalog?lang=pl""#, "/catalog", None, false),
            (
                r#"req.url == "/catalog?lang=pl""#,
                "/Catalog?lang=pl",
                None,
                false,
            ),
            (
                r#"bereq.url ~ "[?]lang=pl$""#,
                "/catalog?lang=pl",
                None,
                true,
            ),
            (
                r#"req.url !~ "^/private(/|$)""#,
                "/private/item",
                None,
                false,
            ),
            (
                r#"req.url !~ "^/private(/|$)""#,
                "/private-copy",
                None,
                true,
            ),
            (r#"req.http.X-Text == """#, "/", None, false),
            (r#"req.http.X-Text == """#, "/", Some(""), true),
            (r#"req.http.X-Text != """#, "/", None, true),
            (r#"req.http.X-Text == "AbC""#, "/", Some("abc"), false),
            (r#"req.http.X-Text ~ "(?i)^abc$""#, "/", Some("AbC"), true),
            (r#"req.http.X-Text !~ "^abc$""#, "/", Some("AbC"), true),
            (r#"!req.http.X-Text"#, "/", Some(""), false),
        ];
        for (expression, target, value, expected) in cases {
            let rules = compile(&format!(
                "sub vcl_recv {{ if ({expression}) {{ return(hash); }} else {{ return(pass); }} }}"
            ));
            let fields: Vec<_> = value.map(|value| ("x-text", value)).into_iter().collect();
            let out = rules.evaluate_request(&request(Method::GET, target, &fields), false);
            assert_eq!(
                out.lookup.is_some(),
                expected,
                "{expression}, {target}, {value:?}"
            );
            assert_eq!(
                out.pass.is_some(),
                !expected,
                "{expression}, {target}, {value:?}"
            );
        }
    }

    #[test]
    fn numeric_status_relations_cover_boundaries_in_both_response_hooks() {
        for operator in ["==", "!=", ">", ">=", "<", "<="] {
            for threshold in [200, 400, 500] {
                let rules = compile(&format!(
                    r#"sub vcl_backend_response {{
                        if (beresp.status {operator} {threshold}) {{ set beresp.ttl = 61s; }}
                        else {{ set beresp.ttl = 13s; }}
                    }}
                    sub vcl_deliver {{
                        if (resp.status {operator} {threshold}) {{ set resp.http.X-Match = "yes"; }}
                        else {{ set resp.http.X-Match = "no"; }}
                    }}"#
                ));
                for status in [
                    100, 199, 200, 201, 299, 300, 399, 400, 401, 499, 500, 501, 599,
                ] {
                    let expected = match operator {
                        "==" => status == threshold,
                        "!=" => status != threshold,
                        ">" => status > threshold,
                        ">=" => status >= threshold,
                        "<" => status < threshold,
                        "<=" => status <= threshold,
                        _ => unreachable!(),
                    };
                    let status = StatusCode::from_u16(status).unwrap();
                    let req = request(Method::GET, "/", &[]);
                    let mut response = HeaderMap::new();
                    let out = rules.evaluate_response(&req, status, &response, false);
                    assert_eq!(
                        out.overrides.ttl,
                        Some(if expected { 61 } else { 13 }),
                        "{status} {operator} {threshold}"
                    );
                    rules
                        .evaluate_deliver(&req, status, &response, false)
                        .apply(&mut response);
                    assert_eq!(
                        response["x-match"],
                        if expected { "yes" } else { "no" },
                        "{status} {operator} {threshold}"
                    );
                }
            }
        }
    }

    #[test]
    fn fractional_durations_and_vcl_fetch_alias_use_whole_seconds() {
        for (literal, seconds) in [
            ("0s", 0),
            ("250ms", 0),
            ("500ms", 1),
            ("1500ms", 2),
            ("1.5", 2),
            ("1.5m", 90),
            ("1.25h", 4500),
            ("0.5d", 43200),
            ("1w", 604800),
            ("1y", 31536000),
        ] {
            let rules = compile(&format!(
                "sub vcl_fetch {{ set beresp.ttl = {literal}; set beresp.grace = {literal}; }}"
            ));
            let out = rules.evaluate_response(
                &request(Method::GET, "/", &[]),
                StatusCode::OK,
                &HeaderMap::new(),
                false,
            );
            assert_eq!(out.overrides.ttl, Some(seconds), "{literal}");
            assert_eq!(out.overrides.grace, Some(seconds), "{literal}");
        }
    }

    #[test]
    fn repeated_header_set_empty_and_unset_are_visible_to_following_guards() {
        for (hook, prefix) in [
            ("vcl_recv", "req"),
            ("vcl_backend_response", "beresp"),
            ("vcl_deliver", "resp"),
        ] {
            let rules = compile(&format!(
                r#"sub {hook} {{
                    set {prefix}.http.X-Value = "";
                    if ({prefix}.http.X-Value) {{ set {prefix}.http.X-Present = "yes"; }}
                    unset {prefix}.http.X-Remove;
                    if (!{prefix}.http.X-Remove) {{ set {prefix}.http.X-Removed = "yes"; }}
                }}"#
            ));
            let req = request(
                Method::GET,
                "/",
                &[
                    ("x-value", "first"),
                    ("X-Value", "second"),
                    ("x-remove", "first"),
                    ("X-Remove", "second"),
                ],
            );
            let mut output = req.headers.clone();
            match hook {
                "vcl_recv" => output = forwarded(&req, &rules.evaluate_request(&req, false)),
                "vcl_backend_response" => rules
                    .evaluate_response(&req, StatusCode::OK, &output, false)
                    .overrides
                    .apply_headers(&mut output),
                _ => rules
                    .evaluate_deliver(&req, StatusCode::OK, &output, false)
                    .apply(&mut output),
            }
            assert_eq!(output.get_all("x-value").iter().count(), 1, "{hook}");
            assert_eq!(output["x-value"], "", "{hook}");
            assert!(!output.contains_key("x-remove"), "{hook}");
            assert_eq!(output["x-present"], "yes", "{hook}");
            assert_eq!(output["x-removed"], "yes", "{hook}");
        }
    }

    #[test]
    fn request_return_keeps_prior_edits_and_hash_hook_ignores_source_order() {
        for terminal in ["pass", "hash", "lookup"] {
            let rules = compile(&format!(
                r#"sub vcl_hash {{ hash_data(req.http.X-Class); }}
                sub vcl_recv {{
                    set req.http.X-Class = "before-return";
                    if (req.url == "/stop") {{ return({terminal}); }}
                    set req.http.X-Class = "after-return";
                }}
                sub vcl_deliver {{ set resp.http.X-Delivered = "yes"; }}"#
            ));
            let req = request(Method::GET, "/stop", &[]);
            let out = rules.evaluate_request(&req, false);
            assert_eq!(
                forwarded(&req, &out)["x-class"],
                "before-return",
                "{terminal}"
            );
            assert_eq!(out.pass.is_some(), terminal == "pass", "{terminal}");
            assert_eq!(out.lookup.is_some(), terminal != "pass", "{terminal}");
            if terminal == "pass" {
                assert!(out.hash.is_empty());
            } else {
                assert_eq!(out.hash, vec!["h:x-class=before-return"]);
            }
            let mut response = HeaderMap::new();
            rules
                .evaluate_deliver(&req, StatusCode::OK, &response, false)
                .apply(&mut response);
            assert_eq!(
                response["x-delivered"], "yes",
                "recv return does not stop deliver"
            );
            let continuing = request(Method::GET, "/continue", &[]);
            assert_eq!(
                rules.evaluate_request(&continuing, false).hash,
                vec!["h:x-class=after-return"]
            );
        }
    }

    #[test]
    fn backend_terminal_aliases_preserve_prior_scalars_and_stop_later_allow_store() {
        for terminal in ["pass", "hit_for_pass", "uncacheable", "deliver"] {
            let rules = compile(&format!(
                "sub vcl_backend_response {{
                    set beresp.ttl = 60s; set beresp.grace = 5s;
                    if (bereq.url == \"/stop\") {{ return({terminal}); }}
                    set beresp.uncacheable = false; set beresp.ttl = 90s;
                }}"
            ));
            let out = rules.evaluate_response(
                &request(Method::GET, "/stop", &[]),
                StatusCode::OK,
                &HeaderMap::new(),
                false,
            );
            assert_eq!(out.overrides.ttl, Some(60), "{terminal}");
            assert_eq!(out.overrides.grace, Some(5), "{terminal}");
            assert_eq!(out.overrides.no_store, terminal != "deliver", "{terminal}");
        }
    }

    #[test]
    fn imported_local_scalar_ownership_is_independent_for_ttl_grace_and_store() {
        let local = import_vcl(
            r#"sub vcl_backend_response {
            if (bereq.url == "/local") {
                set beresp.ttl = 1500ms;
                set beresp.uncacheable = false;
            }
            if (bereq.url == "/private") {
                set beresp.grace = 7s;
                set beresp.uncacheable = true;
                return(deliver);
            }
        }"#,
        )
        .unwrap();
        let global = import_vcl("sub vcl_backend_response { set beresp.ttl = 90s; set beresp.grace = 30s; set beresp.uncacheable = true; }").unwrap();
        assert!(local.warnings.is_empty() && global.warnings.is_empty());
        let rules = CompiledRules::compile("matrix", &local.rules, &global.rules, false).unwrap();
        for (path, ttl, grace, no_store) in [
            ("/local", Some(2), Some(30), false),
            ("/private", None, Some(7), true),
            ("/other", Some(90), Some(30), true),
        ] {
            let out = rules.evaluate_response(
                &request(Method::GET, path, &[]),
                StatusCode::OK,
                &HeaderMap::new(),
                false,
            );
            assert_eq!(out.overrides.ttl, ttl, "{path}");
            assert_eq!(out.overrides.grace, grace, "{path}");
            assert_eq!(out.overrides.no_store, no_store, "{path}");
        }
    }

    #[test]
    fn malformed_late_source_never_returns_earlier_executable_rules() {
        let valid_prefix = "sub vcl_recv { return(hash); }\n";
        for invalid_tail in [
            "sub vcl_deliver { set resp.http.X-Value = \"unterminated; }",
            "sub vcl_deliver { /* unterminated",
            "sub vcl_deliver { set resp.http.X-Value = {\"unterminated; }",
            "sub vcl_deliver { if (resp.status == 200) { return(deliver); }",
            "sub vcl_deliver { set resp.http.X-Value = \"missing-semicolon\" }",
            "sub vcl_deliver { if (resp.status == 200 &&) { return(deliver); } }",
            "sub vcl_deliver { @invalid; }",
        ] {
            assert!(
                import_vcl(&format!("{valid_prefix}{invalid_tail}")).is_err(),
                "{invalid_tail}"
            );
        }
        assert!(import_vcl(&format!("{valid_prefix}{}", " ".repeat(256 * 1024))).is_err());
    }

    #[test]
    fn unsupported_boolean_atoms_do_not_activate_supported_fragments_or_else() {
        for expression in [
            "req.http.X-Allowed && client.ip ~ trusted",
            "req.http.X-Allowed || client.ip ~ trusted",
            "!(req.http.X-Allowed && client.ip ~ trusted)",
        ] {
            let imported = import_vcl(&format!(
                r#"sub vcl_recv {{
                set req.http.X-Safe = "before";
                if ({expression}) {{ set req.http.X-Partial = "bad"; }}
                else {{ set req.http.X-Else = "bad"; }}
                set req.http.X-Safe = "after";
            }}"#
            ))
            .unwrap();
            assert!(
                imported
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("client.ip")),
                "{expression}: {:?}",
                imported.warnings
            );
            assert!(imported
                .warnings
                .iter()
                .all(|warning| warning.starts_with("line ")));
            let rules = CompiledRules::compile("matrix", &[], &imported.rules, false).unwrap();
            for fields in [vec![], vec![("x-allowed", "yes")]] {
                let req = request(Method::GET, "/", &fields);
                let output = forwarded(&req, &rules.evaluate_request(&req, false));
                assert_eq!(output["x-safe"], "after");
                assert!(!output.contains_key("x-partial"), "{expression}");
                assert!(!output.contains_key("x-else"), "{expression}");
            }
        }
    }

    #[test]
    fn invalid_regex_or_nonstatus_numeric_comparison_skips_the_whole_guard() {
        for expression in [
            r#"req.http.X-Value ~ "(""#,
            r#"req.http.X-Value ~ "(?=a)""#,
            r#"req.http.X-Value > "10""#,
            r#"req.method <= "GET""#,
        ] {
            let imported = import_vcl(&format!(
                r#"sub vcl_recv {{ if ({expression}) {{ return(pass); }} set req.http.X-Safe = "yes"; }}"#
            )).unwrap();
            assert!(!imported.warnings.is_empty(), "{expression}");
            let rules = CompiledRules::compile("matrix", &[], &imported.rules, false).unwrap();
            let req = request(Method::GET, "/", &[("x-value", "20")]);
            let out = rules.evaluate_request(&req, false);
            assert!(out.pass.is_none(), "{expression}");
            assert_eq!(forwarded(&req, &out)["x-safe"], "yes", "{expression}");
        }
    }

    #[test]
    fn all_sixteen_examples_keep_behavior_after_canonical_json_roundtrip() {
        assert_eq!(EXAMPLES.len(), 16);
        for (name, source) in EXAMPLES {
            let imported = import_vcl(source).unwrap_or_else(|error| panic!("{name}: {error}"));
            if *name == "tracking-query-restricted" {
                assert_eq!(
                    imported.warnings.len(),
                    1,
                    "{name}: {:?}",
                    imported.warnings
                );
                assert!(imported.warnings[0].contains("converted to strip_query"));
            } else {
                assert!(
                    imported.warnings.is_empty(),
                    "{name}: {:?}",
                    imported.warnings
                );
            }
            assert!(!imported.rules.is_empty(), "{name}");
            validate_rules(&imported.rules, true).unwrap();
            let restored: Vec<Rule> =
                serde_json::from_value(serde_json::to_value(&imported.rules).unwrap()).unwrap();
            let before = CompiledRules::compile("matrix", &[], &imported.rules, false).unwrap();
            let after = CompiledRules::compile("matrix", &[], &restored, false).unwrap();
            for req in [
                request(Method::GET, "/catalog?lang=pl", &[]),
                request(Method::HEAD, "/translations", &[("accept-language", "pl")]),
                request(Method::GET, "/experiment", &[("x-experiment", "A")]),
                request(Method::GET, "/landing?utm_source=a&keep=1", &[]),
                request(Method::GET, "/assets/app.css", &[("cookie", "__cf_bm=x")]),
                request(Method::POST, "/api/public", &[("cookie", "session=x")]),
                request(
                    Method::GET,
                    "/public/banner.svg",
                    &[("authorization", "Bearer test")],
                ),
                request(Method::GET, "/account", &[("cookie", "SESSabc=x; local=y")]),
            ] {
                assert_eq!(
                    serde_json::to_value(before.evaluate_request(&req, false)).unwrap(),
                    serde_json::to_value(after.evaluate_request(&req, false)).unwrap(),
                    "{name}"
                );
                for status in [
                    StatusCode::OK,
                    StatusCode::NOT_MODIFIED,
                    StatusCode::SERVICE_UNAVAILABLE,
                ] {
                    let response = headers(&[
                        ("cache-control", "public, max-age=120"),
                        ("content-type", "application/json; charset=utf-8"),
                        ("set-cookie", "first=1"),
                        ("set-cookie", "second=2"),
                        ("x-debug", "origin"),
                    ]);
                    assert_eq!(
                        serde_json::to_value(
                            before.evaluate_response(&req, status, &response, false)
                        )
                        .unwrap(),
                        serde_json::to_value(
                            after.evaluate_response(&req, status, &response, false)
                        )
                        .unwrap(),
                        "{name}"
                    );
                    let mut left = response.clone();
                    let mut right = response;
                    before
                        .evaluate_deliver(&req, status, &left, false)
                        .apply(&mut left);
                    after
                        .evaluate_deliver(&req, status, &right, false)
                        .apply(&mut right);
                    assert_eq!(left, right, "{name}");
                }
            }
        }
    }

    #[test]
    fn public_catalog_examples_require_public_route_method_and_origin_response() {
        for (name, path, ttl, grace, content_type) in [
            ("public-catalog", "/catalog", 120, Some(20), "text/html"),
            ("language-catalog", "/translations", 60, None, "text/html"),
            (
                "public-json-api",
                "/api/public",
                15,
                Some(5),
                "application/json; charset=utf-8",
            ),
        ] {
            let rules = compile(example(name));
            for method in [Method::GET, Method::HEAD] {
                for target in [
                    path.to_owned(),
                    format!("{path}/item"),
                    format!("{path}?v=1"),
                ] {
                    let req = request(method.clone(), &target, &[]);
                    let out = rules.evaluate_request(&req, false);
                    assert!(
                        out.lookup.is_some() && out.pass.is_none(),
                        "{name}: {target}"
                    );
                    let response = headers(&[
                        ("cache-control", "public, max-age=10"),
                        ("content-type", content_type),
                    ]);
                    let response_out =
                        rules.evaluate_response(&req, StatusCode::OK, &response, false);
                    assert_eq!(response_out.overrides.ttl, Some(ttl), "{name}");
                    assert_eq!(response_out.overrides.grace, grace, "{name}");
                }
            }
            for req in [
                request(Method::POST, path, &[]),
                request(Method::GET, &format!("{path}-private"), &[]),
                request(Method::GET, path, &[("cookie", "")]),
                request(Method::GET, path, &[("authorization", "")]),
            ] {
                assert!(
                    rules.evaluate_request(&req, false).pass.is_some(),
                    "{name}: {req:?}"
                );
            }
            let req = request(Method::GET, path, &[]);
            for (status, cache_control) in [
                (StatusCode::OK, "private, max-age=10"),
                (StatusCode::NOT_MODIFIED, "public, max-age=10"),
                (StatusCode::SERVICE_UNAVAILABLE, "public, max-age=10"),
            ] {
                let response = headers(&[
                    ("cache-control", cache_control),
                    ("content-type", content_type),
                ]);
                assert_eq!(
                    rules
                        .evaluate_response(&req, status, &response, false)
                        .overrides
                        .ttl,
                    None,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn public_json_example_does_not_assign_ttl_to_html_or_missing_content_type() {
        let rules = compile(example("public-json-api"));
        let req = request(Method::GET, "/api/public", &[]);
        for content_type in [None, Some("text/html"), Some("text/event-stream")] {
            let mut response = headers(&[("cache-control", "public, max-age=20")]);
            if let Some(value) = content_type {
                response.insert("content-type", HeaderValue::from_str(value).unwrap());
            }
            assert!(rules
                .evaluate_response(&req, StatusCode::OK, &response, false)
                .overrides
                .is_none());
        }
    }

    #[test]
    fn static_asset_example_strips_cookies_only_on_allowed_paths_and_methods() {
        let rules = compile(example("static-assets-public"));
        for method in [Method::GET, Method::HEAD] {
            let req = request(
                method,
                "/assets/app.css?v=1",
                &[("cookie", "a=1"), ("cookie", "b=2")],
            );
            let out = rules.evaluate_request(&req, false);
            assert!(out.lookup.is_some() && out.pass.is_none());
            assert!(!forwarded(&req, &out).contains_key("cookie"));
        }
        for req in [
            request(Method::GET, "/assets/app.css.private", &[("cookie", "a=1")]),
            request(Method::GET, "/other/app.css", &[("cookie", "a=1")]),
            request(Method::POST, "/assets/app.css", &[("cookie", "a=1")]),
            request(
                Method::GET,
                "/assets/app.css",
                &[("cookie", "a=1"), ("authorization", "Bearer test")],
            ),
        ] {
            let out = rules.evaluate_request(&req, false);
            assert!(out.lookup.is_none(), "{req:?}");
            assert_eq!(forwarded(&req, &out)["cookie"], "a=1");
        }
    }

    #[test]
    fn private_route_example_has_segment_boundaries_and_does_not_opt_in_elsewhere() {
        let rules = compile(example("private-routes-bypass"));
        for target in [
            "/admin",
            "/admin?view=x",
            "/account/orders",
            "/api/private",
            "/webhook/jobs",
        ] {
            assert!(
                rules
                    .evaluate_request(&request(Method::GET, target, &[]), false)
                    .pass
                    .is_some(),
                "{target}"
            );
        }
        for target in [
            "/administrator",
            "/accounting",
            "/api/private-copy",
            "/catalog",
        ] {
            let out = rules.evaluate_request(&request(Method::GET, target, &[]), false);
            assert!(out.pass.is_none() && out.lookup.is_none(), "{target}");
        }
    }

    #[test]
    fn experiment_example_hashes_only_accepted_public_variants() {
        let rules = compile(example("experiment-variants"));
        for variant in ["A", "B"] {
            let req = request(
                Method::GET,
                "/experiment?item=1",
                &[("x-experiment", variant)],
            );
            let out = rules.evaluate_request(&req, false);
            assert!(out.lookup.is_some() && out.pass.is_none());
            assert_eq!(out.hash_variant(), format!("h:x-experiment={variant}"));
        }
        for fields in [
            vec![],
            vec![("x-experiment", "a")],
            vec![("x-experiment", "A,B")],
            vec![("x-experiment", "A"), ("cookie", "session=x")],
        ] {
            let out = rules.evaluate_request(&request(Method::GET, "/experiment", &fields), false);
            assert!(out.pass.is_some() && out.lookup.is_none(), "{fields:?}");
            assert!(out.hash.is_empty(), "{fields:?}");
        }
    }

    #[test]
    fn diagnostic_example_edits_delivery_without_changing_backend_snapshot() {
        let rules = compile(example("headers-and-diagnostics"));
        let req = request(
            Method::GET,
            "/catalog/item",
            &[
                ("x-marketing-source", "first"),
                ("x-marketing-source", "second"),
            ],
        );
        let out = rules.evaluate_request(&req, false);
        let origin_request = forwarded(&req, &out);
        assert!(!origin_request.contains_key("x-marketing-source"));
        assert_eq!(origin_request["x-edge-policy"], "catalog-v1");
        let stored = headers(&[("x-debug", "origin"), ("x-edge-policy", "origin-policy")]);
        let mut delivered = stored.clone();
        rules
            .evaluate_deliver(&req, StatusCode::OK, &stored, false)
            .apply(&mut delivered);
        assert!(!delivered.contains_key("x-debug"));
        assert_eq!(delivered["x-edge-policy"], "catalog-v1");
        assert_eq!(stored["x-debug"], "origin");
        assert_eq!(stored["x-edge-policy"], "origin-policy");
    }

    #[test]
    fn tracking_example_warns_and_preserves_nonmatching_parameter_names() {
        let imported = import_vcl(example("tracking-query-restricted")).unwrap();
        assert_eq!(imported.warnings.len(), 1);
        let rules = CompiledRules::compile("matrix", &[], &imported.rules, false).unwrap();
        let req = request(
            Method::GET,
            "/landing?utm_source=&utm_source=x&keep=1&utm_sources=2&gclid=z",
            &[],
        );
        let out = rules.evaluate_request(&req, false);
        assert_eq!(
            out.rewrite_query(req.query.as_deref()),
            Some(Some("keep=1&utm_sources=2".into()))
        );
        let other = request(Method::GET, "/landing/sub?utm_source=x", &[]);
        assert!(rules
            .evaluate_request(&other, false)
            .rewrite_query(other.query.as_deref())
            .is_none());
    }

    #[test]
    fn stream_example_combines_response_status_and_content_type_guards() {
        let rules = compile(example("stream-and-errors-no-store"));
        for (status, content_type, no_store) in [
            (200, "text/event-stream; charset=utf-8", true),
            (200, "text/plain", false),
            (499, "application/json", false),
            (500, "application/json", true),
            (599, "application/json", true),
        ] {
            let response = headers(&[("content-type", content_type)]);
            let out = rules.evaluate_response(
                &request(Method::GET, "/", &[]),
                StatusCode::from_u16(status).unwrap(),
                &response,
                false,
            );
            assert_eq!(out.overrides.no_store, no_store, "{status}, {content_type}");
        }
    }

    #[test]
    fn set_cookie_example_removes_all_fields_only_for_matching_public_response() {
        let rules = compile(example("advanced-set-cookie-removal"));
        for (target, status, cache_control, removed) in [
            (
                "/public/banner.svg?v=1",
                StatusCode::OK,
                "public, max-age=10",
                true,
            ),
            (
                "/public/banner.svg/private",
                StatusCode::OK,
                "public, max-age=10",
                false,
            ),
            (
                "/public/banner.svg",
                StatusCode::NOT_FOUND,
                "public, max-age=10",
                false,
            ),
            (
                "/public/banner.svg",
                StatusCode::OK,
                "private, max-age=10",
                false,
            ),
        ] {
            let mut response = headers(&[
                ("cache-control", cache_control),
                ("set-cookie", "first=1; Path=/"),
                ("set-cookie", "second=2; Path=/"),
            ]);
            let out = rules.evaluate_response(
                &request(Method::GET, target, &[]),
                status,
                &response,
                false,
            );
            out.overrides.apply_headers(&mut response);
            assert_eq!(
                response.get_all("set-cookie").iter().count(),
                if removed { 0 } else { 2 },
                "{target}"
            );
            assert_eq!(out.overrides.ttl, removed.then_some(3600), "{target}");
        }
    }

    #[test]
    fn selected_if_branch_must_not_fall_into_else_after_mutating_its_header() {
        let rules = compile(
            r#"sub vcl_recv {
            if (req.http.X-State == "before") {
                set req.http.X-State = "after";
            } else {
                set req.http.X-Wrong = "yes";
            }
        }"#,
        );
        let req = request(Method::GET, "/", &[("x-state", "before")]);
        let output = forwarded(&req, &rules.evaluate_request(&req, false));
        assert_eq!(output["x-state"], "after");
        assert!(
            !output.contains_key("x-wrong"),
            "else belongs to the original branch choice"
        );
    }

    #[test]
    fn selected_parent_branch_must_survive_header_unset_for_nested_and_tail_actions() {
        let rules = compile(
            r#"sub vcl_recv {
            if (req.http.X-Flag) {
                unset req.http.X-Flag;
                if (!req.http.X-Flag) { set req.http.X-Nested = "yes"; }
                set req.http.X-Tail = "yes";
            }
        }"#,
        );
        let req = request(Method::GET, "/", &[("x-flag", "on")]);
        let output = forwarded(&req, &rules.evaluate_request(&req, false));
        assert!(!output.contains_key("x-flag"));
        assert_eq!(
            output.get("x-nested").and_then(|value| value.to_str().ok()),
            Some("yes")
        );
        assert_eq!(
            output.get("x-tail").and_then(|value| value.to_str().ok()),
            Some("yes")
        );
    }

    #[test]
    fn mutable_branches_nested_tails_and_later_conditions_work_in_every_header_hook() {
        for (hook, prefix) in [
            ("vcl_recv", "req"),
            ("vcl_backend_response", "beresp"),
            ("vcl_deliver", "resp"),
        ] {
            let rules = compile(&format!(
                r#"sub {hook} {{
                if ({prefix}.http.X-State == "before") {{
                    set {prefix}.http.X-State = "after";
                    if ({prefix}.http.X-Flag) {{
                        unset {prefix}.http.X-Flag;
                        if (!{prefix}.http.X-Flag) {{ set {prefix}.http.X-Nested = "yes"; }}
                        set {prefix}.http.X-Inner-Tail = "yes";
                    }}
                    set {prefix}.http.X-Outer-Tail = "yes";
                }} elsif ({prefix}.http.X-State == "after") {{
                    set {prefix}.http.X-Wrong = "elsif";
                }} else {{ set {prefix}.http.X-Wrong = "else"; }}
                if ({prefix}.http.X-State == "after") {{ set {prefix}.http.X-Later = "yes"; }}
            }}"#
            ));
            let req = request(Method::GET, "/", &[("x-state", "before"), ("x-flag", "")]);
            let mut output = req.headers.clone();
            match hook {
                "vcl_recv" => output = forwarded(&req, &rules.evaluate_request(&req, false)),
                "vcl_backend_response" => rules
                    .evaluate_response(&req, StatusCode::OK, &output, false)
                    .overrides
                    .apply_headers(&mut output),
                _ => rules
                    .evaluate_deliver(&req, StatusCode::OK, &output, false)
                    .apply(&mut output),
            }
            assert_eq!(output["x-state"], "after", "{hook}");
            assert!(!output.contains_key("x-flag"), "{hook}");
            assert!(!output.contains_key("x-wrong"), "{hook}");
            for name in ["x-nested", "x-inner-tail", "x-outer-tail", "x-later"] {
                assert_eq!(
                    output.get(name).and_then(|value| value.to_str().ok()),
                    Some("yes"),
                    "{hook}: {name}"
                );
            }
        }
    }

    #[test]
    fn overlapping_or_clauses_execute_actions_once() {
        let rules = compile(
            r#"sub vcl_recv {
            if (req.http.A || req.http.B) { set req.http.X-Once = "yes"; }
        }"#,
        );
        let req = request(Method::GET, "/", &[("a", "1"), ("b", "1")]);
        let outcome = rules.evaluate_request(&req, false);
        assert_eq!(outcome.header_edits.len(), 1);
        assert_eq!(
            outcome.matched.len(),
            1,
            "control entries are not fake action matches"
        );
        assert_eq!(forwarded(&req, &outcome)["x-once"], "yes");
    }

    #[test]
    fn selected_branch_survives_action_chunk_boundaries() {
        let mut source =
            String::from("sub vcl_recv { if (req.http.X-Flag) { unset req.http.X-Flag;\n");
        for index in 0..40 {
            source.push_str(&format!("set req.http.X-Step-{index} = \"yes\";\n"));
        }
        source.push_str("} else { set req.http.X-Wrong = \"yes\"; } }");
        let rules = compile(&source);
        let req = request(Method::GET, "/", &[("x-flag", "on")]);
        let outcome = rules.evaluate_request(&req, false);
        let output = forwarded(&req, &outcome);
        assert!(!output.contains_key("x-flag"));
        assert!(!output.contains_key("x-wrong"));
        assert_eq!(outcome.header_edits.len(), 41);
        for index in 0..40 {
            assert_eq!(
                output.get(format!("x-step-{index}").as_str()).unwrap(),
                "yes"
            );
        }
    }

    #[test]
    fn empty_or_unsupported_selected_body_still_blocks_else() {
        for body in ["", "return(purge);"] {
            let imported = import_vcl(&format!(
                r#"sub vcl_recv {{
                if (req.http.X-Flag) {{ {body} }}
                else {{ set req.http.X-Else = "yes"; }}
                set req.http.X-Later = "yes";
            }}"#
            ))
            .unwrap();
            assert_eq!(imported.warnings.is_empty(), body.is_empty());
            let rules = CompiledRules::compile("matrix", &[], &imported.rules, false).unwrap();
            for present in [true, false] {
                let fields = if present {
                    vec![("x-flag", "on")]
                } else {
                    vec![]
                };
                let req = request(Method::GET, "/", &fields);
                let output = forwarded(&req, &rules.evaluate_request(&req, false));
                assert_eq!(output.contains_key("x-else"), !present, "{body}");
                assert_eq!(output["x-later"], "yes");
            }
        }
    }

    #[test]
    fn hash_hook_keeps_its_own_nested_decisions_after_recv_return() {
        let rules = compile(
            r#"sub vcl_recv { return(hash); }
            sub vcl_hash {
                if (req.http.X-Flag) {
                    unset req.http.X-Flag;
                    if (!req.http.X-Flag) { hash_data(req.http.X-Class); }
                    hash_data(req.http.X-Tail);
                } else { hash_data(req.http.X-Wrong); }
            }"#,
        );
        let req = request(
            Method::GET,
            "/",
            &[("x-flag", "on"), ("x-class", "a"), ("x-tail", "b")],
        );
        let outcome = rules.evaluate_request(&req, false);
        assert!(outcome.lookup.is_some());
        assert_eq!(outcome.hash, vec!["h:x-class=a", "h:x-tail=b"]);
        assert!(!forwarded(&req, &outcome).contains_key("x-flag"));
    }

    #[test]
    fn flow_state_is_scoped_to_origin_and_fresh_for_each_evaluation() {
        let imported = import_vcl(
            r#"sub vcl_recv {
            if (req.http.X-State == "before") {
                set req.http.X-State = "after";
                set req.http.X-First = "yes";
            } else { set req.http.X-Second = "yes"; }
        }"#,
        )
        .unwrap();
        let rules =
            CompiledRules::compile("matrix", &imported.rules, &imported.rules, false).unwrap();
        for round in 0..8 {
            let before = round % 2 == 0;
            let req = request(
                Method::GET,
                "/",
                &[("x-state", if before { "before" } else { "other" })],
            );
            let outcome = rules.evaluate_request(&req, false);
            let output = forwarded(&req, &outcome);
            assert_eq!(output.contains_key("x-first"), before);
            assert_eq!(output["x-second"], "yes");
            assert_eq!(output["x-state"], if before { "after" } else { "other" });
            assert_eq!(outcome.matched.len(), 2);
            assert_eq!(outcome.matched[0].origin, RuleOrigin::Vhost);
            assert_eq!(outcome.matched[1].origin, RuleOrigin::Global);
            let else_id = &imported.rules.last().unwrap().id;
            assert_eq!(
                &outcome.matched[1].id, else_id,
                "global evaluates after local mutations"
            );
        }
    }

    #[test]
    fn independent_imports_compose_after_id_remapping_and_group_collisions_reject() {
        let source = r#"sub vcl_recv { if (req.http.A) { set req.http.X-Once = "yes"; } }"#;
        let first = import_vcl(source).unwrap();
        let second = import_vcl(source).unwrap();
        assert_ne!(
            first.rules[0].vcl_flow.as_ref().unwrap().group,
            second.rules[0].vcl_flow.as_ref().unwrap().group
        );
        let mut combined = first.rules.clone();
        combined.extend(second.rules);
        for (index, rule) in combined.iter_mut().enumerate() {
            rule.id = format!("arbitrary-{index}");
        }
        validate_rules(&combined, true).unwrap();
        let rules = CompiledRules::compile("matrix", &[], &combined, false).unwrap();
        assert_eq!(
            rules
                .evaluate_request(&request(Method::GET, "/", &[("a", "1")]), false)
                .header_edits
                .len(),
            2
        );

        let mut duplicate = first.rules.clone();
        duplicate.extend(first.rules.clone());
        for (index, rule) in duplicate.iter_mut().enumerate() {
            rule.id = format!("duplicate-{index}");
        }
        assert!(
            validate_rules(&duplicate, true).is_err(),
            "copying IDs alone cannot clone a flow namespace"
        );
        assert!(CompiledRules::compile("matrix", &[], &duplicate, false).is_err());
    }

    #[test]
    fn flow_validation_rejects_incomplete_reordered_and_forged_programs() {
        let original = import_vcl(
            r#"sub vcl_recv {
            if (req.http.A) {
                set req.http.X-One = "yes";
                if (req.http.B) { set req.http.X-Two = "yes"; }
            } else { set req.http.X-Else = "yes"; }
            set req.http.X-Tail = "yes";
        }"#,
        )
        .unwrap()
        .rules;
        assert_eq!(original.len(), 6);
        type RuleMutation = fn(&mut Vec<Rule>);
        let corruptions: &[(&str, RuleMutation)] = &[
            ("version", |rules| {
                rules[0].vcl_flow.as_mut().unwrap().version = 2
            }),
            ("invalid group", |rules| {
                rules[0].vcl_flow.as_mut().unwrap().group = "bad group".into()
            }),
            ("missing row", |rules| {
                rules.remove(1);
            }),
            ("reorder", |rules| rules.swap(1, 2)),
            ("wrong count", |rules| {
                rules[0].vcl_flow.as_mut().unwrap().count = 7
            }),
            ("wrong index", |rules| {
                rules[1].vcl_flow.as_mut().unwrap().index = 0
            }),
            ("flat interruption", |rules| rules[1].vcl_flow = None),
            ("partial disable", |rules| rules[1].enabled = false),
            ("partial targeting", |rules| {
                rules[1].vhosts.push("other".into())
            }),
            ("future entry", |rules| {
                rules[1].vcl_flow.as_mut().unwrap().guards[0].entry = u16::MAX
            }),
            ("unknown branch", |rules| {
                rules[1].vcl_flow.as_mut().unwrap().guards[0].branch = 2
            }),
            ("cross hook", |rules| rules[0].stage = RuleStage::Response),
            ("cross hash hook", |rules| rules[0].hash_stage = true),
            ("wrong ancestry", |rules| {
                rules[3].vcl_flow.as_mut().unwrap().guards.remove(0);
            }),
            ("marker action", |rules| {
                rules[0].actions.push(RuleAction::Pass)
            }),
            ("marker terminal", |rules| rules[0].stop = true),
            ("shadow conditions", |rules| {
                let condition = rules[0].vcl_flow.as_ref().unwrap().branches[0].any[0][0].clone();
                rules[1].conditions.push(condition);
            }),
            ("shadow match mode", |rules| {
                rules[1].match_mode = RuleMatch::Any
            }),
            ("early unconditional", |rules| {
                rules[0].vcl_flow.as_mut().unwrap().branches[0].any = vec![vec![]]
            }),
            ("bad regex", |rules| {
                let condition = &mut rules[0].vcl_flow.as_mut().unwrap().branches[0].any[0][0];
                condition.operator = ConditionOperator::Regex;
                condition.values = vec!["(".into()];
            }),
            ("unguarded cookie pass", |rules| {
                rules[1].actions = vec![RuleAction::CookiePass]
            }),
            ("excess branches", |rules| {
                let flow = rules[0].vcl_flow.as_mut().unwrap();
                flow.branches = vec![flow.branches[0].clone(); MAX_VCL_FLOW_BRANCHES + 1];
            }),
            ("excess clauses", |rules| {
                let branch = &mut rules[0].vcl_flow.as_mut().unwrap().branches[0];
                branch.any = vec![branch.any[0].clone(); MAX_CACHE_RULES + 1];
            }),
            ("excess atoms", |rules| {
                let branch = &mut rules[0].vcl_flow.as_mut().unwrap().branches[0];
                branch.any[0] = vec![branch.any[0][0].clone(); MAX_RULE_CONDITIONS + 1];
            }),
            ("excess guards", |rules| {
                let flow = rules[1].vcl_flow.as_mut().unwrap();
                flow.guards = vec![flow.guards[0].clone(); MAX_RULE_CONDITIONS + 1];
            }),
        ];
        for (label, corrupt) in corruptions {
            let mut rules = original.clone();
            corrupt(&mut rules);
            assert!(validate_rules(&rules, true).is_err(), "accepted {label}");
            assert!(
                CompiledRules::compile("matrix", &[], &rules, false).is_err(),
                "compiled {label}"
            );
        }
        let mut unknown = serde_json::to_value(&original).unwrap();
        unknown[0]["vcl_flow"]["unknown_control"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Vec<Rule>>(unknown).is_err());
    }

    #[test]
    fn complete_group_disable_and_vhost_targeting_are_atomic() {
        let mut imported = import_vcl(r#"sub vcl_recv { if (req.http.A) { return(pass); } }"#)
            .unwrap()
            .rules;
        for rule in &mut imported {
            rule.enabled = false;
        }
        validate_rules(&imported, true).unwrap();
        assert!(CompiledRules::compile("matrix", &[], &imported, false)
            .unwrap()
            .is_empty());
        for rule in &mut imported {
            rule.enabled = true;
            rule.vhosts = vec!["selected".into()];
        }
        validate_rules(&imported, true).unwrap();
        assert!(CompiledRules::compile("matrix", &[], &imported, false)
            .unwrap()
            .is_empty());
        assert!(!CompiledRules::compile("selected", &[], &imported, false)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn cookie_pass_is_validated_through_saved_else_and_nested_guards() {
        let rules = compile(
            r#"sub vcl_recv {
            if (!req.http.Cookie) { return(hash); }
            else { if (req.http.X-Guard) { return(cookie_pass); } }
            return(hash);
        }"#,
        );
        let req = request(Method::GET, "/", &[("cookie", "sid=1"), ("x-guard", "yes")]);
        let guarded = rules.evaluate_request(&req, false);
        assert!(guarded.pass.is_some() && guarded.pass_cookie_guard);
        let relaxed = rules.evaluate_request_without_cookie_guards(&req);
        assert!(relaxed.lookup.is_some() && relaxed.pass.is_none());
        assert!(rules
            .evaluate_request(&request(Method::GET, "/", &[("x-guard", "yes")]), false)
            .lookup
            .is_some());
        let invalid = import_vcl(
            r#"sub vcl_recv {
            if (req.http.Cookie || req.http.X-Guard) { return(cookie_pass); }
        }"#,
        )
        .unwrap();
        assert!(invalid
            .warnings
            .iter()
            .any(|warning| warning.contains("cookie_pass")));
        assert!(!invalid
            .rules
            .iter()
            .any(|rule| rule.actions.contains(&RuleAction::CookiePass)));
    }

    #[test]
    fn plain_rules_keep_independent_sequential_conditions_without_id_inference() {
        let flat: Vec<Rule> = serde_json::from_value(serde_json::json!([
            {"id":"vcl-request-1", "name":"VCL vcl_recv line 1", "conditions":[{"field":"header","name":"X-State","operator":"equals","values":["before"]}], "actions":[{"type":"set_request_header","name":"X-State","value":"after"}]},
            {"id":"vcl-request-2", "conditions":[{"field":"header","name":"X-State","operator":"equals","values":["after"]}], "actions":[{"type":"set_request_header","name":"X-Later","value":"yes"}]}
        ])).unwrap();
        assert!(flat.iter().all(|rule| rule.vcl_flow.is_none()));
        let rules = CompiledRules::compile("matrix", &[], &flat, false).unwrap();
        let req = request(Method::GET, "/", &[("x-state", "before")]);
        let out = rules.evaluate_request(&req, false);
        assert_eq!(forwarded(&req, &out)["x-later"], "yes");
    }

    #[test]
    fn deeply_nested_source_is_bounded_before_control_flow_conversion() {
        let nested_blocks = format!(
            "sub vcl_recv {{ {}return(pass);{} }}",
            "if (req.http.A) {".repeat(100),
            "}".repeat(100)
        );
        assert!(import_vcl(&nested_blocks).is_err());
        let nested_expression = format!(
            "sub vcl_recv {{ if ({}req.http.A) {{ return(pass); }} }}",
            "!".repeat(100)
        );
        assert!(import_vcl(&nested_expression).is_err());
    }
}
