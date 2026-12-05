use super::database::{gauge_columns, gauge_merge, open_reader, read_gauges, Aggregate, GAUGES};
use super::views::{history_view, HistoryView};
use super::{epoch_seconds, series, MAX_HISTORY_POINTS, MAX_SAMPLE_BYTES};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use sqlx::Row;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct GaugeStats {
    pub min: f64,
    pub avg: f64,
    pub max: f64,
}

impl From<Aggregate> for GaugeStats {
    fn from(aggregate: Aggregate) -> Self {
        Self {
            min: aggregate.min,
            avg: aggregate.mean(),
            max: aggregate.max,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct HistoricalSample {
    pub at: i64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub gauges: BTreeMap<String, GaugeStats>,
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

pub async fn read_history(
    data_dir: &Path,
    request: HistoryRequest,
) -> Result<Vec<HistoricalSample>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let cutoff = request.until.unwrap_or_else(epoch_seconds) - i64::from(request.seconds);
    let sql = format!(
        "SELECT s.at, s.payload, {} FROM samples s JOIN \
         (SELECT MAX(at) AS at, {} FROM samples WHERE at >= ? AND at > ? AND at < ? GROUP BY at / ?) b \
         ON b.at = s.at ORDER BY s.at DESC LIMIT ?",
        gauge_columns("b."),
        gauge_merge()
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
            let gauges = read_gauges(&row)?
                .into_iter()
                .zip(GAUGES)
                .filter_map(|(aggregate, (_, section, field))| {
                    Some((format!("{section}.{field}"), aggregate?.into()))
                })
                .collect();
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
            output.push(HistoricalSample { at, gauges, status });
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
    let gauges = paths
        .iter()
        .map(|path| {
            GAUGES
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
                for (segments, gauge) in parsed.iter().zip(&gauges) {
                    let last = series::resolve(&status, segments);
                    let stats = gauge.as_ref().and_then(|key| sample.gauges.get(key));
                    row.push(match stats {
                        Some(stats) => serde_json::json!([stats.min, stats.avg, stats.max, last]),
                        None => last.map_or(Value::Null, Value::from),
                    });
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
    use crate::local_metrics::database::{open_writer, persist, sweep};
    use crate::local_metrics::path;
    use crate::local_metrics::sample::Sample;
    use crate::local_metrics::storage::storage_history;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    fn status(sample: &HistoricalSample) -> Value {
        serde_json::from_str(sample.status.get()).unwrap()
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
                    "system": {"cpu_percent": 1, "memory_used_bytes": 100},
                    "sample_window": {"gauges": {"live_system.cpu_percent": {"min": 1, "max": 50 + i, "sum": 60, "count": 3}}},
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
                "/system/cpu_percent",
                "/system/memory_used_bytes",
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
            serde_json::json!([start + 120, 20.0, 2.0, [1.0, 20.0, 52.0, 5.0]])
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

    fn cpu_sample(at: i64, cpu: f64) -> Sample {
        Sample::encode(
            at,
            &serde_json::json!({
                "metrics": {"requests": at},
                "live_system": {"cpu_percent": cpu},
                "private": "not in overview",
            }),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn bucket_aggregates_survive_downsampling_and_thinning() {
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
        let expected = GaugeStats {
            min: 2.0,
            avg: (11.0 * 2.0 + 97.0) / 12.0,
            max: 97.0,
        };
        assert_eq!(before[0].gauges["live_system.cpu_percent"], expected);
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
        assert_eq!(after[0].gauges["live_system.cpu_percent"], expected);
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
        assert_eq!(rows[0].gauges["live_system.cpu_percent"].max, 42.0);
        pool.close().await;
    }
}
