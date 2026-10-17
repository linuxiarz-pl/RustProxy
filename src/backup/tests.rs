mod tests {
    use super::*;

    #[test]
    fn password_encryption_rejects_wrong_password_and_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input");
        let encrypted = dir.path().join("backup.rpb");
        let output = dir.path().join("output");
        let wrong_output = dir.path().join("wrong-password-output");
        let tampered = dir.path().join("tampered.rpb");
        let tampered_output = dir.path().join("tampered-output");
        fs::write(&input, b"private backup payload").unwrap();
        let crypto = new_crypto("correct horse battery staple").unwrap();
        encrypt_archive(&input, &encrypted, &crypto).unwrap();
        let error = decrypt_archive(&encrypted, &wrong_output, "wrong password").unwrap_err();
        assert!(error.to_string().contains("incorrect backup password or corrupted archive"));
        decrypt_archive(&encrypted, &output, "correct horse battery staple").unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"private backup payload");

        let mut bytes = fs::read(&encrypted).unwrap();
        // Corrupt the last authentication-tag byte, before the four-byte EOF marker.
        let tag_byte = bytes.len() - 5;
        bytes[tag_byte] ^= 1;
        fs::write(&tampered, bytes).unwrap();
        let error = decrypt_archive(&tampered, &tampered_output, "correct horse battery staple")
            .unwrap_err();
        assert!(error.to_string().contains("incorrect backup password or corrupted archive"));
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

    #[test]
    fn backup_excludes_rebuildable_managed_python_runtime() {
        assert!(excluded_directory("acme-python"));
        assert!(excluded_directory("acme_python"));
        assert!(excluded_file(".geoip-update.lock"));
        assert!(!excluded_directory("certs"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn live_backup_round_trips_internal_certbot_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        crate::auth::prepare_directory(&data).unwrap();
        let database = data.join("config.sqlite3");
        crate::auth::prepare_database(&database).unwrap();
        let store = crate::db::Store::open(&database, &crate::config::Config::default())
            .await
            .unwrap();
        crate::secret_store::initialize(&data).unwrap();
        store.close().await;

        let config = data.join("certs/acme/production-linuxiarz/config");
        let archive_dir = config.join("archive/rustproxy");
        let live_dir = config.join("live/rustproxy");
        fs::create_dir_all(&archive_dir).unwrap();
        fs::create_dir_all(&live_dir).unwrap();
        fs::write(archive_dir.join("fullchain1.pem"), b"certificate-v1").unwrap();
        symlink(
            Path::new("../../archive/rustproxy/fullchain1.pem"),
            live_dir.join("fullchain.pem"),
        )
        .unwrap();

        let running_lock = crate::auth::lock_directory(&data).unwrap();
        let archive = dir.path().join("live-backup.rpb");
        create(&data, &archive, "correct horse battery staple")
            .await
            .unwrap();
        drop(running_lock);

        let restored = dir.path().join("restored");
        restore(&archive, &restored, "correct horse battery staple")
            .await
            .unwrap();
        let restored_link =
            restored.join("certs/acme/production-linuxiarz/config/live/rustproxy/fullchain.pem");
        assert_eq!(
            fs::read_link(&restored_link).unwrap(),
            PathBuf::from("../../archive/rustproxy/fullchain1.pem")
        );
        assert_eq!(fs::read(restored_link).unwrap(), b"certificate-v1");
    }


    #[cfg(unix)]
    #[test]
    fn restore_owner_is_applied_recursively() {
        use std::os::unix::fs::MetadataExt;

        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("stage");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("config.sqlite3"), b"test").unwrap();
        let owner = TreeOwner {
            uid: 12_345,
            gid: 12_346,
        };
        set_tree_owner(&stage, owner).unwrap();
        let root = fs::symlink_metadata(&stage).unwrap();
        let file = fs::symlink_metadata(stage.join("config.sqlite3")).unwrap();
        assert_eq!((root.uid(), root.gid()), (owner.uid, owner.gid));
        assert_eq!((file.uid(), file.gid()), (owner.uid, owner.gid));
    }

    #[test]
    fn symlink_targets_must_remain_inside_data_directory() {
        assert!(validate_symlink_target(
            Path::new("certs/acme/profile/config/live/rustproxy/fullchain.pem"),
            Path::new("../../archive/rustproxy/fullchain1.pem")
        )
        .is_ok());
        assert!(validate_symlink_target(
            Path::new("certs/link.pem"),
            Path::new("../../../etc/passwd")
        )
        .is_err());
        assert!(
            validate_symlink_target(Path::new("certs/link.pem"), Path::new("/etc/passwd")).is_err()
        );
    }
}
