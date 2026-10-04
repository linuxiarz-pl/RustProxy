mod tests {
    use super::*;

    #[test]
    fn setup_token_can_be_generated_before_database_or_server() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_setup_token(dir.path()).unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(!dir.path().join("config.sqlite3").exists());
        assert_eq!(load_or_create_setup_token(dir.path()).unwrap(), first);
        assert_eq!(load_setup_token(dir.path()).unwrap(), first);
    }
}
