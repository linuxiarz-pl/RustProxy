mod acme_tests {
    use super::*;
    #[test]
    fn staged_acme_pair_requires_matching_key_and_requested_sans() {
        let dir = tempfile::tempdir().unwrap();
        let cert =
            rcgen::generate_simple_self_signed(vec!["example.org".into(), "*.example.org".into()])
                .unwrap();
        store_pair(
            dir.path(),
            "acme-fixture",
            cert.cert.pem().as_bytes(),
            cert.signing_key.serialize_pem().as_bytes(),
        )
        .unwrap();
        let requested = vec!["example.org".into(), "*.example.org".into()];
        let item = validate_acme(
            dir.path(),
            "public".into(),
            "acme-fixture.pem".into(),
            "acme-fixture.key".into(),
            &requested,
        )
        .unwrap();
        assert_eq!(item.id, "public");
        assert!(item.hosts.is_empty());
        assert_eq!(item.covered_hosts, ["*.example.org", "example.org"]);
        assert!(validate_acme(
            dir.path(),
            "public".into(),
            "acme-fixture.pem".into(),
            "acme-fixture.key".into(),
            &["other.example.net".into()]
        )
        .is_err());
        assert!(validate_acme(
            dir.path(),
            "public".into(),
            "../acme-fixture.pem".into(),
            "acme-fixture.key".into(),
            &requested
        )
        .is_err());
        assert!(validate_acme(
            dir.path(),
            "public".into(),
            "acme-fixture.pem".into(),
            "acme-fixture.key".into(),
            &[]
        )
        .is_err());
    }

    #[test]
    fn acme_validation_has_no_rustproxy_domain_count_ceiling() {
        let dir = tempfile::tempdir().unwrap();
        let requested = (0..24)
            .map(|index| format!("acme-{index}.example.test"))
            .collect::<Vec<_>>();
        let cert = rcgen::generate_simple_self_signed(requested.clone()).unwrap();
        store_pair(
            dir.path(),
            "acme-many",
            cert.cert.pem().as_bytes(),
            cert.signing_key.serialize_pem().as_bytes(),
        )
        .unwrap();
        assert!(validate_acme(
            dir.path(),
            "many".into(),
            "acme-many.pem".into(),
            "acme-many.key".into(),
            &requested,
        )
        .is_ok());
    }
}
