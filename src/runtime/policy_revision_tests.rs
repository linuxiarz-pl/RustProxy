mod policy_revision_tests {
    use super::*;
    fn policy() -> crate::policy::Settings {
        serde_json::from_value(
            serde_json::json!({"rules":[{"id":"representation", "stage":"backend_response",
            "actions":[{"type":"set_header","name":"Vary","value":"Accept-Language"}]}]}),
        )
        .unwrap()
    }
    #[test]
    fn policy_reload_invalidates_the_affected_cache_scope() {
        let base = config::demo_config("127.0.0.1:9000".parse().unwrap());
        let mut global = base.clone();
        global.policy = policy();
        assert_ne!(cache_revision(&base), cache_revision(&global));
        let mut local = base.clone();
        local.vhosts[0].policy = policy();
        assert_eq!(cache_revision(&base), cache_revision(&local));
        assert_ne!(
            vhost_cache_revision(&base.vhosts[0]),
            vhost_cache_revision(&local.vhosts[0])
        );
        let mut location = base.clone();
        location.vhosts[0].routes[0].policy = policy();
        assert_ne!(
            vhost_cache_revision(&base.vhosts[0]),
            vhost_cache_revision(&location.vhosts[0])
        );
    }
}
