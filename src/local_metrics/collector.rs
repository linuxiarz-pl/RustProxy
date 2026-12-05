use super::database::{open_writer, persist_tracked, sweep, sweep_tables};
use super::sample::{DiskSampler, Sample};
use super::storage::{record_storage_usage, STORAGE_SAMPLE_INTERVAL};
use super::{entities, epoch_seconds, path, MAX_SAMPLE_BYTES};
use crate::runtime::App;
use sqlx::SqlitePool;
use std::sync::Weak;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const BATCH_SIZE: usize = 8;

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
