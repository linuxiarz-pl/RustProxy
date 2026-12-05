use super::STORAGE_TIERS;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row as _, SqlitePool};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Kinds {
    pub vhosts: bool,
    pub backends: bool,
    pub web: bool,
    pub docker: bool,
}

impl Kinds {
    pub fn any(self) -> bool {
        self.vhosts || self.backends || self.web || self.docker
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Vhost,
    Backend,
    Web,
    Docker,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vhost => "vhost",
            Self::Backend => "backend",
            Self::Web => "web",
            Self::Docker => "docker",
        }
    }
}

pub const COUNTERS: [&str; 5] = ["requests", "errors", "bytes_in", "bytes_out", "duration_us"];
pub const GAUGES: [&str; 6] = [
    "active",
    "latency_ms",
    "cpu_percent",
    "memory_bytes",
    "rx_bytes_per_second",
    "tx_bytes_per_second",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub id: String,
    pub counters: [Option<i64>; COUNTERS.len()],
    pub gauges: [Option<f64>; GAUGES.len()],
}

const GAUGE_ONLY_INTERVAL: i64 = 300;

impl Row {
    fn traffic_equals(&self, other: &Self) -> bool {
        self.counters == other.counters && self.gauges[0] == other.gauges[0]
    }

    fn new(kind: Kind, id: &str) -> Self {
        Self {
            kind,
            id: id.to_owned(),
            counters: [None; COUNTERS.len()],
            gauges: [None; GAUGES.len()],
        }
    }
}

fn counter(value: Option<&Value>) -> Option<i64> {
    value
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .map(|v| v.min(i64::MAX as u64) as i64)
}

fn gauge(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite())
}

fn add(target: &mut Option<i64>, value: Option<i64>) {
    if let Some(value) = value {
        *target = Some(target.unwrap_or(0).saturating_add(value));
    }
}

fn traffic(row: &mut Row, metrics: &Value) {
    for (index, field) in ["requests", "errors", "bytes_in", "bytes_out"]
        .iter()
        .enumerate()
    {
        add(&mut row.counters[index], counter(metrics.get(*field)));
    }
}

pub fn extract(status: &Value, kinds: Kinds) -> Vec<Row> {
    let mut rows = Vec::new();
    let vhosts = status.get("vhost_metrics").and_then(Value::as_object);
    if kinds.vhosts {
        for (id, metrics) in vhosts.into_iter().flatten() {
            let mut row = Row::new(Kind::Vhost, id);
            traffic(&mut row, metrics);
            row.gauges[0] = gauge(metrics.get("active"));
            row.gauges[1] = gauge(metrics.get("p95_latency_ms"));
            rows.push(row);
        }
    }
    if kinds.backends {
        let pools = status.get("backend_pools").and_then(Value::as_array);
        for pool in pools.into_iter().flatten() {
            let Some(id) = pool.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut row = Row::new(Kind::Backend, id);
            let mut active = None::<f64>;
            let (mut latency, mut probes) = (0.0, 0u32);
            let members = pool.get("members").and_then(Value::as_array);
            for member in members.into_iter().flatten() {
                traffic(&mut row, member);
                if let Some(value) = gauge(member.get("active")) {
                    active = Some(active.unwrap_or(0.0) + value);
                }
                if member.get("status").and_then(Value::as_str) == Some("up") {
                    if let Some(value) = gauge(member.get("latency_ms")) {
                        latency += value;
                        probes += 1;
                    }
                }
            }
            row.gauges[0] = active;
            row.gauges[1] = (probes > 0).then(|| latency / f64::from(probes));
            rows.push(row);
        }
    }
    if kinds.web {
        let services = status.get("web_server_metrics").and_then(Value::as_object);
        for (id, service) in services.into_iter().flatten() {
            let Some(web) = service.get("web") else {
                continue;
            };
            let mut row = Row::new(Kind::Web, id);
            row.counters[0] = counter(web.get("requests"));
            row.counters[1] = counter(web.get("status_5xx"));
            row.counters[3] = counter(web.get("response_bytes"));
            row.counters[4] = counter(web.get("response_headers_us"));
            row.gauges[0] = gauge(web.get("active_headers"));
            rows.push(row);
        }
    }
    if kinds.docker {
        let agents = status
            .get("docker")
            .and_then(|docker| docker.get("agents"))
            .and_then(Value::as_array);
        for agent in agents.into_iter().flatten() {
            let Some(id) = agent.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut row = Row::new(Kind::Docker, id);
            let pools = agent.get("published_pool_ids").and_then(Value::as_array);
            for pool in pools.into_iter().flatten().filter_map(Value::as_str) {
                if let Some(metrics) = vhosts.and_then(|all| all.get(pool)) {
                    traffic(&mut row, metrics);
                }
            }
            if let Some(system) = agent.get("system") {
                row.gauges[0] = gauge(system.get("containers_running"));
                row.gauges[2] = gauge(system.get("cpu_percent"));
                row.gauges[3] = match (
                    gauge(system.get("memory_total_bytes")),
                    gauge(system.get("memory_available_bytes")),
                ) {
                    (Some(total), Some(available)) => Some((total - available).max(0.0)),
                    _ => None,
                };
                row.gauges[4] = gauge(system.get("network_rx_bytes_per_second"));
                row.gauges[5] = gauge(system.get("network_tx_bytes_per_second"));
            }
            rows.push(row);
        }
    }
    rows
}

#[derive(Default)]
pub struct Tracker {
    entities: HashMap<(Kind, String), Entity>,
}

struct Entity {
    last: Row,
    written_at: i64,
    held: Option<(i64, Row)>,
}

impl Tracker {
    pub fn admit(&mut self, at: i64, rows: Vec<Row>) -> Vec<(i64, Row)> {
        let mut admitted = Vec::new();
        let mut seen = std::collections::HashSet::with_capacity(rows.len());
        for row in rows {
            let key = (row.kind, row.id.clone());
            match self.entities.get_mut(&key) {
                Some(entity)
                    if entity.last.traffic_equals(&row)
                        && (entity.last == row || at - entity.written_at < GAUGE_ONLY_INTERVAL) =>
                {
                    entity.held = Some((at, row));
                }
                Some(entity) => {
                    if !entity.last.traffic_equals(&row) {
                        if let Some(held) = entity.held.take() {
                            admitted.push(held);
                        }
                    }
                    entity.held = None;
                    entity.last = row.clone();
                    entity.written_at = at;
                    admitted.push((at, row));
                }
                None => {
                    self.entities.insert(
                        key.clone(),
                        Entity {
                            last: row.clone(),
                            written_at: at,
                            held: None,
                        },
                    );
                    admitted.push((at, row));
                }
            }
            seen.insert(key);
        }
        self.entities.retain(|key, _| seen.contains(key));
        admitted
    }
}

pub async fn create(pool: &SqlitePool) -> Result<()> {
    let columns = COUNTERS
        .iter()
        .map(|name| format!("{name} INTEGER"))
        .chain(GAUGES.iter().map(|name| format!("{name} REAL")))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE IF NOT EXISTS entity_samples (kind TEXT NOT NULL, id TEXT NOT NULL, \
         at INTEGER NOT NULL, {columns}, PRIMARY KEY (kind, id, at)) WITHOUT ROWID"
    )))
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS entity_samples_at ON entity_samples (at)")
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn persist(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    rows: &[(i64, Row)],
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let statement = format!(
        "INSERT OR REPLACE INTO entity_samples (kind, id, at, {}, {}) VALUES (?, ?, ?{})",
        COUNTERS.join(", "),
        GAUGES.join(", "),
        ", ?".repeat(COUNTERS.len() + GAUGES.len())
    );
    for (at, row) in rows {
        let mut query = sqlx::query(sqlx::AssertSqlSafe(statement.as_str()))
            .bind(row.kind.as_str())
            .bind(row.id.as_str())
            .bind(*at);
        for value in row.counters {
            query = query.bind(value);
        }
        for value in row.gauges {
            query = query.bind(value);
        }
        query.execute(&mut **tx).await?;
    }
    Ok(())
}

pub async fn sweep(pool: &SqlitePool, now: i64, cutoff: i64, full: bool) -> Result<()> {
    sqlx::query("DELETE FROM entity_samples WHERE at < ?")
        .bind(cutoff)
        .execute(pool)
        .await?;
    let merge = format!(
        "UPDATE entity_samples SET {} FROM (SELECT kind, id, MAX(at) AS at, {} FROM entity_samples \
         WHERE at < ? AND at >= ? GROUP BY kind, id, at / ? HAVING COUNT(*) > 1) AS agg \
         WHERE entity_samples.kind = agg.kind AND entity_samples.id = agg.id AND entity_samples.at = agg.at",
        GAUGES
            .iter()
            .map(|name| format!("{name} = agg.{name}"))
            .collect::<Vec<_>>()
            .join(", "),
        GAUGES
            .iter()
            .map(|name| format!("MAX({name}) AS {name}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    for &(age, step) in STORAGE_TIERS {
        let limit = now - age;
        let lower = if full {
            cutoff
        } else {
            ((limit - 600).div_euclid(step) * step).max(cutoff)
        };
        if lower >= limit {
            continue;
        }
        sqlx::query(sqlx::AssertSqlSafe(merge.as_str()))
            .bind(limit)
            .bind(lower)
            .bind(step)
            .execute(pool)
            .await?;
        sqlx::query(
            "DELETE FROM entity_samples AS e WHERE e.at < ?1 AND e.at >= ?2 AND EXISTS \
             (SELECT 1 FROM entity_samples AS later WHERE later.kind = e.kind AND later.id = e.id \
             AND later.at > e.at AND later.at < MIN(?1, (e.at / ?3 + 1) * ?3))",
        )
        .bind(limit)
        .bind(lower)
        .bind(step)
        .execute(pool)
        .await?;
    }
    Ok(())
}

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
         SELECT s.at, {}, {} FROM b CROSS JOIN entity_samples AS s \
         ON s.kind = ?1 AND s.id = ?2 AND s.at = b.at ORDER BY s.at DESC LIMIT ?7",
        GAUGES
            .map(|name| format!("MAX({name}) AS {name}"))
            .join(", "),
        COUNTERS.map(|name| format!("s.{name}")).join(", "),
        GAUGES.map(|name| format!("b.{name}")).join(", "),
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
            values.push(
                row.try_get::<Option<f64>, _>(name)?
                    .and_then(serde_json::Number::from_f64)
                    .map_or(Value::Null, Value::Number),
            );
        }
        output.push(values);
    }
    Ok(output)
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub id: String,
    pub first_at: i64,
    pub last_at: i64,
    pub counters: [Option<i64>; COUNTERS.len()],
    pub gauges: [Option<f64>; GAUGES.len()],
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
            .chain(GAUGES.iter())
            .map(|name| format!("e.{name}"))
            .collect::<Vec<_>>()
            .join(", "),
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
            .map(|name| format!("MAX(CASE WHEN at >= ?2 THEN {name} END) AS {name}"))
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
            *slot = row.try_get::<Option<f64>, _>(name)?;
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
        "SELECT id, at / ?3 AS bucket, MAX(requests) AS requests, MAX(cpu_percent) AS cpu \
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

#[cfg(test)]
mod tests {
    use super::*;

    fn status(requests: u64, cpu: f64) -> Value {
        serde_json::json!({
            "vhost_metrics": {
                "app": {"requests": requests, "errors": 1, "bytes_in": 10, "bytes_out": 20,
                    "active": 2, "p95_latency_ms": 12.5},
                "pool-a": {"requests": 5, "errors": 0, "bytes_in": 1, "bytes_out": 2}
            },
            "backend_pools": [{"id": "app", "members": [
                {"requests": 3, "errors": 1, "bytes_in": 4, "bytes_out": 5, "active": 1,
                    "status": "up", "latency_ms": 2.0},
                {"requests": 7, "errors": 0, "bytes_in": 6, "bytes_out": 5, "active": 2,
                    "status": "up", "latency_ms": 4.0}
            ]}],
            "web_server_metrics": {"site": {"web": {"requests": 9, "status_5xx": 1,
                "response_bytes": 99, "response_headers_us": 900, "active_headers": 0}}},
            "docker": {"agents": [{"id": "d1", "published_pool_ids": ["pool-a"], "system": {
                "cpu_percent": cpu, "memory_total_bytes": 100, "memory_available_bytes": 40,
                "network_rx_bytes_per_second": 3, "network_tx_bytes_per_second": 4,
                "containers_running": 6}}]}
        })
    }

    #[test]
    fn extracts_only_enabled_kinds() {
        assert!(extract(&status(1, 1.0), Kinds::default()).is_empty());
        let only = Kinds {
            vhosts: true,
            ..Kinds::default()
        };
        assert!(extract(&status(1, 1.0), only)
            .iter()
            .all(|row| row.kind == Kind::Vhost));
        let all = Kinds {
            vhosts: true,
            backends: true,
            web: true,
            docker: true,
        };
        let rows = extract(&status(42, 9.0), all);
        let find = |kind, id: &str| {
            rows.iter()
                .find(|row| row.kind == kind && row.id == id)
                .unwrap()
        };
        let vhost = find(Kind::Vhost, "app");
        assert_eq!(vhost.counters[..4], [Some(42), Some(1), Some(10), Some(20)]);
        assert_eq!(vhost.gauges[..2], [Some(2.0), Some(12.5)]);
        let backend = find(Kind::Backend, "app");
        assert_eq!(
            backend.counters[..4],
            [Some(10), Some(1), Some(10), Some(10)]
        );
        assert_eq!(backend.gauges[..2], [Some(3.0), Some(3.0)]);
        let web = find(Kind::Web, "site");
        assert_eq!(web.counters, [Some(9), Some(1), None, Some(99), Some(900)]);
        let docker = find(Kind::Docker, "d1");
        assert_eq!(docker.counters[0], Some(5));
        assert_eq!(
            docker.gauges,
            [Some(6.0), None, Some(9.0), Some(60.0), Some(3.0), Some(4.0)]
        );
    }

    #[test]
    fn idle_entities_are_written_only_around_changes() {
        let kinds = Kinds {
            vhosts: true,
            ..Kinds::default()
        };
        let mut tracker = Tracker::default();
        let rows = |requests| extract(&status(requests, 1.0), kinds);
        assert_eq!(tracker.admit(100, rows(1)).len(), 2);
        assert!(tracker.admit(105, rows(1)).is_empty());
        assert!(tracker.admit(110, rows(1)).is_empty());
        let resumed = tracker.admit(115, rows(4));
        assert_eq!(
            resumed
                .iter()
                .map(|(at, row)| (*at, row.counters[0]))
                .collect::<Vec<_>>(),
            vec![(110, Some(1)), (115, Some(4))]
        );
        let gone = tracker.admit(120, Vec::new());
        assert!(gone.is_empty());
        assert_eq!(tracker.admit(125, rows(4)).len(), 2);
    }
}
