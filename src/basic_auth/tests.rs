mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_headers_and_injection() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            HeaderValue::from_static("Basic dXNlcjpwYXNz"),
        );
        assert_eq!(credentials(&h).unwrap().0, "user");
        h.append(
            "authorization",
            HeaderValue::from_static("Basic dXNlcjpwYXNz"),
        );
        assert!(credentials(&h).is_none());
        assert!(Settings {
            realm: "bad\r\nheader".into(),
            ..Default::default()
        }
        .compile()
        .is_err());
        assert!(Settings {
            enabled: true,
            ..Default::default()
        }
        .compile()
        .is_err());
    }
    #[tokio::test]
    async fn validates_and_strips_or_forwards_only_verified_credentials() {
        let hash = crate::auth::hash_password_offline("sufficiently-long-password".into())
            .await
            .unwrap();
        let mut settings = Settings {
            enabled: true,
            users: vec![User {
                username: "alice".into(),
                password_hash: hash,
            }],
            ..Default::default()
        };
        for forward in [false, true] {
            settings.forward_credentials = forward;
            let auth = settings.compile().unwrap().unwrap();
            let mut h = HeaderMap::new();
            let raw = HeaderValue::from_str(&format!(
                "Basic {}",
                STANDARD.encode("alice:sufficiently-long-password")
            ))
            .unwrap();
            h.insert("authorization", raw.clone());
            h.insert("remote-user", HeaderValue::from_static("spoof"));
            let verified = auth
                .authorize(
                    &mut h,
                    true,
                    "127.0.0.1".parse().unwrap(),
                    Arc::new(Semaphore::new(2)),
                    &Limits::default(),
                )
                .await
                .unwrap();
            assert!(!h.contains_key("authorization"));
            auth.apply_upstream(&mut h, verified);
            assert_eq!(h.get("authorization"), forward.then_some(&raw));
            assert!(!h.contains_key("remote-user"));
        }
    }
    #[tokio::test]
    async fn concurrent_browser_assets_wait_instead_of_failing_with_503() {
        let password = "sufficiently-long-password";
        let hash = crate::auth::hash_password_offline(password.into()).await.unwrap();
        let auth = Settings {
            enabled: true,
            users: vec![User { username: "alice".into(), password_hash: hash }],
            ..Default::default()
        }.compile().unwrap().unwrap();
        let raw = HeaderValue::from_str(&format!(
            "Basic {}", STANDARD.encode(format!("alice:{password}"))
        )).unwrap();
        let headers = {
            let mut h = HeaderMap::new();
            h.insert("authorization", raw);
            h
        };
        let (mut h1, mut h2, mut h3, mut h4) =
            (headers.clone(), headers.clone(), headers.clone(), headers);
        let workers = Arc::new(Semaphore::new(1));
        let limits = Limits::default();
        let ip = "127.0.0.1".parse().unwrap();
        let (a, b, c, d) = tokio::join!(
            auth.authorize(&mut h1, true, ip, workers.clone(), &limits),
            auth.authorize(&mut h2, true, ip, workers.clone(), &limits),
            auth.authorize(&mut h3, true, ip, workers.clone(), &limits),
            auth.authorize(&mut h4, true, ip, workers.clone(), &limits),
        );
        assert!(a.is_ok() && b.is_ok() && c.is_ok() && d.is_ok(),
            "parallel authorized asset requests must wait for verification slots");
    }

    #[tokio::test]
    async fn basic_auth_waiting_queue_is_bounded_and_fails_closed() {
        let password = "sufficiently-long-password";
        let hash = crate::auth::hash_password_offline(password.into()).await.unwrap();
        let auth = Settings {
            enabled: true,
            users: vec![User { username: "alice".into(), password_hash: hash }],
            ..Default::default()
        }.compile().unwrap().unwrap();
        let _occupied = (0..MAX_WAITING_VERIFICATIONS)
            .map(|_| auth.waiting.clone().try_acquire_owned().unwrap())
            .collect::<Vec<_>>();
        let mut headers = HeaderMap::new();
        headers.insert("authorization", HeaderValue::from_str(&format!(
            "Basic {}", STANDARD.encode(format!("alice:{password}"))
        )).unwrap());
        let response = auth.authorize(
            &mut headers, true, "127.0.0.1".parse().unwrap(),
            Arc::new(Semaphore::new(2)), &Limits::default()
        ).await.err().expect("queue exhaustion must deny access");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers().get("retry-after").unwrap(), "1");
        assert!(!headers.contains_key("authorization"));
    }

    #[test]
    fn bounds_ip_limiter() {
        let limits = Limits::default();
        let ip = "127.0.0.1".parse().unwrap();
        for _ in 0..10 {
            limits.failed(ip);
        }
        assert!(limits.blocked(ip));
        assert!(!limits.blocked("127.0.0.2".parse().unwrap()));
    }
}
