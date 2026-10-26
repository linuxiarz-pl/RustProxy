mod http_invalidation_request_tests {
    use super::*;

    fn request(method: &str, target: &str) -> Request {
        Request::builder()
            .method(method)
            .uri(target)
            .body(Body::empty())
            .unwrap()
    }

    fn parse(
        method: &str,
        host: &str,
        scheme: &str,
        request: &Request,
    ) -> Result<crate::cache::InvalidationRequest, &'static str> {
        cache_http_invalidation_request(
            &Method::from_bytes(method.as_bytes()).unwrap(),
            host,
            "frontend-1",
            scheme,
            request,
        )
    }

    #[test]
    fn exact_purge_and_prefix_ban_are_scoped_to_current_host_vhost_and_scheme() {
        let purge = request("PURGE", "/a?v=1");
        let parsed = parse("PURGE", "a.example", "https", &purge).unwrap();
        assert_eq!(parsed.selector, crate::cache::InvalidationSelector::Exact);
        assert_eq!(parsed.host.as_deref(), Some("a.example"));
        assert_eq!(parsed.vhost.as_deref(), Some("frontend-1"));
        assert_eq!(parsed.value, "https://a.example/a?v=1");

        let ban = parse("BAN", "a.example", "http", &request("BAN", "/assets/")).unwrap();
        assert_eq!(ban.selector, crate::cache::InvalidationSelector::Prefix);
        assert_eq!(ban.value, "http://a.example/assets/");
        let ipv6 = parse("PURGE", "2001:db8::1", "https", &purge).unwrap();
        assert_eq!(ipv6.value, "https://[2001:db8::1]/a?v=1");
        assert!(parse("BAN", "a.example", "ftp", &request("BAN", "/assets/")).is_err());
    }

    #[test]
    fn wide_ban_must_be_confirmed_and_ttl_is_bounded() {
        assert!(parse("BAN", "a.example", "https", &request("BAN", "/")).is_err());
        let mut wide = request("BAN", "/");
        wide.headers_mut()
            .insert("x-rustproxy-confirm-wide", "1".parse().unwrap());
        assert!(
            parse("BAN", "a.example", "https", &wide)
                .unwrap()
                .confirm_wide
        );
        let mut ttl = request("BAN", "/foo");
        ttl.headers_mut()
            .insert("x-rustproxy-ban-ttl", "604801".parse().unwrap());
        assert!(parse("BAN", "a.example", "https", &ttl).is_err());
        ttl.headers_mut()
            .insert("x-rustproxy-ban-ttl", "30".parse().unwrap());
        assert_eq!(
            parse("BAN", "a.example", "https", &ttl)
                .unwrap()
                .ttl_seconds,
            Some(30)
        );
        ttl.headers_mut()
            .append("x-rustproxy-ban-ttl", "60".parse().unwrap());
        assert!(parse("BAN", "a.example", "https", &ttl).is_err());
    }

    #[test]
    fn maintenance_rejects_bodies_and_ambiguous_or_unsupported_controls() {
        let mut body = request("PURGE", "/foo");
        body.headers_mut()
            .insert(http::header::CONTENT_LENGTH, "99".parse().unwrap());
        assert!(parse("PURGE", "a.example", "https", &body).is_err());
        body.headers_mut()
            .insert(http::header::CONTENT_LENGTH, "0".parse().unwrap());
        assert!(parse("PURGE", "a.example", "https", &body).is_ok());
        body.headers_mut()
            .append(http::header::CONTENT_LENGTH, "0".parse().unwrap());
        assert!(parse("PURGE", "a.example", "https", &body).is_err());
        let mut transfer = request("PURGE", "/foo");
        transfer
            .headers_mut()
            .insert(http::header::TRANSFER_ENCODING, "chunked".parse().unwrap());
        assert!(parse("PURGE", "a.example", "https", &transfer).is_err());
        let mut unexpected = request("PURGE", "/foo");
        unexpected
            .headers_mut()
            .insert("x-rustproxy-confirm-wide", "1".parse().unwrap());
        assert!(parse("PURGE", "a.example", "https", &unexpected).is_err());
        unexpected = request("BAN", "/foo");
        unexpected
            .headers_mut()
            .append("x-rustproxy-confirm-wide", "1".parse().unwrap());
        unexpected
            .headers_mut()
            .append("x-rustproxy-confirm-wide", "1".parse().unwrap());
        assert!(parse("BAN", "a.example", "https", &unexpected).is_err());
        assert!(parse(
            "PURGE",
            "a.example",
            "https",
            &request("PURGE", &format!("/{}", "a".repeat(4097)))
        )
        .is_err());
    }
}
