use crate::runtime::App;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    Row, SqlitePool,
};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Weak,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const MAX_RETENTION_HOURS: u32 = 720;
pub const MAX_HISTORY_POINTS: u32 = 600;
const MAX_SAMPLE_BYTES: usize = 512 * 1024;
const BATCH_SIZE: usize = 8;
const STORAGE_SAMPLE_INTERVAL: i64 = 300; // 5 minutes, in the existing writer task
const STORAGE_HISTORY_SECONDS: i64 = 86400; // only 24 hours of small disk-size samples
const MAX_STORAGE_POINTS: i64 = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Downsampling {
    #[default]
    Auto,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub retention_hours: u32,
    pub downsampling: Downsampling,
    pub manual_step_seconds: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_hours: 24,
            downsampling: Downsampling::Auto,
            manual_step_seconds: 60,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_RETENTION_HOURS).contains(&self.retention_hours) {
            bail!("local_metrics.retention_hours must be 1..=720");
        }
        if !STEPS.contains(&self.manual_step_seconds) {
            bail!("local_metrics.manual_step_seconds must be a supported sampling interval");
        }
        Ok(())
    }
    pub fn retention_seconds(&self) -> u32 {
        self.retention_hours * 3600
    }
    pub fn effective_step(&self, range_seconds: u32, override_step: Option<u32>) -> Result<u32> {
        let requested = match override_step {
            Some(0) => auto_step(range_seconds),
            Some(value) if STEPS.contains(&value) => value,
            Some(_) => bail!("invalid downsampling step"),
            None if self.downsampling == Downsampling::Manual => self.manual_step_seconds,
            None => auto_step(range_seconds),
        };
        let floor = range_seconds.div_ceil(MAX_HISTORY_POINTS);
        Ok(STEPS
            .iter()
            .copied()
            .find(|step| *step >= requested.max(floor))
            .unwrap_or(86400))
    }
}

const STEPS: &[u32] = &[
    1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14400, 28800, 43200, 86400,
];
fn auto_step(span: u32) -> u32 {
    let target = span.div_ceil(360);
    STEPS
        .iter()
        .copied()
        .find(|v| *v >= target)
        .unwrap_or(86400)
}
fn epoch_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("metrics.sqlite3")
}

#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct StorageSizes {
    pub database_bytes: u64,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct StoragePoint {
    pub at: i64,
    pub bytes: i64,
}

fn sidecar_path(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

async fn file_size(path: &Path) -> Result<u64> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

pub async fn storage_sizes(data_dir: &Path) -> Result<StorageSizes> {
    let database = path(data_dir);
    let database_bytes = file_size(&database).await?;
    let wal_bytes = file_size(&sidecar_path(&database, "-wal")).await?;
    let shm_bytes = file_size(&sidecar_path(&database, "-shm")).await?;
    Ok(StorageSizes {
        database_bytes,
        wal_bytes,
        shm_bytes,
        total_bytes: database_bytes
            .saturating_add(wal_bytes)
            .saturating_add(shm_bytes),
    })
}

async fn record_storage_usage(pool: &SqlitePool, data_dir: &Path) -> Result<()> {
    let sizes = storage_sizes(data_dir).await?;
    let now = epoch_seconds();
    sqlx::query("INSERT OR REPLACE INTO storage_usage (at, total_bytes) VALUES (?, ?)")
        .bind(now)
        .bind(sizes.total_bytes.min(i64::MAX as u64) as i64)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM storage_usage WHERE at < ?")
        .bind(now - STORAGE_HISTORY_SECONDS)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn storage_history(data_dir: &Path) -> Result<Vec<StoragePoint>> {
    let database = path(data_dir);
    if !database.is_file() {
        return Ok(Vec::new());
    }
    let options = SqliteConnectOptions::new()
        .filename(database)
        .read_only(true)
        .busy_timeout(Duration::from_secs(2));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'storage_usage'",
    )
    .fetch_one(&pool)
    .await?;
    let points = if exists == 0 {
        Vec::new()
    } else {
        let mut recent = sqlx::query(
            "SELECT at, total_bytes FROM storage_usage WHERE at >= ? ORDER BY at DESC LIMIT ?",
        )
        .bind(epoch_seconds() - STORAGE_HISTORY_SECONDS)
        .bind(MAX_STORAGE_POINTS)
        .fetch_all(&pool)
        .await?
        .into_iter()
        .map(|row| {
            Ok(StoragePoint {
                at: row.try_get("at")?,
                bytes: row.try_get("total_bytes")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
        recent.reverse();
        recent
    };
    pool.close().await;
    Ok(points)
}

struct Sample {
    at: i64,
    document: Vec<u8>,
}

async fn open_writer(path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(2));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("PRAGMA auto_vacuum=INCREMENTAL")
        .execute(&pool)
        .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS samples (at INTEGER PRIMARY KEY NOT NULL, payload BLOB NOT NULL)")
        .execute(&pool).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS storage_usage (at INTEGER PRIMARY KEY NOT NULL, total_bytes INTEGER NOT NULL)")
        .execute(&pool).await?;
    Ok(pool)
}

async fn persist(pool: &SqlitePool, batch: &mut Vec<Sample>) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let samples = std::mem::take(batch);
    let encoded = tokio::task::spawn_blocking(move || -> Result<Vec<(i64, Vec<u8>)>> {
        samples
            .into_iter()
            .map(|sample| Ok((sample.at, zstd::bulk::compress(&sample.document, 1)?)))
            .collect()
    })
    .await??;
    let mut tx = pool.begin().await?;
    for (at, payload) in encoded {
        sqlx::query("INSERT OR REPLACE INTO samples (at, payload) VALUES (?, ?)")
            .bind(at)
            .bind(payload)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn sweep(pool: &SqlitePool, hours: u32) -> Result<()> {
    let now = epoch_seconds();
    let cutoff = now - i64::from(hours) * 3600;
    let old_1s = now - 900;
    let old_10s = now - 6 * 3600;
    let old_60s = now - 3 * 86400;
    sqlx::query("DELETE FROM samples WHERE at < ?")
        .bind(cutoff)
        .execute(pool)
        .await?;
    for (limit, step) in [(old_1s, 10i64), (old_10s, 60), (old_60s, 300)] {
        sqlx::query("DELETE FROM samples WHERE at < ? AND at >= ? AND at % ? != 0")
            .bind(limit)
            .bind(cutoff)
            .bind(step)
            .execute(pool)
            .await?;
    }
    sqlx::query("PRAGMA incremental_vacuum(128)")
        .execute(pool)
        .await?;
    Ok(())
}

async fn writer(pool: SqlitePool, mut channel: mpsc::Receiver<Sample>, config: Weak<App>) {
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    let mut last_storage_sample = 0i64;
    let mut flush_tick = tokio::time::interval(Duration::from_secs(5));
    let mut maintenance = tokio::time::interval(Duration::from_secs(60));
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            sample = channel.recv() => match sample {
                Some(sample) => {
                    batch.push(sample);
                    if batch.len() >= BATCH_SIZE {
                        if let Err(error) = persist(&pool, &mut batch).await { tracing::warn!(%error, "local metrics batch failed"); }
                    }
                }
                None => break,
            },
            _ = flush_tick.tick() => {
                if let Err(error) = persist(&pool, &mut batch).await { tracing::warn!(%error, "local metrics flush failed"); }
            }
            _ = maintenance.tick() => {
                if let Some(app) = config.upgrade() {
                    if let Err(error) = sweep(&pool, app.config.load().envelope.config.local_metrics.retention_hours).await {
                        tracing::warn!(%error, "local metrics retention cleanup failed");
                    }
                    let now = epoch_seconds();
                    if now - last_storage_sample >= STORAGE_SAMPLE_INTERVAL {
                        if let Some(dir) = app.policy.data_dir.as_deref() {
                            match record_storage_usage(&pool, dir).await {
                                Ok(()) => last_storage_sample = now,
                                Err(error) => tracing::warn!(%error, "local metrics storage usage sampling failed"),
                            }
                        }
                    }
                }
            }
        }
    }
    if let Err(error) = persist(&pool, &mut batch).await {
        tracing::warn!(%error, "local metrics final flush failed");
    }
    let _ = pool.close().await;
}

pub async fn sampler(config: Weak<App>, shutdown: CancellationToken) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut channel: Option<mpsc::Sender<Sample>> = None;
    let mut failed_until = 0;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = interval.tick() => {
                let Some(app) = config.upgrade() else { break; };
                if !app.config.load().envelope.config.local_metrics.enabled {
                    channel.take();
                    continue;
                }
                let now = epoch_seconds();
                if channel.is_none() {
                    if now < failed_until { continue; }
                    let Some(data_dir) = app.policy.data_dir.as_deref() else { continue; };
                    match open_writer(&path(data_dir)).await {
                        Ok(pool) => {
                            let settings = app.config.load().envelope.config.local_metrics.clone();
                            if let Err(error) = sweep(&pool, settings.retention_hours).await {
                                tracing::warn!(%error, "local metrics initial cleanup failed");
                            }
                            let (tx, rx) = mpsc::channel(32);
                            app.tunnels.spawn(writer(pool, rx, config.clone()));
                            channel = Some(tx);
                        }
                        Err(error) => {
                            tracing::warn!(%error, "local metrics storage unavailable; retry in 60s");
                            failed_until = now + 60;
                            continue;
                        }
                    }
                }
                let document = match serde_json::to_vec(&crate::admin::local_metrics_snapshot(&app)) {
                    Ok(document) if document.len() <= MAX_SAMPLE_BYTES => document,
                    Ok(_) => { tracing::warn!("local metrics snapshot exceeds 512 KiB; skipping"); continue; }
                    Err(error) => { tracing::warn!(%error, "local metrics serialization failed"); continue; }
                };
                if let Some(sender) = &channel {
                    match sender.try_send(Sample { at: now, document }) {
                        Ok(()) => {},
                        Err(mpsc::error::TrySendError::Closed(_)) => channel = None,
                        Err(mpsc::error::TrySendError::Full(_)) => tracing::warn!("local metrics writer queue full; dropping sample"),
                    }
                }
            }
        }
    }
    drop(channel);
}

#[derive(Debug, Serialize)]
pub struct HistoricalSample {
    pub at: i64,
    pub status: Value,
}

pub async fn history(data_dir: &Path, seconds: u32, step: u32) -> Result<Vec<HistoricalSample>> {
    let database = path(data_dir);
    if !database.is_file() {
        return Ok(Vec::new());
    }
    let options = SqliteConnectOptions::new()
        .filename(&database)
        .read_only(true)
        .busy_timeout(Duration::from_secs(2));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let cutoff = epoch_seconds() - i64::from(seconds);
    let rows = sqlx::query(
        "SELECT at, payload FROM samples WHERE at >= ? AND at % ? = 0 ORDER BY at DESC LIMIT ?",
    )
    .bind(cutoff)
    .bind(i64::from(step))
    .bind(i64::from(MAX_HISTORY_POINTS))
    .fetch_all(&pool)
    .await?;
    pool.close().await;
    let decoded = tokio::task::spawn_blocking(move || -> Result<Vec<HistoricalSample>> {
        let mut output = Vec::with_capacity(rows.len());
        for row in rows.into_iter().rev() {
            let at: i64 = row.try_get("at")?;
            let compressed: Vec<u8> = row.try_get("payload")?;
            let body = zstd::bulk::decompress(&compressed, MAX_SAMPLE_BYTES)
                .context("invalid compressed metrics sample")?;
            output.push(HistoricalSample {
                at,
                status: serde_json::from_slice(&body)?,
            });
        }
        Ok(output)
    })
    .await??;
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_is_off_and_retention_bounded() {
        let mut settings = Settings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.retention_hours, 24);
        assert!(settings.validate().is_ok());
        for invalid in [0, 721] {
            settings.retention_hours = invalid;
            assert!(settings.validate().is_err());
        }
    }
    #[test]
    fn steps_are_bounded_and_manual_cannot_explode_results() {
        let mut settings = Settings::default();
        assert_eq!(settings.effective_step(86400, None).unwrap(), 300);
        assert_eq!(settings.effective_step(2592000, Some(1)).unwrap(), 7200);
        settings.downsampling = Downsampling::Manual;
        settings.manual_step_seconds = 5;
        assert_eq!(settings.effective_step(600, None).unwrap(), 5);
        assert!(settings.effective_step(600, Some(999)).is_err());
    }
    #[tokio::test]
    async fn storage_usage_counts_sqlite_sidecars_and_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = path(dir.path());
        assert_eq!(db_path, dir.path().join("metrics.sqlite3"));
        let pool = open_writer(&db_path).await.unwrap();
        let sizes = storage_sizes(dir.path()).await.unwrap();
        assert!(sizes.database_bytes > 0);
        assert_eq!(
            sizes.total_bytes,
            sizes.database_bytes + sizes.wal_bytes + sizes.shm_bytes
        );
        record_storage_usage(&pool, dir.path()).await.unwrap();
        let points = storage_history(dir.path()).await.unwrap();
        assert_eq!(points.len(), 1);
        assert!(points[0].bytes >= 0);
        pool.close().await;
        let persisted = storage_history(dir.path()).await.unwrap();
        assert_eq!(persisted.len(), 1);
        let missing = tempfile::tempdir().unwrap();
        assert_eq!(
            storage_sizes(missing.path()).await.unwrap(),
            StorageSizes::default()
        );
        assert!(storage_history(missing.path()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn database_roundtrip_and_retention() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let now = epoch_seconds();
        let mut batch = vec![Sample {
            at: now - 2,
            document: br#"{"metrics":{"requests":42}}"#.to_vec(),
        }];
        persist(&pool, &mut batch).await.unwrap();
        assert!(batch.is_empty());
        let results = history(dir.path(), 600, 1).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status["metrics"]["requests"], 42);
        sweep(&pool, 1).await.unwrap();
        pool.close().await;
    }
}
