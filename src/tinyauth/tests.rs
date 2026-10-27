mod tests {
    use super::*;
    fn settings() -> Settings {
        Settings {
            enabled: true,
            url: "http://127.0.0.1:9300".into(),
            login_url: "https://auth.example/login".into(),
            allow_private: true,
            ..Default::default()
        }
    }
    fn compile_settings(settings: Settings) -> Compiled {
        settings
            .compile(
                &ValidationPolicy {
                    proxy_addr: "127.0.0.1:8080".parse().unwrap(),
                    admin_addr: "127.0.0.1:9090".parse().unwrap(),
                    tls_addr: None,
                    cert_dir: None,
                    data_dir: None,
                },
                &[],
            )
            .unwrap()
            .unwrap()
    }
    fn compiled() -> Compiled {
        compile_settings(settings())
    }
    fn request_context(incoming: &HeaderMap) -> forwarding::Context {
        forwarding::Settings::default()
            .compile()
            .unwrap()
            .context(
                incoming,
                "192.0.2.5:34567".parse().unwrap(),
                "10.0.0.1:443".parse().unwrap(),
                true,
                &"app.example:443".parse().unwrap(),
                &"/private?next=%2Fhome".parse().unwrap(),
            )
            .unwrap()
    }
    #[test]
    fn origin_adds_nginx_endpoint() {
        assert_eq!(
            compiled().uri.to_string(),
            "http://127.0.0.1:9300/api/auth/nginx"
        );
    }
    #[test]
    fn nginx_auth_context_has_no_conflicting_forward_auth_headers() {
        let context = request_context(&HeaderMap::new());
        let mut headers = HeaderMap::new();
        apply_nginx_auth_context(&mut headers, &Method::POST, &context).unwrap();

        assert_eq!(
            headers["x-original-url"],
            "https://app.example:443/private?next=%2Fhome"
        );
        assert_eq!(headers["x-original-method"], "POST");
        assert_eq!(headers["x-forwarded-for"], "192.0.2.5");
        assert_eq!(headers["x-real-ip"], "192.0.2.5");
        for name in [
            "x-forwarded-host",
            "x-forwarded-uri",
            "x-forwarded-proto",
            "x-forwarded-port",
            "forwarded",
        ] {
            assert!(!headers.contains_key(name), "{name}");
        }
    }
    #[test]
    fn nginx_auth_context_does_not_forward_spoofed_client_metadata() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("x-original-url", "https://evil.example/"),
            ("x-original-method", "DELETE"),
            ("x-forwarded-host", "evil.example"),
            ("x-forwarded-uri", "/admin"),
            ("x-forwarded-for", "203.0.113.1"),
            ("x-real-ip", "203.0.113.1"),
            ("forwarded", "for=203.0.113.1"),
        ] {
            headers.insert(name, value.parse().unwrap());
        }
        let context = request_context(&headers);
        apply_nginx_auth_context(&mut headers, &Method::GET, &context).unwrap();

        assert_eq!(
            headers["x-original-url"],
            "https://app.example:443/private?next=%2Fhome"
        );
        assert_eq!(headers["x-original-method"], "GET");
        assert_eq!(headers["x-forwarded-for"], "192.0.2.5");
        assert_eq!(headers["x-real-ip"], "192.0.2.5");
        assert!(!headers.contains_key("x-forwarded-host"));
        assert!(!headers.contains_key("x-forwarded-uri"));
        assert!(!headers.contains_key("forwarded"));
    }
    #[test]
    fn rejects_transport_header_injection_and_unsafe_urls() {
        for name in [
            "host",
            "authorization",
            "cookie",
            "content-length",
            "x-forwarded-for",
            "x-real-ip",
        ] {
            let mut s = settings();
            s.response_headers = vec![name.into()];
            assert!(s.validate().is_err(), "{name}");
        }
        let mut s = settings();
        s.url = "http://user:secret@host/".into();
        assert!(s.validate().is_err());
        s = settings();
        s.login_url = "http://auth.example/login".into();
        assert!(s.validate().is_err());
    }
    #[test]
    fn redirect_preserves_original_query_as_one_encoded_parameter() {
        let c = compiled();
        let location = c
            .redirect(None, "https://app.example/a?x=1&next=%2Fa", true)
            .unwrap();
        let url = Url::parse(location.to_str().unwrap()).unwrap();
        assert_eq!(
            url.query_pairs()
                .find(|(k, _)| k == "redirect_uri")
                .unwrap()
                .1,
            "https://app.example/a?x=1&next=%2Fa"
        );
    }
    #[test]
    fn provider_redirects_are_restricted_to_configured_login_origin() {
        let c = compiled();
        for value in [
            "https://evil.example/",
            "//evil.example/",
            "javascript:alert(1)",
            "https://auth.example@evil.example/",
        ] {
            assert!(c
                .redirect(Some(&value.parse().unwrap()), "https://app.example/", false)
                .is_none());
        }
        assert_eq!(
            c.redirect(Some(&"/unauthorized".parse().unwrap()), "", false)
                .unwrap(),
            "https://auth.example/unauthorized"
        );
    }
    #[test]
    fn identity_removes_unselected_remote_headers_too() {
        let c = compiled();
        let mut h = HeaderMap::new();
        for name in [
            "remote-user",
            "remote-email",
            "remote-groups",
            "remote-name",
        ] {
            h.insert(name, "forged".parse().unwrap());
        }
        c.strip_identity(&mut h);
        assert!(h.is_empty());
    }
    #[test]
    fn same_port_different_remote_auth_is_allowed_but_self_loop_is_not() {
        let mut s = settings();
        s.url = "http://127.0.0.1:8080".into();
        assert!(s
            .compile(
                &ValidationPolicy {
                    proxy_addr: "127.0.0.1:8080".parse().unwrap(),
                    admin_addr: "127.0.0.1:9090".parse().unwrap(),
                    tls_addr: None,
                    cert_dir: None,
                    data_dir: None,
                },
                &[]
            )
            .is_err());
    }

    #[tokio::test]
    async fn tinyauth_gateway_pages_are_distinct_and_fail_closed() {
        use http_body_util::BodyExt;

        for (kind, status, text) in [
            (
                GatewayFailure::Connection,
                StatusCode::BAD_GATEWAY,
                "Tinyauth connection error",
            ),
            (
                GatewayFailure::Verification,
                StatusCode::BAD_GATEWAY,
                "Tinyauth verification error",
            ),
            (
                GatewayFailure::Timeout,
                StatusCode::GATEWAY_TIMEOUT,
                "Tinyauth timeout",
            ),
        ] {
            let response = auth_provider::gateway_failure("Tinyauth", kind);
            assert_eq!(response.status(), status);
            assert_eq!(
                response.headers()["content-type"],
                "text/html; charset=utf-8"
            );
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            assert!(response
                .extensions()
                .get::<auth_provider::AuthenticationResponse>()
                .is_some());
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let html = std::str::from_utf8(&body).unwrap();
            assert!(html.contains(text));
            assert!(html.contains("Access") && html.contains("protected"));
            assert!(html.contains("<style>"));
            assert!(!html.contains("<script") && !html.contains("href=\"http"));
            assert!(!html.contains("127.0.0.1") && !html.contains("/api/auth/nginx"));
        }
    }

    #[tokio::test]
    async fn unreachable_tinyauth_returns_branded_connection_error() {
        use http_body_util::BodyExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let mut config = settings();
        config.url = format!("http://{address}");
        config.connect_timeout_seconds = 1;
        config.timeout_seconds = 2;
        let auth = compile_settings(config);
        let headers = HeaderMap::new();
        let response = auth
            .authorize(
                &headers,
                &Method::GET,
                &request_context(&headers),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let html = std::str::from_utf8(&body).unwrap();
        assert!(html.contains("Tinyauth connection error"));
        assert!(!html.contains(&address.to_string()));
    }

    #[tokio::test]
    async fn unresponsive_tinyauth_returns_branded_timeout() {
        use http_body_util::BodyExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = settings();
        config.url = format!("http://{}", listener.local_addr().unwrap());
        config.connect_timeout_seconds = 1;
        config.timeout_seconds = 1;
        let auth = compile_settings(config);
        let headers = HeaderMap::new();
        let response = auth
            .authorize(
                &headers,
                &Method::GET,
                &request_context(&headers),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        assert!(
            std::str::from_utf8(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap()
                .contains("Tinyauth timeout")
        );
        drop(listener);
    }

    #[tokio::test]
    async fn tinyauth_http_503_is_not_misdiagnosed_as_connection_error() {
        use http_body_util::BodyExt;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = settings();
        config.url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let read = socket.read(&mut request).await.unwrap();
            assert!(read > 0, "auth request must be sent to Tinyauth");
            socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        });
        let auth = compile_settings(config);
        let headers = HeaderMap::new();
        let response = auth
            .authorize(
                &headers,
                &Method::GET,
                &request_context(&headers),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap_err();
        server.await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(std::str::from_utf8(&body)
            .unwrap()
            .contains("Tinyauth verification error"));
    }
}
