use super::Store;
use crate::config::Config;
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use sqlx::Row;

pub(super) const CONFIG_HISTORY_CAPACITY: i64 = 512;

#[derive(Debug, Clone, Serialize)]
pub struct ConfigurationRevision {
    pub revision: u64,
    pub time: i64,
    pub actor: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigurationHistoryDetail {
    pub revision: u64,
    pub time: i64,
    pub actor: String,
    pub config: Config,
    pub previous_revision: Option<u64>,
    pub previous_config: Option<Config>,
}

impl Store {
    pub async fn configuration_history(&self, limit: usize) -> Result<Vec<ConfigurationRevision>> {
        let limit = i64::try_from(limit.min(CONFIG_HISTORY_CAPACITY as usize))?;
        let rows = sqlx::query(
            "SELECT revision, time, actor FROM configuration_history ORDER BY revision DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ConfigurationRevision {
                    revision: row.try_get::<i64, _>("revision")?.try_into()?,
                    time: row.try_get("time")?,
                    actor: row.try_get("actor")?,
                })
            })
            .collect()
    }

    pub async fn configuration_revision(
        &self,
        revision: u64,
    ) -> Result<Option<ConfigurationHistoryDetail>> {
        let revision_i64: i64 = revision.try_into().context("revision overflow")?;
        let Some(row) = sqlx::query(
            "SELECT revision, time, actor, document FROM configuration_history WHERE revision = ?",
        )
        .bind(revision_i64)
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let document: String = row.try_get("document")?;
        ensure!(
            document.len() <= crate::config::MAX_CONFIG_BYTES,
            "stored configuration history exceeds size limit"
        );
        let previous = sqlx::query(
            "SELECT revision, document FROM configuration_history WHERE revision < ? ORDER BY revision DESC LIMIT 1",
        )
        .bind(revision_i64)
        .fetch_optional(&self.pool)
        .await?;
        let (previous_revision, previous_config) = if let Some(previous) = previous {
            let previous_document: String = previous.try_get("document")?;
            ensure!(
                previous_document.len() <= crate::config::MAX_CONFIG_BYTES,
                "stored configuration history exceeds size limit"
            );
            (
                Some(previous.try_get::<i64, _>("revision")?.try_into()?),
                Some(
                    serde_json::from_str(&previous_document)
                        .context("invalid previous configuration history document")?,
                ),
            )
        } else {
            (None, None)
        };
        Ok(Some(ConfigurationHistoryDetail {
            revision: row.try_get::<i64, _>("revision")?.try_into()?,
            time: row.try_get("time")?,
            actor: row.try_get("actor")?,
            config: serde_json::from_str(&document)
                .context("invalid configuration history document")?,
            previous_revision,
            previous_config,
        }))
    }
}
