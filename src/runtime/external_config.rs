//! Explicit JSON configuration backing file. SQLite remains the revision/audit journal.
//! File replacement is atomic on the containing filesystem and refuses symlink targets.
use crate::config::{Config, MAX_CONFIG_BYTES};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub type Fingerprint = [u8; 32];

pub fn read(path: &Path) -> Result<(Config, Fingerprint)> {
    ensure!(path.is_absolute(), "--config requires an absolute filename");
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .with_context(|| format!("cannot open configuration file {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_CONFIG_BYTES as u64,
        "configuration file must be a regular, non-symlink JSON file within size limit"
    );
    let mut contents = Vec::new();
    file.take((MAX_CONFIG_BYTES as u64) + 1)
        .read_to_end(&mut contents)?;
    ensure!(
        contents.len() <= MAX_CONFIG_BYTES,
        "configuration file exceeds size limit"
    );
    let config = serde_json::from_slice(&contents).context("invalid --config JSON")?;
    Ok((config, Sha256::digest(&contents).into()))
}

// Only compare fingerprints of bytes, never raw secrets in logs. Caller serializes
// saves under App::update_lock; conflicts with out-of-band file edits fail closed.
pub fn save(path: &Path, expected: Fingerprint, config: &Config) -> Result<Fingerprint> {
    let (_, actual) = read(path)?;
    if actual != expected {
        bail!("configuration file changed externally; reload before saving");
    }
    let bytes = serde_json::to_vec_pretty(config)?;
    ensure!(
        bytes.len() <= MAX_CONFIG_BYTES,
        "configuration exceeds file size limit"
    );
    let parent = path
        .parent()
        .context("configuration has no parent directory")?;
    let name = path
        .file_name()
        .context("configuration has no filename")?
        .to_string_lossy();
    let temp: PathBuf = parent.join(format!(
        ".{name}.rustproxy-{}",
        crate::auth::random_secret()
    ));
    let result = (|| -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        // An external writer may have changed the source while the temp was prepared.
        if read(path)?.1 != expected {
            bail!("configuration file changed during save");
        }
        fs::rename(&temp, path)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result?;
    Ok(Sha256::digest(&bytes).into())
}
