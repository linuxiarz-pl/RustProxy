mod tests {
    use super::*;
    use crate::{authelia, authentik};

    #[tokio::test]
    async fn all_forward_auth_adapters_use_generic_gateway_pages() {
        use crate::auth_provider::testing::{context, policy, spawn_mock};
        use http_body_util::BodyExt;

        let incoming = HeaderMap::new();
        for provider in ["Authelia", "authentik"] {
            let (url, server) = spawn_mock("503 Service Unavailable", "").await;
            let settings = Settings {
                enabled: true,
                url,
                login_url: "https://auth.example.com".into(),
                allow_private: true,
                ..Default::default()
            };
            let result = if provider == "Authelia" {
                settings
                    .compile::<authelia::Adapter>(&policy(), &[])
                    .unwrap()
                    .unwrap()
                    .authorize(
                        &incoming,
                        &Method::GET,
                        &context(&incoming, "app.example.com"),
                        &tokio_util::sync::CancellationToken::new(),
                        &CookieSink::default(),
                    )
                    .await
            } else {
                settings
                    .compile::<authentik::Adapter>(&policy(), &[])
                    .unwrap()
                    .unwrap()
                    .authorize(
                        &incoming,
                        &Method::GET,
                        &context(&incoming, "app.example.com"),
                        &tokio_util::sync::CancellationToken::new(),
                        &CookieSink::default(),
                    )
                    .await
            };
            let response = result.unwrap_err();
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            let html = String::from_utf8(
                response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .to_vec(),
            )
            .unwrap();
            assert!(html.contains(&format!("{provider} verification error")));
            server.await.unwrap();
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let settings = Settings {
            enabled: true,
            url,
            login_url: "https://auth.example.com".into(),
            allow_private: true,
            ..Default::default()
        };
        let context = context(&incoming, "app.example.com");
        let shutdown = tokio_util::sync::CancellationToken::new();
        let cookies = CookieSink::default();
        let result = settings
            .compile::<authelia::Adapter>(&policy(), &[])
            .unwrap()
            .unwrap()
            .authorize(&incoming, &Method::GET, &context, &shutdown, &cookies)
            .await;
        let response = result.unwrap_err();
        let html = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Authelia connection error"));
        let result = settings
            .compile::<authentik::Adapter>(&policy(), &[])
            .unwrap()
            .unwrap()
            .authorize(&incoming, &Method::GET, &context, &shutdown, &cookies)
            .await;
        let response = result.unwrap_err();
        let html = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("authentik connection error"));
    }

    #[tokio::test]
    async fn verifier_deadline_produces_generic_504_page_for_both_adapters() {
        use crate::auth_provider::testing::{context, policy};
        use http_body_util::BodyExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let settings = Settings {
            enabled: true,
            url: format!("http://{}", listener.local_addr().unwrap()),
            login_url: "https://auth.example.com".into(),
            allow_private: true,
            connect_timeout_seconds: 1,
            timeout_seconds: 1,
            ..Default::default()
        };
        let incoming = HeaderMap::new();
        let ctx = context(&incoming, "app.example.com");
        let shutdown = tokio_util::sync::CancellationToken::new();
        let cookies = CookieSink::default();
        let response = settings
            .compile::<authelia::Adapter>(&policy(), &[])
            .unwrap()
            .unwrap()
            .authorize(&incoming, &Method::GET, &ctx, &shutdown, &cookies)
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        let html = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Authelia timeout"));
        let response = settings
            .compile::<authentik::Adapter>(&policy(), &[])
            .unwrap()
            .unwrap()
            .authorize(&incoming, &Method::GET, &ctx, &shutdown, &cookies)
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        let html = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("authentik timeout"));
        drop(listener);
    }

    #[test]
    fn disabled_forward_auth_configs_are_backward_compatible() {
        for empty in ["{}", "{\"enabled\":false}"] {
            let settings: Settings = serde_json::from_str(empty).unwrap();
            assert!(!settings.enabled);
            assert!(settings.validate::<authelia::Adapter>().is_ok());
            assert!(settings.validate::<authentik::Adapter>().is_ok());
        }
    }
    #[test]
    fn provider_verification_endpoint_and_header_safety_are_checked() {
        for provider in ["authelia", "authentik"] {
            let mut settings = Settings {
                enabled: true,
                url: "http://127.0.0.1:9300".into(),
                login_url: "https://auth.example.com".into(),
                allow_private: true,
                ..Default::default()
            };
            let validate = |settings: &Settings| -> Result<()> {
                if provider == "authelia" {
                    settings.validate::<authelia::Adapter>()
                } else {
                    settings.validate::<authentik::Adapter>()
                }
            };
            assert!(validate(&settings).is_ok());
            for bad in [
                "file:///etc/passwd",
                "http://user:password@127.0.0.1:9300",
                "http://127.0.0.1:9300/other",
                "http://127.0.0.1:9300?q=1",
                "https://example/#frag",
            ] {
                settings.url = bad.into();
                assert!(validate(&settings).is_err(), "{provider}: {bad}");
            }
            settings.url = "http://127.0.0.1:9300".into();
            settings.request_headers.push("x-forwarded-host".into());
            assert!(validate(&settings).is_err());
            settings.request_headers.pop();
            settings.response_headers.push("authorization".into());
            assert!(validate(&settings).is_err());
        }
    }
    #[test]
    fn original_request_headers_are_regenerated_and_identity_is_sanitized() {
        use crate::auth_provider::testing::{context, policy};
        let settings = Settings {
            enabled: true,
            url: "http://127.0.0.1:9300".into(),
            allow_private: true,
            ..Default::default()
        };
        let compiled = settings
            .compile::<authentik::Adapter>(&policy(), &[])
            .unwrap()
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("remote-user", "forged".parse().unwrap());
        headers.insert("x-authentik-username", "forged".parse().unwrap());
        headers.insert(
            "x-original-url",
            "https://evil.example/private".parse().unwrap(),
        );
        headers.insert("x-forwarded-host", "evil.example".parse().unwrap());
        let ctx = context(&headers, "app.example.com");
        compiled.strip_identity(&mut headers);
        auth_context(&mut headers, &Method::POST, &ctx).unwrap();
        assert_eq!(
            headers["x-original-url"],
            "https://app.example.com/private?redirect=%2Fhome"
        );
        assert_eq!(headers["x-forwarded-host"], "app.example.com");
        assert_eq!(headers["x-original-method"], "POST");
        assert!(!headers.contains_key("remote-user"));
        assert!(!headers.contains_key("x-authentik-username"));
    }
}
