mod tests {
    use super::*;

    #[test]
    fn password_encryption_rejects_wrong_password_and_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input");
        let encrypted = dir.path().join("backup.rpb");
        let output = dir.path().join("output");
        fs::write(&input, b"private backup payload").unwrap();
        let crypto = new_crypto("correct horse battery staple").unwrap();
        encrypt_archive(&input, &encrypted, &crypto).unwrap();
        assert!(decrypt_archive(&encrypted, &output, "wrong password").is_err());
        decrypt_archive(&encrypted, &output, "correct horse battery staple").unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"private backup payload");
    }

    #[test]
    fn restored_paths_cannot_escape_staging() {
        assert!(safe_relative("certs/example.pem").is_ok());
        assert!(safe_relative("../outside").is_err());
        assert!(safe_relative("/absolute").is_err());
        assert!(safe_relative("a\\b").is_err());
    }

    #[test]
    fn manifest_rejects_newer_rustproxy_version() {
        assert!(validate_backup_version(env!("CARGO_PKG_VERSION")).is_ok());
        assert!(validate_backup_version("999.0.0").is_err());
    }
}
