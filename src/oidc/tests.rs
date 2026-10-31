#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{self, KeyPair};

    fn enabled() -> Settings {
        Settings {
            enabled: true,
            issuer_url: "https://auth.example.com".into(),
            client_id: "rustproxy-app".into(),
            client_secret: "super-secret-client".into(),
            session_secret: "an-uncorrelated-high-entropy-session-secret-value".into(),
            redirect_url: "https://app.example.com/_rustproxy/oidc/callback".into(),
            ..Settings::default()
        }
    }

    #[test]
    fn off_by_default_and_issuer_may_be_on_unrelated_domain() {
        assert!(!Settings::default().enabled);
        let settings = enabled();
        assert!(settings.validate().is_ok());
        assert_eq!(
            https_url(&settings.issuer_url).unwrap().host_str(),
            Some("auth.example.com")
        );
        assert_eq!(
            https_url(&settings.redirect_url).unwrap().host_str(),
            Some("app.example.com")
        );
    }

    #[test]
    fn invalid_configuration_is_rejected() {
        let mut settings = enabled();
        settings.issuer_url = "http://auth.example.com".into();
        assert!(settings.validate().is_err());
        settings = enabled();
        settings.redirect_url = "https://app.example.com/other".into();
        assert!(settings.validate().is_err());
        settings = enabled();
        settings.client_secret.clear();
        assert!(settings.validate().is_err());
        settings = enabled();
        settings.session_secret = "short".into();
        assert!(settings.validate().is_err());
        settings = enabled();
        settings.scopes = "profile email".into();
        assert!(settings.validate().is_err());
        settings = enabled();
        settings.scopes = "openid \r\nuser".into();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn encrypted_cookies_are_authenticated_and_not_readable() {
        let secret = "session-secret-at-least-32-bytes-unique";
        let session = Session {
            subject: "a-stable-id".into(),
            username: "alice".into(),
            email: Some("alice@example.com".into()),
            name: None,
            groups: vec!["member".into()],
            expires: now().unwrap() + 3600,
        };
        let encoded = seal(secret, &session).unwrap();
        assert!(!encoded.contains("alice"));
        let opened: Session = open(secret, &encoded).unwrap();
        assert_eq!(opened.subject, "a-stable-id");
        assert!(open::<Session>("wrong-session-secret-at-least-32-bytes", &encoded).is_err());
        let mut corrupted = encoded.into_bytes();
        let last = corrupted.len() - 1;
        corrupted[last] = if corrupted[last] == b'A' { b'B' } else { b'A' };
        assert!(open::<Session>(secret, std::str::from_utf8(&corrupted).unwrap()).is_err());
        let header = cookie("__Host-rpoidc-test", "abc", 3600).unwrap();
        let text = header.to_str().unwrap();
        for expected in ["Path=/", "HttpOnly", "Secure", "SameSite=Lax"] {
            assert!(text.contains(expected));
        }
    }

    #[test]
    fn cookies_cannot_be_reused_across_oidc_clients_or_redirect_hosts() {
        let shared = "same-admin-configured-secret-for-multiple-applications";
        let a = scoped_secret(
            shared,
            "https://auth.example.com",
            "app1",
            "https://app1.example.org/_rustproxy/oidc/callback",
        );
        let b = scoped_secret(
            shared,
            "https://auth.example.com",
            "app2",
            "https://app2.example.org/_rustproxy/oidc/callback",
        );
        assert_ne!(a, b);
        let encrypted = seal(&a, &serde_json::json!({"sub": "alice"})).unwrap();
        assert!(open::<Value>(&b, &encrypted).is_err());
    }

    #[test]
    fn duplicate_cookies_cannot_override_a_valid_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "a=1; login=ok; login=malicious".parse().unwrap(),
        );
        assert!(cookie_value(&headers, "login").is_none());
        headers.insert(header::COOKIE, "a=1; login=ok".parse().unwrap());
        assert_eq!(cookie_value(&headers, "login"), Some("ok"));
    }

    #[test]
    fn userinfo_must_match_signed_subject_and_does_not_trust_unverified_email() {
        let mut claims = token::Claims {
            subject: "id-42".into(),
            username: "id-42".into(),
            email: None,
            name: None,
            groups: vec![],
        };
        assert!(token::merge_userinfo(
            &mut claims,
            &serde_json::json!({
                "sub":"other-user", "preferred_username":"admin"
            })
        )
        .is_err());
        assert_eq!(claims.username, "id-42");
        token::merge_userinfo(
            &mut claims,
            &serde_json::json!({
                "sub":"id-42", "preferred_username":"alice", "email":"alice@example.com",
                "email_verified":false, "groups":["users"]
            }),
        )
        .unwrap();
        assert_eq!(claims.username, "alice");
        assert_eq!(claims.email, None);
        assert_eq!(claims.groups, vec!["users".to_string()]);
    }

    #[test]
    fn id_token_signature_issuer_audience_nonce_and_expiry_are_checked() {
        let rng = SystemRandom::new();
        let pkcs8 = signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        let keypair = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8.as_ref(),
            &rng,
        )
        .unwrap();
        let public = keypair.public_key().as_ref();
        let jwks = serde_json::json!({ "keys": [{
            "kid":"key1", "kty":"EC", "use":"sig", "alg":"ES256", "crv":"P-256",
            "x": URL_SAFE_NO_PAD.encode(&public[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&public[33..65]),
        }] });
        let claims = serde_json::json!({
            "iss": "https://auth.example.com", "aud": "rustproxy", "sub": "id-42",
            "nonce": "session-nonce", "iat": now().unwrap() - 2, "exp": now().unwrap() + 100,
            "preferred_username": "alice", "email": "alice@example.com",
        });
        let header = serde_json::json!({"alg":"ES256","kid":"key1","typ":"JWT"});
        let token = |claims: &Value| {
            let data = format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap()),
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
            );
            let sig = keypair.sign(&rng, data.as_bytes()).unwrap();
            format!("{}.{}", data, URL_SAFE_NO_PAD.encode(sig.as_ref()))
        };
        let jwt = token(&claims);
        let verified = token::verify_id_token(
            &jwt,
            &jwks,
            "https://auth.example.com",
            "rustproxy",
            "session-nonce",
        )
        .unwrap();
        assert_eq!(verified.subject, "id-42");
        assert_eq!(verified.username, "alice");
        assert!(token::verify_id_token(
            &jwt,
            &jwks,
            "https://other.example.com",
            "rustproxy",
            "session-nonce"
        )
        .is_err());
        assert!(token::verify_id_token(
            &jwt,
            &jwks,
            "https://auth.example.com",
            "other-client",
            "session-nonce"
        )
        .is_err());
        assert!(token::verify_id_token(
            &jwt,
            &jwks,
            "https://auth.example.com",
            "rustproxy",
            "wrong-nonce"
        )
        .is_err());
        let mut expired = claims.clone();
        expired["exp"] = serde_json::json!(now().unwrap() - 1);
        assert!(token::verify_id_token(
            &token(&expired),
            &jwks,
            "https://auth.example.com",
            "rustproxy",
            "session-nonce"
        )
        .is_err());
        let mut wrong = claims.clone();
        wrong["sub"] = serde_json::json!("another-user");
        let forged_parts: Vec<_> = token(&wrong).split('.').map(str::to_string).collect();
        let modified = format!(
            "{}.{}.{}",
            forged_parts[0],
            forged_parts[1],
            jwt.split('.').next_back().unwrap()
        );
        assert!(token::verify_id_token(
            &modified,
            &jwks,
            "https://auth.example.com",
            "rustproxy",
            "session-nonce"
        )
        .is_err());
    }
}
