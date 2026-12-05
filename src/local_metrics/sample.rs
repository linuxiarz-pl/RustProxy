use super::database::PEAK_COLUMNS;
use super::entities;
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Sample {
    pub(super) at: i64,
    pub(super) document: Vec<u8>,
    pub(super) peaks: [Option<f64>; PEAK_COLUMNS.len()],
    pub(super) entities: Vec<entities::Row>,
}

impl Sample {
    pub(super) fn encode(at: i64, status: &Value) -> Result<Self> {
        Ok(Self {
            at,
            document: serde_json::to_vec(status)?,
            peaks: sample_peaks(status),
            entities: Vec::new(),
        })
    }
}

fn sample_peaks(status: &Value) -> [Option<f64>; PEAK_COLUMNS.len()] {
    let gauges = status
        .get("sample_window")
        .and_then(|window| window.get("gauges"));
    std::array::from_fn(|index| {
        let (_, section, field) = PEAK_COLUMNS[index];
        gauges
            .and_then(|gauges| gauges.get(format!("{section}.{field}")))
            .and_then(|stats| stats.get("max"))
            .or_else(|| status.get(section).and_then(|item| item.get(field)))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
    })
}

const GAUGE_FIELDS: &[(&str, &str)] = &[
    ("metrics", "active"),
    ("metrics", "active_connections"),
    ("metrics", "websocket_active"),
    ("live_system", "cpu_percent"),
    ("live_system", "process_cpu_percent"),
    ("live_system", "process_rss_bytes"),
    ("live_system", "open_fds"),
    ("live_system", "process_threads"),
    ("live_system", "network_rx_bytes_per_second"),
    ("live_system", "network_tx_bytes_per_second"),
    ("system", "cpu_percent"),
    ("system", "process_cpu_percent"),
    ("system", "process_rss_bytes"),
    ("system", "memory_used_bytes"),
    ("system", "system_swap_used_bytes"),
    ("cache", "resident_bytes"),
    ("cache", "transient_bytes"),
    ("cache", "fill_bytes_active"),
    ("cache", "cold_queue_bytes"),
    ("cache", "cold_bytes"),
];

#[derive(Default)]
struct GaugeAggregate {
    count: u32,
    min: f64,
    max: f64,
    sum: f64,
}

impl GaugeAggregate {
    fn add(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        if self.count == 0 {
            self.min = value;
            self.max = value;
        } else {
            self.min = self.min.min(value);
            self.max = self.max.max(value);
        }
        self.count += 1;
        self.sum += value;
    }
}

struct SampleBucket {
    kinds: entities::Kinds,
    index: i64,
    interval: u32,
    first_at: i64,
    last_at: i64,
    observations: u32,
    last: Value,
    gauges: BTreeMap<String, GaugeAggregate>,
}

impl SampleBucket {
    fn new(at: i64, interval: u32, value: Value) -> Self {
        let mut bucket = Self {
            kinds: entities::Kinds::default(),
            index: at.div_euclid(i64::from(interval)),
            interval,
            first_at: at,
            last_at: at,
            observations: 0,
            last: Value::Null,
            gauges: BTreeMap::new(),
        };
        bucket.add(at, value);
        bucket
    }

    fn add(&mut self, at: i64, value: Value) {
        self.observations += 1;
        self.last_at = at;
        for (section, field) in GAUGE_FIELDS {
            if let Some(number) = value
                .get(section)
                .and_then(|item| item.get(field))
                .and_then(Value::as_f64)
            {
                self.gauges
                    .entry(format!("{section}.{field}"))
                    .or_default()
                    .add(number);
            }
        }
        self.last = value;
    }

    fn finish(mut self) -> Result<Sample> {
        let gauges = self
            .gauges
            .into_iter()
            .filter(|(_, aggregate)| aggregate.count > 0)
            .map(|(name, stats)| {
                (
                    name,
                    serde_json::json!({
                        "min": stats.min, "max": stats.max,
                        "avg": stats.sum / f64::from(stats.count), "sum": stats.sum,
                    }),
                )
            })
            .collect::<serde_json::Map<String, Value>>();
        self.last["sample_window"] = serde_json::json!({
            "interval_seconds": self.interval,
            "first_at": self.first_at,
            "last_at": self.last_at,
            "observations": self.observations,
            "gauges": gauges,
        });
        let mut sample = Sample::encode(self.last_at, &self.last)?;
        sample.entities = entities::extract(&self.last, self.kinds);
        Ok(sample)
    }
}

#[derive(Default)]
pub(super) struct DiskSampler {
    pending: Option<SampleBucket>,
    pub(super) kinds: entities::Kinds,
}

impl DiskSampler {
    pub(super) fn observe(
        &mut self,
        at: i64,
        interval: u32,
        value: Value,
    ) -> Result<Option<Sample>> {
        let index = at.div_euclid(i64::from(interval));
        let complete = match self.pending.as_ref() {
            Some(bucket)
                if bucket.index != index || bucket.interval != interval || at < bucket.last_at =>
            {
                self.pending.take().map(SampleBucket::finish).transpose()?
            }
            _ => None,
        };
        if let Some(bucket) = &mut self.pending {
            bucket.add(at, value);
        } else {
            self.pending = Some(SampleBucket::new(at, interval, value));
        }
        if let Some(bucket) = &mut self.pending {
            bucket.kinds = self.kinds;
        }
        Ok(complete)
    }

    pub(super) fn clear(&mut self) {
        self.pending = None;
    }

    pub(super) fn finish(&mut self) -> Result<Option<Sample>> {
        self.pending.take().map(SampleBucket::finish).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampled_windows_keep_cumulative_counters_and_gauge_extrema() {
        let mut sampler = DiskSampler::default();
        let mut completed = None;
        for (i, cpu) in [5, 20, 99, 10, 1, 8].into_iter().enumerate() {
            let at = 100 + i as i64;
            completed = sampler
                .observe(
                    at,
                    5,
                    serde_json::json!({
                        "metrics": {"requests": 100 + i, "active": i},
                        "live_system": {"cpu_percent": cpu},
                    }),
                )
                .unwrap()
                .or(completed);
        }
        let sample = completed.expect("one aggregated 5s bucket");
        assert_eq!(sample.at, 104);
        let decoded: Value = serde_json::from_slice(&sample.document).unwrap();
        assert_eq!(decoded["metrics"]["requests"], 104);
        assert_eq!(decoded["sample_window"]["observations"], 5);
        assert_eq!(decoded["sample_window"]["first_at"], 100);
        assert_eq!(decoded["sample_window"]["last_at"], 104);
        let stats = &decoded["sample_window"]["gauges"]["live_system.cpu_percent"];
        assert_eq!(stats["min"], 1.0);
        assert_eq!(stats["max"], 99.0);
        assert_eq!(stats["sum"], 135.0);
        assert_eq!(stats["avg"], 27.0);
        assert_eq!(sampler.finish().unwrap().unwrap().at, 105);
    }

    #[test]
    fn sampling_interval_change_finishes_old_bucket_without_losing_new_sample() {
        let mut sampler = DiskSampler::default();
        assert!(sampler
            .observe(100, 30, serde_json::json!({"metrics":{"requests": 4}}))
            .unwrap()
            .is_none());
        let former = sampler
            .observe(101, 5, serde_json::json!({"metrics":{"requests": 6}}))
            .unwrap()
            .unwrap();
        assert_eq!(former.at, 100);
        let latest = sampler.finish().unwrap().unwrap();
        assert_eq!(latest.at, 101);
        assert_eq!(
            serde_json::from_slice::<Value>(&latest.document).unwrap()["metrics"]["requests"],
            6
        );
    }
}
