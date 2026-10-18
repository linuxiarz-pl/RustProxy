    use super::*;
    use http::HeaderValue;

    fn headers(value: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(value) = value {
            headers.insert(USER_AGENT, HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn plain_patterns_match_case_insensitive_substrings() {
        let policy = Policy {
            enabled: true,
            patterns: vec!["BadBot".into()],
        }
        .compile()
        .unwrap();
        assert!(policy.blocks(&headers(Some("Mozilla/5.0 badbot/2.1"))));
        assert!(!policy.blocks(&headers(Some("Mozilla/5.0"))));
    }

    #[test]
    fn wildcard_patterns_can_anchor_or_span() {
        let policy = Policy {
            enabled: true,
            patterns: vec!["curl/*".into(), "*scanner*".into()],
        }
        .compile()
        .unwrap();
        assert!(policy.blocks(&headers(Some("curl/8.4.0"))));
        assert!(policy.blocks(&headers(Some("AcmeScanner/1"))));
        assert!(!policy.blocks(&headers(Some("prefix curl/8.4.0"))));
    }

    #[test]
    fn disabled_or_missing_user_agent_is_allowed() {
        let disabled = Policy {
            enabled: false,
            patterns: vec!["*".into()],
        }
        .compile()
        .unwrap();
        assert!(!disabled.blocks(&headers(Some("anything"))));
        let enabled = Policy {
            enabled: true,
            patterns: vec!["*".into()],
        }
        .compile()
        .unwrap();
        assert!(!enabled.blocks(&headers(None)));
    }

    #[test]
    fn allocation_free_ascii_matcher_matches_original_policy() {
        for candidate in ["", "Mozilla/5.0", "CURL/8.4.0", "AcmeScanner/1",
                          "abc-DEF-ghi", "aBcXDeFz", "Content:Token", "żółw TOKEN"] {
            for pattern in ["*", "curl/*", "*scanner*", "abc*ghi", "abc*def*", "*def",
                            "token", "missing", "mozilla", "*x*d*f*", "żółw*"] {
                let normalized = pattern.to_ascii_lowercase();
                assert_eq!(
                    wildcard_match_case_insensitive(candidate, &normalized),
                    wildcard_match(&candidate.to_ascii_lowercase(), &normalized),
                    "{candidate:?} vs {pattern:?}",
                );
            }
        }
        let policy = Policy { enabled: true,
            patterns: vec!["*bot*".into(), "curl/*".into()] }.compile().unwrap();
        assert!(policy.blocks(&headers(Some("GOOD-BOT/1.0"))));
        assert!(policy.blocks(&headers(Some("CURL/9.0"))));
        assert!(!policy.blocks(&headers(Some("Mozilla/5.0"))));
    }
