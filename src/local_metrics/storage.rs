use super::{epoch_seconds, path};
use anyhow::Result;
use serde::Serialize;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const STORAGE_SAMPLE_INTERVAL: i64 = 300;
const STORAGE_HISTORY_SECONDS: i64 = 86400;
const MAX_STORAGE_POINTS: i64 = 512;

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

#[derive(Debug, Default)]
pub struct StorageHistory {
    pub samples: Vec<StoragePoint>,
    pub oldest_sample_at: Option<i64>,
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

pub(super) async fn record_storage_usage(pool: &SqlitePool, data_dir: &Path) -> Result<()> {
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

pub async fn storage_history(data_dir: &Path) -> Result<StorageHistory> {
    let database = path(data_dir);
    if !database.is_file() {
        return Ok(StorageHistory::default());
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

    let oldest_sample_at: Option<i64> = sqlx::query_scalar("SELECT MIN(at) FROM samples")
        .fetch_one(&pool)
        .await?;
    pool.close().await;
    Ok(StorageHistory {
        samples: points,
        oldest_sample_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_metrics::database::open_writer;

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
        assert_eq!(points.samples.len(), 1);
        assert!(points.samples[0].bytes >= 0);
        assert_eq!(points.oldest_sample_at, None);
        pool.close().await;
        let persisted = storage_history(dir.path()).await.unwrap();
        assert_eq!(persisted.samples.len(), 1);
        let missing = tempfile::tempdir().unwrap();
        assert_eq!(
            storage_sizes(missing.path()).await.unwrap(),
            StorageSizes::default()
        );
        assert!(storage_history(missing.path())
            .await
            .unwrap()
            .samples
            .is_empty());
    }
}
