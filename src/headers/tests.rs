mod tests {
    use super::*;
    #[test]
    fn transformations_preserve_distinct_set_cookie_fields() {
        let source = r#"{"request":[],"response":[{"op":"remove","name":"server"},{"op":"set","name":"x-test","value":"one"},{"op":"append","name":"x-test","value":"two"},{"op":"append","name":"set-cookie","value":"b=2"}]}"#;
        let rules: HeaderRules = serde_json::from_str(source).unwrap();
        let compiled = rules.compile().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("server", "upstream".parse().unwrap());
        headers.append("set-cookie", "a=1".parse().unwrap());
        apply(&mut headers, &compiled.response);
        assert!(!headers.contains_key("server"));
        assert_eq!(headers.get_all("x-test").iter().count(), 2);
        assert_eq!(headers.get_all("set-cookie").iter().count(), 2);
    }
    #[test]
    fn transport_identity_and_crlf_are_rejected() {
        for name in [
            "Host",
            "Connection",
            "Content-Length",
            "x-forwarded-for",
            "Upgrade",
            "X-RustProxy-Backend",
            "X-Rust-Proxy-Backend",
            "X-RustProxy-Backend-Time",
            "X-Rust-Proxy-Backend-Time",
        ] {
            let rules = HeaderRules {
                request: vec![Rule {
                    op: Operation::Set,
                    name: name.into(),
                    value: Some("x".into()),
                }],
                response: vec![],
            };
            assert!(rules.compile().is_err(), "{name}");
            let response_rules = HeaderRules {
                request: vec![],
                response: rules.request,
            };
            assert!(response_rules.compile().is_err(), "response {name}");
        }
        let rules = HeaderRules {
            request: vec![Rule {
                op: Operation::Set,
                name: "x-test".into(),
                value: Some("hello\r\ninjected: yes".into()),
            }],
            response: vec![],
        };
        assert!(rules.compile().is_err());
    }

    #[test]
    fn response_age_is_allowed_but_applied_only_at_wire_stage() {
        let request_age = HeaderRules {
            request: vec![Rule {
                op: Operation::Set,
                name: "Age".into(),
                value: Some("7".into()),
            }],
            response: vec![],
        };
        let request_compiled = request_age.compile().unwrap();
        let mut request_headers = HeaderMap::new();
        apply(&mut request_headers, &request_compiled.request);
        assert_eq!(request_headers["age"], "7");

        let response_age = HeaderRules {
            request: vec![],
            response: vec![Rule {
                op: Operation::Remove,
                name: "Age".into(),
                value: None,
            }],
        };
        let compiled = response_age.compile().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("age", HeaderValue::from_static("42"));
        apply(&mut headers, &compiled.response);
        assert_eq!(headers["age"], "42");
        apply_wire_age(&mut headers, &compiled.response);
        assert!(!headers.contains_key("age"));
    }

    #[test]
    fn response_age_keeps_0266_rule_compatibility() {
        let rules = HeaderRules {
            request: vec![],
            response: vec![
                Rule {
                    op: Operation::Set,
                    name: "age".into(),
                    value: Some("custom".into()),
                },
                Rule {
                    op: Operation::Append,
                    name: "age".into(),
                    value: Some("7".into()),
                },
            ],
        };
        let compiled = rules.compile().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("age", HeaderValue::from_static("42"));
        apply(&mut headers, &compiled.response);
        assert_eq!(headers["age"], "42");
        apply_wire_age(&mut headers, &compiled.response);
        assert_eq!(headers.get_all("age").iter().count(), 2);
    }
    #[test]
    fn variables_render_per_request_and_only_on_the_wire() {
        let rules: HeaderRules = serde_json::from_value(serde_json::json!({
            "request": [{"op":"set","name":"x-shard","value":"%[srv_id]"},
                        {"op":"set","name":"x-static","value":"100%"}],
            "response": [{"op":"set","name":"x-s","value":"%[srv_id]@%[location] (%[cache_status], %[backend_time])"},
                         {"op":"append","name":"x-lb","value":"%[lb_algorithm]:%[hash_key]"},
                         {"op":"set","name":"x-plain","value":"yes"}]
        }))
        .unwrap();
        let compiled = rules.compile().unwrap();
        assert!(compiled.has_templates());
        assert!(compiled.uses(Var::HashKey) && !compiled.uses(Var::Country));
        let vars = Vars {
            srv_id: Some("mp3_2"),
            location: Some("mp3"),
            lb_algorithm: Some("hash"),
            hash_key: Some("/a.mp3"),
            cache_status: Some("HIT"),
            ..Default::default()
        };
        // Static stage: templates are skipped, so cached objects never carry them.
        let mut headers = HeaderMap::new();
        apply(&mut headers, &compiled.response);
        assert_eq!(headers["x-plain"], "yes");
        assert!(!headers.contains_key("x-s") && !headers.contains_key("x-lb"));
        apply_wire(&mut headers, &compiled.response, &vars);
        assert_eq!(headers["x-s"], "mp3_2@mp3 (HIT, -)");
        assert_eq!(headers["x-lb"], "hash:/a.mp3");
        assert_eq!(headers.get_all("x-plain").iter().count(), 1);
        let mut request = HeaderMap::new();
        apply(&mut request, &compiled.request);
        assert_eq!(request["x-static"], "100%");
        assert!(!request.contains_key("x-shard"));
        apply_with_vars(&mut request, &compiled.request, &vars);
        assert_eq!(request["x-shard"], "mp3_2");
        // Values that are not valid header values drop the header instead of failing.
        let mut bad = HeaderMap::new();
        apply_wire(&mut bad, &compiled.response, &Vars { srv_id: Some("a b"), ..vars.clone() });
        assert_eq!(bad["x-s"], "a b@mp3 (HIT, -)");
        let mut dropped = HeaderMap::new();
        apply_wire(&mut dropped, &compiled.response, &Vars { srv_id: Some("a\r\nX-Evil: 1"), ..vars });
        assert!(!dropped.contains_key("x-s"), "CR/LF never reaches a header");
        assert!(!dropped.contains_key("x-evil"));
    }
    #[test]
    fn invalid_variables_are_rejected() {
        for rules in [
            serde_json::json!({"response":[{"op":"set","name":"x","value":"%[nope]"}]}),
            serde_json::json!({"response":[{"op":"set","name":"x","value":"%[srv_id"}]}),
            serde_json::json!({"request":[{"op":"set","name":"x","value":"%[cache_status]"}]}),
            serde_json::json!({"request":[{"op":"set","name":"x","value":"%[backend_time]"}]}),
        ] {
            let parsed: HeaderRules = serde_json::from_value(rules.clone()).unwrap();
            assert!(parsed.compile().is_err(), "{rules} should be rejected");
        }
    }
}
