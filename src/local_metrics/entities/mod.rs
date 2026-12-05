mod extract;
pub mod history;
mod read;
mod store;
#[cfg(test)]
mod tests;
mod tracker;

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
}

impl Kinds {
    pub fn any(self) -> bool {
        self.vhosts || self.backends || self.web || self.docker
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Vhost,
    Backend,
    Web,
    Docker,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vhost => "vhost",
            Self::Backend => "backend",
            Self::Web => "web",
            Self::Docker => "docker",
        }
    }
}

pub const COUNTERS: [&str; 5] = ["requests", "errors", "bytes_in", "bytes_out", "duration_us"];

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
}

impl Row {
    fn traffic_equals(&self, other: &Self) -> bool {
        self.counters == other.counters && self.gauges[0] == other.gauges[0]
    }

    fn new(kind: Kind, id: &str) -> Self {
        Self {
            kind,
            id: id.to_owned(),
            counters: [None; COUNTERS.len()],
            gauges: [None; GAUGES.len()],
        }
    }
}
