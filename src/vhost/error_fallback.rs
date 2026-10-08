pub const ERROR_FALLBACK_STATUSES: [u16; 6] = [403, 404, 500, 502, 503, 504];

fn default_error_fallback_statuses() -> Vec<u16> {
    vec![404]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ErrorFallback {
    /// Stable ID of an internal Custom Location within the same vhost.
    pub target: String,
    /// HTTP statuses intercepted before normal response finalization/cache publication.
    #[serde(default = "default_error_fallback_statuses")]
    pub statuses: Vec<u16>,
}

impl Default for ErrorFallback {
    fn default() -> Self {
        Self {
            target: String::new(),
            statuses: default_error_fallback_statuses(),
        }
    }
}

impl ErrorFallback {
    pub fn validate(&mut self) -> Result<()> {
        self.target = self.target.trim().to_owned();
        ensure!(crate::config::valid_id(&self.target), "invalid error fallback target");
        ensure!(
            !self.statuses.is_empty() && self.statuses.len() <= ERROR_FALLBACK_STATUSES.len(),
            "error fallback requires 1..={} status codes",
            ERROR_FALLBACK_STATUSES.len()
        );
        self.statuses.sort_unstable();
        self.statuses.dedup();
        ensure!(
            self.statuses
                .iter()
                .all(|status| ERROR_FALLBACK_STATUSES.contains(status)),
            "error fallback status must be one of 403, 404, 500, 502, 503, 504"
        );
        Ok(())
    }

    pub fn matches(&self, status: http::StatusCode) -> bool {
        self.statuses.contains(&status.as_u16())
    }
}

