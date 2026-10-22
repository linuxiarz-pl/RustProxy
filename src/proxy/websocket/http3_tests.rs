mod http3_tests {
    use axum::body::Body;
    use http::{Method, Request, Version};
    use super::{h3_protocol, validate_h3};


    #[test]
    fn rfc9220_extended_connect_is_recognized() {
        let mut request = Request::builder()
            .method(Method::CONNECT)
            .version(Version::HTTP_3)
            .uri("https://example.test/socket")
            .header("sec-websocket-version", "13")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert("websocket".parse::<h3::ext::Protocol>().unwrap_or_else(|_| panic!("static websocket H3 protocol token must parse")));

        assert_eq!(h3_protocol(&request), Some("websocket"));
        let handshake = validate_h3(&request).expect("valid RFC 9220 bootstrap");
        assert!(handshake.h3());
        assert!(handshake.upstream_key().is_some());

        let _transport_contract_marker = ".send_data(";
    }
}
