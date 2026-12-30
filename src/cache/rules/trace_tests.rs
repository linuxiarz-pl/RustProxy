#[cfg(test)]
mod rule_trace_tests {
    use super::*;
    use serde_json::json;

    fn request() -> RuleRequest {
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "_ga=1".parse().unwrap());
        RuleRequest {
            host: "example.com".into(),
            path: "/shop".into(),
            query: None,
            method: Method::GET,
            headers,
            client_ip: None,
        }
    }

    #[test]
    fn traces_show_each_condition_as_the_rule_saw_it() {
        let rules: Vec<Rule> = serde_json::from_value(json!([
            {"id": "strip", "actions": [{"type": "remove_named_cookies", "names": ["_ga"]}]},
            {"id": "guard", "conditions": [
                {"field": "path", "operator": "prefix", "values": ["/shop"]},
                {"field": "header", "name": "Cookie", "operator": "exists"}
            ], "actions": [{"type": "pass"}]},
            {"id": "end", "actions": [], "stop": true},
            {"id": "never", "actions": [{"type": "pass"}]},
            {"id": "ok", "stage": "response", "conditions": [{"field": "status", "operator": "equals", "values": ["404"]}], "actions": [{"type": "no_store"}]},
            {"id": "out", "stage": "deliver", "actions": [{"type": "remove_header", "name": "Server"}]}
        ]))
        .unwrap();
        let compiled = CompiledRules::compile("", &[], &rules, false).unwrap();
        let traces = compiled.trace_request(&request());
        let ids: Vec<_> = traces.iter().map(|trace| trace.id.as_str()).collect();
        assert_eq!(ids, ["strip", "guard", "end"]);
        assert!(!traces[1].matched && traces[1].reached);
        assert_eq!(traces[1].conditions, [true, false]);
        let response = compiled.trace_response(&request(), StatusCode::OK, &HeaderMap::new());
        assert_eq!(response[0].conditions, [false]);
        let deliver = compiled.trace_deliver(&request(), StatusCode::OK, &HeaderMap::new());
        assert!(deliver[0].matched && deliver[0].conditions.is_empty());
    }

    #[test]
    fn traces_of_blocks_name_the_branch() {
        let rules = import_vcl(
            r#"sub vcl_recv {
                if (req.url ~ "^/a") { return (pass); }
                elsif (req.method == "GET" && req.http.X-None) { return (pass); }
                else { unset req.http.X-A; }
            }"#,
        )
        .unwrap()
        .rules;
        let compiled = CompiledRules::compile("", &[], &rules, false).unwrap();
        let traces = compiled.trace_request(&request());
        assert_eq!(traces[0].branch, Some(2));
        assert_eq!(
            traces[0].branches,
            [vec![vec![false]], vec![vec![true, false]], vec![vec![]]]
        );
        let reached: Vec<_> = traces[1..].iter().map(|trace| trace.reached).collect();
        assert_eq!(reached, [false, false, true]);
        assert!(traces[3].matched);
        assert_eq!(
            compiled
                .evaluate_request(&request(), false)
                .matched
                .iter()
                .map(|rule| &rule.id)
                .collect::<Vec<_>>(),
            traces
                .iter()
                .filter(|trace| trace.matched)
                .map(|trace| &trace.id)
                .collect::<Vec<_>>()
        );
    }
}
