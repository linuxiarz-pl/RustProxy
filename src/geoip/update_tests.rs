mod tests {
    use super::*;

    #[test]
    fn defaults_use_direct_csv_sources_without_mandatory_checksums() {
        let settings = UpdateSettings::default();
        assert!(settings.enabled);
        assert_eq!(settings.format, crate::geoip::DatabaseFormat::CsvPair);
        assert_eq!(settings.ipv4_url, DEFAULT_IPV4_URL);
        assert_eq!(settings.ipv6_url, DEFAULT_IPV6_URL);
        assert!(settings.ipv4_checksum_url.is_none());
        assert!(settings.ipv6_checksum_url.is_none());
        assert_eq!(settings.mmdb_url, DEFAULT_MMDB_URL);
        assert!(settings.mmdb_checksum_url.is_none());
        assert_eq!(settings.max_bytes, 256 * 1024 * 1024);
        assert_eq!(settings.interval_seconds, 24 * 60 * 60);
    }

    #[test]
    fn settings_require_https_and_safe_bounds() {
        let mut settings = UpdateSettings {
            ipv4_url: "http://example.invalid/db.csv".into(),
            ..Default::default()
        };
        assert!(settings.validate().is_err());
        let mut settings = UpdateSettings {
            interval_seconds: 59,
            ..Default::default()
        };
        assert!(settings.validate().is_err());
        let mut settings = UpdateSettings {
            max_bytes: DEFAULT_MAX_BYTES + 1,
            ..Default::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn local_mmdb_can_disable_downloader_and_leave_url_empty() {
        let mut settings = UpdateSettings {
            enabled: false,
            format: crate::geoip::DatabaseFormat::Mmdb,
            mmdb_url: String::new(),
            ..UpdateSettings::default()
        };
        settings.validate().unwrap();
        assert!(settings.mmdb_url.is_empty());
    }

    #[test]
    fn enabled_mmdb_requires_a_direct_url() {
        let mut settings = UpdateSettings {
            enabled: true,
            format: crate::geoip::DatabaseFormat::Mmdb,
            mmdb_url: String::new(),
            ..UpdateSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn legacy_default_checksum_configuration_migrates_to_checksum_optional_defaults() {
        let mut settings = UpdateSettings {
            release_url: Some(LEGACY_RELEASE_URL.into()),
            checksum_url: Some(LEGACY_CHECKSUM_URL.into()),
            ..UpdateSettings::default()
        };
        settings.validate().unwrap();
        assert_eq!(settings.ipv4_url, DEFAULT_IPV4_URL);
        assert_eq!(settings.ipv6_url, DEFAULT_IPV6_URL);
        assert!(settings.ipv4_checksum_url.is_none());
        assert!(settings.ipv6_checksum_url.is_none());
        assert!(settings.release_url.is_none());
        assert!(settings.checksum_url.is_none());
    }

    #[test]
    fn publishing_a_downloaded_database_hot_swaps_future_geoip_lookups() {
        let directory = tempfile::tempdir().unwrap();
        let ipv4 = directory.path().join("user-country-ipv4.csv");
        let ipv6 = directory.path().join("user-country-ipv6.csv");
        std::fs::write(&ipv4, "192.0.2.0,192.0.2.255,PL\n").unwrap();
        std::fs::write(&ipv6, "2001:db8::,2001:db8::ffff,PL\n").unwrap();
        let slot = arc_swap::ArcSwap::from_pointee(
            crate::geoip::Database::load_format(
                directory.path(),
                crate::geoip::DatabaseFormat::CsvPair,
            )
            .unwrap(),
        );
        let previous = slot.load_full();
        assert_eq!(
            slot.load().country("192.0.2.7".parse().unwrap()).as_deref(),
            Some("PL")
        );

        std::fs::write(&ipv4, "192.0.2.0,192.0.2.255,DE\n").unwrap();
        std::fs::write(&ipv6, "2001:db8::,2001:db8::ffff,DE\n").unwrap();
        publish_database(
            &slot,
            crate::geoip::Database::load_format(
                directory.path(),
                crate::geoip::DatabaseFormat::CsvPair,
            )
            .unwrap(),
        );

        assert_eq!(
            slot.load().country("192.0.2.7".parse().unwrap()).as_deref(),
            Some("DE")
        );
        assert_eq!(
            previous.country("192.0.2.7".parse().unwrap()).as_deref(),
            Some("PL")
        );
    }
}
