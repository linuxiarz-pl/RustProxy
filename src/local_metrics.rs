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

pub const MAX_RETENTION_HOURS: u32 = 720;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub retention_hours: u32,
    pub sampling_interval_seconds: u32,
    pub downsampling: Downsampling,
    pub manual_step_seconds: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_hours: 24,
            sampling_interval_seconds: 5,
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
    let budget = if span > 7 * 86400 {
        120
    } else if span > 86400 {
        180
    } else {
        360
    };
    let target = span.div_ceil(budget);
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
        Ok(Sample {
            at: self.last_at,
            document: serde_json::to_vec(&self.last)?,
        })
    }
}

#[derive(Default)]
struct DiskSampler {
    pending: Option<SampleBucket>,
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
    pub status: Value,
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
}

fn history_view(status: Value, view: HistoryView) -> Value {
    let (section, fields): (&str, &[&str]) = match view {
        HistoryView::Full => return status,
        HistoryView::Overview => return overview_history_view(status),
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

// Overview replays only counters and gauges consumed by chart widgets. Keep
// full samples on disk and preserve the original API view=full contract.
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
        "SELECT s.at, s.payload FROM samples s JOIN (SELECT MAX(at) AS at FROM samples WHERE at >= ? AND at > ? GROUP BY at / ?) b ON b.at = s.at ORDER BY s.at DESC LIMIT ?",
    )
    .bind(cutoff)
    .bind(after.unwrap_or(i64::MIN))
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
                status: history_view(serde_json::from_slice(&body)?, view),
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
        for invalid in [0, 721] {
            settings.retention_hours = invalid;
            assert!(settings.validate().is_err());
        }
    }
    #[test]
    fn steps_are_bounded_and_manual_cannot_explode_results() {
        let mut settings = Settings::default();
        assert_eq!(settings.effective_step(86400, None).unwrap(), 300);
        assert_eq!(settings.effective_step(604800, None).unwrap(), 3600);
        assert_eq!(settings.effective_step(2592000, None).unwrap(), 28800);
        assert_eq!(settings.effective_step(2592000, Some(1)).unwrap(), 7200);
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
            .map(|i| Sample {
                at: start + i * 5,
                document: br#"{"metrics":{"requests":12}}"#.to_vec(),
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
        let system = history_view(source, HistoryView::System);
        assert_eq!(system["system"].as_object().unwrap().len(), 6);
        assert_eq!(system["system"]["cpu_percent"], 12.5);
        assert!(system["system"].get("host_id").is_none());
    }

    #[tokio::test]
    async fn history_cursor_returns_only_new_buckets_and_updates_last_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let start = (epoch_seconds() - 150).div_euclid(60) * 60 + 2;
        let sample = |at| Sample {
            at,
            document: format!(r#"{{"metrics":{{"requests":{at}}},"cache":{{"hits":{at}}}}}"#)
                .into_bytes(),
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
        assert_eq!(delta[0].status["cache"]["hits"], start + 2);
        assert!(delta[0].status.get("metrics").is_none());
        let overview = history(dir.path(), 600, 60, None, HistoryView::Overview)
            .await
            .unwrap();
        assert_eq!(overview.len(), 2);
        assert_eq!(overview[0].status["metrics"]["requests"], start + 2);
        assert_eq!(overview[1].status["metrics"]["requests"], start + 60);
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
        let mut batch = vec![Sample {
            at: now - 2,
            document: br#"{"metrics":{"requests":42}}"#.to_vec(),
        }];
        persist(&pool, &mut batch).await.unwrap();
        assert!(batch.is_empty());
        let usage = storage_history(dir.path()).await.unwrap();
        assert_eq!(usage.oldest_sample_at, Some(now - 2));
        let results = history(dir.path(), 600, 1, None, HistoryView::Full)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status["metrics"]["requests"], 42);
        sweep(&pool, 1).await.unwrap();
        pool.close().await;
    }
}
