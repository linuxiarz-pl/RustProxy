//! Local filesystem authority. The process owner can initialize or recover the sole admin.
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use rand::{rngs::OsRng, RngCore};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options
}
pub fn prepare_directory(path: &Path) -> Result<()> {
    if !path.exists() {
        fs::create_dir_all(path).context("cannot create data directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "data directory must not be a symlink"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "data directory must be private: chmod 700 {}",
            path.display()
        );
    }
    Ok(())
}
pub fn lock_directory(path: &Path) -> Result<File> {
    let file = private_options()
        .create(true)
        .truncate(false)
        .open(path.join("process.lock"))?;
    file.try_lock_exclusive()
        .context("another RustProxy process already owns this data directory")?;
    Ok(file)
}
pub fn load_setup_token(dir: &Path) -> Result<String> {
    let path = dir.join("setup-token");
    let meta = fs::symlink_metadata(&path).context("setup token does not exist")?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "token must be a regular file"
    );
    ensure!(meta.len() <= 128, "invalid setup token file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "token permissions must be 600"
        );
    }
    let token = fs::read_to_string(path)?.trim().to_owned();
    ensure!(
        token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid setup token"
    );
    Ok(token)
}
pub fn load_or_create_setup_token(dir: &Path) -> Result<String> {
    let path = dir.join("setup-token");
    if path.try_exists()? {
        return load_setup_token(dir);
    }
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let mut file = match private_options().create_new(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return load_setup_token(dir);
        }
        Err(error) => return Err(error.into()),
    };
    writeln!(file, "{token}")?;
    file.sync_all()?;
    Ok(token)
}

/// Validate database/WAL paths before opening SQLite. The private parent directory is
/// the local CLI authorization boundary; files owned by the same OS user are trusted.
pub fn prepare_database(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        private_options().create_new(true).open(path)?.sync_all()?;
    }
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        let candidate = std::path::PathBuf::from(name);
        match fs::symlink_metadata(&candidate) {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && !meta.file_type().is_symlink(),
                    "database files must be regular files"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    ensure!(
                        meta.permissions().mode() & 0o077 == 0,
                        "database files must be private (chmod 600)"
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
#[cfg(test)]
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
