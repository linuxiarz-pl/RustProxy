use super::super::history::GaugeStats;
use super::store::{part_columns, part_merge};
use super::{Kind, COUNTERS, GAUGES};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use sqlx::{Row as _, SqlitePool};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub kind: Kind,
    pub id: &'a str,
    pub from: i64,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub step: u32,
    pub limit: u32,
}

pub async fn exists(pool: &SqlitePool) -> Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'entity_samples'",
    )
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

pub async fn ids(pool: &SqlitePool, kind: Kind, from: i64) -> Result<Vec<String>> {
    if !exists(pool).await? {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "SELECT id FROM entity_samples WHERE kind = ? AND at >= ? GROUP BY id ORDER BY id",
    )
    .bind(kind.as_str())
    .bind(from)
    .fetch_all(pool)
    .await?)
}

pub async fn read(pool: &SqlitePool, request: Request<'_>) -> Result<Vec<Vec<Value>>> {
    if !exists(pool).await? {
        return Ok(Vec::new());
    }
    let sql = format!(
        "WITH b AS MATERIALIZED (SELECT MAX(at) AS at, {} FROM entity_samples \
         WHERE kind = ?1 AND id = ?2 AND +at >= ?3 AND +at > ?4 AND +at < ?5 GROUP BY at / ?6) \
         SELECT s.at, {}, {}, {} FROM b CROSS JOIN entity_samples AS s \
         ON s.kind = ?1 AND s.id = ?2 AND s.at = b.at ORDER BY s.at DESC LIMIT ?7",
        part_merge(),
        COUNTERS.map(|name| format!("s.{name}")).join(", "),
        GAUGES.map(|name| format!("s.{name}")).join(", "),
        part_columns("b."),
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(request.kind.as_str())
        .bind(request.id)
        .bind(request.from)
        .bind(request.after.unwrap_or(i64::MIN))
        .bind(request.before.unwrap_or(i64::MAX))
        .bind(i64::from(request.step.max(1)))
        .bind(i64::from(request.limit))
        .fetch_all(pool)
        .await?;
    let mut output = Vec::with_capacity(rows.len());
    for row in rows.into_iter().rev() {
        let mut values = vec![Value::from(row.try_get::<i64, _>("at")?)];
        for name in COUNTERS {
            values.push(
                row.try_get::<Option<i64>, _>(name)?
                    .map_or(Value::Null, Value::from),
            );
        }
        for name in GAUGES {
            let last = row
                .try_get::<Option<f64>, _>(name)?
                .and_then(serde_json::Number::from_f64)
                .map_or(Value::Null, Value::Number);
            values.push(match stats(&row, name)? {
                Some(stats) => serde_json::json!([stats.min, stats.avg, stats.max, last]),
                None => last,
            });
        }
        output.push(values);
    }
    Ok(output)
}

fn stats(row: &sqlx::sqlite::SqliteRow, name: &str) -> Result<Option<GaugeStats>> {
    let count = row
        .try_get::<Option<i64>, _>(format!("{name}_n").as_str())?
        .filter(|count| *count > 0);
    let (Some(min), Some(max), Some(sum), Some(count)) = (
        row.try_get::<Option<f64>, _>(format!("{name}_min").as_str())?,
        row.try_get::<Option<f64>, _>(format!("{name}_max").as_str())?,
        row.try_get::<Option<f64>, _>(format!("{name}_sum").as_str())?,
        count,
    ) else {
        return Ok(None);
    };
    Ok(Some(GaugeStats {
        min,
        avg: sum / count as f64,
        max,
    }))
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub id: String,
    pub first_at: i64,
    pub last_at: i64,
    pub counters: [Option<i64>; COUNTERS.len()],
    pub gauges: [Option<GaugeStats>; GAUGES.len()],
    pub spark: Vec<(i64, Option<i64>, Option<f64>)>,
}

pub async fn summaries(
    pool: &SqlitePool,
    kind: Kind,
    from: i64,
    spark_step: u32,
) -> Result<Vec<Summary>> {
    if !exists(pool).await? {
        return Ok(Vec::new());
    }
    let sql = format!(
        "WITH base AS (SELECT id, MAX(at) AS at FROM entity_samples WHERE kind = ?1 AND at < ?2 GROUP BY id), \
         r AS (SELECT e.id, e.at, {columns}, {previous} FROM entity_samples AS e \
         WHERE e.kind = ?1 AND (e.at >= ?2 OR e.at = (SELECT base.at FROM base WHERE base.id = e.id))) \
         SELECT id, MIN(at) AS first_at, MAX(at) AS last_at, {sums}, {gauges} FROM r \
         GROUP BY id HAVING MAX(at) >= ?2 ORDER BY id",
        columns = COUNTERS
            .iter()
            .map(|name| format!("e.{name}"))
            .collect::<Vec<_>>()
            .join(", ")
            + ", "
            + &part_columns("e."),
        previous = COUNTERS
            .map(|name| format!("LAG(e.{name}) OVER (PARTITION BY e.id ORDER BY e.at) AS p_{name}"))
            .join(", "),
        sums = COUNTERS
            .map(|name| format!(
                "SUM(CASE WHEN at >= ?2 AND p_{name} IS NOT NULL AND {name} IS NOT NULL \
                 THEN CASE WHEN {name} >= p_{name} THEN {name} - p_{name} ELSE {name} END END) AS {name}"
            ))
            .join(", "),
        gauges = GAUGES
            .map(|name| format!(
                "MIN(CASE WHEN at >= ?2 THEN {name}_min END) AS {name}_min, \
                 MAX(CASE WHEN at >= ?2 THEN {name}_max END) AS {name}_max, \
                 SUM(CASE WHEN at >= ?2 THEN {name}_sum END) AS {name}_sum, \
                 SUM(CASE WHEN at >= ?2 THEN {name}_n END) AS {name}_n"
            ))
            .join(", "),
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(kind.as_str())
        .bind(from)
        .fetch_all(pool)
        .await?;
    let mut output = Vec::with_capacity(rows.len());
    let mut index = HashMap::new();
    for row in rows {
        let id: String = row.try_get("id")?;
        let mut counters = [None; COUNTERS.len()];
        for (slot, name) in counters.iter_mut().zip(COUNTERS) {
            *slot = row.try_get::<Option<i64>, _>(name)?;
        }
        let mut gauges = [None; GAUGES.len()];
        for (slot, name) in gauges.iter_mut().zip(GAUGES) {
            *slot = stats(&row, name)?;
        }
        index.insert(id.clone(), output.len());
        output.push(Summary {
            first_at: row.try_get("first_at")?,
            last_at: row.try_get("last_at")?,
            id,
            counters,
            gauges,
            spark: Vec::new(),
        });
    }
    let step = i64::from(spark_step.max(1));
    let buckets = sqlx::query(
        "SELECT id, at / ?3 AS bucket, MAX(requests) AS requests, SUM(cpu_percent_sum) / SUM(cpu_percent_n) AS cpu \
         FROM entity_samples WHERE kind = ?1 AND at >= ?2 GROUP BY id, bucket ORDER BY id, bucket",
    )
    .bind(kind.as_str())
    .bind(from)
    .bind(step)
    .fetch_all(pool)
    .await?;
    for row in buckets {
        let id: String = row.try_get("id")?;
        if let Some(&position) = index.get(&id) {
            output[position].spark.push((
                row.try_get::<i64, _>("bucket")? * step,
                row.try_get("requests")?,
                row.try_get("cpu")?,
            ));
        }
    }
    Ok(output)
}
