use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryView {
    #[default]
    Full,
    Overview,
    Cache,
    Transform,
    System,
    Proxy,
}

const PROXY_SECTIONS: &[(&str, &[&str])] = &[
    ("metrics", &[]),
    ("live_system", &[]),
    ("system", &[]),
    ("memory_allocator", &[]),
    (
        "cache",
        &[
            "hits",
            "misses",
            "bypasses",
            "entries",
            "resident_bytes",
            "transient_bytes",
            "cold_bytes",
            "evictions",
            "stored",
            "stale",
            "revalidated",
            "saved_body_bytes",
            "store_encoded",
            "store_saved_bytes",
            "hit_encoded_passthrough",
            "hit_decoded",
        ],
    ),
    (
        "transform_metrics",
        &[
            "applied",
            "cache_hits",
            "skipped",
            "errors",
            "original_bytes",
            "saved_bytes",
        ],
    ),
];

fn proxy_history_view(status: Value) -> Value {
    let mut result = serde_json::Map::new();
    for (section, fields) in PROXY_SECTIONS {
        let Some(source) = status.get(*section).and_then(Value::as_object) else {
            continue;
        };
        let selected = source
            .iter()
            .filter(|(key, value)| {
                if fields.is_empty() {
                    value.is_number() || key.as_str() == "load_average"
                } else {
                    fields.contains(&key.as_str())
                }
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>();
        result.insert((*section).to_owned(), Value::Object(selected));
    }
    Value::Object(result)
}

pub(super) fn history_view(status: Value, view: HistoryView) -> Value {
    let (section, fields): (&str, &[&str]) = match view {
        HistoryView::Full => return status,
        HistoryView::Overview => return overview_history_view(status),
        HistoryView::Proxy => return proxy_history_view(status),
        HistoryView::Cache => (
            "cache",
            &[
                "hits",
                "misses",
                "bypasses",
                "resident_bytes",
                "cold_bytes",
                "stale",
                "revalidated",
                "saved_body_bytes",
                "store_saved_bytes",
                "hit_encoded_passthrough",
                "hit_decoded",
            ],
        ),
        HistoryView::Transform => (
            "transform_metrics",
            &["applied", "cache_hits", "skipped", "errors"],
        ),
        HistoryView::System => (
            "system",
            &[
                "cpu_percent",
                "process_cpu_percent",
                "memory_used_bytes",
                "process_rss_bytes",
                "network_rx_bytes_per_second",
                "network_tx_bytes_per_second",
            ],
        ),
    };
    let source = status.get(section).and_then(Value::as_object);
    let selected = fields
        .iter()
        .filter_map(|field| {
            source?
                .get(*field)
                .map(|value| ((*field).to_owned(), value.clone()))
        })
        .collect::<serde_json::Map<_, _>>();
    let mut result = serde_json::Map::new();
    result.insert(section.to_owned(), Value::Object(selected));
    Value::Object(result)
}

fn keep_fields(value: &mut Value, fields: &[&str]) {
    if let Some(object) = value.as_object_mut() {
        object.retain(|key, _| fields.contains(&key.as_str()));
    }
}

fn overview_history_view(mut status: Value) -> Value {
    let Some(root) = status.as_object_mut() else {
        return status;
    };
    let docker_pools: BTreeSet<String> = root
        .get("docker")
        .and_then(|docker| docker.get("agents"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|agent| {
            agent
                .get("published_pool_ids")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    root.retain(|key, _| {
        [
            "revision",
            "metrics",
            "system",
            "memory_allocator",
            "live_system",
            "cache",
            "transform_metrics",
            "backend_pools",
            "web_server_metrics",
            "vhost_metrics",
            "streams",
            "docker",
            "sample_window",
        ]
        .contains(&key.as_str())
    });

    if let Some(cache) = root.get_mut("cache") {
        keep_fields(
            cache,
            &[
                "hits",
                "misses",
                "bypasses",
                "entries",
                "resident_bytes",
                "hot_logical_bytes",
                "hot_allocated_bytes",
                "hot_limit_bytes",
                "transient_bytes",
                "transient_limit_bytes",
                "cold_queue_bytes",
                "cold_queue_limit_bytes",
                "cold_bytes",
                "cold_limit_bytes",
                "cold_entries",
                "cold_limit_entries",
                "fill_bytes_active",
                "cold_write_bytes_active",
                "cold_read_bytes_active",
                "evictions",
                "expired",
            ],
        );
    }
    if let Some(interfaces) = root
        .get_mut("live_system")
        .and_then(|system| system.get_mut("network_interfaces"))
        .and_then(Value::as_array_mut)
    {
        for interface in interfaces {
            keep_fields(
                interface,
                &["name", "rx_bytes_per_second", "tx_bytes_per_second"],
            );
        }
    }
    if let Some(pools) = root.get_mut("backend_pools").and_then(Value::as_array_mut) {
        for pool in pools {
            keep_fields(pool, &["id", "members"]);
            if let Some(members) = pool.get_mut("members").and_then(Value::as_array_mut) {
                for member in members {
                    keep_fields(
                        member,
                        &[
                            "id",
                            "status",
                            "protocol",
                            "url",
                            "health_mode",
                            "health_check_enabled",
                            "healthy",
                            "active",
                            "requests",
                            "errors",
                            "bytes_in",
                            "bytes_out",
                            "http_5xx_total",
                            "timeouts_total",
                            "connect_errors_total",
                            "dns_errors_total",
                            "tls_errors_total",
                            "io_errors_total",
                            "retry_attempts_total",
                            "retry_successes_total",
                            "queue_timeouts_total",
                            "capacity_rejections_total",
                            "max_concurrent_requests",
                            "last_probe_ms",
                            "latency_ms",
                            "upstream_client_rotations_total",
                            "upstream_client_generation",
                            "upstream_client_generation_age_seconds",
                        ],
                    );
                }
            }
        }
    }
    if let Some(services) = root
        .get_mut("web_server_metrics")
        .and_then(Value::as_object_mut)
    {
        for service in services.values_mut() {
            keep_fields(service, &["web", "php"]);
            if let Some(web) = service.get_mut("web") {
                keep_fields(
                    web,
                    &[
                        "requests",
                        "response_headers_us",
                        "response_bytes",
                        "status_2xx",
                        "status_3xx",
                        "status_4xx",
                        "status_5xx",
                        "static_requests",
                        "php_requests",
                        "fastcgi_requests",
                        "other_requests",
                        "methods",
                        "selected_status",
                        "active_headers",
                    ],
                );
            }
            if let Some(php) = service.get_mut("php") {
                keep_fields(php, &["metrics", "capacity_limit", "capacity_used"]);
                if let Some(metrics) = php.get_mut("metrics") {
                    keep_fields(
                        metrics,
                        &[
                            "requests",
                            "response_headers_us",
                            "response_bytes",
                            "failures",
                        ],
                    );
                }
            }
        }
    }
    if let Some(vhosts) = root.get_mut("vhost_metrics").and_then(Value::as_object_mut) {
        vhosts.retain(|id, _| docker_pools.contains(id));
        for metrics in vhosts.values_mut() {
            keep_fields(metrics, &["requests", "active", "errors"]);
        }
    }
    if let Some(streams) = root.get_mut("streams") {
        keep_fields(streams, &["active", "metrics"]);
        if let Some(metrics) = streams.get_mut("metrics").and_then(Value::as_object_mut) {
            for stream in metrics.values_mut() {
                keep_fields(stream, &["active", "bytes_in", "bytes_out", "backends"]);
                if let Some(backends) = stream.get_mut("backends").and_then(Value::as_array_mut) {
                    for backend in backends {
                        keep_fields(backend, &["status", "enabled", "drain"]);
                    }
                }
            }
        }
    }
    if let Some(docker) = root.get_mut("docker") {
        keep_fields(docker, &["agents"]);
        if let Some(agents) = docker.get_mut("agents").and_then(Value::as_array_mut) {
            for agent in agents {
                keep_fields(
                    agent,
                    &[
                        "id",
                        "name",
                        "enabled",
                        "observed",
                        "ok",
                        "services",
                        "published_pool_ids",
                        "missing_services",
                        "system",
                    ],
                );
                if let Some(system) = agent.get_mut("system") {
                    keep_fields(
                        system,
                        &[
                            "os",
                            "uptime_seconds",
                            "cpu_percent",
                            "memory_total_bytes",
                            "memory_available_bytes",
                            "load1",
                            "cpu_count",
                            "network_rx_bytes_per_second",
                            "network_tx_bytes_per_second",
                            "containers_running",
                            "containers_total",
                            "images",
                            "runtime",
                        ],
                    );
                }
            }
        }
    }
    if let Some(window) = root.get_mut("sample_window") {
        if let Some(gauges) = window.get_mut("gauges").and_then(Value::as_object_mut) {
            gauges.retain(|key, _| {
                [
                    "live_system.cpu_percent",
                    "live_system.process_cpu_percent",
                    "live_system.process_rss_bytes",
                    "cache.resident_bytes",
                    "cache.transient_bytes",
                    "cache.cold_bytes",
                ]
                .contains(&key.as_str())
            });
            for stats in gauges.values_mut() {
                keep_fields(stats, &["max"]);
            }
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_view_removes_repeated_non_chart_fields_without_changing_full() {
        let source = serde_json::json!({
            "revision": 9,
            "metrics": {"requests": 42},
            "cache": {"hits": 3, "resident_bytes": 512, "purges": 2},
            "live_system": {"cpu_percent": 2.0, "network_interfaces": [{
                "name": "eth0", "rx_bytes_per_second": 3, "tx_bytes_per_second": 4,
                "debug_address": "private",
            }]},
            "backend_pools": [{"id": "pool1", "debug": "private", "members": [{
                "id": "node", "requests": 5, "errors": 0, "status": "up",
                "debug": "private",
            }]}],
            "web_server_metrics": {"web": {"web": {"requests": 10, "debug": "private"},
                "php": {"metrics": {"requests": 1, "failures": [0], "debug": "private"},
                    "capacity_used": 1, "debug": "private"}}},
            "vhost_metrics": {
                "docker-pool": {"requests": 6, "active": 1, "errors": 0, "debug": "private"},
                "unrelated": {"requests": 10, "debug": "private"}
            },
            "docker": {"agents": [{"id": "docker1", "ok": true,
                "published_pool_ids": ["docker-pool"], "debug": "private",
                "system": {"cpu_percent": 3, "containers_running": 2, "private_inventory": [1, 2, 3]}
            }], "alerts": ["private"]},
            "streams": {"active": [{"id": "tcp1", "protocol": "tcp"}],
                "metrics": {"tcp1": {"bytes_in": 7, "active": 1, "sessions_total": 4,
                    "backends": [{"status": "healthy", "address": "private"}]}}},
            "sample_window": {"observations": 5, "gauges": {
                "live_system.cpu_percent": {"min": 1.0, "max": 99.0, "avg": 50.0},
                "metrics.active": {"min": 1, "max": 6}
            }},
            "private_top_level": "private"
        });
        assert_eq!(history_view(source.clone(), HistoryView::Full), source);
        let compact = history_view(source.clone(), HistoryView::Overview);
        assert_eq!(compact["metrics"]["requests"], 42);
        assert_eq!(compact["cache"]["hits"], 3);
        assert!(compact["cache"].get("purges").is_none());
        assert!(compact.get("private_top_level").is_none());
        assert!(compact["live_system"]["network_interfaces"][0]
            .get("debug_address")
            .is_none());
        assert!(compact["backend_pools"][0].get("debug").is_none());
        assert_eq!(
            compact["web_server_metrics"]["web"]["php"]["metrics"]["requests"],
            1
        );
        assert_eq!(compact["vhost_metrics"].as_object().unwrap().len(), 1);
        assert_eq!(compact["vhost_metrics"]["docker-pool"]["active"], 1);
        assert_eq!(compact["docker"]["agents"][0]["system"]["cpu_percent"], 3);
        assert!(compact["docker"]["agents"][0]["system"]
            .get("private_inventory")
            .is_none());
        assert_eq!(compact["streams"]["metrics"]["tcp1"]["bytes_in"], 7);
        assert_eq!(
            compact["sample_window"]["gauges"]["live_system.cpu_percent"]["max"],
            99.0
        );
        assert!(
            compact["sample_window"]["gauges"]["live_system.cpu_percent"]
                .get("avg")
                .is_none()
        );
        assert!(compact["sample_window"]["gauges"]
            .get("metrics.active")
            .is_none());
        assert!(
            serde_json::to_vec(&compact).unwrap().len()
                < serde_json::to_vec(&source).unwrap().len()
        );
    }

    #[test]
    fn history_views_include_only_the_fields_used_by_each_panel() {
        let source = serde_json::json!({
            "metrics": {"requests": 100},
            "cache": {"hits": 5, "misses": 2, "bypasses": 1,
                "resident_bytes": 1024, "cold_bytes": 2048, "private_key": "never-send"},
            "transform_metrics": {"applied": 2, "cache_hits": 3, "skipped": 4, "errors": 5, "unused": 9},
            "system": {"cpu_percent": 12.5, "process_cpu_percent": 4.5,
                "memory_used_bytes": 1024, "process_rss_bytes": 512,
                "network_rx_bytes_per_second": 3, "network_tx_bytes_per_second": 2,
                "host_id": "never-send"},
        });
        assert_eq!(history_view(source.clone(), HistoryView::Full), source);
        let cache = history_view(source.clone(), HistoryView::Cache);
        assert_eq!(cache.as_object().unwrap().len(), 1);
        assert_eq!(cache["cache"].as_object().unwrap().len(), 5);
        assert_eq!(cache["cache"]["hits"], 5);
        assert!(cache["cache"].get("private_key").is_none());
        let transform = history_view(source.clone(), HistoryView::Transform);
        assert_eq!(transform["transform_metrics"].as_object().unwrap().len(), 4);
        assert_eq!(transform["transform_metrics"]["cache_hits"], 3);
        let system = history_view(source.clone(), HistoryView::System);
        assert_eq!(system["system"].as_object().unwrap().len(), 6);
        assert_eq!(system["system"]["cpu_percent"], 12.5);
        assert!(system["system"].get("host_id").is_none());
        let proxy = history_view(source, HistoryView::Proxy);
        assert_eq!(proxy["cache"]["hits"], 5);
        assert!(proxy["cache"].get("private_key").is_none());
        assert_eq!(proxy["system"]["cpu_percent"], 12.5);
        assert!(proxy["system"].get("host_id").is_none());
        assert!(proxy.get("vhost_metrics").is_none());
    }
}
