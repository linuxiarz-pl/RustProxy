use super::Store;
use anyhow::{ensure, Result};
use sqlx::Row;

pub const MAX_METRIC_VIEWS: i64 = 32;

pub struct StoredMetricView {
    pub id: String,
    pub name: String,
    pub document: String,
    pub updated_at: i64,
}

pub enum MetricViewWrite {
    Saved,
    NameTaken,
    Limit,
    Missing,
}

impl Store {
    pub async fn list_metric_views(&self, username: &str) -> Result<Vec<StoredMetricView>> {
        let rows = sqlx::query(
            "SELECT v.id, v.name, v.document, v.updated_at FROM metric_views v \
             JOIN administrator a ON a.id = v.administrator_id \
             WHERE a.id = 1 AND a.username = ? ORDER BY v.name COLLATE NOCASE",
        )
        .bind(username)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(StoredMetricView {
                    id: row.try_get("id")?,
                    name: row.try_get("name")?,
                    document: row.try_get("document")?,
                    updated_at: row.try_get("updated_at")?,
                })
            })
            .collect()
    }

    pub async fn create_metric_view(
        &self,
        username: &str,
        id: &str,
        name: &str,
        document: &str,
    ) -> Result<MetricViewWrite> {
        ensure!(
            document.len() >= 2 && document.len() <= 16384,
            "invalid metric view size"
        );
        let mut transaction = self.pool.begin().await?;
        let owner: Option<i64> =
            sqlx::query_scalar("SELECT id FROM administrator WHERE id = 1 AND username = ?")
                .bind(username)
                .fetch_optional(&mut *transaction)
                .await?;
        let Some(owner) = owner else {
            return Ok(MetricViewWrite::Missing);
        };
        let (count, taken): (i64, i64) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(name = ?), 0) FROM metric_views WHERE administrator_id = ?",
        )
        .bind(name)
        .bind(owner)
        .fetch_one(&mut *transaction)
        .await?;
        if taken > 0 {
            return Ok(MetricViewWrite::NameTaken);
        }
        if count >= MAX_METRIC_VIEWS {
            return Ok(MetricViewWrite::Limit);
        }
        sqlx::query(
            "INSERT INTO metric_views(administrator_id, id, name, document, updated_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(owner)
        .bind(id)
        .bind(name)
        .bind(document)
        .bind(crate::auth::now())
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(MetricViewWrite::Saved)
    }

    pub async fn update_metric_view(
        &self,
        username: &str,
        id: &str,
        name: &str,
        document: &str,
    ) -> Result<MetricViewWrite> {
        ensure!(
            document.len() >= 2 && document.len() <= 16384,
            "invalid metric view size"
        );
        let taken: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM metric_views WHERE administrator_id = \
             (SELECT id FROM administrator WHERE id = 1 AND username = ?) AND name = ? AND id <> ?",
        )
        .bind(username)
        .bind(name)
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        if taken > 0 {
            return Ok(MetricViewWrite::NameTaken);
        }
        let result = sqlx::query(
            "UPDATE metric_views SET name = ?, document = ?, updated_at = ? WHERE administrator_id = \
             (SELECT id FROM administrator WHERE id = 1 AND username = ?) AND id = ?",
        )
        .bind(name)
        .bind(document)
        .bind(crate::auth::now())
        .bind(username)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(if result.rows_affected() == 1 {
            MetricViewWrite::Saved
        } else {
            MetricViewWrite::Missing
        })
    }

    pub async fn delete_metric_view(&self, username: &str, id: &str) -> Result<bool> {
        let result = sqlx::query(
            "DELETE FROM metric_views WHERE administrator_id = \
             (SELECT id FROM administrator WHERE id = 1 AND username = ?) AND id = ?",
        )
        .bind(username)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}
