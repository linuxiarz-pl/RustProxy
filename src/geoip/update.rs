use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use url::Url;

pub const DEFAULT_IPV4_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/latest/user-country-ipv4.csv";
pub const DEFAULT_IPV6_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/latest/user-country-ipv6.csv";
pub const DEFAULT_MMDB_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/latest/user-country.mmdb";
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub const DEFAULT_INTERVAL_SECONDS: u64 = 24 * 60 * 60;
const LEGACY_RELEASE_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/latest/";
const LEGACY_CHECKSUM_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/checksum/";
const MAX_CONFIGURED_BYTES: u64 = DEFAULT_MAX_BYTES;
const MAX_CHECKSUM_BYTES: usize = 4096;
const RETRY_INTERVAL: Duration = Duration::from_secs(15 * 60);
const CONFIG_POLL_INTERVAL: Duration = Duration::from_secs(60);
const LOCK_FILE: &str = ".geoip-update.lock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateSettings {
    pub enabled: bool,
    pub format: super::DatabaseFormat,
    pub ipv4_url: String,
    pub ipv6_url: String,
    pub mmdb_url: String,
    pub ipv4_checksum_url: Option<String>,
    pub ipv6_checksum_url: Option<String>,
    pub mmdb_checksum_url: Option<String>,
    pub max_bytes: u64,
    pub interval_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum_url: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            format: super::DatabaseFormat::CsvPair,
            ipv4_url: DEFAULT_IPV4_URL.into(),
            ipv6_url: DEFAULT_IPV6_URL.into(),
            mmdb_url: DEFAULT_MMDB_URL.into(),
            ipv4_checksum_url: None,
            ipv6_checksum_url: None,
            mmdb_checksum_url: None,
            max_bytes: DEFAULT_MAX_BYTES,
            interval_seconds: DEFAULT_INTERVAL_SECONDS,
            release_url: None,
            checksum_url: None,
        }
    }
}

impl UpdateSettings {
    pub fn validate(&mut self) -> Result<()> {
        self.migrate_legacy()?;
        self.ipv4_url = self.ipv4_url.trim().to_owned();
        self.ipv6_url = self.ipv6_url.trim().to_owned();
        self.mmdb_url = self.mmdb_url.trim().to_owned();
        match self.format {
            super::DatabaseFormat::CsvPair => {
                self.ipv4_url = validate_direct_url("GeoIP IPv4 URL", &self.ipv4_url)?;
                self.ipv6_url = validate_direct_url("GeoIP IPv6 URL", &self.ipv6_url)?;
                if !self.mmdb_url.is_empty() {
                    self.mmdb_url = validate_direct_url("GeoIP MMDB URL", &self.mmdb_url)?;
                }
            }
            super::DatabaseFormat::Mmdb => {
                if self.enabled || !self.mmdb_url.is_empty() {
                    self.mmdb_url = validate_direct_url("GeoIP MMDB URL", &self.mmdb_url)?;
                }
                if !self.ipv4_url.is_empty() {
                    self.ipv4_url = validate_direct_url("GeoIP IPv4 URL", &self.ipv4_url)?;
                }
                if !self.ipv6_url.is_empty() {
                    self.ipv6_url = validate_direct_url("GeoIP IPv6 URL", &self.ipv6_url)?;
                }
            }
        }
        self.ipv4_checksum_url =
            validate_optional_url("GeoIP IPv4 checksum URL", self.ipv4_checksum_url.take())?;
        self.ipv6_checksum_url =
            validate_optional_url("GeoIP IPv6 checksum URL", self.ipv6_checksum_url.take())?;
        self.mmdb_checksum_url =
            validate_optional_url("GeoIP MMDB checksum URL", self.mmdb_checksum_url.take())?;
        ensure!(
            (1024 * 1024..=MAX_CONFIGURED_BYTES).contains(&self.max_bytes),
            "GeoIP maximum file size must be between 1 MiB and 256 MiB"
        );
        ensure!(
            (60..=31 * 24 * 60 * 60).contains(&self.interval_seconds),
            "GeoIP update interval must be between 60 seconds and 31 days"
        );
        Ok(())
    }

    fn migrate_legacy(&mut self) -> Result<()> {
        if let Some(release) = self.release_url.take() {
            let base = validate_legacy_base("GeoIP legacy release URL", &release)?;
            if base != LEGACY_RELEASE_URL
                && self.ipv4_url == DEFAULT_IPV4_URL
                && self.ipv6_url == DEFAULT_IPV6_URL
            {
                self.ipv4_url = format!("{base}user-country-ipv4.csv");
                self.ipv6_url = format!("{base}user-country-ipv6.csv");
            }
        }
        if let Some(checksum) = self.checksum_url.take() {
            let base = validate_legacy_base("GeoIP legacy checksum URL", &checksum)?;
            if base != LEGACY_CHECKSUM_URL
                && self.ipv4_checksum_url.is_none()
                && self.ipv6_checksum_url.is_none()
            {
                self.ipv4_checksum_url = Some(format!("{base}user-country-ipv4.csv.sha256"));
                self.ipv6_checksum_url = Some(format!("{base}user-country-ipv6.csv.sha256"));
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Asset {
    name: &'static str,
    url: String,
    checksum_url: Option<String>,
}

fn assets(settings: &UpdateSettings) -> Vec<Asset> {
    match settings.format {
        super::DatabaseFormat::CsvPair => vec![
            Asset {
                name: "user-country-ipv4.csv",
                url: settings.ipv4_url.clone(),
                checksum_url: settings.ipv4_checksum_url.clone(),
            },
            Asset {
                name: "user-country-ipv6.csv",
                url: settings.ipv6_url.clone(),
                checksum_url: settings.ipv6_checksum_url.clone(),
            },
        ],
        super::DatabaseFormat::Mmdb => vec![Asset {
            name: "country.mmdb",
            url: settings.mmdb_url.clone(),
            checksum_url: settings.mmdb_checksum_url.clone(),
        }],
    }
}

fn validate_direct_url(label: &str, value: &str) -> Result<String> {
    let parsed = Url::parse(value).with_context(|| format!("invalid {label}"))?;
    ensure!(parsed.scheme() == "https", "{label} must use https://");
    ensure!(parsed.host_str().is_some(), "{label} must contain a host");
    ensure!(
        parsed.username().is_empty() && parsed.password().is_none(),
        "{label} must not contain URL credentials"
    );
    ensure!(
        parsed.fragment().is_none(),
        "{label} must not contain a fragment"
    );
    Ok(parsed.to_string())
}

fn validate_optional_url(label: &str, value: Option<String>) -> Result<Option<String>> {
    let value = value.unwrap_or_default();
    let value = value.trim();
    if value.is_empty() {
        Ok(None)
    } else {
        validate_direct_url(label, value).map(Some)
    }
}

fn validate_legacy_base(label: &str, value: &str) -> Result<String> {
    let mut parsed = Url::parse(value).with_context(|| format!("invalid {label}"))?;
    ensure!(
        parsed.scheme() == "https" && parsed.host_str().is_some(),
        "{label} must be an HTTPS URL"
    );
    ensure!(
        parsed.username().is_empty() && parsed.password().is_none(),
        "{label} must not contain credentials"
    );
    ensure!(
        parsed.query().is_none() && parsed.fragment().is_none(),
        "{label} must not contain a query or fragment"
    );
    if !parsed.path().ends_with('/') {
        parsed.set_path(&format!("{}/", parsed.path()));
    }
    Ok(parsed.to_string())
}

struct UpdateLock(File);
impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

fn try_update_lock(data_dir: &Path) -> Result<Option<UpdateLock>> {
    let path = data_dir.join(LOCK_FILE);
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(&path)
        .with_context(|| format!("open GeoIP update lock {}", path.display()))?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(Some(UpdateLock(file))),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error).context("lock GeoIP updater"),
    }
}

pub async fn poll_loop(app: Weak<crate::runtime::App>, shutdown: CancellationToken) {
    let mut observed: Option<UpdateSettings> = None;
    let mut next_attempt = tokio::time::Instant::now();
    loop {
        if shutdown.is_cancelled() {
            return;
        }
        let Some(app) = app.upgrade() else {
            return;
        };
        let settings = app.config.load().envelope.config.geoip_updates.clone();
        if observed.as_ref() != Some(&settings) {
            next_attempt = tokio::time::Instant::now();
            observed = Some(settings.clone());
        }
        let now = tokio::time::Instant::now();
        if settings.enabled && now >= next_attempt {
            let interval = match update_once(&app, &settings).await {
                Ok(UpdateOutcome::Updated(names)) => {
                    tracing::info!(files = %names.join(", "), "GeoIP database updated and hot-reloaded");
                    Duration::from_secs(settings.interval_seconds)
                }
                Ok(UpdateOutcome::Current) => Duration::from_secs(settings.interval_seconds),
                Ok(UpdateOutcome::Busy) => {
                    RETRY_INTERVAL.min(Duration::from_secs(settings.interval_seconds))
                }
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "GeoIP update failed; proxy traffic is unaffected");
                    RETRY_INTERVAL.min(Duration::from_secs(settings.interval_seconds))
                }
            };
            next_attempt = tokio::time::Instant::now() + interval;
        }
        let wait = if settings.enabled {
            next_attempt
                .saturating_duration_since(tokio::time::Instant::now())
                .min(CONFIG_POLL_INTERVAL)
        } else {
            CONFIG_POLL_INTERVAL
        };
        drop(app);
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

enum UpdateOutcome {
    Updated(Vec<String>),
    Current,
    Busy,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateResult {
    pub outcome: &'static str,
    pub updated_files: Vec<String>,
    pub database: super::View,
}

pub async fn update_now(app: &Arc<crate::runtime::App>) -> Result<UpdateResult> {
    let settings = app.config.load().envelope.config.geoip_updates.clone();
    let outcome = update_once(app, &settings).await?;
    let (outcome, updated_files) = match outcome {
        UpdateOutcome::Updated(files) => ("updated", files),
        UpdateOutcome::Current => ("current", Vec::new()),
        UpdateOutcome::Busy => ("busy", Vec::new()),
    };
    Ok(UpdateResult {
        outcome,
        updated_files,
        database: app.geoip.load().view(),
    })
}

async fn update_once(
    app: &Arc<crate::runtime::App>,
    settings: &UpdateSettings,
) -> Result<UpdateOutcome> {
    let data_dir = app
        .policy
        .data_dir
        .as_deref()
        .context("GeoIP updater requires a data directory")?;
    let Some(_lock) = try_update_lock(data_dir)? else {
        return Ok(UpdateOutcome::Busy);
    };
    let directory = data_dir.join("geoip");
    ensure_safe_directory(&directory)?;
    if settings.format == super::DatabaseFormat::Mmdb && settings.mmdb_url.trim().is_empty() {
        reload(app, directory, settings.format).await?;
        return Ok(UpdateOutcome::Current);
    }
    let assets = assets(settings);
    let mut expected = Vec::with_capacity(assets.len());
    for asset in &assets {
        expected.push(match asset.checksum_url.as_deref() {
            Some(url) => Some(publisher_checksum(url).await?),
            None => None,
        });
    }
    let mut current = Vec::with_capacity(assets.len());
    for asset in &assets {
        current.push(file_digest(
            &directory.join(asset.name),
            settings.max_bytes,
        )?);
    }
    if assets.iter().enumerate().all(|(index, _)| {
        expected[index]
            .as_ref()
            .is_some_and(|digest| current[index].as_deref() == Some(digest))
    }) {
        reload_if_needed(app, directory, settings.format).await?;
        return Ok(UpdateOutcome::Current);
    }

    let stage = data_dir.join(format!(".geoip-stage-{:016x}", rand::random::<u64>()));
    private_directory(&stage)?;
    let result = async {
        for (index, asset) in assets.iter().enumerate() {
            let target = stage.join(asset.name);
            if expected[index]
                .as_ref()
                .is_some_and(|digest| current[index].as_deref() == Some(digest))
            {
                copy_private(&directory.join(asset.name), &target, settings.max_bytes)?;
            } else {
                super::update_http::download(
                    &asset.url,
                    &target,
                    settings.max_bytes,
                    expected[index].as_deref(),
                )
                .await?;
            }
        }
        let validation_stage = stage.clone();
        let format = settings.format;
        tokio::task::spawn_blocking(move || {
            super::validate_directory_format(&validation_stage, format)
        })
        .await
        .context("GeoIP validation worker failed")??;

        let mut changed = Vec::new();
        for (index, asset) in assets.iter().enumerate() {
            let staged = file_digest(&stage.join(asset.name), settings.max_bytes)?
                .context("staged GeoIP file disappeared")?;
            if current[index].as_deref() != Some(staged.as_str()) {
                publish_private(
                    &stage.join(asset.name),
                    &directory.join(asset.name),
                    settings.max_bytes,
                )?;
                changed.push(asset.name.to_string());
            }
        }
        reload(app, directory.clone(), settings.format).await?;
        Ok::<Vec<String>, anyhow::Error>(changed)
    }
    .await;
    let _ = fs::remove_dir_all(&stage);
    let changed = result?;
    if changed.is_empty() {
        Ok(UpdateOutcome::Current)
    } else {
        Ok(UpdateOutcome::Updated(changed))
    }
}

async fn reload_if_needed(
    app: &Arc<crate::runtime::App>,
    directory: PathBuf,
    format: super::DatabaseFormat,
) -> Result<()> {
    let expected = match format {
        super::DatabaseFormat::CsvPair => "csv_pair",
        super::DatabaseFormat::Mmdb => "mmdb",
    };
    let view = app.geoip.load().view();
    if !view.loaded || view.format != expected {
        reload(app, directory, format).await?;
    }
    Ok(())
}

async fn reload(
    app: &Arc<crate::runtime::App>,
    directory: PathBuf,
    format: super::DatabaseFormat,
) -> Result<()> {
    let database =
        tokio::task::spawn_blocking(move || super::Database::load_format(&directory, format))
            .await
            .context("GeoIP reload worker failed")??;
    publish_database(&app.geoip, database);
    Ok(())
}

fn publish_database(slot: &arc_swap::ArcSwap<super::Database>, database: super::Database) {
    slot.store(Arc::new(database));
}

async fn publisher_checksum(url: &str) -> Result<String> {
    let payload = super::update_http::fetch_bytes(url, MAX_CHECKSUM_BYTES).await?;
    let text = std::str::from_utf8(&payload).context("GeoIP checksum is not UTF-8")?;
    text.split(|character: char| !character.is_ascii_hexdigit())
        .find(|token| token.len() == 64)
        .map(str::to_ascii_lowercase)
        .context("GeoIP publisher checksum is invalid")
}

fn ensure_safe_directory(directory: &Path) -> Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) => ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "GeoIP directory must be a real directory"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => private_directory(directory)?,
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn private_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "GeoIP directory must not be a symlink"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn file_digest(path: &Path, max_bytes: u64) -> Result<Option<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > max_bytes {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(Some(crate::hex::encode_lower(&digest.finalize())))
}

fn copy_private(source: &Path, target: &Path, max_bytes: u64) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "GeoIP source must be a regular file"
    );
    ensure!(
        metadata.len() <= max_bytes,
        "GeoIP source exceeds configured maximum size"
    );
    let mut source_options = OpenOptions::new();
    source_options.read(true);
    let mut target_options = OpenOptions::new();
    target_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        source_options.custom_flags(libc::O_NOFOLLOW);
        target_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let source = source_options.open(source)?;
    let mut input = source.take(max_bytes.saturating_add(1));
    let mut output = target_options.open(target)?;
    let copied = std::io::copy(&mut input, &mut output)?;
    ensure!(
        copied <= max_bytes,
        "GeoIP source exceeds configured maximum size"
    );
    output.sync_all()?;
    Ok(())
}

fn publish_private(source: &Path, target: &Path, max_bytes: u64) -> Result<()> {
    let parent = target.parent().context("GeoIP target has no parent")?;
    ensure_safe_directory(parent)?;
    let temporary = parent.join(format!(
        ".{}.tmp-{:016x}",
        target.file_name().unwrap_or_default().to_string_lossy(),
        rand::random::<u64>()
    ));
    if let Err(error) = copy_private(source, &temporary, max_bytes) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, target) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(parent)?;
        directory.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
include!("update_tests.rs");
