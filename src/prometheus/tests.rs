mod tests {
    use super::*;
    #[test]
    fn secure_defaults_and_paths() {
        let mut settings = Settings::default();
        assert!(!settings.enabled);
        assert!(settings.include_traffic);
        settings.validate().unwrap();
        settings.enabled = true;
        settings.listen = "0.0.0.0:9191".parse().unwrap();
        // With generated tokens validation permits remote binds; without a
        // configured credential the exporter itself returns 401, never 200.
        assert!(settings.validate().is_ok());
        settings.bearer_token_env = Some("RUST_PROXY_METRICS_TOKEN".into());
        settings.validate().unwrap();
        settings.bearer_token_env = None;
        settings.allow_trusted_network_without_token = true;
        settings.allowed_cidrs = vec!["10.20.30.0/24".into()];
        settings.validate().unwrap();
        settings.allowed_cidrs = vec!["0.0.0.0/0".into()];
        assert!(settings.validate().is_err());
        settings.allowed_cidrs = vec!["10.20.30.0/24".into()];
        for path in [
            "metrics",
            "/metrics?secret=x",
            "/../metrics",
            "/m\nTYPE fake gauge",
        ] {
            settings.path = path.into();
            assert!(settings.validate().is_err());
        }
    }
    #[test]
    fn traffic_labels_are_bounded() {
        assert!(safe_country("PL"));
        assert!(!safe_country("pl"));
        assert!(!safe_country("POL"));
        assert!(safe_traffic_state(
            "web_server",
            &["web_server", "reverse_proxy"]
        ));
        assert!(!safe_traffic_state(
            "attacker-value",
            &["web_server", "reverse_proxy"]
        ));
    }

    #[test]
    fn escaping_and_grouping() {
        assert_eq!(escaped("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        let mut f = Families::default();
        f.add("x", "gauge", "Test.", "a=\"1\"", 1);
        f.add("x", "gauge", "Test.", "a=\"2\"", 2);
        let mut text = String::new();
        f.finish(&mut text);
        assert_eq!(text.matches("# TYPE x").count(), 1);
        assert!(text.ends_with('\n'));
    }
}
