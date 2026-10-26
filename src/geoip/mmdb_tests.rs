#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> Vec<u8> {
        assert!(value.len() <= 28);
        let mut out = vec![0x40 | value.len() as u8];
        out.extend_from_slice(value.as_bytes());
        out
    }

    fn uint16(value: u8) -> [u8; 2] {
        [0xa1, value]
    }

    fn uint32(value: u8) -> [u8; 2] {
        [0xc1, value]
    }

    fn fixture_with_record(record: Vec<u8>) -> Vec<u8> {
        let mut bytes = vec![0, 0, 17, 0, 0, 17];
        bytes.extend_from_slice(&[0; 16]);
        bytes.extend(record);
        bytes.extend_from_slice(METADATA_MARKER);
        bytes.push(0xe5);
        bytes.extend(string("node_count"));
        bytes.extend(uint32(1));
        bytes.extend(string("record_size"));
        bytes.extend(uint16(24));
        bytes.extend(string("ip_version"));
        bytes.extend(uint16(4));
        bytes.extend(string("binary_format_major_version"));
        bytes.extend(uint16(2));
        bytes.extend(string("database_type"));
        bytes.extend(string("GeoLite2-Country"));
        bytes
    }

    fn fixture(country: &str) -> Vec<u8> {
        let mut record = vec![0xe1];
        record.extend(string("country"));
        record.push(0xe1);
        record.extend(string("iso_code"));
        record.extend(string(country));
        fixture_with_record(record)
    }

    fn sapics_fixture(country: &str) -> Vec<u8> {
        let mut record = vec![0xe1];
        record.extend(string("country_code"));
        record.extend(string(country));
        fixture_with_record(record)
    }

    #[test]
    fn reads_standard_country_iso_code_from_mmdb() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("country.mmdb");
        std::fs::write(&path, fixture("PL")).unwrap();
        let database = Database::load(&path, 1024 * 1024).unwrap();
        assert_eq!(database.database_type(), "GeoLite2-Country");
        assert_eq!(
            database.country("192.0.2.1".parse().unwrap()).as_deref(),
            Some("PL")
        );
        assert!(database.country("2001:db8::1".parse().unwrap()).is_none());
    }

    #[test]
    fn reads_sapics_country_code_from_mmdb() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("country.mmdb");
        std::fs::write(&path, sapics_fixture("DE")).unwrap();
        let database = Database::load(&path, 1024 * 1024).unwrap();
        assert_eq!(
            database.country("198.51.100.8".parse().unwrap()).as_deref(),
            Some("DE")
        );
    }

    #[test]
    fn reads_root_country_code_string_from_custom_mmdb() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("country.mmdb");
        std::fs::write(&path, fixture_with_record(string("FR"))).unwrap();
        let database = Database::load(&path, 1024 * 1024).unwrap();
        assert_eq!(
            database.country("192.0.2.44".parse().unwrap()).as_deref(),
            Some("FR")
        );
    }

    #[test]
    fn rejects_invalid_country_code_without_breaking_lookup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("country.mmdb");
        std::fs::write(&path, fixture("POL")).unwrap();
        let database = Database::load(&path, 1024 * 1024).unwrap();
        assert!(database.country("203.0.113.4".parse().unwrap()).is_none());
    }
}
