#[test]
fn shared_php_fpm_profile_is_reused_and_detach_restores_local_configuration() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'ok';").unwrap();
    let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
    config.php_fpm_profiles.push(crate::web_server::PhpFpmProfile {
        id: "php-default".into(),
        name: "Default PHP pool".into(),
        php: crate::web_server::Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            ..Default::default()
        },
    });
    let service = crate::web_server::Service {
        id: "site-one".into(),
        name: "Site One".into(),
        document_root: tmp.path().to_path_buf(),
        php_profile_id: Some("php-default".into()),
        // Standalone settings remain distinct and disabled.
        php: crate::web_server::Php::default(),
        ..Default::default()
    };
    let mut second = service.clone();
    second.id = "site-two".into();
    second.name = "Site Two".into();
    config.web_services.extend([service, second]);
    config.vhosts[0].source = crate::vhost::Source::WebServer {
        web_service_id: "site-one".into(),
    };
    config.vhosts[0].routes.clear();
    config.vhosts[0].backends.clear();

    let snapshot = compile(config, 1, &policy()).unwrap();
    for id in ["site-one", "site-two"] {
        let compiled = snapshot.web_php_services.get(id).unwrap();
        assert!(compiled.php.is_some(), "{id} must use the shared FPM profile");
    }
    assert_eq!(snapshot.envelope.config.php_fpm_profiles.len(), 1);
    assert!(!snapshot.envelope.config.web_services[0].php.enabled);
    assert!(!snapshot.envelope.config.web_services[1].php.enabled);

    let serialized = serde_json::to_string(&snapshot.envelope.config).unwrap();
    let mut detached: Config = serde_json::from_str(&serialized).unwrap();
    detached.web_services[0].php_profile_id = None;
    let snapshot = compile(detached, 2, &policy()).unwrap();
    assert!(snapshot.web_php_services.get("site-one").unwrap().php.is_none());
    assert!(snapshot.web_php_services.get("site-two").unwrap().php.is_some());
}

#[test]
fn shared_php_fpm_profile_reference_and_duplicate_ids_are_rejected() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut config = demo_config("127.0.0.1:9000".parse().unwrap());
    config.web_services.push(crate::web_server::Service {
        id: "site".into(),
        name: "Site".into(),
        document_root: tmp.path().to_path_buf(),
        php_profile_id: Some("missing".into()),
        ..Default::default()
    });
    let err = compile(config.clone(), 1, &policy()).unwrap_err().to_string();
    assert!(err.contains("unknown PHP-FPM profile"), "{err}");
    config.web_services[0].php_profile_id = None;
    let profile = crate::web_server::PhpFpmProfile {
        id: "duplicate".into(),
        name: "Duplicate".into(),
        php: Default::default(),
    };
    config.php_fpm_profiles = vec![profile.clone(), profile];
    let err = compile(config, 1, &policy()).unwrap_err().to_string();
    assert!(err.contains("duplicate PHP-FPM profile"), "{err}");
}
