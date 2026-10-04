//! Per-vhost request throttling and country access policy.
//! The limiter is deliberately bounded and uses fixed windows: predictable,
//! cheap and sufficient for an edge safety control without an external store.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

const MAX_BUCKETS: usize = 65_536;
const MAX_COUNTRY_RULES: usize = 64;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
fn default_requests() -> u32 {
    120
}
fn default_window() -> u64 {
    60
}
fn default_burst() -> u32 {
    30
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountryMode {
    #[default]
    Off,
    Block,
    Allow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CountryAccess {
    pub mode: CountryMode,
    pub countries: Vec<String>,
}
impl Default for CountryAccess {
    fn default() -> Self {
        Self {
            mode: CountryMode::Off,
            countries: Vec::new(),
        }
    }
}
impl CountryAccess {
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            self.countries.len() <= 128,
            "country access list allows at most 128 countries"
        );
        let mut countries = HashSet::new();
        for country in &mut self.countries {
            *country = normalize_country(country)?;
            ensure!(
                countries.insert(country.clone()),
                "duplicate country access rule"
            );
        }
        ensure!(
            self.mode == CountryMode::Off || !self.countries.is_empty(),
            "country allow/block mode requires at least one country"
        );
        Ok(())
    }
    pub fn needs_geoip(&self) -> bool {
        self.mode != CountryMode::Off
    }
    pub fn allows(&self, country: Option<&str>) -> bool {
        match self.mode {
            CountryMode::Off => true,
            CountryMode::Block => country.is_none_or(|code| {
                !self
                    .countries
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(code))
            }),
            CountryMode::Allow => country.is_some_and(|code| {
                self.countries
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(code))
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CountryLimit {
    pub country: String,
    pub requests: u32,
    pub window_seconds: u64,
    pub burst: u32,
}
impl Default for CountryLimit {
    fn default() -> Self {
        Self {
            country: String::new(),
            requests: default_requests(),
            window_seconds: default_window(),
            burst: default_burst(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub requests: u32,
    pub window_seconds: u64,
    pub burst: u32,
    pub country_access: CountryAccess,
    pub country_limits: Vec<CountryLimit>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            requests: default_requests(),
            window_seconds: default_window(),
            burst: default_burst(),
            country_access: CountryAccess::default(),
            country_limits: Vec::new(),
        }
    }
}

fn normalize_country(value: &str) -> Result<String> {
    let value = value.trim().to_ascii_uppercase();
    ensure!(
        value.len() == 2 && value.bytes().all(|b| b.is_ascii_uppercase()),
        "country must use a two-letter ISO 3166-1 alpha-2 code"
    );
    Ok(value)
}
fn validate_limit(requests: u32, window_seconds: u64, burst: u32) -> Result<()> {
    ensure!(
        (1..=1_000_000).contains(&requests),
        "rate limit requests must be 1..1000000"
    );
    ensure!(
        (1..=3600).contains(&window_seconds),
        "rate limit window_seconds must be 1..3600"
    );
    ensure!(burst <= 1_000_000, "rate limit burst must be 0..1000000");
    ensure!(
        requests.saturating_add(burst) <= 2_000_000,
        "rate limit requests + burst is too large"
    );
    Ok(())
}
impl Settings {
    pub fn validate(&mut self) -> Result<()> {
        validate_limit(self.requests, self.window_seconds, self.burst)?;
        self.country_access.validate()?;
        ensure!(
            self.country_limits.len() <= MAX_COUNTRY_RULES,
            "at most 64 country rate-limit overrides"
        );
        let mut overrides = HashSet::new();
        for rule in &mut self.country_limits {
            rule.country = normalize_country(&rule.country)?;
            ensure!(
                overrides.insert(rule.country.clone()),
                "duplicate country rate-limit override"
            );
            validate_limit(rule.requests, rule.window_seconds, rule.burst)?;
        }
        Ok(())
    }
    pub fn needs_geoip(&self) -> bool {
        self.country_access.mode != CountryMode::Off || !self.country_limits.is_empty()
    }
    pub fn country_allowed(&self, country: Option<&str>) -> bool {
        self.country_access.allows(country)
    }
    fn effective(&self, country: Option<&str>) -> Option<Limit> {
        if let Some(country) = country {
            if let Some(rule) = self
                .country_limits
                .iter()
                .find(|rule| rule.country.eq_ignore_ascii_case(country))
            {
                return Some(Limit {
                    requests: rule.requests,
                    window_seconds: rule.window_seconds,
                    burst: rule.burst,
                });
            }
        }
        self.enabled.then_some(Limit {
            requests: self.requests,
            window_seconds: self.window_seconds,
            burst: self.burst,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct Limit {
    requests: u32,
    window_seconds: u64,
    burst: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    revision: u64,
    vhost: String,
    client: IpAddr,
}
#[derive(Debug)]
struct Bucket {
    started: Instant,
    count: u32,
    window_seconds: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limited {
    pub retry_after_seconds: u64,
}
#[derive(Debug, Default)]
pub struct Limiter {
    buckets: Mutex<HashMap<Key, Bucket>>,
}
impl Limiter {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reset(&self) {
        lock(&self.buckets).clear();
    }
    pub fn check(
        &self,
        revision: u64,
        vhost: &str,
        client: IpAddr,
        country: Option<&str>,
        settings: &Settings,
    ) -> std::result::Result<(), Limited> {
        let Some(limit) = settings.effective(country) else {
            return Ok(());
        };
        let key = Key {
            revision,
            vhost: vhost.to_owned(),
            client,
        };
        let mut buckets = lock(&self.buckets);
        if !buckets.contains_key(&key) && buckets.len() >= MAX_BUCKETS {
            buckets.retain(|key, bucket| {
                key.revision == revision
                    && bucket.started.elapsed()
                        < Duration::from_secs(bucket.window_seconds.saturating_mul(2).max(2))
            });
            if buckets.len() >= MAX_BUCKETS {
                return Err(Limited {
                    retry_after_seconds: 1,
                });
            }
        }
        let now = Instant::now();
        let bucket = buckets.entry(key).or_insert(Bucket {
            started: now,
            count: 0,
            window_seconds: limit.window_seconds,
        });
        if bucket.window_seconds != limit.window_seconds
            || now.duration_since(bucket.started) >= Duration::from_secs(limit.window_seconds)
        {
            bucket.started = now;
            bucket.count = 0;
            bucket.window_seconds = limit.window_seconds;
        }
        let capacity = limit.requests.saturating_add(limit.burst);
        if bucket.count >= capacity {
            let elapsed = now.duration_since(bucket.started).as_secs();
            return Err(Limited {
                retry_after_seconds: limit.window_seconds.saturating_sub(elapsed).max(1),
            });
        }
        bucket.count = bucket.count.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn access_modes_are_fail_closed_for_allow_lists() {
        let mut settings = Settings::default();
        settings.country_access.mode = CountryMode::Allow;
        settings.country_access.countries = vec!["pl".into()];
        settings.validate().unwrap();
        assert!(settings.country_allowed(Some("PL")));
        assert!(!settings.country_allowed(Some("DE")));
        assert!(!settings.country_allowed(None));
        settings.country_access.mode = CountryMode::Block;
        assert!(!settings.country_allowed(Some("PL")));
        assert!(settings.country_allowed(None));
    }
    #[test]
    fn country_limit_overrides_base_limit() {
        let mut settings = Settings {
            enabled: true,
            requests: 10,
            burst: 0,
            country_limits: vec![CountryLimit {
                country: "PL".into(),
                requests: 1,
                window_seconds: 60,
                burst: 0,
            }],
            ..Default::default()
        };
        settings.validate().unwrap();
        let limiter = Limiter::new();
        let ip = "192.0.2.1".parse().unwrap();
        assert!(limiter.check(1, "site", ip, Some("PL"), &settings).is_ok());
        assert!(limiter.check(1, "site", ip, Some("PL"), &settings).is_err());
    }
}
