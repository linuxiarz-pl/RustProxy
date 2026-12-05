use crate::runtime::App;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    Row, SqlitePool,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Weak,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub mod entities;
pub mod series;

pub const MAX_RETENTION_HOURS: u32 = 8760;
pub const MAX_HISTORY_POINTS: u32 = 600;
const MAX_SAMPLE_BYTES: usize = 512 * 1024;
const BATCH_SIZE: usize = 8;
const DISK_SAMPLE_INTERVALS: &[u32] = &[1, 5, 10, 30];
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Low,
    #[default]
    Standard,
    High,
}

impl Detail {
    pub const fn points(self) -> u32 {
        match self {
            Self::Low => 120,
            Self::Standard => 240,
            Self::High => 480,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub retention_hours: u32,
    pub sampling_interval_seconds: u32,
    pub downsampling: Downsampling,
    pub manual_step_seconds: u32,
    pub detail: Detail,
    pub entities: entities::Kinds,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_hours: 24,
            sampling_interval_seconds: 5,
            downsampling: Downsampling::Auto,
            manual_step_seconds: 60,
            detail: Detail::Standard,
            entities: entities::Kinds::default(),
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_RETENTION_HOURS).contains(&self.retention_hours) {
            bail!("local_metrics.retention_hours must be 1..=8760");
        }
        if !DISK_SAMPLE_INTERVALS.contains(&self.sampling_interval_seconds) {
            bail!("local_metrics.sampling_interval_seconds must be 1, 5, 10 or 30");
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
        let automatic = || auto_step(range_seconds, self.detail.points());
        let requested = match override_step {
            Some(0) => automatic(),
            Some(value) if STEPS.contains(&value) => value,
            Some(_) => bail!("invalid downsampling step"),
            None if self.downsampling == Downsampling::Manual => self.manual_step_seconds,
            None => automatic(),
        };
        let floor = range_seconds
            .div_ceil(MAX_HISTORY_POINTS)
            .max(self.sampling_interval_seconds);
        Ok(snap_step(requested.max(floor)))
    }
}

pub const STEPS: &[u32] = &[
    1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 14400, 21600, 28800,
    43200, 86400,
];

pub(crate) fn snap_step(target: u32) -> u32 {
    STEPS
        .iter()
        .copied()
        .find(|v| *v >= target)
        .unwrap_or(86400)
}

fn auto_step(span: u32, points: u32) -> u32 {
    snap_step(span.div_ceil(points.clamp(2, MAX_HISTORY_POINTS)))
}

pub const STORAGE_TIERS: &[(i64, i64)] = &[
    (900, 10),
    (6 * 3600, 60),
    (3 * 86400, 300),
    (30 * 86400, 3600),
];
const SCHEMA_VERSION: i64 = 2;
const PEAK_COLUMNS: &[(&str, &str, &str)] = &[
    ("peak_cpu", "live_system", "cpu_percent"),
    ("peak_process_cpu", "live_system", "process_cpu_percent"),
    ("peak_process_rss", "live_system", "process_rss_bytes"),
    ("peak_cache_resident", "cache", "resident_bytes"),
    ("peak_cache_transient", "cache", "transient_bytes"),
    ("peak_cache_cold", "cache", "cold_bytes"),
];
pub fn now_seconds() -> i64 {
    epoch_seconds()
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

struct Sample {
    at: i64,
    document: Vec<u8>,
    peaks: [Option<f64>; PEAK_COLUMNS.len()],
    entities: Vec<entities::Row>,
}

impl Sample {
    fn encode(at: i64, status: &Value) -> Result<Self> {
        Ok(Self {
            at,
            document: serde_json::to_vec(status)?,
            peaks: sample_peaks(status),
            entities: Vec::new(),
        })
    }
}

fn sample_peaks(status: &Value) -> [Option<f64>; PEAK_COLUMNS.len()] {
    let gauges = status
        .get("sample_window")
        .and_then(|window| window.get("gauges"));
    std::array::from_fn(|index| {
        let (_, section, field) = PEAK_COLUMNS[index];
        gauges
            .and_then(|gauges| gauges.get(format!("{section}.{field}")))
            .and_then(|stats| stats.get("max"))
            .or_else(|| status.get(section).and_then(|item| item.get(field)))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
    })
}

const GAUGE_FIELDS: &[(&str, &str)] = &[
    ("metrics", "active"),
    ("metrics", "active_connections"),
    ("metrics", "websocket_active"),
    ("live_system", "cpu_percent"),
    ("live_system", "process_cpu_percent"),
    ("live_system", "process_rss_bytes"),
    ("live_system", "open_fds"),
    ("live_system", "process_threads"),
    ("live_system", "network_rx_bytes_per_second"),
    ("live_system", "network_tx_bytes_per_second"),
    ("system", "cpu_percent"),
    ("system", "process_cpu_percent"),
    ("system", "process_rss_bytes"),
    ("system", "memory_used_bytes"),
    ("system", "system_swap_used_bytes"),
    ("cache", "resident_bytes"),
    ("cache", "transient_bytes"),
    ("cache", "fill_bytes_active"),
    ("cache", "cold_queue_bytes"),
    ("cache", "cold_bytes"),
];

#[derive(Default)]
struct GaugeAggregate {
    count: u32,
    min: f64,
    max: f64,
    sum: f64,
}

impl GaugeAggregate {
    fn add(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        if self.count == 0 {
            self.min = value;
            self.max = value;
        } else {
            self.min = self.min.min(value);
            self.max = self.max.max(value);
        }
        self.count += 1;
        self.sum += value;
    }
}

struct SampleBucket {
    kinds: entities::Kinds,
    index: i64,
    interval: u32,
    first_at: i64,
    last_at: i64,
    observations: u32,
    last: Value,
    gauges: BTreeMap<String, GaugeAggregate>,
}

impl SampleBucket {
    fn new(at: i64, interval: u32, value: Value) -> Self {
        let mut bucket = Self {
            kinds: entities::Kinds::default(),
            index: at.div_euclid(i64::from(interval)),
            interval,
            first_at: at,
            last_at: at,
            observations: 0,
            last: Value::Null,
            gauges: BTreeMap::new(),
        };
        bucket.add(at, value);
        bucket
    }

    fn add(&mut self, at: i64, value: Value) {
        self.observations += 1;
        self.last_at = at;
        for (section, field) in GAUGE_FIELDS {
            if let Some(number) = value
                .get(section)
                .and_then(|item| item.get(field))
                .and_then(Value::as_f64)
            {
                self.gauges
                    .entry(format!("{section}.{field}"))
                    .or_default()
                    .add(number);
            }
        }
        self.last = value;
    }

    fn finish(mut self) -> Result<Sample> {
        let gauges = self
            .gauges
            .into_iter()
            .filter(|(_, aggregate)| aggregate.count > 0)
            .map(|(name, stats)| {
                (
                    name,
                    serde_json::json!({
                        "min": stats.min, "max": stats.max,
                        "avg": stats.sum / f64::from(stats.count), "sum": stats.sum,
                    }),
                )
            })
            .collect::<serde_json::Map<String, Value>>();
        self.last["sample_window"] = serde_json::json!({
            "interval_seconds": self.interval,
            "first_at": self.first_at,
            "last_at": self.last_at,
            "observations": self.observations,
            "gauges": gauges,
        });
        let mut sample = Sample::encode(self.last_at, &self.last)?;
        sample.entities = entities::extract(&self.last, self.kinds);
        Ok(sample)
    }
}

#[derive(Default)]
struct DiskSampler {
    pending: Option<SampleBucket>,
    kinds: entities::Kinds,
}

impl DiskSampler {
    fn observe(&mut self, at: i64, interval: u32, value: Value) -> Result<Option<Sample>> {
        let index = at.div_euclid(i64::from(interval));
        let complete = match self.pending.as_ref() {
            Some(bucket)
                if bucket.index != index || bucket.interval != interval || at < bucket.last_at =>
            {
                self.pending.take().map(SampleBucket::finish).transpose()?
            }
            _ => None,
        };
        if let Some(bucket) = &mut self.pending {
            bucket.add(at, value);
        } else {
            self.pending = Some(SampleBucket::new(at, interval, value));
        }
        if let Some(bucket) = &mut self.pending {
            bucket.kinds = self.kinds;
        }
        Ok(complete)
    }

    fn clear(&mut self) {
        self.pending = None;
    }

    fn finish(&mut self) -> Result<Option<Sample>> {
        self.pending.take().map(SampleBucket::finish).transpose()
    }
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

fn peak_list(prefix: &str) -> String {
    PEAK_COLUMNS
        .iter()
        .map(|(column, _, _)| format!("{prefix}{column}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
async fn persist(pool: &SqlitePool, batch: &mut Vec<Sample>) -> Result<()> {
    persist_tracked(pool, batch, &mut entities::Tracker::default()).await
}

async fn persist_tracked(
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

async fn sweep(pool: &SqlitePool, hours: u32) -> Result<()> {
    sweep_tables(pool, hours, true).await
}

async fn sweep_tables(pool: &SqlitePool, hours: u32, full: bool) -> Result<()> {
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

async fn writer(pool: SqlitePool, mut channel: mpsc::Receiver<Sample>, config: Weak<App>) {
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    let mut last_storage_sample = 0i64;
    let mut tracker = entities::Tracker::default();
    let mut flush_tick = tokio::time::interval(Duration::from_secs(5));
    let mut maintenance = tokio::time::interval(Duration::from_secs(60));
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if config
            .upgrade()
            .is_some_and(|app| !app.config.load().envelope.config.local_metrics.enabled)
        {
            batch.clear();
            pool.close().await;
            return;
        }
        tokio::select! {
            sample = channel.recv() => match sample {
                Some(sample) => {
                    batch.push(sample);
                    if batch.len() >= BATCH_SIZE {
                        if let Err(error) = persist_tracked(&pool, &mut batch, &mut tracker).await { tracing::warn!(%error, "local metrics batch failed"); }
                    }
                }
                None => break,
            },
            _ = flush_tick.tick() => {
                if let Err(error) = persist_tracked(&pool, &mut batch, &mut tracker).await { tracing::warn!(%error, "local metrics flush failed"); }
            }
            _ = maintenance.tick() => {
                if let Some(app) = config.upgrade() {
                    if let Err(error) = sweep_tables(&pool, app.config.load().envelope.config.local_metrics.retention_hours, false).await {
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
    if let Err(error) = persist_tracked(&pool, &mut batch, &mut tracker).await {
        tracing::warn!(%error, "local metrics final flush failed");
    }
    let _ = pool.close().await;
}

pub async fn sampler(config: Weak<App>, shutdown: CancellationToken) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut channel: Option<mpsc::Sender<Sample>> = None;
    let mut disk_sampler = DiskSampler::default();
    let mut failed_until = 0;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = interval.tick() => {
                let Some(app) = config.upgrade() else { break; };
                let settings = app.config.load().envelope.config.local_metrics.clone();
                if !settings.enabled {
                    disk_sampler.clear();
                    channel.take();
                    continue;
                }
                let now = epoch_seconds();
                if channel.is_none() {
                    if now < failed_until { continue; }
                    let Some(data_dir) = app.policy.data_dir.as_deref() else { continue; };
                    match open_writer(&path(data_dir)).await {
                        Ok(pool) => {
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
                let status = crate::admin::local_metrics_snapshot(&app);
                disk_sampler.kinds = settings.entities;
                match disk_sampler.observe(now, settings.sampling_interval_seconds, status) {
                    Ok(Some(sample)) => send_sample(&mut channel, sample),
                    Ok(None) => {},
                    Err(error) => tracing::warn!(%error, "local metrics sampling failed"),
                }
            }
        }
    }
    if let Ok(Some(sample)) = disk_sampler.finish() {
        send_sample(&mut channel, sample);
    }
    drop(channel);
}

fn send_sample(channel: &mut Option<mpsc::Sender<Sample>>, sample: Sample) {
    if sample.document.len() > MAX_SAMPLE_BYTES {
        tracing::warn!("local metrics aggregate exceeds 512 KiB; skipping");
        return;
    }
    if let Some(sender) = channel {
        match sender.try_send(sample) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Closed(_)) => *channel = None,
            Err(mpsc::error::TrySendError::Full(_)) => {
                tracing::warn!("local metrics writer queue full; dropping sample")
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct HistoricalSample {
    pub at: i64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub peaks: BTreeMap<String, f64>,
    pub status: Box<serde_json::value::RawValue>,
}

#[derive(Clone, Copy, Debug)]
pub struct HistoryRequest {
    pub seconds: u32,
    pub step: u32,
    pub after: Option<i64>,
    pub view: HistoryView,
    pub before: Option<i64>,
    pub until: Option<i64>,
}
pub fn complete_before(now: i64, step: u32, sampling_interval: u32) -> i64 {
    let grace = i64::from(sampling_interval) + 6;
    (now - grace).div_euclid(i64::from(step.max(1))) * i64::from(step.max(1))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryView {
    #[default]
    Full,
    Overview,
    Cache,
    Transform,
    System,
    Proxy,
}

const PROXY_SECTIONS: &[(&str, &[&str])] = &[
    ("metrics", &[]),
    ("live_system", &[]),
    ("system", &[]),
    ("memory_allocator", &[]),
    (
        "cache",
        &[
            "hits",
            "misses",
            "bypasses",
            "entries",
            "resident_bytes",
            "transient_bytes",
            "cold_bytes",
            "evictions",
        ],
    ),
    (
        "transform_metrics",
        &[
            "applied",
            "cache_hits",
            "skipped",
            "errors",
            "original_bytes",
            "saved_bytes",
        ],
    ),
];

fn proxy_history_view(status: Value) -> Value {
    let mut result = serde_json::Map::new();
    for (section, fields) in PROXY_SECTIONS {
        let Some(source) = status.get(*section).and_then(Value::as_object) else {
            continue;
        };
        let selected = source
            .iter()
            .filter(|(key, value)| {
                if fields.is_empty() {
                    value.is_number() || key.as_str() == "load_average"
                } else {
                    fields.contains(&key.as_str())
                }
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>();
        result.insert((*section).to_owned(), Value::Object(selected));
    }
    Value::Object(result)
}

fn history_view(status: Value, view: HistoryView) -> Value {
    let (section, fields): (&str, &[&str]) = match view {
        HistoryView::Full => return status,
        HistoryView::Overview => return overview_history_view(status),
        HistoryView::Proxy => return proxy_history_view(status),
        HistoryView::Cache => (
            "cache",
            &["hits", "misses", "bypasses", "resident_bytes", "cold_bytes"],
        ),
        HistoryView::Transform => (
            "transform_metrics",
            &["applied", "cache_hits", "skipped", "errors"],
        ),
        HistoryView::System => (
            "system",
            &[
                "cpu_percent",
                "process_cpu_percent",
                "memory_used_bytes",
                "process_rss_bytes",
                "network_rx_bytes_per_second",
                "network_tx_bytes_per_second",
            ],
        ),
    };
    let source = status.get(section).and_then(Value::as_object);
    let selected = fields
        .iter()
        .filter_map(|field| {
            source?
                .get(*field)
                .map(|value| ((*field).to_owned(), value.clone()))
        })
        .collect::<serde_json::Map<_, _>>();
    let mut result = serde_json::Map::new();
    result.insert(section.to_owned(), Value::Object(selected));
    Value::Object(result)
}

fn keep_fields(value: &mut Value, fields: &[&str]) {
    if let Some(object) = value.as_object_mut() {
        object.retain(|key, _| fields.contains(&key.as_str()));
    }
}

fn overview_history_view(mut status: Value) -> Value {
    let Some(root) = status.as_object_mut() else {
        return status;
    };
    let docker_pools: BTreeSet<String> = root
        .get("docker")
        .and_then(|docker| docker.get("agents"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|agent| {
            agent
                .get("published_pool_ids")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    root.retain(|key, _| {
        [
            "revision",
            "metrics",
            "system",
            "memory_allocator",
            "live_system",
            "cache",
            "transform_metrics",
            "backend_pools",
            "web_server_metrics",
            "vhost_metrics",
            "streams",
            "docker",
            "sample_window",
        ]
        .contains(&key.as_str())
    });

    if let Some(cache) = root.get_mut("cache") {
        keep_fields(
            cache,
            &[
                "hits",
                "misses",
                "bypasses",
                "entries",
                "resident_bytes",
                "hot_logical_bytes",
                "hot_allocated_bytes",
                "hot_limit_bytes",
                "transient_bytes",
                "transient_limit_bytes",
                "cold_queue_bytes",
                "cold_queue_limit_bytes",
                "cold_bytes",
                "cold_limit_bytes",
                "cold_entries",
                "cold_limit_entries",
                "fill_bytes_active",
                "cold_write_bytes_active",
                "cold_read_bytes_active",
                "evictions",
                "expired",
            ],
        );
    }
    if let Some(interfaces) = root
        .get_mut("live_system")
        .and_then(|system| system.get_mut("network_interfaces"))
        .and_then(Value::as_array_mut)
    {
        for interface in interfaces {
            keep_fields(
                interface,
                &["name", "rx_bytes_per_second", "tx_bytes_per_second"],
            );
        }
    }
    if let Some(pools) = root.get_mut("backend_pools").and_then(Value::as_array_mut) {
        for pool in pools {
            keep_fields(pool, &["id", "members"]);
            if let Some(members) = pool.get_mut("members").and_then(Value::as_array_mut) {
                for member in members {
                    keep_fields(
                        member,
                        &[
                            "id",
                            "status",
                            "protocol",
                            "url",
                            "health_mode",
                            "health_check_enabled",
                            "healthy",
                            "active",
                            "requests",
                            "errors",
                            "bytes_in",
                            "bytes_out",
                            "http_5xx_total",
                            "timeouts_total",
                            "connect_errors_total",
                            "dns_errors_total",
                            "tls_errors_total",
                            "io_errors_total",
                            "retry_attempts_total",
                            "retry_successes_total",
                            "queue_timeouts_total",
                            "capacity_rejections_total",
                            "max_concurrent_requests",
                            "last_probe_ms",
                            "latency_ms",
                            "upstream_client_rotations_total",
                            "upstream_client_generation",
                            "upstream_client_generation_age_seconds",
                        ],
                    );
                }
            }
        }
    }
    if let Some(services) = root
        .get_mut("web_server_metrics")
        .and_then(Value::as_object_mut)
    {
        for service in services.values_mut() {
            keep_fields(service, &["web", "php"]);
            if let Some(web) = service.get_mut("web") {
                keep_fields(
                    web,
                    &[
                        "requests",
                        "response_headers_us",
                        "response_bytes",
                        "status_2xx",
                        "status_3xx",
                        "status_4xx",
                        "status_5xx",
                        "static_requests",
                        "php_requests",
                        "other_requests",
                        "methods",
                        "selected_status",
                        "active_headers",
                    ],
                );
            }
            if let Some(php) = service.get_mut("php") {
                keep_fields(php, &["metrics", "capacity_limit", "capacity_used"]);
                if let Some(metrics) = php.get_mut("metrics") {
                    keep_fields(
                        metrics,
                        &[
                            "requests",
                            "response_headers_us",
                            "response_bytes",
                            "failures",
                        ],
                    );
                }
            }
        }
    }
    if let Some(vhosts) = root.get_mut("vhost_metrics").and_then(Value::as_object_mut) {
        vhosts.retain(|id, _| docker_pools.contains(id));
        for metrics in vhosts.values_mut() {
            keep_fields(metrics, &["requests", "active", "errors"]);
        }
    }
    if let Some(streams) = root.get_mut("streams") {
        keep_fields(streams, &["active", "metrics"]);
        if let Some(metrics) = streams.get_mut("metrics").and_then(Value::as_object_mut) {
            for stream in metrics.values_mut() {
                keep_fields(stream, &["active", "bytes_in", "bytes_out", "backends"]);
                if let Some(backends) = stream.get_mut("backends").and_then(Value::as_array_mut) {
                    for backend in backends {
                        keep_fields(backend, &["status", "enabled", "drain"]);
                    }
                }
            }
        }
    }
    if let Some(docker) = root.get_mut("docker") {
        keep_fields(docker, &["agents"]);
        if let Some(agents) = docker.get_mut("agents").and_then(Value::as_array_mut) {
            for agent in agents {
                keep_fields(
                    agent,
                    &[
                        "id",
                        "name",
                        "enabled",
                        "observed",
                        "ok",
                        "services",
                        "published_pool_ids",
                        "missing_services",
                        "system",
                    ],
                );
                if let Some(system) = agent.get_mut("system") {
                    keep_fields(
                        system,
                        &[
                            "os",
                            "uptime_seconds",
                            "cpu_percent",
                            "memory_total_bytes",
                            "memory_available_bytes",
                            "load1",
                            "cpu_count",
                            "network_rx_bytes_per_second",
                            "network_tx_bytes_per_second",
                            "containers_running",
                            "containers_total",
                            "images",
                            "runtime",
                        ],
                    );
                }
            }
        }
    }
    if let Some(window) = root.get_mut("sample_window") {
        if let Some(gauges) = window.get_mut("gauges").and_then(Value::as_object_mut) {
            gauges.retain(|key, _| {
                [
                    "live_system.cpu_percent",
                    "live_system.process_cpu_percent",
                    "live_system.process_rss_bytes",
                    "cache.resident_bytes",
                    "cache.transient_bytes",
                    "cache.cold_bytes",
                ]
                .contains(&key.as_str())
            });
            for stats in gauges.values_mut() {
                keep_fields(stats, &["max"]);
            }
        }
    }
    status
}

pub async fn history(
    data_dir: &Path,
    seconds: u32,
    step: u32,
    after: Option<i64>,
    view: HistoryView,
) -> Result<Vec<HistoricalSample>> {
    read_history(
        data_dir,
        HistoryRequest {
            seconds,
            step,
            after,
            view,
            before: None,
            until: None,
        },
    )
    .await
}

async fn open_reader(data_dir: &Path) -> Result<Option<SqlitePool>> {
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

#[derive(Clone, Copy, Debug)]
pub struct EntityRequest<'a> {
    pub kind: entities::Kind,
    pub id: &'a str,
    pub seconds: u32,
    pub step: u32,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub until: Option<i64>,
}

pub async fn entity_ids(
    data_dir: &Path,
    kind: entities::Kind,
    seconds: u32,
) -> Result<Vec<String>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let ids = entities::ids(&pool, kind, epoch_seconds() - i64::from(seconds)).await;
    pool.close().await;
    ids
}

pub async fn entity_summaries(
    data_dir: &Path,
    kind: entities::Kind,
    seconds: u32,
    spark_step: u32,
) -> Result<Vec<entities::Summary>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let rows = entities::summaries(
        &pool,
        kind,
        epoch_seconds() - i64::from(seconds),
        spark_step,
    )
    .await;
    pool.close().await;
    rows
}

pub async fn entity_history(
    data_dir: &Path,
    request: EntityRequest<'_>,
) -> Result<Vec<Vec<Value>>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let rows = entities::read(
        &pool,
        entities::Request {
            kind: request.kind,
            id: request.id,
            from: request.until.unwrap_or_else(epoch_seconds) - i64::from(request.seconds),
            after: request.after,
            before: request.before,
            step: request.step,
            limit: MAX_HISTORY_POINTS,
        },
    )
    .await;
    pool.close().await;
    rows
}

pub async fn read_history(
    data_dir: &Path,
    request: HistoryRequest,
) -> Result<Vec<HistoricalSample>> {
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
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    if version != SCHEMA_VERSION {
        pool.close().await;
        return Ok(Vec::new());
    }
    let cutoff = request.until.unwrap_or_else(epoch_seconds) - i64::from(request.seconds);
    let peaks = peak_list("b.");
    let maxima = PEAK_COLUMNS
        .iter()
        .map(|(column, _, _)| format!("MAX({column}) AS {column}"))
        .collect::<Vec<_>>()
        .join(", ");

    let sql = format!(
        "SELECT s.at, s.payload, {peaks} FROM samples s JOIN \
         (SELECT MAX(at) AS at, {maxima} FROM samples WHERE at >= ? AND at > ? AND at < ? GROUP BY at / ?) b \
         ON b.at = s.at ORDER BY s.at DESC LIMIT ?"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(cutoff)
        .bind(request.after.unwrap_or(i64::MIN))
        .bind(request.before.unwrap_or(i64::MAX))
        .bind(i64::from(request.step.max(1)))
        .bind(i64::from(MAX_HISTORY_POINTS))
        .fetch_all(&pool)
        .await?;
    pool.close().await;
    let view = request.view;
    let decoded = tokio::task::spawn_blocking(move || -> Result<Vec<HistoricalSample>> {
        let mut output = Vec::with_capacity(rows.len());
        for row in rows.into_iter().rev() {
            let at: i64 = row.try_get("at")?;
            let mut peaks = BTreeMap::new();
            for (column, section, field) in PEAK_COLUMNS {
                if let Some(value) = row.try_get::<Option<f64>, _>(*column)? {
                    peaks.insert(format!("{section}.{field}"), value);
                }
            }
            let compressed: Vec<u8> = row.try_get("payload")?;
            let body = zstd::bulk::decompress(&compressed, MAX_SAMPLE_BYTES)
                .context("invalid compressed metrics sample")?;
            let status = if view == HistoryView::Full {
                serde_json::value::RawValue::from_string(String::from_utf8(body)?)?
            } else {
                serde_json::value::to_raw_value(&history_view(
                    serde_json::from_slice(&body)?,
                    view,
                ))?
            };
            output.push(HistoricalSample { at, peaks, status });
        }
        Ok(output)
    })
    .await??;
    Ok(decoded)
}

pub async fn metric_catalog(data_dir: &Path, seconds: u32) -> Result<Vec<String>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let cutoff = epoch_seconds() - i64::from(seconds);
    let payloads: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT payload FROM (SELECT payload FROM samples ORDER BY at DESC LIMIT 1) \
         UNION ALL SELECT payload FROM (SELECT payload FROM samples WHERE at >= ? ORDER BY at LIMIT 1)",
    )
    .bind(cutoff)
    .fetch_all(&pool)
    .await?;
    pool.close().await;
    tokio::task::spawn_blocking(move || -> Result<Vec<String>> {
        let mut paths = BTreeSet::new();
        for payload in payloads {
            let body = zstd::bulk::decompress(&payload, MAX_SAMPLE_BYTES)
                .context("invalid compressed metrics sample")?;
            series::flatten(&serde_json::from_slice(&body)?, &mut paths);
        }
        Ok(paths.into_iter().collect())
    })
    .await?
}

pub async fn metric_series(
    data_dir: &Path,
    request: HistoryRequest,
    paths: &[String],
) -> Result<Vec<Vec<Value>>> {
    let parsed = paths
        .iter()
        .map(|path| series::parse(path))
        .collect::<Result<Vec<_>>>()?;
    let peaks = paths
        .iter()
        .map(|path| {
            PEAK_COLUMNS
                .iter()
                .find(|(_, section, field)| *path == format!("/{section}/{field}"))
                .map(|(_, section, field)| format!("{section}.{field}"))
        })
        .collect::<Vec<_>>();
    let samples = read_history(
        data_dir,
        HistoryRequest {
            view: HistoryView::Full,
            ..request
        },
    )
    .await?;
    tokio::task::spawn_blocking(move || -> Result<Vec<Vec<Value>>> {
        samples
            .into_iter()
            .map(|sample| {
                let status: Value = serde_json::from_str(sample.status.get())?;
                let mut row = Vec::with_capacity(parsed.len() + 1);
                row.push(Value::from(sample.at));
                for (segments, peak) in parsed.iter().zip(&peaks) {
                    let value = peak
                        .as_ref()
                        .and_then(|key| sample.peaks.get(key).copied())
                        .or_else(|| series::resolve(&status, segments));
                    row.push(value.map_or(Value::Null, Value::from));
                }
                Ok(row)
            })
            .collect()
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status(sample: &HistoricalSample) -> Value {
        serde_json::from_str(sample.status.get()).unwrap()
    }
    #[test]
    fn default_is_off_and_retention_bounded() {
        let mut settings = Settings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.retention_hours, 24);
        assert_eq!(settings.sampling_interval_seconds, 5);
        assert!(settings.validate().is_ok());
        for invalid in [0, 2, 15, 31] {
            settings.sampling_interval_seconds = invalid;
            assert!(settings.validate().is_err());
        }
        for valid in [1, 5, 10, 30] {
            settings.sampling_interval_seconds = valid;
            assert!(settings.validate().is_ok());
        }
        for invalid in [0, 8761] {
            settings.retention_hours = invalid;
            assert!(settings.validate().is_err());
        }
        for valid in [1, 720, 8760] {
            settings.retention_hours = valid;
            assert!(settings.validate().is_ok());
        }
        assert_eq!(settings.effective_step(31_536_000, None).unwrap(), 86400);
    }
    #[test]
    fn steps_are_bounded_and_manual_cannot_explode_results() {
        let mut settings = Settings::default();
        assert_eq!(settings.effective_step(900, None).unwrap(), 5);
        assert_eq!(settings.effective_step(86400, None).unwrap(), 600);
        assert_eq!(settings.effective_step(604800, None).unwrap(), 3600);
        assert_eq!(settings.effective_step(2592000, None).unwrap(), 10800);
        assert_eq!(settings.effective_step(2592000, Some(1)).unwrap(), 7200);
        settings.detail = Detail::High;
        assert_eq!(settings.effective_step(86400, None).unwrap(), 300);
        settings.detail = Detail::Low;
        assert_eq!(settings.effective_step(86400, None).unwrap(), 900);
        settings.sampling_interval_seconds = 30;
        assert_eq!(settings.effective_step(600, Some(1)).unwrap(), 30);
        settings.sampling_interval_seconds = 5;
        for range in [60, 900, 3600, 86400, 604800, 2592000] {
            for detail in [Detail::Low, Detail::Standard, Detail::High] {
                settings.detail = detail;
                let step = settings.effective_step(range, None).unwrap();
                assert!(
                    range.div_ceil(step) <= detail.points(),
                    "{range} {detail:?}"
                );
            }
        }
        settings.detail = Detail::Standard;
        settings.downsampling = Downsampling::Manual;
        settings.manual_step_seconds = 5;
        assert_eq!(settings.effective_step(600, None).unwrap(), 5);
        assert!(settings.effective_step(600, Some(999)).is_err());
    }
    #[test]
    fn sampled_windows_keep_cumulative_counters_and_gauge_extrema() {
        let mut sampler = DiskSampler::default();
        let mut completed = None;
        for (i, cpu) in [5, 20, 99, 10, 1, 8].into_iter().enumerate() {
            let at = 100 + i as i64;
            completed = sampler
                .observe(
                    at,
                    5,
                    serde_json::json!({
                        "metrics": {"requests": 100 + i, "active": i},
                        "live_system": {"cpu_percent": cpu},
                    }),
                )
                .unwrap()
                .or(completed);
        }
        let sample = completed.expect("one aggregated 5s bucket");
        assert_eq!(sample.at, 104);
        let decoded: Value = serde_json::from_slice(&sample.document).unwrap();
        assert_eq!(decoded["metrics"]["requests"], 104);
        assert_eq!(decoded["sample_window"]["observations"], 5);
        assert_eq!(decoded["sample_window"]["first_at"], 100);
        assert_eq!(decoded["sample_window"]["last_at"], 104);
        let stats = &decoded["sample_window"]["gauges"]["live_system.cpu_percent"];
        assert_eq!(stats["min"], 1.0);
        assert_eq!(stats["max"], 99.0);
        assert_eq!(stats["sum"], 135.0);
        assert_eq!(stats["avg"], 27.0);
        assert_eq!(sampler.finish().unwrap().unwrap().at, 105);
    }

    #[test]
    fn sampling_interval_change_finishes_old_bucket_without_losing_new_sample() {
        let mut sampler = DiskSampler::default();
        assert!(sampler
            .observe(100, 30, serde_json::json!({"metrics":{"requests": 4}}))
            .unwrap()
            .is_none());
        let former = sampler
            .observe(101, 5, serde_json::json!({"metrics":{"requests": 6}}))
            .unwrap()
            .unwrap();
        assert_eq!(former.at, 100);
        let latest = sampler.finish().unwrap().unwrap();
        assert_eq!(latest.at, 101);
        assert_eq!(
            serde_json::from_slice::<Value>(&latest.document).unwrap()["metrics"]["requests"],
            6
        );
    }

    #[tokio::test]
    async fn non_aligned_disk_samples_survive_sweep_and_history_bucketing() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let start = (epoch_seconds() - 1800).div_euclid(5) * 5 + 4;
        let mut batch = (0..60)
            .map(|i| {
                Sample::encode(
                    start + i * 5,
                    &serde_json::json!({"metrics":{"requests":12}}),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        persist(&pool, &mut batch).await.unwrap();
        sweep(&pool, 1).await.unwrap();
        let points = history(dir.path(), 3600, 60, None, HistoryView::Full)
            .await
            .unwrap();
        assert!(!points.is_empty());
        assert!(points.len() <= 6);
        pool.close().await;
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

    #[test]
    fn overview_view_removes_repeated_non_chart_fields_without_changing_full() {
        let source = serde_json::json!({
            "revision": 9,
            "metrics": {"requests": 42},
            "cache": {"hits": 3, "resident_bytes": 512, "purges": 2},
            "live_system": {"cpu_percent": 2.0, "network_interfaces": [{
                "name": "eth0", "rx_bytes_per_second": 3, "tx_bytes_per_second": 4,
                "debug_address": "private",
            }]},
            "backend_pools": [{"id": "pool1", "debug": "private", "members": [{
                "id": "node", "requests": 5, "errors": 0, "status": "up",
                "debug": "private",
            }]}],
            "web_server_metrics": {"web": {"web": {"requests": 10, "debug": "private"},
                "php": {"metrics": {"requests": 1, "failures": [0], "debug": "private"},
                    "capacity_used": 1, "debug": "private"}}},
            "vhost_metrics": {
                "docker-pool": {"requests": 6, "active": 1, "errors": 0, "debug": "private"},
                "unrelated": {"requests": 10, "debug": "private"}
            },
            "docker": {"agents": [{"id": "docker1", "ok": true,
                "published_pool_ids": ["docker-pool"], "debug": "private",
                "system": {"cpu_percent": 3, "containers_running": 2, "private_inventory": [1, 2, 3]}
            }], "alerts": ["private"]},
            "streams": {"active": [{"id": "tcp1", "protocol": "tcp"}],
                "metrics": {"tcp1": {"bytes_in": 7, "active": 1, "sessions_total": 4,
                    "backends": [{"status": "healthy", "address": "private"}]}}},
            "sample_window": {"observations": 5, "gauges": {
                "live_system.cpu_percent": {"min": 1.0, "max": 99.0, "avg": 50.0},
                "metrics.active": {"min": 1, "max": 6}
            }},
            "private_top_level": "private"
        });
        assert_eq!(history_view(source.clone(), HistoryView::Full), source);
        let compact = history_view(source.clone(), HistoryView::Overview);
        assert_eq!(compact["metrics"]["requests"], 42);
        assert_eq!(compact["cache"]["hits"], 3);
        assert!(compact["cache"].get("purges").is_none());
        assert!(compact.get("private_top_level").is_none());
        assert!(compact["live_system"]["network_interfaces"][0]
            .get("debug_address")
            .is_none());
        assert!(compact["backend_pools"][0].get("debug").is_none());
        assert_eq!(
            compact["web_server_metrics"]["web"]["php"]["metrics"]["requests"],
            1
        );
        assert_eq!(compact["vhost_metrics"].as_object().unwrap().len(), 1);
        assert_eq!(compact["vhost_metrics"]["docker-pool"]["active"], 1);
        assert_eq!(compact["docker"]["agents"][0]["system"]["cpu_percent"], 3);
        assert!(compact["docker"]["agents"][0]["system"]
            .get("private_inventory")
            .is_none());
        assert_eq!(compact["streams"]["metrics"]["tcp1"]["bytes_in"], 7);
        assert_eq!(
            compact["sample_window"]["gauges"]["live_system.cpu_percent"]["max"],
            99.0
        );
        assert!(
            compact["sample_window"]["gauges"]["live_system.cpu_percent"]
                .get("avg")
                .is_none()
        );
        assert!(compact["sample_window"]["gauges"]
            .get("metrics.active")
            .is_none());
        assert!(
            serde_json::to_vec(&compact).unwrap().len()
                < serde_json::to_vec(&source).unwrap().len()
        );
    }

    #[test]
    fn history_views_include_only_the_fields_used_by_each_panel() {
        let source = serde_json::json!({
            "metrics": {"requests": 100},
            "cache": {"hits": 5, "misses": 2, "bypasses": 1,
                "resident_bytes": 1024, "cold_bytes": 2048, "private_key": "never-send"},
            "transform_metrics": {"applied": 2, "cache_hits": 3, "skipped": 4, "errors": 5, "unused": 9},
            "system": {"cpu_percent": 12.5, "process_cpu_percent": 4.5,
                "memory_used_bytes": 1024, "process_rss_bytes": 512,
                "network_rx_bytes_per_second": 3, "network_tx_bytes_per_second": 2,
                "host_id": "never-send"},
        });
        assert_eq!(history_view(source.clone(), HistoryView::Full), source);
        let cache = history_view(source.clone(), HistoryView::Cache);
        assert_eq!(cache.as_object().unwrap().len(), 1);
        assert_eq!(cache["cache"].as_object().unwrap().len(), 5);
        assert_eq!(cache["cache"]["hits"], 5);
        assert!(cache["cache"].get("private_key").is_none());
        let transform = history_view(source.clone(), HistoryView::Transform);
        assert_eq!(transform["transform_metrics"].as_object().unwrap().len(), 4);
        assert_eq!(transform["transform_metrics"]["cache_hits"], 3);
        let system = history_view(source.clone(), HistoryView::System);
        assert_eq!(system["system"].as_object().unwrap().len(), 6);
        assert_eq!(system["system"]["cpu_percent"], 12.5);
        assert!(system["system"].get("host_id").is_none());
        let proxy = history_view(source, HistoryView::Proxy);
        assert_eq!(proxy["cache"]["hits"], 5);
        assert!(proxy["cache"].get("private_key").is_none());
        assert_eq!(proxy["system"]["cpu_percent"], 12.5);
        assert!(proxy["system"].get("host_id").is_none());
        assert!(proxy.get("vhost_metrics").is_none());
    }

    #[tokio::test]
    async fn metric_catalog_and_series_read_selected_paths() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let start = (epoch_seconds() - 600).div_euclid(60) * 60;
        let mut batch = (0..3)
            .map(|i| {
                let status = serde_json::json!({
                    "revision": i,
                    "metrics": {"requests": 10 * i},
                    "live_system": {"cpu_percent": 5},
                    "sample_window": {"gauges": {"live_system.cpu_percent": {"max": 50 + i}}},
                    "backend_pools": [{"id": "p", "members": [{"id": "m", "active": i}]}],
                });
                Sample::encode(start + i * 60, &status).unwrap()
            })
            .collect::<Vec<_>>();
        persist(&pool, &mut batch).await.unwrap();
        let catalog = metric_catalog(dir.path(), 3600).await.unwrap();
        assert_eq!(
            catalog,
            [
                "/backend_pools/@p/members/@m/active",
                "/live_system/cpu_percent",
                "/metrics/requests",
            ]
        );
        let paths = [
            "/metrics/requests".to_owned(),
            "/backend_pools/@p/members/@m/active".to_owned(),
            "/live_system/cpu_percent".to_owned(),
        ];
        let request = HistoryRequest {
            seconds: 3600,
            step: 60,
            after: None,
            view: HistoryView::Overview,
            before: None,
            until: None,
        };
        let rows = metric_series(dir.path(), request, &paths).await.unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[2],
            serde_json::json!([start + 120, 20.0, 2.0, 52.0])
                .as_array()
                .unwrap()
                .clone()
        );
        let window = metric_series(
            dir.path(),
            HistoryRequest {
                seconds: 60,
                until: Some(start + 60),
                before: Some(start + 61),
                ..request
            },
            &paths,
        )
        .await
        .unwrap();
        assert_eq!(window.len(), 2);
        assert!(metric_series(dir.path(), request, &["metrics".to_owned()])
            .await
            .is_err());
    }

    #[tokio::test]
    async fn history_cursor_returns_only_new_buckets_and_updates_last_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let start = (epoch_seconds() - 150).div_euclid(60) * 60 + 2;
        let sample = |at: i64| {
            Sample::encode(
                at,
                &serde_json::json!({"metrics": {"requests": at}, "cache": {"hits": at}}),
            )
            .unwrap()
        };
        let mut initial = vec![sample(start), sample(start + 1)];
        persist(&pool, &mut initial).await.unwrap();
        let first = history(dir.path(), 600, 60, None, HistoryView::Full)
            .await
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].at, start + 1);
        assert!(
            history(dir.path(), 600, 60, Some(start + 1), HistoryView::Full)
                .await
                .unwrap()
                .is_empty()
        );
        let mut additional = vec![sample(start + 2), sample(start + 60)];
        persist(&pool, &mut additional).await.unwrap();
        let delta = history(dir.path(), 600, 60, Some(start + 1), HistoryView::Cache)
            .await
            .unwrap();
        assert_eq!(
            delta.iter().map(|row| row.at).collect::<Vec<_>>(),
            vec![start + 2, start + 60]
        );
        assert_eq!(status(&delta[0])["cache"]["hits"], start + 2);
        assert!(status(&delta[0]).get("metrics").is_none());
        let overview = history(dir.path(), 600, 60, None, HistoryView::Overview)
            .await
            .unwrap();
        assert_eq!(overview.len(), 2);
        assert_eq!(status(&overview[0])["metrics"]["requests"], start + 2);
        assert_eq!(status(&overview[1])["metrics"]["requests"], start + 60);
        assert!(
            history(dir.path(), 600, 60, Some(start + 60), HistoryView::Full)
                .await
                .unwrap()
                .is_empty()
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn database_roundtrip_and_retention() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let now = epoch_seconds();
        let mut batch =
            vec![Sample::encode(now - 2, &serde_json::json!({"metrics":{"requests":42}})).unwrap()];
        persist(&pool, &mut batch).await.unwrap();
        assert!(batch.is_empty());
        let usage = storage_history(dir.path()).await.unwrap();
        assert_eq!(usage.oldest_sample_at, Some(now - 2));
        let results = history(dir.path(), 600, 1, None, HistoryView::Full)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(status(&results[0])["metrics"]["requests"], 42);
        sweep(&pool, 1).await.unwrap();
        pool.close().await;
    }

    #[test]
    fn complete_boundary_waits_for_the_disk_flush() {
        assert_eq!(complete_before(130, 60, 5), 60);
        assert_eq!(complete_before(131, 60, 5), 120);
        assert_eq!(complete_before(1_000, 300, 30), 900);
    }

    #[test]
    fn detail_is_optional_in_existing_configs() {
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "enabled": true, "retention_hours": 48, "sampling_interval_seconds": 5,
            "downsampling": "auto", "manual_step_seconds": 60
        }))
        .unwrap();
        assert_eq!(settings.detail, Detail::Standard);
        let high: Settings = serde_json::from_value(serde_json::json!({"detail": "high"})).unwrap();
        assert_eq!(high.detail.points(), 480);
        assert!(
            serde_json::from_value::<Settings>(serde_json::json!({"detail": "ultra"})).is_err()
        );
    }

    fn cpu_sample(at: i64, cpu: f64) -> Sample {
        Sample::encode(
            at,
            &serde_json::json!({
                "metrics": {"requests": at},
                "live_system": {"cpu_percent": cpu},
                "sample_window": {"gauges": {"live_system.cpu_percent": {"max": cpu}}},
                "private": "not in overview",
            }),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn bucket_peaks_survive_downsampling_and_thinning() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let start = (epoch_seconds() - 7 * 3600).div_euclid(60) * 60;
        let mut batch = (0..12)
            .map(|i| cpu_sample(start + i * 5, if i == 3 { 97.0 } else { 2.0 }))
            .collect::<Vec<_>>();
        persist(&pool, &mut batch).await.unwrap();
        let before = read_history(
            dir.path(),
            HistoryRequest {
                seconds: 8 * 3600,
                step: 60,
                after: None,
                view: HistoryView::Overview,
                before: None,
                until: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].at, start + 55);
        assert_eq!(before[0].peaks["live_system.cpu_percent"], 97.0);
        assert!(status(&before[0]).get("private").is_none());
        sweep(&pool, 24).await.unwrap();
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM samples")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
        let after = history(dir.path(), 8 * 3600, 60, None, HistoryView::Overview)
            .await
            .unwrap();
        assert_eq!(after[0].peaks["live_system.cpu_percent"], 97.0);
        pool.close().await;
    }

    #[tokio::test]
    async fn complete_reads_exclude_the_open_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let now = epoch_seconds();
        let boundary = complete_before(now, 60, 5);
        let mut batch = vec![
            cpu_sample(boundary - 10, 1.0),
            cpu_sample(boundary + 1, 2.0),
        ];
        persist(&pool, &mut batch).await.unwrap();
        let request = HistoryRequest {
            seconds: 3600,
            step: 60,
            after: None,
            view: HistoryView::Overview,
            before: Some(boundary),
            until: None,
        };
        let closed = read_history(dir.path(), request).await.unwrap();
        assert_eq!(
            closed.iter().map(|row| row.at).collect::<Vec<_>>(),
            vec![boundary - 10]
        );
        let cursor = read_history(
            dir.path(),
            HistoryRequest {
                after: Some(boundary - 10),
                ..request
            },
        )
        .await
        .unwrap();
        assert!(cursor.is_empty());
        let open = read_history(
            dir.path(),
            HistoryRequest {
                before: None,
                ..request
            },
        )
        .await
        .unwrap();
        assert_eq!(open.len(), 2);
        pool.close().await;
    }

    #[tokio::test]
    async fn other_schema_versions_start_a_new_history() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        {
            let options = SqliteConnectOptions::new()
                .filename(&file)
                .create_if_missing(true);
            let legacy = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .unwrap();
            for statement in [
                "CREATE TABLE samples (at INTEGER PRIMARY KEY NOT NULL, payload BLOB NOT NULL)",
                "CREATE TABLE storage_usage (at INTEGER PRIMARY KEY NOT NULL, total_bytes INTEGER NOT NULL)",
                "INSERT INTO samples VALUES (1, x'00')",
                "INSERT INTO storage_usage VALUES (2, 4096)",
            ] {
                sqlx::query(statement).execute(&legacy).await.unwrap();
            }
            assert!(history(dir.path(), 600, 5, None, HistoryView::Overview)
                .await
                .unwrap()
                .is_empty());
            legacy.close().await;
        }
        let pool = open_writer(&file).await.unwrap();
        let samples: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM samples")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(samples, 0);
        let usage: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM storage_usage")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(usage, 1);
        let mut batch = vec![cpu_sample(epoch_seconds() - 30, 42.0)];
        persist(&pool, &mut batch).await.unwrap();
        pool.close().await;
        let pool = open_writer(&file).await.unwrap();
        let rows = history(dir.path(), 600, 5, None, HistoryView::Overview)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].peaks["live_system.cpu_percent"], 42.0);
        pool.close().await;
    }

    #[tokio::test]
    async fn entity_history_roundtrip_skips_idle_and_keeps_peaks() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let kinds = entities::Kinds {
            vhosts: true,
            ..entities::Kinds::default()
        };
        let start = (epoch_seconds() - 7 * 3600).div_euclid(60) * 60;
        let mut tracker = entities::Tracker::default();
        let mut batch = (0..12)
            .map(|i| {
                let requests = if i < 6 { 10 } else { 10 + i };
                let status = serde_json::json!({"metrics": {"requests": i},
                    "vhost_metrics": {"app": {"requests": requests, "active": if i == 8 { 9 } else { 1 }}}});
                let mut sample = Sample::encode(start + i * 5, &status).unwrap();
                sample.entities = entities::extract(&status, kinds);
                sample
            })
            .collect::<Vec<_>>();
        persist_tracked(&pool, &mut batch, &mut tracker)
            .await
            .unwrap();
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM entity_samples")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, 8);
        let request = EntityRequest {
            kind: entities::Kind::Vhost,
            id: "app",
            seconds: 8 * 3600,
            step: 5,
            after: None,
            before: None,
            until: None,
        };
        let rows = entity_history(dir.path(), request).await.unwrap();
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0][0], start);
        assert_eq!(rows[1][0], start + 25);
        assert_eq!(rows[1][1], 10);
        let bucket = entity_history(
            dir.path(),
            EntityRequest {
                step: 60,
                ..request
            },
        )
        .await
        .unwrap();
        assert_eq!(bucket.len(), 1);
        assert_eq!(bucket[0][1], 21);
        assert_eq!(bucket[0][1 + entities::COUNTERS.len()], 9.0);
        let window = entity_history(
            dir.path(),
            EntityRequest {
                seconds: 60,
                before: Some(start + 31),
                until: Some(start + 30),
                ..request
            },
        )
        .await
        .unwrap();
        assert_eq!(window[0][0], start);
        assert!(window.len() < 8);
        assert!(window
            .iter()
            .all(|row| row[0].as_i64().unwrap() <= start + 30));
        sweep(&pool, 24).await.unwrap();
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM entity_samples")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, 1);
        let thinned = entity_history(dir.path(), request).await.unwrap();
        assert_eq!(thinned[0][1], 21);
        assert_eq!(thinned[0][1 + entities::COUNTERS.len()], 9.0);
        assert_eq!(
            entity_ids(dir.path(), entities::Kind::Vhost, 8 * 3600)
                .await
                .unwrap(),
            vec!["app".to_owned()]
        );
        assert!(entity_ids(dir.path(), entities::Kind::Docker, 8 * 3600)
            .await
            .unwrap()
            .is_empty());
        pool.close().await;
    }

    #[test]
    fn entity_kinds_are_optional_in_settings() {
        let settings: Settings =
            serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
        assert!(!settings.entities.any());
        let settings: Settings = serde_json::from_value(
            serde_json::json!({"entities": {"vhosts": true, "docker": true}}),
        )
        .unwrap();
        assert!(settings.entities.vhosts && settings.entities.docker && !settings.entities.web);
        assert!(serde_json::from_value::<Settings>(
            serde_json::json!({"entities": {"streams": true}})
        )
        .is_err());
    }

    #[tokio::test]
    async fn entity_summary_measures_from_the_row_before_the_range() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let kinds = entities::Kinds {
            vhosts: true,
            ..entities::Kinds::default()
        };
        let now = epoch_seconds();
        let sample = |at: i64, requests: u64, active: u64| {
            let status = serde_json::json!({"metrics": {"requests": 1},
                "vhost_metrics": {"app": {"requests": requests, "errors": 1, "bytes_out": requests * 10, "active": active}}});
            let mut sample = Sample::encode(at, &status).unwrap();
            sample.entities = entities::extract(&status, kinds);
            sample
        };
        let mut batch = vec![
            sample(now - 7200, 100, 1),
            sample(now - 1800, 160, 4),
            sample(now - 600, 190, 2),
            sample(now - 300, 20, 1),
        ];
        persist(&pool, &mut batch).await.unwrap();
        let summary = entity_summaries(dir.path(), entities::Kind::Vhost, 3600, 300)
            .await
            .unwrap();
        assert_eq!(summary.len(), 1);
        let app = &summary[0];
        assert_eq!(app.first_at, now - 7200);
        assert_eq!(app.last_at, now - 300);
        assert_eq!(app.counters[0], Some(110));
        assert_eq!(app.counters[3], Some(1100));
        assert_eq!(app.gauges[0], Some(4.0));
        assert_eq!(app.spark.len(), 3);
        let earlier = entity_summaries(dir.path(), entities::Kind::Vhost, 3600 * 3, 300)
            .await
            .unwrap();
        assert_eq!(earlier[0].counters[0], Some(110));
        let before_restart = {
            let mut batch = vec![sample(now - 200, 25, 1)];
            persist(&pool, &mut batch).await.unwrap();
            entity_summaries(dir.path(), entities::Kind::Vhost, 400, 60)
                .await
                .unwrap()
        };
        assert_eq!(before_restart[0].counters[0], Some(25));
        assert!(entity_summaries(dir.path(), entities::Kind::Web, 3600, 300)
            .await
            .unwrap()
            .is_empty());
        pool.close().await;
    }
}
