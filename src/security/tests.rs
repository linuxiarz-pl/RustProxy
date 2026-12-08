mod tests {
    use super::*;
    #[test]
    fn hsts_is_tls_only_and_preload_is_explicit() {
        let mut s = SecurityHeaders::default();
        s.hsts.enabled = true;
        let c = s.compile().unwrap();
        let mut h = HeaderMap::new();
        c.apply(&mut h, true);
        assert_eq!(h["strict-transport-security"], "max-age=31536000");
        c.apply(&mut h, false);
        assert!(!h.contains_key("strict-transport-security"));
        s.hsts.preload = true;
        assert!(s.compile().is_err());
        s.hsts.include_subdomains = true;
        assert!(s.compile().is_ok());
        s.hsts.max_age_seconds = 0;
        assert!(s.compile().is_err());
        s.hsts.preload = false;
        assert!(s.compile().is_ok());
    }
    #[test]
    fn per_vhost_hsts_override_inherits_enables_and_disables() {
        let mut global = SecurityHeaders::default();
        global.hsts.enabled = true;
        global.hsts.max_age_seconds = 31_536_000;
        let mut response = HeaderMap::new();
        global.compile().unwrap().apply(&mut response, true);

        let mut local = SecurityHeaders::default();
        local.compile().unwrap().apply(&mut response, true);
        assert_eq!(response["strict-transport-security"], "max-age=31536000");

        local.hsts.enabled = true;
        local.hsts.max_age_seconds = 15_552_000;
        local.compile().unwrap().apply(&mut response, true);
        assert_eq!(response["strict-transport-security"], "max-age=15552000");

        local.hsts.enabled = false;
        local.hsts_override = true;
        local.compile().unwrap().apply(&mut response, true);
        assert!(!response.contains_key("strict-transport-security"));
        assert_eq!(serde_json::to_value(&local).unwrap()["hsts_override"], true);

        local.hsts_override = false;
        let value = serde_json::to_value(&local).unwrap();
        assert!(value.get("hsts_override").is_none());
        let legacy: SecurityHeaders = serde_json::from_value(value).unwrap();
        assert!(!legacy.hsts_override);
    }

    #[test]
    fn rejects_response_splitting() {
        let s = SecurityHeaders {
            content_security_policy: Some("x\r\ninjected: yes".into()),
            ..Default::default()
        };
        assert!(s.compile().is_err());
    }
}
