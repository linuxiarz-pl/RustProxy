use super::super::database::Aggregate;
use super::super::STORAGE_TIERS;
use super::{Row, COUNTERS, GAUGES};

pub(super) const PARTS: [(&str, &str, &str); 4] = [
    ("min", "REAL", "MIN"),
    ("max", "REAL", "MAX"),
    ("sum", "REAL", "SUM"),
    ("n", "INTEGER", "SUM"),
];

pub(super) fn part_columns(prefix: &str) -> String {
    GAUGES
        .iter()
        .flat_map(|name| {
            PARTS
                .iter()
                .map(move |(part, _, _)| format!("{prefix}{name}_{part}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn part_merge() -> String {
    GAUGES
        .iter()
        .flat_map(|name| {
            PARTS
                .iter()
                .map(move |(part, _, merge)| format!("{merge}({name}_{part}) AS {name}_{part}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}
use anyhow::Result;
use sqlx::SqlitePool;

pub async fn create(pool: &SqlitePool) -> Result<()> {
    let columns = COUNTERS
        .iter()
        .map(|name| format!("{name} INTEGER"))
        .chain(GAUGES.iter().map(|name| format!("{name} REAL")))
        .chain(GAUGES.iter().flat_map(|name| {
            PARTS
                .iter()
                .map(move |(part, kind, _)| format!("{name}_{part} {kind}"))
        }))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE IF NOT EXISTS entity_samples (kind TEXT NOT NULL, id TEXT NOT NULL, \
         at INTEGER NOT NULL, {columns}, PRIMARY KEY (kind, id, at)) WITHOUT ROWID"
    )))
    .execute(pool)
    .await?;
    let existing: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('entity_samples')")
            .fetch_all(pool)
            .await?;
    for name in COUNTERS {
        if !existing.iter().any(|column| column == name) {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER TABLE entity_samples ADD COLUMN {name} INTEGER"
            )))
            .execute(pool)
            .await?;
        }
    }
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
        "INSERT OR REPLACE INTO entity_samples (kind, id, at, {}, {}, {}) VALUES (?, ?, ?{})",
        COUNTERS.join(", "),
        GAUGES.join(", "),
        part_columns(""),
        ", ?".repeat(COUNTERS.len() + GAUGES.len() * (1 + PARTS.len()))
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
        for (aggregate, value) in row.aggregates.iter().zip(row.gauges) {
            let aggregate = aggregate.or_else(|| {
                value
                    .filter(|value| value.is_finite())
                    .map(Aggregate::single)
            });
            query = query
                .bind(aggregate.map(|item| item.min))
                .bind(aggregate.map(|item| item.max))
                .bind(aggregate.map(|item| item.sum))
                .bind(aggregate.map(|item| item.count));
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
            .flat_map(|name| {
                PARTS
                    .iter()
                    .map(move |(part, _, _)| format!("{name}_{part} = agg.{name}_{part}"))
            })
            .collect::<Vec<_>>()
            .join(", "),
        part_merge(),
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
