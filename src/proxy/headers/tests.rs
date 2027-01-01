mod tests {
    use super::*;
    #[test]
    fn removes_nominated_fields_and_preserves_cookies() {
        let mut h = HeaderMap::new();
        h.insert("connection", "keep-alive, X-Internal".parse().unwrap());
        h.insert("x-internal", "secret".parse().unwrap());
        h.insert("keep-alive", "timeout=5".parse().unwrap());
        h.append("set-cookie", "a=1".parse().unwrap());
        h.append("set-cookie", "b=2".parse().unwrap());
        strip_hop_by_hop(&mut h);
        assert!(!h.contains_key("x-internal"));
        assert!(!h.contains_key("connection"));
        assert_eq!(h.get_all("set-cookie").iter().count(), 2);
    }
    #[test]
    fn upgrade_is_case_insensitive() {
        let mut h = HeaderMap::new();
        h.insert("connection", "keep-alive, Upgrade".parse().unwrap());
        assert!(requests_upgrade(&h));
    }
    #[test]
    fn common_connection_tokens_do_not_request_websocket_upgrade() {
        for connection in [None, Some("keep-alive"), Some("KEEP-ALIVE"), Some("close")] {
            let mut headers = HeaderMap::new();
            if let Some(value) = connection {
                headers.insert("connection", value.parse().unwrap());
            }
            assert!(!requests_upgrade(&headers));
        }
        let mut headers = HeaderMap::new();
        headers.insert("connection", "close, Upgrade".parse().unwrap());
        assert!(requests_upgrade(&headers));
        headers.insert("connection", "keep-alive".parse().unwrap());
        headers.insert("upgrade", "websocket".parse().unwrap());
        assert!(requests_upgrade(&headers));
    }

    #[test]
    fn absent_cookies_leave_headers_unchanged() {
        let mut headers = HeaderMap::new();
        headers.insert("x-pass", "yes".parse().unwrap());
        assert!(strip_admin_cookie(&mut headers).is_empty());
        strip_admin_set_cookie(&mut headers);
        assert_eq!(headers.get("x-pass").unwrap(), "yes");
        assert!(!headers.contains_key(http::header::COOKIE));
        assert!(!headers.contains_key(http::header::SET_COOKIE));
    }

    #[test]
    fn set_cookie_keeps_valid_unreserved_values() {
        let mut headers = HeaderMap::new();
        headers.append("set-cookie", "a=1; Secure".parse().unwrap());
        headers.append("set-cookie", "rustproxy_session=secret".parse().unwrap());
        headers.append("set-cookie", "b=2; HttpOnly".parse().unwrap());
        strip_admin_set_cookie(&mut headers);
        let cookies: Vec<_> = headers
            .get_all("set-cookie")
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect();
        assert_eq!(cookies, vec!["a=1; Secure", "b=2; HttpOnly"]);
    }

    #[test]
    fn admin_cookie_can_be_restored_only_from_captured_fragment() {
        let mut h = HeaderMap::new();
        h.insert(
            "cookie",
            "a=1; rustproxy_session=secret; b=2".parse().unwrap(),
        );
        let admin = strip_admin_cookie(&mut h);
        assert_eq!(h.get("cookie").unwrap(), "a=1; b=2");
        assert_eq!(admin, vec!["rustproxy_session=secret"]);
        restore_admin_cookie(&mut h, &admin);
        assert_eq!(
            h.get("cookie").unwrap(),
            "a=1; b=2; rustproxy_session=secret"
        );
    }

    #[test]
    fn common_keep_alive_does_not_strip_unrelated_headers() {
        for value in ["keep-alive", "KEEP-ALIVE", "Keep-Alive"] {
            let mut headers = HeaderMap::new();
            headers.insert("connection", value.parse().unwrap());
            headers.insert("keep-alive", "timeout=2".parse().unwrap());
            headers.insert("x-tenant", "alpha".parse().unwrap());
            headers.insert("authorization", "Bearer allowed".parse().unwrap());
            strip_hop_by_hop(&mut headers);
            assert!(!headers.contains_key("connection"));
            assert!(!headers.contains_key("keep-alive"));
            assert_eq!(headers["x-tenant"], "alpha");
            assert_eq!(headers["authorization"], "Bearer allowed");
        }
    }
    #[test]
    fn absent_and_close_connection_preserve_non_hop_headers() {
        for value in [None, Some("close"), Some("CLOSE")] {
            let mut headers = HeaderMap::new();
            if let Some(value) = value {
                headers.insert("connection", value.parse().unwrap());
            }
            headers.insert("x-request-policy", "allowed".parse().unwrap());
            headers.insert("transfer-encoding", "chunked".parse().unwrap());
            strip_hop_by_hop(&mut headers);
            assert!(!headers.contains_key("connection"));
            assert!(!headers.contains_key("transfer-encoding"));
            assert_eq!(headers["x-request-policy"], "allowed");
        }
    }

    #[test]
    fn connection_close_still_strips_a_close_field_if_present() {
        let mut headers = HeaderMap::new();
        headers.insert("connection", "close".parse().unwrap());
        headers.insert("close", "private-hop-value".parse().unwrap());
        headers.insert("x-public", "allowed".parse().unwrap());
        strip_hop_by_hop(&mut headers);
        assert!(!headers.contains_key("close"));
        assert_eq!(headers["x-public"], "allowed");
    }

    #[test]
    fn multiple_connection_fields_still_strip_all_nominated_headers() {
        let mut headers = HeaderMap::new();
        headers.append("connection", "keep-alive".parse().unwrap());
        headers.append("connection", "x-hidden, upgrade".parse().unwrap());
        headers.insert("x-hidden", "sensitive".parse().unwrap());
        headers.insert("x-public", "allowed".parse().unwrap());
        headers.insert("upgrade", "websocket".parse().unwrap());
        strip_hop_by_hop(&mut headers);
        assert!(!headers.contains_key("x-hidden"));
        assert!(!headers.contains_key("connection"));
        assert!(!headers.contains_key("upgrade"));
        assert_eq!(headers["x-public"], "allowed");
    }
}

#[test]
fn underscore_twins_of_identity_headers_are_removed() {
    let mut headers = HeaderMap::new();
    for name in ["remote_user", "x_forwarded_for", "x-forwarded_proto", "x_real_ip", "api_key", "x-app"] {
        headers.insert(HeaderName::from_static(name), "x".parse().unwrap());
    }
    strip_ambiguous_names(&mut headers);
    assert_eq!(headers.len(), 2);
    assert!(headers.contains_key("api_key") && headers.contains_key("x-app"));
    headers.insert(HeaderName::from_static("x_custom_user"), "admin".parse().unwrap());
    strip_identity_twins(&mut headers, |probe| {
        probe.remove("x-custom-user");
    });
    assert!(!headers.contains_key("x_custom_user") && headers.contains_key("api_key"));
}
