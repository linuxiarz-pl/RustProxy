use anyhow::{bail, Result};
use serde_json::Value;
use std::collections::BTreeSet;

pub const MAX_PATHS: usize = 128;
const MAX_PATH_LENGTH: usize = 512;
const MAX_DEPTH: usize = 12;
const MAX_CATALOG: usize = 20_000;
const SKIPPED_SECTIONS: &[&str] = &["revision", "sample_window"];
const SKIPPED_FIELDS: &[&str] = &[
    "checked_at_unix_ms",
    "last_probe_ms",
    "sampled_at_ms",
    "upstream_client_generation",
];
const IDENTIFIERS: &[&str] = &["id", "name", "key", "address"];
/// Numeric fields that are `null` while undefined (cache shares of an interval without
/// cache decisions); listed in the catalog anyway so they can always be selected.
pub const NULLABLE_FIELDS: &[&str] = &[
    "hit_percent",
    "miss_percent",
    "bypass_percent",
    "hit_ratio_percent",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Key(String),
    Id(String),
    Index(usize),
}

fn escape(raw: &str) -> String {
    let escaped = raw.replace('~', "~0").replace('/', "~1");
    if escaped.starts_with('@') || escaped.starts_with('#') {
        format!("~2{escaped}")
    } else {
        escaped
    }
}

fn unescape(raw: &str) -> String {
    raw.strip_prefix("~2")
        .unwrap_or(raw)
        .replace("~1", "/")
        .replace("~0", "~")
}

fn identifier(value: &Value) -> Option<String> {
    IDENTIFIERS.iter().find_map(|key| match value.get(*key)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    })
}

pub fn parse(path: &str) -> Result<Vec<Segment>> {
    if path.len() > MAX_PATH_LENGTH || !path.starts_with('/') {
        bail!("invalid metric path");
    }
    let segments = path[1..]
        .split('/')
        .map(|raw| {
            if raw.is_empty() {
                bail!("invalid metric path");
            }
            Ok(if let Some(id) = raw.strip_prefix('@') {
                Segment::Id(unescape(id))
            } else if let Some(index) = raw.strip_prefix('#') {
                Segment::Index(index.parse()?)
            } else {
                Segment::Key(unescape(raw))
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if segments.is_empty() || segments.len() > MAX_DEPTH {
        bail!("invalid metric path");
    }
    Ok(segments)
}

pub fn resolve(value: &Value, segments: &[Segment]) -> Option<f64> {
    let mut current = value;
    for segment in segments {
        current = match segment {
            Segment::Key(key) => current.as_object()?.get(key)?,
            Segment::Index(index) => current.as_array()?.get(*index)?,
            Segment::Id(id) => current
                .as_array()?
                .iter()
                .find(|item| identifier(item).as_deref() == Some(id.as_str()))?,
        };
    }
    current.as_f64().filter(|value| value.is_finite())
}

pub fn flatten(value: &Value, paths: &mut BTreeSet<String>) {
    fn walk(value: &Value, prefix: &mut String, depth: usize, paths: &mut BTreeSet<String>) {
        if paths.len() >= MAX_CATALOG || depth > MAX_DEPTH {
            return;
        }
        match value {
            Value::Number(_) => {
                paths.insert(prefix.clone());
            }
            Value::Null
                if prefix
                    .rsplit('/')
                    .next()
                    .is_some_and(|field| NULLABLE_FIELDS.contains(&field)) =>
            {
                paths.insert(prefix.clone());
            }
            Value::Object(object) => {
                for (key, item) in object {
                    if (depth == 0 && SKIPPED_SECTIONS.contains(&key.as_str()))
                        || SKIPPED_FIELDS.contains(&key.as_str())
                    {
                        continue;
                    }
                    let length = prefix.len();
                    prefix.push('/');
                    prefix.push_str(&escape(key));
                    walk(item, prefix, depth + 1, paths);
                    prefix.truncate(length);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let length = prefix.len();
                    match identifier(item) {
                        Some(id) => {
                            prefix.push_str("/@");
                            prefix.push_str(escape(&id).trim_start_matches("~2"));
                        }
                        None => {
                            prefix.push_str("/#");
                            prefix.push_str(&index.to_string());
                        }
                    }
                    walk(item, prefix, depth + 1, paths);
                    prefix.truncate(length);
                }
            }
            _ => {}
        }
    }
    walk(value, &mut String::new(), 0, paths);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flattened_paths_resolve_back_to_their_values() {
        let status = json!({
            "revision": 4,
            "sample_window": {"interval_seconds": 5},
            "metrics": {"requests": 10, "label": "x", "ok": true},
            "backend_pools": [{"id": "app/main", "members": [{"id": "@origin", "active": 2}]}],
            "system": {"load_average": [0.5, 0.25]},
            "vhost_metrics": {"a~b": {"requests": 7}},
            "docker": {"agents": [{"id": "d1", "checked_at_unix_ms": 1, "system": {"cpu_percent": 4.5}}]}
        });
        let mut paths = BTreeSet::new();
        flatten(&status, &mut paths);
        let expected = [
            "/backend_pools/@app~1main/members/@@origin/active",
            "/docker/agents/@d1/system/cpu_percent",
            "/metrics/requests",
            "/system/load_average/#0",
            "/system/load_average/#1",
            "/vhost_metrics/a~0b/requests",
        ];
        assert_eq!(
            paths.iter().map(String::as_str).collect::<Vec<_>>(),
            expected
        );
        let values = expected
            .iter()
            .map(|path| resolve(&status, &parse(path).unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            [
                Some(2.0),
                Some(4.5),
                Some(10.0),
                Some(0.5),
                Some(0.25),
                Some(7.0)
            ]
        );
        assert_eq!(resolve(&status, &parse("/metrics/label").unwrap()), None);
        assert_eq!(
            resolve(
                &status,
                &parse("/backend_pools/@missing/members/#0/active").unwrap()
            ),
            None
        );
    }

    #[test]
    fn invalid_paths_are_rejected() {
        for path in [
            "",
            "metrics",
            "/",
            "/a//b",
            "/#x",
            &format!("/{}", "a/".repeat(20)),
        ] {
            assert!(parse(path).is_err(), "{path}");
        }
        assert_eq!(
            parse("/~2#x/@~1y").unwrap(),
            [Segment::Key("#x".into()), Segment::Id("/y".into())]
        );
    }
}
