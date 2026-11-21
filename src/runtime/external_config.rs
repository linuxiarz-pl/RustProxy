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
    let (contents, fingerprint) = read_bytes(path)?;
    let config = serde_json::from_slice(&contents).context("invalid --config JSON")?;
    Ok((config, fingerprint))
}

pub fn fingerprint(path: &Path) -> Result<Fingerprint> {
    Ok(read_bytes(path)?.1)
}

pub fn read_headless(
    path: &Path,
    listeners: &crate::settings::Listeners,
) -> Result<(Config, Fingerprint)> {
    let load = load_headless(Some(path), listeners)?;
    Ok((load.config, load.fingerprint))
}

/// A headless configuration with every command-line and file TLS source applied.
pub struct HeadlessLoad {
    pub config: Config,
    pub fingerprint: Fingerprint,
    /// Effective TLS sources (command line + `"headless"` section of the file).
    pub tls: crate::runtime::HeadlessTls,
    /// Number of certificates the TLS sources added.
    pub added_certificates: usize,
    /// Automatic reload on file changes (`--watch` or `"headless": {"watch": true}`).
    pub watch: bool,
}

/// Loads the headless configuration with the options registered at start.
/// Without a file (only `--route`) an empty document is used.
pub fn load_headless(
    path: Option<&Path>,
    listeners: &crate::settings::Listeners,
) -> Result<HeadlessLoad> {
    let default = crate::runtime::HeadlessOptions::default();
    let options = crate::runtime::headless_options().unwrap_or(&default);
    load_headless_with(
        path,
        listeners,
        options,
        crate::runtime::headless_cert_dir(),
    )
}

pub fn load_headless_with(
    path: Option<&Path>,
    listeners: &crate::settings::Listeners,
    options: &crate::runtime::HeadlessOptions,
    cert_dir: Option<&Path>,
) -> Result<HeadlessLoad> {
    let (contents, fingerprint) = match path {
        Some(path) => read_bytes(path)?,
        None => {
            let contents = b"{}".to_vec();
            let fingerprint = Sha256::digest(&contents).into();
            (contents, fingerprint)
        }
    };
    let (mut config, file) = headless_document(&contents, listeners, options)?;
    let base = match path.and_then(Path::parent) {
        Some(parent) => parent.to_owned(),
        None => std::env::current_dir()?,
    };
    let tls = options.resolve(&file, &base)?;
    let added_certificates = crate::runtime::apply_headless_tls(&mut config, &tls, cert_dir)?;
    Ok(HeadlessLoad {
        config,
        fingerprint,
        tls,
        added_certificates,
        watch: options.watch || file.watch,
    })
}

/// Reads a headless document without command-line options; the `"headless"`
/// section is accepted and ignored.
pub fn headless_config(contents: &[u8], listeners: &crate::settings::Listeners) -> Result<Config> {
    Ok(headless_document(contents, listeners, &Default::default())?.0)
}

fn headless_document(
    contents: &[u8],
    listeners: &crate::settings::Listeners,
    options: &crate::runtime::HeadlessOptions,
) -> Result<(Config, crate::runtime::HeadlessFileSettings)> {
    let mut value: serde_json::Value =
        serde_json::from_slice(contents).context("invalid --config JSON")?;
    let object = value
        .as_object_mut()
        .context("configuration file must contain a JSON object")?;
    let settings: crate::runtime::HeadlessFileSettings = match object.remove("headless") {
        Some(section) => serde_json::from_value(section).context("invalid \"headless\" section")?,
        None => Default::default(),
    };
    if !options.routes.is_empty() {
        let vhosts = object
            .entry("vhosts")
            .or_insert_with(|| serde_json::Value::Array(Vec::new()))
            .as_array_mut()
            .context("\"vhosts\" must be an array")?;
        for route in &options.routes {
            let id = route.id();
            ensure!(
                !vhosts
                    .iter()
                    .any(|vhost| vhost.get("id").and_then(serde_json::Value::as_str)
                        == Some(id.as_str())),
                "--route vhost id {id} is already used in the configuration file"
            );
            vhosts.push(route.vhost_json(options.force_https));
        }
    }
    let declared = object
        .get("listeners")
        .and_then(|item| item.get("endpoints"))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|endpoints| !endpoints.is_empty());
    if !declared {
        object.insert("listeners".into(), serde_json::to_value(listeners)?);
    }
    let listener_ids: Vec<serde_json::Value> = object
        .get("listeners")
        .and_then(|item| item.get("endpoints"))
        .and_then(serde_json::Value::as_array)
        .map(|endpoints| {
            endpoints
                .iter()
                .filter(|endpoint| {
                    endpoint
                        .get("enabled")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true)
                })
                .filter_map(|endpoint| endpoint.get("id").cloned())
                .collect()
        })
        .unwrap_or_default();
    for section in ["vhosts", "redirects", "not_found_hosts"] {
        let Some(items) = object
            .get_mut(section)
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for frontend in items.iter_mut().filter_map(|item| {
            item.get_mut("frontend")
                .and_then(serde_json::Value::as_object_mut)
        }) {
            frontend
                .entry("listener_ids")
                .or_insert_with(|| serde_json::Value::Array(listener_ids.clone()));
        }
    }
    object
        .entry("geoip_updates")
        .or_insert_with(|| serde_json::json!({ "enabled": false }));
    let config = serde_json::from_value(value).context("invalid --config JSON")?;
    Ok((config, settings))
}

fn read_bytes(path: &Path) -> Result<(Vec<u8>, Fingerprint)> {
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
    let fingerprint = Sha256::digest(&contents).into();
    Ok((contents, fingerprint))
}

pub fn save(path: &Path, expected: Fingerprint, config: &Config) -> Result<Fingerprint> {
    ensure!(
        !crate::runtime::headless_enabled(),
        "headless mode never writes the configuration file"
    );
    let actual = fingerprint(path)?;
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
        if fingerprint(path)? != expected {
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
