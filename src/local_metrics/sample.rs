use super::database::{Aggregate, GAUGES};
use super::entities;
use anyhow::Result;
use serde_json::Value;

pub(super) struct Sample {
    pub(super) at: i64,
    pub(super) document: Vec<u8>,
    pub(super) gauges: [Option<Aggregate>; GAUGES.len()],
    pub(super) entities: Vec<entities::Row>,
}

impl Sample {
    pub(super) fn encode(at: i64, status: &Value) -> Result<Self> {
        Ok(Self {
            at,
            document: serde_json::to_vec(status)?,
            gauges: sample_gauges(status),
            entities: Vec::new(),
        })
    }
}

fn gauge_value(status: &Value, section: &str, field: &str) -> Option<f64> {
    status
        .get(section)
        .and_then(|item| item.get(field))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

fn sample_gauges(status: &Value) -> [Option<Aggregate>; GAUGES.len()] {
    let window = status
        .get("sample_window")
        .and_then(|window| window.get("gauges"));
    std::array::from_fn(|index| {
        let (_, section, field) = GAUGES[index];
        let stats = window.and_then(|gauges| gauges.get(format!("{section}.{field}")));
        let number = |key: &str| {
            stats
                .and_then(|stats| stats.get(key))
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
        };
        let count = stats
            .and_then(|stats| stats.get("count"))
            .and_then(Value::as_i64)
            .filter(|count| *count > 0);
        match (number("min"), number("max"), number("sum"), count) {
            (Some(min), Some(max), Some(sum), Some(count)) => Some(Aggregate {
                min,
                max,
                sum,
                count,
            }),
            _ => gauge_value(status, section, field).map(Aggregate::single),
        }
    })
}

struct SampleBucket {
    kinds: entities::Kinds,
    index: i64,
    interval: u32,
    first_at: i64,
    last_at: i64,
    observations: u32,
    last: Value,
    gauges: [Option<Aggregate>; GAUGES.len()],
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
            gauges: [None; GAUGES.len()],
        };
        bucket.add(at, value);
        bucket
    }

    fn add(&mut self, at: i64, value: Value) {
        self.observations += 1;
        self.last_at = at;
        for (slot, (_, section, field)) in self.gauges.iter_mut().zip(GAUGES) {
            if let Some(number) = gauge_value(&value, section, field) {
                match slot {
                    Some(aggregate) => aggregate.add(number),
                    None => *slot = Some(Aggregate::single(number)),
                }
            }
        }
        self.last = value;
    }

    fn finish(mut self) -> Result<Sample> {
        let gauges = self
            .gauges
            .iter()
            .zip(GAUGES)
            .filter_map(|(aggregate, (_, section, field))| {
                let stats = aggregate.as_ref()?;
                Some((
                    format!("{section}.{field}"),
                    serde_json::json!({
                        "min": stats.min, "max": stats.max, "avg": stats.mean(),
                        "sum": stats.sum, "count": stats.count,
                    }),
                ))
            })
            .collect::<serde_json::Map<String, Value>>();
        self.last["sample_window"] = serde_json::json!({
            "interval_seconds": self.interval,
            "first_at": self.first_at,
            "last_at": self.last_at,
            "observations": self.observations,
            "gauges": gauges,
        });
        let entities = entities::extract(&self.last, self.kinds);
        // Per-domain cache counters can hold thousands of entries; they are stored as
        // entity rows only and never inflate the global sample document.
        if let Some(root) = self.last.as_object_mut() {
            root.remove("vhost_cache_domains");
        }
        let mut sample = Sample::encode(self.last_at, &self.last)?;
        sample.entities = entities;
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
        assert_eq!(stats["count"], 5);
        let cpu = GAUGES
            .iter()
            .position(|(_, section, field)| *section == "live_system" && *field == "cpu_percent")
            .unwrap();
        assert_eq!(
            sample.gauges[cpu],
            Some(Aggregate {
                min: 1.0,
                max: 99.0,
                sum: 135.0,
                count: 5
            })
        );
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
