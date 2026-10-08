pub fn certificate_files_are_external(cert_file: &str, key_file: &str) -> Result<bool> {
    let cert_external = Path::new(cert_file).is_absolute();
    let key_external = Path::new(key_file).is_absolute();
    ensure!(
        cert_external == key_external,
        "certificate and private key must both use filenames from the RustProxy certificate directory or both use absolute external paths"
    );
    if cert_external {
        ensure!(
            !cert_file.is_empty()
                && !key_file.is_empty()
                && cert_file.len() <= MAX_CERTIFICATE_PATH
                && key_file.len() <= MAX_CERTIFICATE_PATH,
            "external certificate paths must be absolute paths up to 4096 bytes"
        );
        Ok(true)
    } else {
        safe_name(cert_file)?;
        safe_name(key_file)?;
        Ok(false)
    }
}

#[cfg(unix)]
fn validate_external_parent_chain(path: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let parent = path
        .parent()
        .context("external certificate path has no parent directory")?;
    for directory in parent.ancestors() {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let meta = fs::symlink_metadata(directory).with_context(|| {
            format!(
                "cannot inspect external certificate parent directory {}",
                directory.display()
            )
        })?;
        ensure!(
            meta.is_dir(),
            "external certificate parent path must contain real directories, not symlinks or special files: {}",
            directory.display()
        );
        let mode = meta.permissions().mode();
        let owner = meta.uid();
        let service_uid = unsafe { libc::geteuid() };
        ensure!(
            owner == 0 || owner == service_uid,
            "external certificate parent directory must be owned by root or the RustProxy service user: {}",
            directory.display()
        );
        if mode & 0o022 != 0 {
            // Root-owned sticky directories such as /tmp and /var/tmp cannot have
            // entries renamed/unlinked by arbitrary users, so they are safe as an
            // ancestor of a private service-owned test/custom directory.
            ensure!(
                owner == 0 && mode & 0o1000 != 0,
                "external certificate parent directory must not be group/world-writable unless it is a root-owned sticky directory: {}",
                directory.display()
            );
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_external_parent_chain(_path: &Path) -> Result<()> {
    Ok(())
}

fn configured_certificate_path(directory: &Path, value: &str) -> Result<PathBuf> {
    if Path::new(value).is_absolute() {
        ensure!(
            !value.is_empty() && value.len() <= MAX_CERTIFICATE_PATH,
            "external certificate path must be an absolute path up to 4096 bytes"
        );
        let configured = Path::new(value);
        // The configured path itself may be Certbot's final live/*.pem symlink, but
        // every parent directory must be a stable, non-writable directory. This
        // prevents a writable parent from redirecting canonicalize() to attacker-
        // controlled material between validation and open.
        validate_external_parent_chain(configured)?;
        let resolved = fs::canonicalize(configured)
            .with_context(|| format!("cannot resolve external certificate path {value}"))?;
        // Validate the resolved archive/custom path as well. Certbot's final file
        // symlink is intentionally followed on each reload; intermediate symlinks
        // and group/world-writable parent directories are rejected.
        validate_external_parent_chain(&resolved)?;
        return Ok(resolved);
    }
    safe_name(value)?;
    Ok(directory.join(value))
}

fn read_configured_pem(directory: &Path, value: &str, private: bool) -> Result<Zeroizing<Vec<u8>>> {
    let external = Path::new(value).is_absolute();
    let path = configured_certificate_path(directory, value)?;
    read_pem_with_policy(&path, private, external)
}

fn read_pem(path: &Path, private: bool) -> Result<Zeroizing<Vec<u8>>> {
    read_pem_with_policy(path, private, false)
}

fn read_pem_with_policy(
    path: &Path,
    private: bool,
    external_group_read: bool,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .with_context(|| format!("cannot open certificate input {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_PEM,
        "certificate inputs must be regular files up to 128 KiB"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = meta.permissions().mode();
        if external_group_read {
            let owner = meta.uid();
            let service_uid = unsafe { libc::geteuid() };
            ensure!(
                owner == 0 || owner == service_uid,
                "external certificate/key must be owned by root or the RustProxy service user: {}",
                path.display()
            );
            // POSIX ACL masks are reflected in the traditional group mode bits.
            // Therefore do not require an exact chmod such as 0600/0640 and do
            // not reject harmless execute-mask bits. What matters here is that
            // an untrusted group/other identity cannot modify the material and
            // that the private key is never readable by "other". A named ACL
            // such as `u:rustproxy:r--` is intentionally supported.
            ensure!(
                mode & 0o022 == 0,
                "external certificate/key must not be group/world-writable: {}",
                path.display()
            );
            if private {
                ensure!(
                    mode & 0o004 == 0,
                    "external private key must not be world-readable; use a restricted group or POSIX ACL for the rustproxy user: {}",
                    path.display()
                );
            }
        } else if private {
            ensure!(
                mode & 0o077 == 0,
                "private key permissions must not grant group/world access: {}",
                path.display()
            );
        }
    }
    #[cfg(not(unix))]
    let _ = (private, external_group_read);
    let mut data = Zeroizing::new(Vec::new());
    file.take(MAX_PEM + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= MAX_PEM as usize,
        "PEM file grew beyond its limit"
    );
    Ok(data)
}
