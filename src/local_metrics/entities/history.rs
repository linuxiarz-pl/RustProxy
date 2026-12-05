use super::super::database::open_reader;
use super::super::{epoch_seconds, MAX_HISTORY_POINTS};
use super::{Kind, Summary};
use anyhow::Result;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub struct EntityRequest<'a> {
    pub kind: Kind,
    pub id: &'a str,
    pub seconds: u32,
    pub step: u32,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub until: Option<i64>,
}

pub async fn entity_ids(data_dir: &Path, kind: Kind, seconds: u32) -> Result<Vec<String>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let ids = super::ids(&pool, kind, epoch_seconds() - i64::from(seconds)).await;
    pool.close().await;
    ids
}

pub async fn entity_summaries(
    data_dir: &Path,
    kind: Kind,
    seconds: u32,
    spark_step: u32,
) -> Result<Vec<Summary>> {
    let Some(pool) = open_reader(data_dir).await? else {
        return Ok(Vec::new());
    };
    let rows = super::summaries(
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
    let rows = super::read(
        &pool,
        super::Request {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_metrics::database::{open_writer, persist, persist_tracked, sweep};
    use crate::local_metrics::entities::{self, Kinds};
    use crate::local_metrics::path;
    use crate::local_metrics::sample::Sample;

    #[tokio::test]
    async fn entity_history_roundtrip_skips_idle_and_keeps_gauge_statistics() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let kinds = Kinds {
            vhosts: true,
            ..Kinds::default()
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
            kind: Kind::Vhost,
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
        let active = serde_json::json!([1.0, 20.0 / 12.0, 9.0, 1.0]);
        assert_eq!(bucket[0][1 + entities::COUNTERS.len()], active);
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
        assert_eq!(thinned[0][1 + entities::COUNTERS.len()], active);
        assert_eq!(
            entity_ids(dir.path(), Kind::Vhost, 8 * 3600).await.unwrap(),
            vec!["app".to_owned()]
        );
        assert!(entity_ids(dir.path(), Kind::Docker, 8 * 3600)
            .await
            .unwrap()
            .is_empty());
        pool.close().await;
    }

    #[tokio::test]
    async fn entity_summary_measures_from_the_row_before_the_range() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_writer(&path(dir.path())).await.unwrap();
        let kinds = Kinds {
            vhosts: true,
            ..Kinds::default()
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
        let summary = entity_summaries(dir.path(), Kind::Vhost, 3600, 300)
            .await
            .unwrap();
        assert_eq!(summary.len(), 1);
        let app = &summary[0];
        assert_eq!(app.first_at, now - 7200);
        assert_eq!(app.last_at, now - 300);
        assert_eq!(app.counters[0], Some(110));
        assert_eq!(app.counters[3], Some(1100));
        let active = app.gauges[0].unwrap();
        assert_eq!((active.min, active.max), (1.0, 4.0));
        assert!((active.avg - 7.0 / 3.0).abs() < 1e-9);
        assert_eq!(app.spark.len(), 3);
        let earlier = entity_summaries(dir.path(), Kind::Vhost, 3600 * 3, 300)
            .await
            .unwrap();
        assert_eq!(earlier[0].counters[0], Some(110));
        let before_restart = {
            let mut batch = vec![sample(now - 200, 25, 1)];
            persist(&pool, &mut batch).await.unwrap();
            entity_summaries(dir.path(), Kind::Vhost, 400, 60)
                .await
                .unwrap()
        };
        assert_eq!(before_restart[0].counters[0], Some(25));
        assert!(entity_summaries(dir.path(), Kind::Web, 3600, 300)
            .await
            .unwrap()
            .is_empty());
        pool.close().await;
    }
}
