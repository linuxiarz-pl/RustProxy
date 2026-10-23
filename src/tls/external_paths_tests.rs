#[cfg(unix)]
#[test]
fn external_absolute_paths_follow_certbot_style_symlinks_on_each_reload() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let root = tempfile::tempdir().unwrap();
    let cert_dir = root.path().join("rustproxy-certs");
    fs::create_dir(&cert_dir).unwrap();
    initialize_default(&cert_dir).unwrap();

    let archive = root.path().join("archive/example.test");
    let live = root.path().join("live/example.test");
    fs::create_dir_all(&archive).unwrap();
    fs::create_dir_all(&live).unwrap();

    let first = rcgen::generate_simple_self_signed(vec!["example.test".into()]).unwrap();
    fs::write(archive.join("fullchain1.pem"), first.cert.pem()).unwrap();
    fs::write(
        archive.join("privkey1.pem"),
        first.signing_key.serialize_pem(),
    )
    .unwrap();
    fs::set_permissions(
        archive.join("privkey1.pem"),
        fs::Permissions::from_mode(0o650),
    )
    .unwrap();
    symlink(
        "../../archive/example.test/fullchain1.pem",
        live.join("fullchain.pem"),
    )
    .unwrap();
    symlink(
        "../../archive/example.test/privkey1.pem",
        live.join("privkey.pem"),
    )
    .unwrap();

    let cert_path = live.join("fullchain.pem").display().to_string();
    let key_path = live.join("privkey.pem").display().to_string();
    assert!(certificate_files_are_external(&cert_path, &key_path).unwrap());
    let settings = Settings {
        default_certificate: Some("letsencrypt".into()),
        certificates: vec![Certificate {
            issuer: None,
            id: "letsencrypt".into(),
            covered_hosts: Vec::new(),
            hosts: vec!["example.test".into()],
            cert_file: cert_path.clone(),
            key_file: key_path.clone(),
        }],
        ..Settings::default()
    };
    assert!(compile(&settings, Some(&cert_dir)).unwrap().is_some());
    assert_eq!(
        certificate_metadata(&cert_dir, &cert_path)
            .unwrap()
            .covered_hosts,
        vec!["example.test"]
    );

    let second =
        rcgen::generate_simple_self_signed(vec!["example.test".into(), "www.example.test".into()])
            .unwrap();
    fs::write(archive.join("fullchain2.pem"), second.cert.pem()).unwrap();
    fs::write(
        archive.join("privkey2.pem"),
        second.signing_key.serialize_pem(),
    )
    .unwrap();
    fs::set_permissions(
        archive.join("privkey2.pem"),
        fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    fs::remove_file(live.join("fullchain.pem")).unwrap();
    fs::remove_file(live.join("privkey.pem")).unwrap();
    symlink(
        "../../archive/example.test/fullchain2.pem",
        live.join("fullchain.pem"),
    )
    .unwrap();
    symlink(
        "../../archive/example.test/privkey2.pem",
        live.join("privkey.pem"),
    )
    .unwrap();

    assert!(compile(&settings, Some(&cert_dir)).unwrap().is_some());
    assert_eq!(
        certificate_metadata(&cert_dir, &cert_path)
            .unwrap()
            .covered_hosts,
        vec!["example.test", "www.example.test"]
    );
}

#[cfg(unix)]
#[test]
fn external_key_permissions_accept_acl_style_group_mask_but_reject_unsafe_write_or_world_read() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let key = root.path().join("external.key");
    fs::write(&key, b"not-a-real-key").unwrap();

    fs::set_permissions(&key, fs::Permissions::from_mode(0o650)).unwrap();
    assert!(read_pem_with_policy(&key, true, true).is_ok());

    fs::set_permissions(&key, fs::Permissions::from_mode(0o660)).unwrap();
    assert!(read_pem_with_policy(&key, true, true).is_err());

    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_pem_with_policy(&key, true, true).is_err());
}

#[cfg(unix)]
#[test]
fn external_paths_reject_writable_non_sticky_parent_directories() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let unsafe_parent = root.path().join("unsafe");
    fs::create_dir(&unsafe_parent).unwrap();
    fs::set_permissions(&unsafe_parent, fs::Permissions::from_mode(0o770)).unwrap();
    let cert = unsafe_parent.join("cert.pem");
    fs::write(&cert, b"dummy").unwrap();
    assert!(configured_certificate_path(root.path(), cert.to_str().unwrap()).is_err());
}

#[cfg(unix)]
#[test]
fn certificate_input_rejects_fifo_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;

    let root = tempfile::tempdir().unwrap();
    let fifo = root.path().join("certificate.pipe");
    let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(read_pem_with_policy(&fifo, false, false).is_err());
    });
    assert!(receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("certificate reads must reject a FIFO without blocking"));
}
