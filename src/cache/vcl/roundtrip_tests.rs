#[cfg(test)]
mod vcl_roundtrip_tests {
    use super::*;
    use serde_json::json;

    fn rules(value: serde_json::Value) -> Vec<Rule> {
        serde_json::from_value(value).unwrap()
    }

    fn round_trip(rules: &[Rule]) -> String {
        let export = export_vcl(rules).unwrap();
        let back =
            import_vcl(&export.vcl).unwrap_or_else(|error| panic!("{error}\n{}", export.vcl));
        assert!(
            back.warnings.is_empty(),
            "{:?}\n{}",
            back.warnings,
            export.vcl
        );
        assert_eq!(back.rules, rules, "\n{}", export.vcl);
        assert!(export.lossless);
        assert_eq!(export_vcl(&back.rules).unwrap().vcl, export.vcl);
        export.vcl
    }

    fn all_actions() -> Vec<serde_json::Value> {
        let mut actions = vec![
            json!({"type": "pass"}),
            json!({"type": "cookie_pass"}),
            json!({"type": "lookup"}),
            json!({"type": "set_request_header", "name": "X-Device", "value": "a \"b\" \\ \\\\ \\d #c"}),
            json!({"type": "set_request_header", "name": "X!Odd", "value": ""}),
            json!({"type": "remove_request_header", "name": "X-Tracking"}),
            json!({"type": "remove_request_header", "name": "x.odd"}),
            json!({"type": "strip_cookies"}),
            json!({"type": "strip_cookies", "keep": ["lang", "theme"]}),
            json!({"type": "remove_named_cookies", "names": ["_ga", "__utm*"]}),
            json!({"type": "strip_query"}),
            json!({"type": "strip_query", "params": ["utm_*", "gclid"]}),
            json!({"type": "strip_query", "params": ["id"], "keep_only": true}),
            json!({"type": "hash_header", "name": "Accept-Language"}),
            json!({"type": "hash_header", "name": "Host"}),
            json!({"type": "hash_cookie", "name": "lang"}),
            json!({"type": "ttl", "seconds": 0}),
            json!({"type": "ttl", "seconds": 31_536_000}),
            json!({"type": "grace", "seconds": 61}),
            json!({"type": "no_store"}),
            json!({"type": "allow_store"}),
            json!({"type": "ignore_cache_control"}),
            json!({"type": "strip_set_cookie"}),
            json!({"type": "set_backend_header", "name": "X-Mixed-Case", "value": "żółć"}),
            json!({"type": "remove_backend_header", "name": "X-Powered-By"}),
            json!({"type": "set_header", "name": "Cache-Control", "value": "private, no-store"}),
            json!({"type": "remove_header", "name": "X_Under"}),
            json!({"type": "default_header", "name": "X-Frame-Options", "value": "SAMEORIGIN"}),
        ];
        for encoding in ["gzip", "br", "zstd", "identity", "off"] {
            actions.push(json!({"type": "store_compression", "encoding": encoding}));
        }
        actions
    }

    fn all_conditions() -> Vec<serde_json::Value> {
        let mut conditions = Vec::new();
        for field in ["host", "url", "path", "extension", "method", "content_type"] {
            for operator in ["equals", "prefix", "suffix", "contains", "glob", "regex"] {
                conditions
                    .push(json!({"field": field, "operator": operator, "values": ["a.b\\.c"]}));
                conditions.push(
                    json!({"field": field, "operator": operator, "values": ["a", "b\\\\\"d"]}),
                );
            }
        }
        for field in ["query", "header", "cookie", "response_header"] {
            for name in ["Name", "host", "content-type", "x.y"] {
                conditions.push(json!({"field": field, "name": name, "operator": "exists"}));
                for operator in ["equals", "prefix", "suffix", "contains", "glob", "regex"] {
                    conditions.push(json!({"field": field, "name": name, "operator": operator, "values": ["(^|; *)v="]}));
                }
            }
        }
        for value in [
            "200", "4xx", "500-599", "100-399", "100-599", "301-308", " 404",
        ] {
            conditions.push(json!({"field": "status", "operator": "equals", "values": [value]}));
        }
        conditions.push(json!({"field": "status", "operator": "equals", "values": ["200", "404"]}));
        conditions.push(json!({"field": "client_ip", "operator": "cidr", "values": ["10.0.0.0/8", "2001:db8::/32"]}));
        let negated: Vec<_> = conditions
            .iter()
            .cloned()
            .map(|mut condition| {
                condition["negate"] = json!(true);
                condition
            })
            .collect();
        conditions.extend(negated);
        conditions
    }

    const COOKIE: &str = r#"{"field":"header","name":"Cookie","operator":"exists"}"#;

    #[test]
    fn every_action_and_ending_survives() {
        let cookie: serde_json::Value = serde_json::from_str(COOKIE).unwrap();
        for action in all_actions() {
            let parsed: RuleAction = serde_json::from_value(action.clone()).unwrap();
            let stage = parsed.stage();
            for stop in [false, true] {
                for hash_stage in [false, true] {
                    if hash_stage && stage != RuleStage::Request {
                        continue;
                    }
                    round_trip(&rules(json!([{
                        "id": "one", "stage": stage, "conditions": [cookie],
                        "actions": [action], "stop": stop, "hash_stage": hash_stage,
                    }])));
                }
            }
        }
        for stage in ["request", "response", "deliver"] {
            round_trip(&rules(
                json!([{"id": "end", "stage": stage, "actions": [], "stop": true}]),
            ));
        }
    }

    #[test]
    fn every_condition_survives_in_every_stage() {
        let mut checked = 0;
        for condition in all_conditions() {
            for (stage, action) in [
                ("request", "pass"),
                ("response", "no_store"),
                ("deliver", ""),
            ] {
                let action = match action {
                    "" => json!({"type": "remove_header", "name": "X-A"}),
                    kind => json!({"type": kind}),
                };
                let rule = rules(json!([{
                    "id": "one", "stage": stage, "conditions": [condition], "actions": [action],
                }]));
                if validate_rules(&rule, true).is_ok() {
                    round_trip(&rule);
                    checked += 1;
                }
            }
        }
        assert!(checked > 350, "{checked}");
    }

    #[test]
    fn metadata_order_and_match_mode_survive() {
        let vcl = round_trip(&rules(json!([
            {"id": "deliver-first", "name": "Zażółć \"x\" # } {", "stage": "deliver", "actions": [{"type": "remove_header", "name": "Server"}]},
            {"id": "a", "enabled": false, "vhosts": ["shop", "blog"], "match": "any", "actions": [{"type": "pass"}]},
            {"id": "b", "match": "any", "conditions": [{"field": "path", "operator": "prefix", "values": ["/a"]}], "actions": [{"type": "pass"}, {"type": "strip_query"}], "stop": true},
            {"id": "c", "match": "any", "conditions": [{"field": "path", "operator": "prefix", "values": ["/a"]}, {"field": "method", "operator": "equals", "values": ["POST"], "negate": true}], "actions": [{"type": "pass"}]},
            {"id": "h", "hash_stage": true, "actions": [{"type": "hash_header", "name": "X-A"}]},
            {"id": "d", "conditions": [{"field": "method", "operator": "equals", "values": ["GET", "HEAD"]}, {"field": "url", "operator": "regex", "values": ["^/x"]}], "actions": [{"type": "lookup"}], "stop": true},
        ])));
        assert!(vcl.contains(r#"if (rustproxy.path.prefix("/a") || req.method != "POST") {"#));
        assert!(vcl.contains(r#"# @rule id="a" match="any" enabled=false vhosts=["shop","blog"]"#));
    }

    /// The cases that the previous preview changed without a warning.
    #[test]
    fn stop_path_and_cache_control_keep_their_meaning() {
        let vcl = round_trip(&rules(json!([
            {"id": "stop", "conditions": [{"field": "path", "operator": "regex", "values": ["^/foo$"]}], "actions": [{"type": "strip_query"}], "stop": true},
            {"id": "cc", "stage": "response", "actions": [{"type": "ignore_cache_control"}]},
        ])));
        assert!(vcl.contains("rustproxy.stop();") && !vcl.contains("return (hash)"));
        assert!(vcl.contains(r#"rustproxy.path.regex("^/foo$")"#));
        assert!(!vcl.contains("unset beresp.http.Cache-Control"));
    }

    #[test]
    fn imported_blocks_and_all_examples_survive() {
        let mut files = 0;
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/vcl");
        for entry in std::fs::read_dir(folder).unwrap() {
            let source = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            round_trip(&import_vcl(&source).unwrap().rules);
            files += 1;
        }
        assert!(files >= 16);
        let nested = r#"
            sub vcl_recv {
                set req.http.X-A = "1";
                if (req.url ~ "^/a" && (req.http.X || req.http.Y == "2")) {
                    if (req.http.Cookie) { return (cookie_pass); } elsif (req.method != "GET") { unset req.http.X-B; } else { set req.http.X-C = "3"; }
                    set req.http.X-D = "4";
                } elsif (!(req.url ~ "^/b")) { } else { return (pass); }
                return (hash);
            }
            sub vcl_recv { unset req.http.X-Late; }
            sub vcl_hash { if (req.http.X-A) { hash_data(req.http.X-A); } }
            sub vcl_backend_response { if (beresp.status >= 500) { set beresp.ttl = 1s; return (deliver); } }
            sub vcl_deliver { unset resp.http.Server; }
        "#;
        let mut block = import_vcl(nested).unwrap();
        assert!(block.warnings.is_empty(), "{:?}", block.warnings);
        for rule in &mut block.rules {
            rule.enabled = false;
            rule.vhosts = vec!["shop".into()];
        }
        block.rules[0].name = "Renamed".into();
        let mut mixed = rules(json!([{"id": "before", "actions": [{"type": "pass"}]}]));
        mixed.extend(block.rules);
        mixed.extend(
            import_vcl("sub vcl_recv { return (pass); }")
                .unwrap()
                .rules
                .into_iter()
                .map(|mut rule| {
                    rule.id = "second".into();
                    rule
                }),
        );
        mixed.extend(rules(
            json!([{"id": "after", "actions": [{"type": "pass"}]}]),
        ));
        round_trip(&mixed);
    }

    #[test]
    fn random_rule_lists_survive() {
        let (actions, conditions) = (all_actions(), all_conditions());
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut pick = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as usize % limit
        };
        let mut checked = 0;
        for _ in 0..1500 {
            let mut list = Vec::new();
            for index in 0..1 + pick(6) {
                let first = actions[pick(actions.len())].clone();
                let stage = serde_json::from_value::<RuleAction>(first.clone())
                    .unwrap()
                    .stage();
                let mut chosen = vec![first];
                for _ in 0..pick(4) {
                    let action = actions[pick(actions.len())].clone();
                    if serde_json::from_value::<RuleAction>(action.clone())
                        .unwrap()
                        .stage()
                        == stage
                    {
                        chosen.push(action);
                    }
                }
                let tests: Vec<_> = (0..pick(4))
                    .map(|_| conditions[pick(conditions.len())].clone())
                    .collect();
                let rule = rules(json!([{
                    "id": format!("vcl-request-{index}"), "name": if pick(2) == 0 { "" } else { "n" },
                    "enabled": pick(3) > 0, "stage": stage, "match": if pick(2) == 0 { "all" } else { "any" },
                    "conditions": tests, "actions": chosen, "stop": pick(2) == 0,
                    "hash_stage": stage == RuleStage::Request && pick(4) == 0,
                }]));
                if validate_rules(&rule, true).is_ok() {
                    list.extend(rule);
                }
            }
            if !list.is_empty() {
                round_trip(&list);
                checked += 1;
            }
        }
        assert!(checked > 1000, "{checked}");
    }

    #[test]
    fn edited_text_joins_blocks_and_reports_broken_rules() {
        let source = r#"
            sub vcl_recv {
                # @rule id="vcl-request-9" name="Admin"
                if (rustproxy.path.prefix("/admin")) { return (pass); }
                if (req.http.X-Plain) { return (pass); }
                # @rule id="last"
                if (true) { rustproxy.strip_query("utm_*"); }
            }
        "#;
        let imported = import_vcl(source).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        assert!(imported.rules[0].vcl_flow.is_none());
        assert_eq!(imported.rules[1].vcl_flow.as_ref().unwrap().count, 2);
        assert_eq!(imported.rules.last().unwrap().id, "last");
        validate_rules(&imported.rules, true).unwrap();
        round_trip(&imported.rules);

        for (body, expected) in [
            (
                r#"if (req.url ~ "a" && (req.http.A || req.http.B)) { return (pass); }"#,
                "joined only by",
            ),
            (
                r#"if (req.url ~ "a") { return (pass); } else { return (hash); }"#,
                "no else",
            ),
            (
                r#"if (true) { if (req.http.A) { return (pass); } }"#,
                "another if",
            ),
            (
                r#"if (true) { return (pass); unset req.http.A; }"#,
                "after the end",
            ),
            (
                r#"if (true) { unset req.http.A; restart; }"#,
                "not supported",
            ),
            (r#"if (true) { rustproxy.ttl("5"); }"#, "not a known action"),
            (
                r#"if (true) { rustproxy.no_such("5", ); }"#,
                "quoted values",
            ),
            (
                r#"if (rustproxy.path.nope("5")) { return (pass); }"#,
                "not a known condition",
            ),
            (
                r#"if (true) { rustproxy.ignore_cache_control(); }"#,
                "request stage",
            ),
            (r#"unset req.http.A;"#, "needs an if"),
        ] {
            let result =
                import_vcl(&format!("sub vcl_recv {{\n# @rule id=\"x\"\n{body}\n}}")).unwrap();
            assert!(result.rules.is_empty(), "{body}: {:?}", result.rules);
            assert!(
                result
                    .warnings
                    .iter()
                    .any(|warning| warning.contains(expected)),
                "{body}: {:?}",
                result.warnings
            );
        }
        for source in [
            "sub vcl_recv { \n# @rule id=x\n if (true) { return (pass); } }",
            "sub vcl_recv { \n# @rule colour=\"x\"\n if (true) { return (pass); } }",
            "# @rule id=\"x\"\nsub vcl_recv { return (pass); }",
            "sub vcl_recv { \n# @block group=\"x\"\n return (pass); }",
        ] {
            assert!(import_vcl(source).is_err(), "{source}");
        }
        assert!(import_vcl("# @rules of the house\nsub vcl_recv { return (pass); }").is_ok());
    }
}
