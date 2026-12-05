mod collector;
mod database;
pub mod entities;
mod history;
mod sample;
pub mod series;
mod settings;
mod storage;
mod views;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub use collector::sampler;
pub use database::STORAGE_TIERS;
pub use entities::history::{entity_history, entity_ids, entity_summaries, EntityRequest};
pub use history::{
    complete_before, history, metric_catalog, metric_series, read_history, HistoricalSample,
    HistoryRequest,
};
pub(crate) use settings::snap_step;
pub use settings::{Detail, Downsampling, Settings, STEPS};
pub use storage::{storage_history, storage_sizes, StorageHistory, StoragePoint, StorageSizes};
pub use views::HistoryView;

pub const MAX_RETENTION_HOURS: u32 = 8760;

pub const MAX_HISTORY_POINTS: u32 = 600;

const MAX_SAMPLE_BYTES: usize = 512 * 1024;

pub fn now_seconds() -> i64 {
    epoch_seconds()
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
