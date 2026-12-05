use super::sample::Sample;
use super::{entities, epoch_seconds, path};
use anyhow::Result;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;
use std::path::Path;
use std::time::Duration;

pub const STORAGE_TIERS: &[(i64, i64)] = &[
    (900, 10),
    (6 * 3600, 60),
    (3 * 86400, 300),
    (30 * 86400, 3600),
];

pub(super) const SCHEMA_VERSION: i64 = 2;

pub(super) const PEAK_COLUMNS: &[(&str, &str, &str)] = &[
    ("peak_cpu", "live_system", "cpu_percent"),
    ("peak_process_cpu", "live_system", "process_cpu_percent"),
    ("peak_process_rss", "live_system", "process_rss_bytes"),
    ("peak_cache_resident", "cache", "resident_bytes"),
    ("peak_cache_transient", "cache", "transient_bytes"),
    ("peak_cache_cold", "cache", "cold_bytes"),
];

pub(super) async fn open_writer(path: &Path) -> Result<SqlitePool> {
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

    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let existing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'samples'",
    )
    .fetch_one(&pool)
    .await?;
    let reset = version != SCHEMA_VERSION && existing > 0;
    if reset {
        tracing::info!(
            version,
            "local metrics history schema changed; starting a new history"
        );
        sqlx::query("DROP TABLE samples").execute(&pool).await?;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE IF NOT EXISTS samples (at INTEGER PRIMARY KEY NOT NULL, payload BLOB NOT NULL, {})",
        PEAK_COLUMNS
            .iter()
            .map(|(column, _, _)| format!("{column} REAL"))
            .collect::<Vec<_>>()
            .join(", ")
    )))
    .execute(&pool)
    .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS storage_usage (at INTEGER PRIMARY KEY NOT NULL, total_bytes INTEGER NOT NULL)")
        .execute(&pool).await?;
    entities::create(&pool).await?;
    if version != SCHEMA_VERSION {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "PRAGMA user_version = {SCHEMA_VERSION}"
        )))
        .execute(&pool)
        .await?;
    }
    if reset {
        sqlx::query("VACUUM").execute(&pool).await?;
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&pool)
            .await?;
    }
    Ok(pool)
}

pub(super) async fn open_reader(data_dir: &Path) -> Result<Option<SqlitePool>> {
    let database = path(data_dir);
    if !database.is_file() {
        return Ok(None);
    }
    let options = SqliteConnectOptions::new()
        .filename(&database)
        .read_only(true)
        .busy_timeout(Duration::from_secs(2));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    if version != SCHEMA_VERSION {
        pool.close().await;
        return Ok(None);
    }
    Ok(Some(pool))
}

pub(super) fn peak_list(prefix: &str) -> String {
    PEAK_COLUMNS
        .iter()
        .map(|(column, _, _)| format!("{prefix}{column}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
pub(super) async fn persist(pool: &SqlitePool, batch: &mut Vec<Sample>) -> Result<()> {
    persist_tracked(pool, batch, &mut entities::Tracker::default()).await
}

pub(super) async fn persist_tracked(
    pool: &SqlitePool,
    batch: &mut Vec<Sample>,
    tracker: &mut entities::Tracker,
) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut samples = std::mem::take(batch);
    let entity_rows = samples
        .iter_mut()
        .flat_map(|sample| tracker.admit(sample.at, std::mem::take(&mut sample.entities)))
        .collect::<Vec<_>>();
    let encoded = tokio::task::spawn_blocking(move || -> Result<Vec<_>> {
        samples
            .into_iter()
            .map(|sample| {
                Ok((
                    sample.at,
                    zstd::bulk::compress(&sample.document, 1)?,
                    sample.peaks,
                ))
            })
            .collect()
    })
    .await??;
    let statement = format!(
        "INSERT OR REPLACE INTO samples (at, payload, {}) VALUES (?, ?{})",
        peak_list(""),
        ", ?".repeat(PEAK_COLUMNS.len())
    );
    let mut tx = pool.begin().await?;
    for (at, payload, peaks) in encoded {
        let mut query = sqlx::query(sqlx::AssertSqlSafe(statement.as_str()))
            .bind(at)
            .bind(payload);
        for peak in peaks {
            query = query.bind(peak);
        }
        query.execute(&mut *tx).await?;
    }
    entities::persist(&mut tx, &entity_rows).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn sweep(pool: &SqlitePool, hours: u32) -> Result<()> {
    sweep_tables(pool, hours, true).await
}

pub(super) async fn sweep_tables(pool: &SqlitePool, hours: u32, full: bool) -> Result<()> {
    let now = epoch_seconds();
    let cutoff = now - i64::from(hours) * 3600;
    entities::sweep(pool, now, cutoff, full).await?;
    sqlx::query("DELETE FROM samples WHERE at < ?")
        .bind(cutoff)
        .execute(pool)
        .await?;
    let merge = format!(
        "UPDATE samples SET {} FROM (SELECT MAX(at) AS at, {} FROM samples \
         WHERE at < ? AND at >= ? GROUP BY at / ? HAVING COUNT(*) > 1) AS agg \
         WHERE samples.at = agg.at",
        PEAK_COLUMNS
            .iter()
            .map(|(column, _, _)| format!("{column} = agg.{column}"))
            .collect::<Vec<_>>()
            .join(", "),
        PEAK_COLUMNS
            .iter()
            .map(|(column, _, _)| format!("MAX({column}) AS {column}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    for &(age, step) in STORAGE_TIERS {
        let limit = now - age;
        sqlx::query(sqlx::AssertSqlSafe(merge.as_str()))
            .bind(limit)
            .bind(cutoff)
            .bind(step)
            .execute(pool)
            .await?;
        sqlx::query("DELETE FROM samples WHERE at < ? AND at >= ? AND at NOT IN (SELECT MAX(at) FROM samples WHERE at < ? AND at >= ? GROUP BY at / ?)")
            .bind(limit).bind(cutoff)
            .bind(limit).bind(cutoff).bind(step)
            .execute(pool)
            .await?;
    }
    sqlx::query("PRAGMA incremental_vacuum(128)")
        .execute(pool)
        .await?;
    Ok(())
}
