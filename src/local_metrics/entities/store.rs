use super::super::STORAGE_TIERS;
use super::{Row, COUNTERS, GAUGES};
use anyhow::Result;
use sqlx::SqlitePool;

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
