mod extract;
pub mod history;
mod read;
mod store;
#[cfg(test)]
mod tests;
mod tracker;

use super::database::Aggregate;
use serde::{Deserialize, Serialize};

pub use extract::extract;
pub use read::{exists, ids, read, summaries, Request, Summary};
pub use store::{create, persist, sweep};
pub use tracker::Tracker;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Kinds {
    pub vhosts: bool,
    pub backends: bool,
    pub web: bool,
    pub docker: bool,
    /// Cache HIT/MISS/BYPASS and saved bytes per configured domain inside a vhost.
    pub cache_domains: bool,
}

impl Kinds {
    pub fn any(self) -> bool {
        self.vhosts || self.backends || self.web || self.docker || self.cache_domains
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Vhost,
    Backend,
    Web,
    Docker,
    CacheDomain,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vhost => "vhost",
            Self::Backend => "backend",
            Self::Web => "web",
            Self::Docker => "docker",
            Self::CacheDomain => "cache_domain",
        }
    }
}

/// Cumulative counters. New names must only be appended: `store::create` adds missing
/// columns to an existing history so upgrades keep the stored samples.
pub const COUNTERS: [&str; 11] = [
    "requests",
    "errors",
    "bytes_in",
    "bytes_out",
    "duration_us",
    "cache_hits",
    "cache_misses",
    "cache_bypasses",
    "cache_saved_bytes",
    "transform_applied",
    "transform_saved_bytes",
];

/// Separator between the vhost id and the domain in `cache_domain` entity ids.
pub const CACHE_DOMAIN_SEPARATOR: char = '/';

pub const GAUGES: [&str; 6] = [
    "active",
    "latency_ms",
    "cpu_percent",
    "memory_bytes",
    "rx_bytes_per_second",
    "tx_bytes_per_second",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub id: String,
    pub counters: [Option<i64>; COUNTERS.len()],
    pub gauges: [Option<f64>; GAUGES.len()],
    pub(super) aggregates: [Option<Aggregate>; GAUGES.len()],
}

impl Row {
    fn fold_into(&self, target: &mut [Option<Aggregate>; GAUGES.len()]) {
        for (slot, value) in target.iter_mut().zip(self.gauges) {
            let Some(value) = value.filter(|value| value.is_finite()) else {
                continue;
            };
            match slot {
                Some(aggregate) => aggregate.add(value),
                None => *slot = Some(Aggregate::single(value)),
            }
        }
    }

    fn traffic_equals(&self, other: &Self) -> bool {
        self.counters == other.counters && self.gauges[0] == other.gauges[0]
    }

    fn new(kind: Kind, id: &str) -> Self {
        Self {
            kind,
            id: id.to_owned(),
            counters: [None; COUNTERS.len()],
            gauges: [None; GAUGES.len()],
            aggregates: [None; GAUGES.len()],
        }
    }
}
