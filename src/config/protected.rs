//! Files of RustProxy itself that the configuration must not publish or overwrite.
use super::ValidationPolicy;
use std::path::{Path, PathBuf};

/// The path with symbolic links resolved, as far as it exists.
fn resolved(path: &Path) -> PathBuf {
    for base in path.ancestors() {
        if let Ok(real) = std::fs::canonicalize(base) {
            return match path.strip_prefix(base) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    path.to_path_buf()
}

fn private_directories(policy: &ValidationPolicy) -> Vec<PathBuf> {
    policy
        .data_dir
        .iter()
        .flat_map(|data| [data.join("secrets"), data.join("certs")])
        .chain(policy.cert_dir.clone())
        .map(|path| resolved(&path))
        .collect()
}

/// A published directory that contains, or is inside, a private directory.
pub(super) fn exposes(policy: &ValidationPolicy, directory: &Path) -> bool {
    let directory = resolved(directory);
    private_directories(policy)
        .iter()
        .any(|private| private.starts_with(&directory) || directory.starts_with(private))
}

/// A file inside a private directory, or the database.
pub(super) fn holds(policy: &ValidationPolicy, file: &Path) -> bool {
    let file = resolved(file);
    private_directories(policy)
        .iter()
        .any(|private| file.starts_with(private))
        || policy.data_dir.as_ref().is_some_and(|data| {
            file.parent() == Some(resolved(data).as_path())
                && file
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".sqlite3"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_and_database_are_neither_published_nor_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join("secrets")).unwrap();
        std::fs::create_dir_all(data.join("www")).unwrap();
        let policy = ValidationPolicy {
            tls_addr: None,
            cert_dir: Some(data.join("certs")),
            data_dir: Some(data.clone()),
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        };
        for path in [
            Path::new("/"),
            &data,
            &data.join("secrets"),
            &data.join("certs/acme"),
        ] {
            assert!(exposes(&policy, path), "{}", path.display());
        }
        assert!(!exposes(&policy, &data.join("www")));
        assert!(!exposes(&policy, Path::new("/var/www")));
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&data, &link).unwrap();
            assert!(exposes(&policy, &link));
            assert!(holds(&policy, &link.join("secrets/master.key")));
        }
        assert!(holds(&policy, &data.join("config.sqlite3")));
        assert!(!holds(&policy, &data.join("access.jsonl")));
    }
}
