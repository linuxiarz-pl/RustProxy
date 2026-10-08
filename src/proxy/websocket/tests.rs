mod tests {
    use super::*;
    use axum::body::Body;
    fn request() -> Request {
        Request::builder()
            .method("GET")
            .version(Version::HTTP_11)
            .header("upgrade", "websocket")
            .header("connection", "Upgrade")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(Body::empty())
            .unwrap()
    }
    fn h3_request() -> Request {
        let mut request = Request::builder()
            .method(Method::CONNECT)
            .version(Version::HTTP_3)
            .uri("https://example.test/socket")
            .header("sec-websocket-version", "13")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(
            "websocket"
                .parse::<h3::ext::Protocol>()
                .unwrap_or_else(|_| panic!("static websocket H3 protocol token must parse")),
        );
        request
    }
    fn h2_request() -> Request {
        let mut request = Request::builder()
            .method(Method::CONNECT)
            .version(Version::HTTP_2)
            .uri("https://example.test/socket")
            .header("sec-websocket-version", "13")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(hyper::ext::Protocol::from_static("websocket"));
        request
    }
    #[test]
    fn rfc_handshake_vector() {
        let handshake = validate(&request()).unwrap();
        assert_eq!(handshake.accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }
    #[test]
    fn rfc9220_bootstrap_uses_extended_connect_without_h1_proof_headers() {
        let request = h3_request();
        let handshake = validate_h3(&request).unwrap();
        assert!(handshake.h3());
        let key = handshake.upstream_key().expect("backend nonce");
        assert_eq!(STANDARD.decode(key).unwrap().len(), 16);
        assert!(!request.headers().contains_key("connection"));
        assert!(!request.headers().contains_key("upgrade"));
        assert!(!request.headers().contains_key("sec-websocket-key"));
        assert!(!request.headers().contains_key("sec-websocket-accept"));

        let mut backend = HeaderMap::new();
        backend.insert("connection", "Upgrade".parse().unwrap());
        backend.insert("upgrade", "websocket".parse().unwrap());
        backend.insert("sec-websocket-accept", accept_for_key(key).parse().unwrap());
        assert!(validate_response(&backend, &handshake, false).is_ok());
    }
    #[test]
    fn rfc8441_h2_bootstrap_uses_extended_connect_without_h1_proof_headers() {
        let request = h2_request();
        let handshake = validate_h2(&request).unwrap();
        assert!(handshake.h2());
        assert!(!handshake.h1());
        let key = handshake.upstream_key().expect("HTTP/1 bridge nonce");
        assert_eq!(STANDARD.decode(key).unwrap().len(), 16);
        assert!(!request.headers().contains_key("connection"));
        assert!(!request.headers().contains_key("upgrade"));
        assert!(!request.headers().contains_key("sec-websocket-key"));

        let mut h2_response = HeaderMap::new();
        h2_response.insert("sec-websocket-protocol", "chat".parse().unwrap());
        assert!(validate_h2_response(&h2_response, &handshake).is_err());
    }
    #[test]
    fn rfc8441_h2_response_rejects_h1_framing_fields() {
        let handshake = validate_h2(&h2_request()).unwrap();
        for (name, value) in [
            ("connection", "close"),
            ("upgrade", "websocket"),
            ("content-length", "0"),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
            assert!(
                validate_h2_response(&headers, &handshake).is_err(),
                "accepted forbidden response {name}"
            );
        }
    }

    #[test]
    fn tunnel_transport_metrics_classify_frontend_protocol() {
        assert!(matches!(
            TunnelTransport::from_protocol("h1-upgrade"),
            TunnelTransport::H1
        ));
        assert!(matches!(
            TunnelTransport::from_protocol("h2-rfc8441-h1-upstream"),
            TunnelTransport::H2
        ));
        assert!(matches!(
            TunnelTransport::from_protocol("h2-rfc8441-h2-upstream"),
            TunnelTransport::H2
        ));
        assert!(matches!(
            TunnelTransport::from_protocol("h3-rfc9220"),
            TunnelTransport::H3
        ));
    }

    #[test]
    fn rfc8441_h2_rejects_h1_only_fields_and_wrong_protocol() {
        for (name, value) in [
            ("connection", "Upgrade"),
            ("upgrade", "websocket"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("sec-websocket-accept", "ignored"),
            ("content-length", "0"),
            ("transfer-encoding", "chunked"),
        ] {
            let mut request = h2_request();
            request.headers_mut().insert(
                http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
            assert!(validate_h2(&request).is_err(), "accepted forbidden {name}");
        }
        let mut request = h2_request();
        request
            .extensions_mut()
            .insert(hyper::ext::Protocol::from_static("connect-udp"));
        assert!(validate_h2(&request).is_err());
    }
    #[test]
    fn rfc9220_rejects_h1_only_fields_and_non_websocket_protocols() {
        for (name, value) in [
            ("connection", "Upgrade"),
            ("upgrade", "websocket"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("sec-websocket-accept", "ignored"),
            ("content-length", "0"),
            ("transfer-encoding", "chunked"),
        ] {
            let mut request = h3_request();
            request.headers_mut().insert(
                http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
            assert!(validate_h3(&request).is_err(), "accepted forbidden {name}");
        }
        let mut request = h3_request();
        request.extensions_mut().insert(
            "connect-udp"
                .parse::<h3::ext::Protocol>()
                .unwrap_or_else(|_| panic!("static connect-udp H3 protocol token must parse")),
        );
        assert!(validate_h3(&request).is_err());
    }
    #[test]
    fn malformed_or_body_bearing_upgrade_fails() {
        let mut req = request();
        req.headers_mut()
            .insert("content-length", "1".parse().unwrap());
        assert!(validate(&req).is_err());
        let mut req = request();
        req.headers_mut()
            .insert("sec-websocket-key", "invalid".parse().unwrap());
        assert!(validate(&req).is_err());
        let mut req = request();
        *req.version_mut() = Version::HTTP_2;
        assert!(validate(&req).is_err());
    }
    #[test]
    fn legacy_upstream_response_accepts_old_101_syntax_but_keeps_accept_proof_strict() {
        let expected = validate(&request()).unwrap();
        let mut headers = HeaderMap::new();
        headers.append("upgrade", "websocket".parse().unwrap());
        headers.append("upgrade", "WebSocket".parse().unwrap());
        headers.insert("content-length", "0".parse().unwrap());
        headers.insert("transfer-encoding", "chunked".parse().unwrap());
        headers.insert("sec-websocket-accept", expected.accept.parse().unwrap());
        assert!(validate_response(&headers, &expected, false).is_err());
        assert!(validate_response(&headers, &expected, true).is_ok());

        headers.insert("content-length", "1".parse().unwrap());
        assert!(validate_response(&headers, &expected, true).is_err());
        headers.insert("content-length", "0".parse().unwrap());
        headers.insert("sec-websocket-accept", "wrong".parse().unwrap());
        assert!(validate_response(&headers, &expected, true).is_err());
    }

    #[test]
    fn strict_upstream_101_body_framing_matrix() {
        let expected = validate(&request()).unwrap();
        let base = || {
            let mut headers = HeaderMap::new();
            headers.insert("connection", "Upgrade".parse().unwrap());
            headers.insert("upgrade", "websocket".parse().unwrap());
            headers.insert("sec-websocket-accept", expected.accept.parse().unwrap());
            headers
        };

        assert!(validate_response(&base(), &expected, false).is_ok());
        let mut content_length_zero = base();
        content_length_zero.insert("content-length", "0".parse().unwrap());
        assert!(validate_response(&content_length_zero, &expected, false).is_ok());
        let mut content_length_body = base();
        content_length_body.insert("content-length", "1".parse().unwrap());
        assert!(validate_response(&content_length_body, &expected, false).is_err());
        let mut transfer_encoding = base();
        transfer_encoding.insert("transfer-encoding", "chunked".parse().unwrap());
        assert!(validate_response(&transfer_encoding, &expected, false).is_err());
    }

    #[test]
    fn normal_tcp_close_is_not_a_websocket_proxy_error() {
        for kind in [
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::NotConnected,
        ] {
            assert!(benign_tunnel_close(&io::Error::new(kind, "closed")));
        }
        assert!(!benign_tunnel_close(&io::Error::new(
            io::ErrorKind::TimedOut,
            "idle timeout"
        )));
    }
    #[test]
    fn upstream_cannot_select_unoffered_protocol() {
        let expected = validate(&request()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("connection", "Upgrade".parse().unwrap());
        headers.insert("upgrade", "websocket".parse().unwrap());
        headers.insert("sec-websocket-accept", expected.accept.parse().unwrap());
        assert!(validate_response(&headers, &expected, false).is_ok());
        headers.insert("sec-websocket-protocol", "unoffered".parse().unwrap());
        assert!(validate_response(&headers, &expected, false).is_err());
    }
}
