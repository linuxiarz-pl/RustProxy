use super::*;
use http::HeaderValue;
use serde_json::{json, Value};

fn settings(value: Value) -> Settings {
    serde_json::from_value(value).unwrap()
}
fn program(stage: &str, when: Value, actions: Value) -> CompiledPolicy {
    settings(json!({"rules":[{"id":"test","stage":stage,"when":when,"actions":actions}]}))
        .compile()
        .unwrap()
}
fn context(fields: &[(&str, &str)]) -> Context {
    let mut context = Context {
        method: "GET".into(),
        path: "/assets/file.js".into(),
        host: "example.test".into(),
        status: Some(200),
        ..Context::default()
    };
    for (name, value) in fields {
        context.response_headers.append(
            name.parse::<http::HeaderName>().unwrap(),
            value.parse().unwrap(),
        );
    }
    context
}
fn marker(stage: &str, when: Value) -> CompiledPolicy {
    program(
        stage,
        when,
        json!([{"type":"set_header","name":"X-Matched","value":"yes"}]),
    )
}
const VARY_CONFIG: &str = r#"
acl vary_duplicate res.fhdr_cnt(Vary) eq 2
acl vary_encoding res.fhdr(Vary) -i Accept-Encoding
acl vary_combined res.fhdr(Vary) -i "Accept,Accept-Encoding" "Accept, Accept-Encoding"
http-response set-header Vary "Accept, Accept-Encoding" if vary_duplicate vary_encoding vary_combined
"#;

#[test]
fn exact_user_haproxy_example_works_for_both_spacings_and_orders() {
    let imported = import_haproxy(VARY_CONFIG).unwrap();
    assert!(imported.warnings.is_empty());
    let policy = imported.policy.compile().unwrap();
    for combined in [
        "Accept,Accept-Encoding",
        "Accept, Accept-Encoding",
        "accept, accept-encoding",
    ] {
        for reversed in [false, true] {
            let mut fields = vec![("Vary", "accept-ENCODING"), ("Vary", combined)];
            if reversed {
                fields.reverse();
            }
            let mut ctx = context(&fields);
            let result = policy.apply(Stage::BackendResponse, &mut ctx, true);
            assert!(result.trace[0].matched);
            assert_eq!(ctx.response_headers.get_all("vary").iter().count(), 1);
            assert_eq!(ctx.response_headers["vary"], "Accept, Accept-Encoding");
        }
    }
}
#[test]
fn exact_example_does_not_match_one_or_three_fields_or_extra_dimension() {
    let policy = import_haproxy(VARY_CONFIG)
        .unwrap()
        .policy
        .compile()
        .unwrap();
    for fields in [
        vec![],
        vec![("Vary", "Accept, Accept-Encoding")],
        vec![
            ("Vary", "Accept-Encoding"),
            ("Vary", "Accept, Accept-Encoding"),
            ("Vary", "Cookie"),
        ],
        vec![
            ("Vary", "Accept-Encoding"),
            ("Vary", "Accept, Accept-Encoding, Cookie"),
        ],
    ] {
        let mut ctx = context(&fields);
        let before = ctx.response_headers.clone();
        assert!(!policy.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched);
        assert_eq!(ctx.response_headers, before);
    }
}
#[test]
fn field_count_token_count_occurrence_and_quoted_commas_differ() {
    let mut ctx = context(&[("X-List", "a, \"b,c\""), ("X-List", "d")]);
    for (fetch, operator, values) in [
        ("res.fhdr_cnt(X-List)", "eq", json!(["2"])),
        ("res.hdr_cnt(X-List)", "eq", json!(["3"])),
        ("res.fhdr(X-List,1)", "equals", json!(["a, \"b,c\""])),
        ("res.hdr(X-List,-1)", "equals", json!(["d"])),
        ("res.hdr(X-List,2)", "equals", json!(["\"b,c\""])),
    ] {
        let p = marker(
            "backend_response",
            json!({"fetch":fetch,"operator":operator,"values":values}),
        );
        assert!(
            p.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched,
            "{fetch}"
        );
    }
}
#[test]
fn missing_empty_and_nontext_fields_have_correct_existence() {
    let p = marker(
        "backend_response",
        json!({"fetch":"res.fhdr(X-Test)","operator":"exists"}),
    );
    let mut ctx = context(&[]);
    assert!(!p.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched);
    ctx.response_headers
        .insert("x-test", HeaderValue::from_static(""));
    assert!(p.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched);
    ctx.response_headers
        .insert("x-test", HeaderValue::from_bytes(&[0xff]).unwrap());
    assert!(p.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched);
    let equal = marker(
        "backend_response",
        json!({"fetch":"res.fhdr(X-Test)","operator":"equals","values":[""]}),
    );
    assert!(!equal.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched);
    for (operator, value) in [("equals", "-"), ("regex", "^-$"), ("regex", ".*")] {
        let text_match = marker(
            "backend_response",
            json!({"fetch":"res.fhdr(X-Test)","operator":operator,"values":[value]}),
        );
        assert!(
            !text_match
                .apply(Stage::BackendResponse, &mut ctx, true)
                .trace[0]
                .matched
        );
    }
}
#[test]
fn named_acls_re_evaluate_after_prior_mutations() {
    let p=settings(json!({"acls":{"changed":{"fetch":"res.fhdr(X-State)","operator":"equals","values":["new"]}},"rules":[
        {"id":"first","stage":"deliver","actions":[{"type":"set_header","name":"X-State","value":"new"}]},
        {"id":"next","stage":"deliver","when":{"acl":"changed"},"actions":[{"type":"set_header","name":"X-Result","value":"yes"}]}
    ]})).compile().unwrap();
    let mut ctx = context(&[]);
    p.apply(Stage::Deliver, &mut ctx, false);
    assert_eq!(ctx.response_headers["x-result"], "yes");
}
#[test]
fn boolean_groups_unless_and_repeated_acl_definitions() {
    let p=import_haproxy("acl selected path_beg /assets/\nacl selected path_beg /api/\nhttp-request set-header X-Selected yes if selected !{ method POST }\nhttp-request set-header X-Other yes unless selected\nhttp-request set-header X-Or yes if FALSE or selected\n").unwrap().policy.compile().unwrap();
    let mut ctx = context(&[]);
    p.apply(Stage::Request, &mut ctx, false);
    assert_eq!(ctx.request_headers["x-selected"], "yes");
    assert_eq!(ctx.request_headers["x-or"], "yes");
    assert!(!ctx.request_headers.contains_key("x-other"));
    ctx.path = "/other".into();
    ctx.request_headers.clear();
    p.apply(Stage::Request, &mut ctx, false);
    assert_eq!(ctx.request_headers["x-other"], "yes");
}
#[test]
fn quoted_if_literal_is_action_operand_not_condition() {
    let p = import_haproxy("http-response set-header X-Literal \"if\"")
        .unwrap()
        .policy
        .compile()
        .unwrap();
    let mut ctx = context(&[]);
    p.apply(Stage::BackendResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["x-literal"], "if");
}
#[test]
fn importer_rejects_unknown_directives_and_incomplete_boolean_expressions() {
    for source in [
        "http-response set-header X-OK yes\nhttp-response lua.foo",
        "acl x path_beg /\nhttp-request deny if x or",
        "http-request deny if { method GET",
        "http-request set-header X \"unterminated",
        "frontend app",
        "http-request deny if unknown",
    ] {
        assert!(import_haproxy(source).is_err(), "{source}");
    }
}
#[test]
fn importer_rejects_extra_action_operands_instead_of_accepting_prefix() {
    assert!(import_haproxy("http-response set-header X yes extra").is_err());
    assert!(import_haproxy("acl x res.fhdr(Vary) -m found unexpected").is_err());
}
#[test]
fn map_prefix_and_ip_use_longest_match() {
    let p=settings(json!({"maps":{
        "paths":{"kind":"prefix","entries":[{"key":"/","value":"root"},{"key":"/assets/","value":"assets"}]},
        "nets":{"kind":"ip","entries":[{"key":"10.0.0.0/8","value":"wide"},{"key":"10.1.0.0/16","value":"narrow"}]}
    },"rules":[{"id":"map","actions":[{"type":"set_header","name":"X-Path","value":"%[path,map(paths)]"},{"type":"set_header","name":"X-Net","value":"%[src,map(nets,other)]"}]}]})).compile().unwrap();
    let mut ctx = context(&[]);
    ctx.client_ip = Some("10.1.2.3".parse().unwrap());
    p.apply(Stage::Request, &mut ctx, false);
    assert_eq!(ctx.request_headers["x-path"], "assets");
    assert_eq!(ctx.request_headers["x-net"], "narrow");
    ctx.client_ip = Some("192.0.2.1".parse().unwrap());
    p.apply(Stage::Request, &mut ctx, false);
    assert_eq!(ctx.request_headers["x-net"], "other");
}
#[test]
fn transaction_vars_cross_stages_and_do_not_cross_transactions() {
    let p=import_haproxy("http-request set-var(txn.device) req.fhdr(X-Device),lower\nhttp-after-response set-header X-Device %[var(txn.device)]").unwrap().policy.compile().unwrap();
    let mut ctx = context(&[]);
    ctx.request_headers
        .insert("x-device", HeaderValue::from_static("MOBILE"));
    p.apply(Stage::Request, &mut ctx, false);
    p.apply(Stage::AfterResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["x-device"], "mobile");
    let mut other = context(&[]);
    p.apply(Stage::AfterResponse, &mut other, false);
    assert_eq!(other.response_headers["x-device"], "-");
}
#[test]
fn normalize_vary_retains_all_dimensions_and_deduplicates_case_insensitively() {
    let p = program(
        "after_response",
        json!({"all":[]}),
        json!([{"type":"normalize_header","name":"Vary"}]),
    );
    let mut ctx = context(&[
        ("Vary", "Accept-Encoding, Cookie"),
        ("Vary", "accept-encoding, Authorization, Accept-Language"),
    ]);
    p.apply(Stage::AfterResponse, &mut ctx, false);
    assert_eq!(
        ctx.response_headers["vary"],
        "Accept-Encoding, Cookie, Authorization, Accept-Language"
    );
    assert_eq!(ctx.response_headers.get_all("vary").iter().count(), 1);
}
#[test]
fn normalization_preserves_wildcard_and_leaves_malformed_values_unchanged() {
    let p = program(
        "after_response",
        json!({"all":[]}),
        json!([{"type":"normalize_header","name":"Vary"}]),
    );
    let mut ctx = context(&[("Vary", "Cookie"), ("Vary", "*, Accept-Encoding")]);
    p.apply(Stage::AfterResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["vary"], "*");
    for value in ["Accept-Encoding,,Cookie", "bad token", "", "Cookie, ="] {
        let mut ctx = context(&[("Vary", value)]);
        let before = ctx.response_headers.clone();
        assert_eq!(
            p.apply(Stage::AfterResponse, &mut ctx, true).trace[0]
                .warnings
                .len(),
            1
        );
        assert_eq!(ctx.response_headers, before);
    }
}
#[test]
fn final_stage_cannot_erase_any_existing_vary_dimension() {
    for action in [
        json!({"type":"set_header","name":"Vary","value":"Accept-Encoding"}),
        json!({"type":"remove_header","name":"Vary"}),
        json!({"type":"remove_value","name":"Vary","value":"Cookie"}),
        json!({"type":"replace_header","name":"Vary","pattern":"Cookie","replacement":"X-Other"}),
    ] {
        let p = program("deliver", json!({"all":[]}), json!([action]));
        let mut ctx = context(&[("Vary", "Cookie, Accept-Encoding")]);
        let before = ctx.response_headers.clone();
        assert!(!p.apply(Stage::Deliver, &mut ctx, true).trace[0]
            .warnings
            .is_empty());
        assert_eq!(ctx.response_headers, before);
    }
    let p = program(
        "after_response",
        json!({"all":[]}),
        json!([{"type":"set_header","name":"Vary","value":"Accept, Accept-Encoding"}]),
    );
    let mut ctx = context(&[
        ("Vary", "Accept-Encoding"),
        ("Vary", "Accept,Accept-Encoding"),
    ]);
    assert!(p.apply(Stage::AfterResponse, &mut ctx, true).trace[0]
        .warnings
        .is_empty());
    assert_eq!(ctx.response_headers["vary"], "Accept, Accept-Encoding");
}
#[test]
fn backend_stage_may_intentionally_change_variant_plan() {
    let p = program(
        "backend_response",
        json!({"all":[]}),
        json!([{"type":"set_header","name":"Vary","value":"Accept-Language"}]),
    );
    let mut ctx = context(&[("Vary", "Cookie")]);
    p.apply(Stage::BackendResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["vary"], "Accept-Language");
}
#[test]
fn list_actions_cannot_merge_set_cookie_or_cache_control() {
    for name in ["Set-Cookie", "Cache-Control", "Date", "Content-Length"] {
        assert!(settings(json!({"rules":[{"id":"bad","stage":"after_response","actions":[{"type":"normalize_header","name":name}]}]})).compile().is_err());
    }
}
#[test]
fn private_backend_response_rules_are_marked_for_cache_bypass() {
    let p = program(
        "backend_response",
        json!({"fetch":"req.fhdr(Cookie)","operator":"exists"}),
        json!([{"type":"set_header","name":"X-Personal","value":"yes"}]),
    );
    assert!(p.requires_private_response());
    let p = program(
        "backend_response",
        json!({"all":[]}),
        json!([{"type":"set_header","name":"X-Personal","value":"%[var(txn.user)]"}]),
    );
    assert!(p.requires_private_response());
    let p = program(
        "backend_response",
        json!({"fetch":"path","operator":"prefix","values":["/assets/"]}),
        json!([{"type":"set_ttl","seconds":60}]),
    );
    assert!(!p.requires_private_response());
}

#[test]
fn method_tls_and_balancer_hash_response_dependencies_require_cache_bypass() {
    for (fetch, operator, value) in [
        ("method", "equals", "HEAD"),
        ("req.method", "equals", "GET"),
        ("ssl_fc", "eq", "1"),
        ("tls", "eq", "0"),
        ("hash_key", "equals", "client-cookie"),
    ] {
        let conditional = program(
            "backend_response",
            json!({"fetch":fetch,"operator":operator,"values":[value]}),
            json!([{"type":"set_header","name":"X-Personal","value":"selected"}]),
        );
        assert!(conditional.requires_private_response(), "condition {fetch}");
        let interpolated = program(
            "backend_response",
            json!({"all":[]}),
            json!([{"type":"set_header","name":"X-Personal","value":format!("%[{fetch}]")}]),
        );
        assert!(interpolated.requires_private_response(), "template {fetch}");
    }
    let converted = program(
        "backend_response",
        json!({"all":[]}),
        json!([{"type":"set_header","name":"X-Personal","value":"%[method,lower] %[hash_key,lower]"}]),
    );
    assert!(converted.requires_private_response());
    let delivery = program(
        "after_response",
        json!({"all":[]}),
        json!([{"type":"set_header","name":"X-Method","value":"%[method]"}]),
    );
    assert!(!delivery.requires_private_response());
}
#[test]
fn stage_capabilities_and_protected_headers_are_rejected_on_compile() {
    for (stage, action) in [
        ("request", json!({"type":"set_path","value":"/private"})),
        ("after_response", json!({"type":"set_ttl","seconds":60})),
        ("deliver", json!({"type":"deny"})),
        (
            "request",
            json!({"type":"set_header","name":"Authorization","value":"x"}),
        ),
        (
            "deliver",
            json!({"type":"set_header","name":"Content-Length","value":"5"}),
        ),
        ("after_response", json!({"type":"disable_compression"})),
    ] {
        assert!(
            settings(json!({"rules":[{"id":"bad","stage":stage,"actions":[action]}]}))
                .compile()
                .is_err()
        );
    }
    assert!(settings(json!({"rules":[{"id":"bad","when":{"fetch":"res.fhdr(Vary)","operator":"exists"},"actions":[{"type":"stop"}]}]})).compile().is_err());
}
#[test]
fn acl_cycles_unknown_fields_and_numeric_type_errors_are_rejected() {
    assert!(settings(json!({"acls":{"a":{"acl":"b"},"b":{"acl":"a"}}}))
        .compile()
        .is_err());
    assert!(serde_json::from_value::<Settings>(json!({"unknown":true})).is_err());
    assert!(serde_json::from_value::<Condition>(json!({"all":[],"typo":true})).is_err());
    assert!(settings(json!({"rules":[{"id":"bad","when":{"fetch":"path","operator":"gt","values":["3"]},"actions":[{"type":"stop"}]}]})).compile().is_err());
}
#[test]
fn pass_is_monotonic_and_backend_selection_always_passes() {
    let p = program(
        "request",
        json!({"all":[]}),
        json!([{"type":"pass"},{"type":"lookup"},{"type":"use_backend","id":"member"}]),
    );
    let result = p.apply(Stage::Request, &mut context(&[]), false);
    assert!(result.cache.pass);
    assert!(!result.cache.lookup);
    assert_eq!(result.backend.as_deref(), Some("member"));
    assert_eq!(p.backend_ids(), vec!["member"]);
}
#[test]
fn stop_is_stage_local_and_sequential_rules_observe_mutations() {
    let p=settings(json!({"rules":[
        {"id":"stop","actions":[{"type":"stop"}]},
        {"id":"skip","actions":[{"type":"set_header","name":"X-Skip","value":"yes"}]},
        {"id":"later","stage":"after_response","actions":[{"type":"set_header","name":"X-Later","value":"yes"}]}
    ]})).compile().unwrap();
    let mut ctx = context(&[]);
    assert!(p.apply(Stage::Request, &mut ctx, false).stopped);
    assert!(!ctx.request_headers.contains_key("x-skip"));
    p.apply(Stage::AfterResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["x-later"], "yes");
}
#[test]
fn template_uses_last_header_occurrence_while_acl_matches_any() {
    let p = program(
        "backend_response",
        json!({"fetch":"res.fhdr(X-Multi)","operator":"equals","values":["first"]}),
        json!([{"type":"set_header","name":"X-Last","value":"%[res.fhdr(X-Multi)]"}]),
    );
    let mut ctx = context(&[("X-Multi", "first"), ("X-Multi", "last")]);
    p.apply(Stage::BackendResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["x-last"], "last");
}
#[test]
fn replace_header_and_replace_value_preserve_field_cardinality() {
    let p=import_haproxy("http-response replace-value X-List ^foo$ bar\nhttp-response replace-header X-Version ^v([0-9]+)$ \"version-\\1\"").unwrap().policy.compile().unwrap();
    let mut ctx = context(&[
        ("X-List", "foo, other"),
        ("X-List", "foo"),
        ("X-Version", "v12"),
    ]);
    p.apply(Stage::BackendResponse, &mut ctx, false);
    assert_eq!(
        ctx.response_headers
            .get_all("x-list")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["bar, other", "bar"]
    );
    assert_eq!(ctx.response_headers["x-version"], "version-12");
}
#[test]
fn invalid_dynamic_uri_or_header_does_not_partially_apply() {
    let p = program(
        "pre_route",
        json!({"all":[]}),
        json!([{"type":"set_path","value":"%[var(txn.path)]"},{"type":"set_header","name":"X-Test","value":"%[var(txn.value)]"}]),
    );
    let mut ctx = context(&[]);
    ctx.variables
        .insert("txn.path".into(), "//evil.example/path".into());
    ctx.variables
        .insert("txn.value".into(), "a\r\nInjected: yes".into());
    let result = p.apply(Stage::PreRoute, &mut ctx, true);
    assert_eq!(ctx.path, "/assets/file.js");
    assert!(!ctx.request_headers.contains_key("x-test"));
    assert_eq!(result.trace[0].warnings.len(), 2);
}
#[test]
fn disabled_rules_validate_but_do_not_execute() {
    let p = settings(json!({"rules":[{"id":"off","enabled":false,"actions":[{"type":"deny"}]}]}))
        .compile()
        .unwrap();
    assert!(p.is_empty());
    assert!(p
        .apply(Stage::Request, &mut context(&[]), true)
        .trace
        .is_empty());
    assert!(settings(json!({"rules":[{"id":"off","enabled":false,"actions":[{"type":"set_header","name":"Host","value":"bad"}]}]})).compile().is_err());
}
#[test]
fn settings_roundtrip_is_lossless_for_native_policies() {
    let original = import_haproxy(VARY_CONFIG).unwrap().policy;
    let serialized = serde_json::to_value(&original).unwrap();
    let roundtrip: Settings = serde_json::from_value(serialized.clone()).unwrap();
    assert_eq!(serde_json::to_value(roundtrip).unwrap(), serialized);
}
#[test]
fn resource_limits_reject_oversized_programs_before_runtime() {
    let rules = (0..129)
        .map(|i| json!({"id":format!("r{i}"),"actions":[{"type":"stop"}]}))
        .collect::<Vec<_>>();
    assert!(settings(json!({"rules":rules})).compile().is_err());
    assert!(import_haproxy(&" ".repeat(256 * 1024 + 1)).is_err());
    let huge = "a".repeat(8193);
    assert!(settings(json!({"rules":[{"id":"huge","actions":[{"type":"set_header","name":"X-Large","value":huge}]}]})).compile().is_err());
}

#[test]
fn live_counters_exclude_tester_and_count_skipped_actions() {
    let p = program(
        "deliver",
        json!({"all":[]}),
        json!([{"type":"remove_header","name":"Vary"}]),
    );
    let mut ctx = context(&[("Vary", "Cookie")]);
    p.apply(Stage::Deliver, &mut ctx, true);
    assert_eq!(p.stats()[0].matches, 0);
    p.apply(Stage::Deliver, &mut ctx, false);
    let stats = p.stats();
    assert_eq!(stats[0].matches, 1);
    assert_eq!(stats[0].errors, 1);
    assert_eq!(p.clone().stats()[0].matches, 1);
}

#[test]
fn regex_converter_parses_character_classes_and_bounds_expansion() {
    let p = program(
        "request",
        json!({"all":[]}),
        json!([{"type":"set_header","name":"X-Clean","value":"%[path,regsub([0-9],x)]"}]),
    );
    let mut ctx = context(&[]);
    ctx.path = "/a123".into();
    p.apply(Stage::Request, &mut ctx, false);
    assert_eq!(ctx.request_headers["x-clean"], "/axxx");
    let p = program(
        "backend_response",
        json!({"all":[]}),
        json!([{"type":"replace_header","name":"X-Value","pattern":"","replacement":"a".repeat(8192)}]),
    );
    let mut ctx = context(&[("X-Value", "data")]);
    let before = ctx.response_headers.clone();
    assert_eq!(
        p.apply(Stage::BackendResponse, &mut ctx, true).trace[0]
            .warnings
            .len(),
        1
    );
    assert_eq!(ctx.response_headers, before);
}

#[test]
fn merge_remove_and_default_preserve_other_fields() {
    let p = program(
        "backend_response",
        json!({"all":[]}),
        json!([
            {"type":"merge_header","name":"Vary","value":"Cookie, Accept-Encoding"},
            {"type":"remove_value","name":"Vary","value":"Accept-Language"},
            {"type":"set_if_missing","name":"X-Existing","value":"new"},
            {"type":"set_if_missing","name":"X-Missing","value":"default"}
        ]),
    );
    let mut ctx = context(&[("Vary", "Accept-Language, Cookie"), ("X-Existing", "")]);
    p.apply(Stage::BackendResponse, &mut ctx, false);
    assert_eq!(ctx.response_headers["vary"], "Cookie, Accept-Encoding");
    assert_eq!(ctx.response_headers["x-existing"], "");
    assert_eq!(ctx.response_headers["x-missing"], "default");
}

#[test]
fn redirect_deny_and_return_terminate_only_request_processing() {
    for (action, status) in [
        (json!({"type":"deny","status":429}), 429),
        (
            json!({"type":"return","status":200,"body":"maintenance"}),
            200,
        ),
        (
            json!({"type":"redirect","status":307,"location":"https://example.test/new"}),
            307,
        ),
    ] {
        let p = program(
            "request",
            json!({"all":[]}),
            json!([action,{"type":"set_header","name":"X-Unreached","value":"no"}]),
        );
        let mut ctx = context(&[]);
        let result = p.apply(Stage::Request, &mut ctx, false);
        assert_eq!(result.terminal.unwrap().status, status);
        assert!(!ctx.request_headers.contains_key("x-unreached"));
    }
}

#[test]
fn numeric_cidr_cookies_and_query_samples_are_typed_and_ordered() {
    let p = marker(
        "backend_response",
        json!({"all":[
            {"fetch":"status","operator":"ge","values":["200"]},
            {"fetch":"src","operator":"cidr","values":["192.0.2.0/24"]},
            {"fetch":"req.cook(session)","operator":"equals","values":["second"]},
            {"fetch":"res.cook(session)","operator":"equals","values":["returned"]},
            {"fetch":"url_param(x)","operator":"equals","values":["two"]}
        ]}),
    );
    let mut ctx = context(&[("Set-Cookie", "session=returned; Path=/; HttpOnly")]);
    ctx.client_ip = Some("192.0.2.12".parse().unwrap());
    ctx.query = Some("x=one&x=two".into());
    ctx.request_headers
        .append("cookie", HeaderValue::from_static("session=first"));
    ctx.request_headers
        .append("cookie", HeaderValue::from_static("session=second"));
    assert!(p.apply(Stage::BackendResponse, &mut ctx, true).trace[0].matched);
}

#[test]
fn expanded_acl_regex_budget_rejects_repeated_expensive_programs() {
    let rules = (0..128)
        .map(|i| json!({"id":format!("r{i}"),"when":{"acl":"re"},"actions":[{"type":"stop"}]}))
        .collect::<Vec<_>>();
    assert!(settings(
        json!({"acls":{"re":{"fetch":"path","operator":"regex","values":["a","b"]}},"rules":rules})
    )
    .compile()
    .is_err());
}

#[test]
fn preroute_cannot_return_or_redirect_before_location_authorization() {
    for action in [
        json!({"type":"return","status":200,"body":"early"}),
        json!({"type":"redirect","status":302,"location":"/new"}),
    ] {
        assert!(
            settings(json!({"rules":[{"id":"early","stage":"pre_route","actions":[action]}]}))
                .compile()
                .is_err()
        );
    }
    let p = program(
        "pre_route",
        json!({"all":[]}),
        json!([{"type":"deny","status":403}]),
    );
    assert_eq!(
        p.apply(Stage::PreRoute, &mut context(&[]), false)
            .terminal
            .unwrap()
            .status,
        403
    );
}
