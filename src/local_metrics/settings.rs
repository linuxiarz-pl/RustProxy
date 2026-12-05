use super::entities;
use super::{MAX_HISTORY_POINTS, MAX_RETENTION_HOURS};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

const DISK_SAMPLE_INTERVALS: &[u32] = &[1, 5, 10, 30];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Downsampling {
    #[default]
    Auto,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Low,
    #[default]
    Standard,
    High,
}

impl Detail {
    pub const fn points(self) -> u32 {
        match self {
            Self::Low => 120,
            Self::Standard => 240,
            Self::High => 480,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub retention_hours: u32,
    pub sampling_interval_seconds: u32,
    pub downsampling: Downsampling,
    pub manual_step_seconds: u32,
    pub detail: Detail,
    pub entities: entities::Kinds,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_hours: 24,
            sampling_interval_seconds: 5,
            downsampling: Downsampling::Auto,
            manual_step_seconds: 60,
            detail: Detail::Standard,
            entities: entities::Kinds::default(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_RETENTION_HOURS).contains(&self.retention_hours) {
            bail!("local_metrics.retention_hours must be 1..=8760");
        }
        if !DISK_SAMPLE_INTERVALS.contains(&self.sampling_interval_seconds) {
            bail!("local_metrics.sampling_interval_seconds must be 1, 5, 10 or 30");
        }
        if !STEPS.contains(&self.manual_step_seconds) {
            bail!("local_metrics.manual_step_seconds must be a supported sampling interval");
        }
        Ok(())
    }
    pub fn retention_seconds(&self) -> u32 {
        self.retention_hours * 3600
    }

    pub fn effective_step(&self, range_seconds: u32, override_step: Option<u32>) -> Result<u32> {
        let automatic = || auto_step(range_seconds, self.detail.points());
        let requested = match override_step {
            Some(0) => automatic(),
            Some(value) if STEPS.contains(&value) => value,
            Some(_) => bail!("invalid downsampling step"),
            None if self.downsampling == Downsampling::Manual => self.manual_step_seconds,
            None => automatic(),
        };
        let floor = range_seconds
            .div_ceil(MAX_HISTORY_POINTS)
            .max(self.sampling_interval_seconds);
        Ok(snap_step(requested.max(floor)))
    }
}

pub const STEPS: &[u32] = &[
    1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 14400, 21600, 28800,
    43200, 86400,
];

pub(crate) fn snap_step(target: u32) -> u32 {
    STEPS
        .iter()
        .copied()
        .find(|v| *v >= target)
        .unwrap_or(86400)
}

fn auto_step(span: u32, points: u32) -> u32 {
    snap_step(span.div_ceil(points.clamp(2, MAX_HISTORY_POINTS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_off_and_retention_bounded() {
        let mut settings = Settings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.retention_hours, 24);
        assert_eq!(settings.sampling_interval_seconds, 5);
        assert!(settings.validate().is_ok());
        for invalid in [0, 2, 15, 31] {
            settings.sampling_interval_seconds = invalid;
            assert!(settings.validate().is_err());
        }
        for valid in [1, 5, 10, 30] {
            settings.sampling_interval_seconds = valid;
            assert!(settings.validate().is_ok());
        }
        for invalid in [0, 8761] {
            settings.retention_hours = invalid;
            assert!(settings.validate().is_err());
        }
        for valid in [1, 720, 8760] {
            settings.retention_hours = valid;
            assert!(settings.validate().is_ok());
        }
        assert_eq!(settings.effective_step(31_536_000, None).unwrap(), 86400);
    }

    #[test]
    fn steps_are_bounded_and_manual_cannot_explode_results() {
        let mut settings = Settings::default();
        assert_eq!(settings.effective_step(900, None).unwrap(), 5);
        assert_eq!(settings.effective_step(86400, None).unwrap(), 600);
        assert_eq!(settings.effective_step(604800, None).unwrap(), 3600);
        assert_eq!(settings.effective_step(2592000, None).unwrap(), 10800);
        assert_eq!(settings.effective_step(2592000, Some(1)).unwrap(), 7200);
        settings.detail = Detail::High;
        assert_eq!(settings.effective_step(86400, None).unwrap(), 300);
        settings.detail = Detail::Low;
        assert_eq!(settings.effective_step(86400, None).unwrap(), 900);
        settings.sampling_interval_seconds = 30;
        assert_eq!(settings.effective_step(600, Some(1)).unwrap(), 30);
        settings.sampling_interval_seconds = 5;
        for range in [60, 900, 3600, 86400, 604800, 2592000] {
            for detail in [Detail::Low, Detail::Standard, Detail::High] {
                settings.detail = detail;
                let step = settings.effective_step(range, None).unwrap();
                assert!(
                    range.div_ceil(step) <= detail.points(),
                    "{range} {detail:?}"
                );
            }
        }
        settings.detail = Detail::Standard;
        settings.downsampling = Downsampling::Manual;
        settings.manual_step_seconds = 5;
        assert_eq!(settings.effective_step(600, None).unwrap(), 5);
        assert!(settings.effective_step(600, Some(999)).is_err());
    }

    #[test]
    fn detail_is_optional_in_existing_configs() {
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "enabled": true, "retention_hours": 48, "sampling_interval_seconds": 5,
            "downsampling": "auto", "manual_step_seconds": 60
        }))
        .unwrap();
        assert_eq!(settings.detail, Detail::Standard);
        let high: Settings = serde_json::from_value(serde_json::json!({"detail": "high"})).unwrap();
        assert_eq!(high.detail.points(), 480);
        assert!(
            serde_json::from_value::<Settings>(serde_json::json!({"detail": "ultra"})).is_err()
        );
    }

    #[test]
    fn entity_kinds_are_optional_in_settings() {
        let settings: Settings =
            serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
        assert!(!settings.entities.any());
        let settings: Settings = serde_json::from_value(
            serde_json::json!({"entities": {"vhosts": true, "docker": true}}),
        )
        .unwrap();
        assert!(settings.entities.vhosts && settings.entities.docker && !settings.entities.web);
        assert!(serde_json::from_value::<Settings>(
            serde_json::json!({"entities": {"streams": true}})
        )
        .is_err());
    }
}
