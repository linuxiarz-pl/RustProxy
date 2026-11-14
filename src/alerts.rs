use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub notifications: bool,
    pub certificate_expiry: bool,
    pub certificate_warning_days: u32,
    pub certificate_error_days: u32,
    pub certificate_renewal: bool,
    pub acme_runtime: bool,
    pub file_descriptors: bool,
    pub file_descriptors_warning_percent: u8,
    pub file_descriptors_error_percent: u8,
    pub geoip: bool,
    pub prometheus: bool,
    pub update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            notifications: true,
            certificate_expiry: true,
            certificate_warning_days: 14,
            certificate_error_days: 3,
            certificate_renewal: true,
            acme_runtime: true,
            file_descriptors: true,
            file_descriptors_warning_percent: 80,
            file_descriptors_error_percent: 95,
            geoip: true,
            prometheus: true,
            update: true,
        }
    }
}

impl Settings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=90).contains(&self.certificate_warning_days),
            "certificate warning must be 1..=90 days"
        );
        ensure!(
            self.certificate_error_days < self.certificate_warning_days,
            "certificate error days must be lower than the warning days"
        );
        ensure!(
            (50..=99).contains(&self.file_descriptors_warning_percent)
                && (50..=100).contains(&self.file_descriptors_error_percent)
                && self.file_descriptors_warning_percent < self.file_descriptors_error_percent,
            "file descriptor thresholds must be 50..=100 percent and warning below error"
        );
        Ok(())
    }
}
