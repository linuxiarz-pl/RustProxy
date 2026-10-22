mod http2_tests {
    use axum::body::Body;
    use http::{Method, Request, Version};
    use super::{h2_protocol, validate_h2};

    fn extended_connect(protocol: &'static str) -> Request<Body> {
        let mut request = Request::builder()
            .method(Method::CONNECT)
            .version(Version::HTTP_2)
            .uri("https://example.test/socket")
            .header("sec-websocket-version", "13")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(hyper::ext::Protocol::from_static(protocol));
        request
    }


    #[test]
    fn rfc8441_extended_connect_is_recognized() {
        let request = extended_connect("websocket");
        assert_eq!(h2_protocol(&request), Some("websocket"));
        let handshake = validate_h2(&request).expect("valid RFC 8441 bootstrap");
        assert!(handshake.h2());
        assert!(handshake.upstream_key().is_some());
    }

    #[test]
    fn rfc8441_rejects_h1_upgrade_fields_and_other_protocols() {
        let mut request = extended_connect("websocket");
        request
            .headers_mut()
            .insert("upgrade", "websocket".parse().unwrap());
        assert!(validate_h2(&request).is_err());

        let request = extended_connect("connect-udp");
        assert!(validate_h2(&request).is_err());
    }
}
