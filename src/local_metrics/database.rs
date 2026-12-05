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

pub(super) const SCHEMA_VERSION: i64 = 3;

pub(super) const GAUGES: &[(&str, &str, &str)] = &[
    ("active", "metrics", "active"),
    ("connections", "metrics", "active_connections"),
    ("websockets", "metrics", "websocket_active"),
    ("cpu", "live_system", "cpu_percent"),
    ("process_cpu", "live_system", "process_cpu_percent"),
    ("process_rss", "live_system", "process_rss_bytes"),
    ("open_fds", "live_system", "open_fds"),
    ("threads", "live_system", "process_threads"),
    ("rx", "live_system", "network_rx_bytes_per_second"),
    ("tx", "live_system", "network_tx_bytes_per_second"),
    ("sys_cpu", "system", "cpu_percent"),
    ("sys_process_cpu", "system", "process_cpu_percent"),
    ("sys_process_rss", "system", "process_rss_bytes"),
    ("memory_used", "system", "memory_used_bytes"),
    ("swap_used", "system", "system_swap_used_bytes"),
    ("sys_rx", "system", "network_rx_bytes_per_second"),
    ("sys_tx", "system", "network_tx_bytes_per_second"),
    ("cache_resident", "cache", "resident_bytes"),
    ("cache_transient", "cache", "transient_bytes"),
    ("cache_fill", "cache", "fill_bytes_active"),
    ("cache_cold_queue", "cache", "cold_queue_bytes"),
    ("cache_cold", "cache", "cold_bytes"),
];

const PARTS: [(&str, &str, &str); 4] = [
    ("min", "REAL", "MIN"),
    ("max", "REAL", "MAX"),
    ("sum", "REAL", "SUM"),
    ("n", "INTEGER", "SUM"),
];

pub(super) fn gauge_columns(prefix: &str) -> String {
    GAUGES
        .iter()
        .flat_map(|(name, _, _)| {
            PARTS
                .iter()
                .map(move |(part, _, _)| format!("{prefix}g_{name}_{part}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn gauge_merge() -> String {
    GAUGES
        .iter()
        .flat_map(|(name, _, _)| {
            PARTS
                .iter()
                .map(move |(part, _, merge)| format!("{merge}(g_{name}_{part}) AS g_{name}_{part}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn gauge_definitions() -> String {
    GAUGES
        .iter()
        .flat_map(|(name, _, _)| {
            PARTS
                .iter()
                .map(move |(part, kind, _)| format!("g_{name}_{part} {kind}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn read_gauges(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<[Option<Aggregate>; GAUGES.len()]> {
    use sqlx::Row as _;
    let mut output = [None; GAUGES.len()];
    for (slot, (name, _, _)) in output.iter_mut().zip(GAUGES) {
        let count: Option<i64> = row.try_get(format!("g_{name}_n").as_str())?;
        let (Some(min), Some(max), Some(sum), Some(count)) = (
            row.try_get::<Option<f64>, _>(format!("g_{name}_min").as_str())?,
            row.try_get::<Option<f64>, _>(format!("g_{name}_max").as_str())?,
            row.try_get::<Option<f64>, _>(format!("g_{name}_sum").as_str())?,
            count.filter(|count| *count > 0),
        ) else {
            continue;
        };
        *slot = Some(Aggregate {
            min,
            max,
            sum,
            count,
        });
    }
    Ok(output)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Aggregate {
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) sum: f64,
    pub(super) count: i64,
}

impl Aggregate {
    pub(super) fn single(value: f64) -> Self {
        Self {
            min: value,
            max: value,
            sum: value,
            count: 1,
        }
    }

    pub(super) fn add(&mut self, value: f64) {
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        self.sum += value;
        self.count += 1;
    }

    pub(super) fn mean(&self) -> f64 {
        self.sum / self.count as f64
    }
}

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
        sqlx::query("DROP TABLE IF EXISTS entity_samples")
            .execute(&pool)
            .await?;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE IF NOT EXISTS samples (at INTEGER PRIMARY KEY NOT NULL, payload BLOB NOT NULL, {})",
        gauge_definitions()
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
                    sample.gauges,
                ))
            })
            .collect()
    })
    .await??;
    let statement = format!(
        "INSERT OR REPLACE INTO samples (at, payload, {}) VALUES (?, ?{})",
        gauge_columns(""),
        ", ?".repeat(GAUGES.len() * PARTS.len())
    );
    let mut tx = pool.begin().await?;
    for (at, payload, gauges) in encoded {
        let mut query = sqlx::query(sqlx::AssertSqlSafe(statement.as_str()))
            .bind(at)
            .bind(payload);
        for gauge in gauges {
            query = query
                .bind(gauge.map(|item| item.min))
                .bind(gauge.map(|item| item.max))
                .bind(gauge.map(|item| item.sum))
                .bind(gauge.map(|item| item.count));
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
        GAUGES
            .iter()
            .flat_map(|(name, _, _)| {
                PARTS
                    .iter()
                    .map(move |(part, _, _)| format!("g_{name}_{part} = agg.g_{name}_{part}"))
            })
            .collect::<Vec<_>>()
            .join(", "),
        gauge_merge(),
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
