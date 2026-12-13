use super::{Kind, Kinds, Row, CACHE_DOMAIN_SEPARATOR};
use serde_json::Value;

fn counter(value: Option<&Value>) -> Option<i64> {
    value
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .map(|v| v.min(i64::MAX as u64) as i64)
}

fn gauge(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite())
}

fn add(target: &mut Option<i64>, value: Option<i64>) {
    if let Some(value) = value {
        *target = Some(target.unwrap_or(0).saturating_add(value));
    }
}

fn traffic(row: &mut Row, metrics: &Value) {
    for (index, field) in ["requests", "errors", "bytes_in", "bytes_out"]
        .iter()
        .enumerate()
    {
        add(&mut row.counters[index], counter(metrics.get(*field)));
    }
}

/// Cache counter slots (`cache_hits`, `cache_misses`, `cache_bypasses`, `cache_saved_bytes`).
const CACHE_SLOTS: usize = 5;
/// Transform counter slots (`transform_applied`, `transform_saved_bytes`).
const TRANSFORM_SLOTS: usize = 9;

fn cache_counters(row: &mut Row, totals: &Value) {
    for (offset, field) in ["hits", "misses", "bypasses", "saved_body_bytes"]
        .iter()
        .enumerate()
    {
        row.counters[CACHE_SLOTS + offset] = counter(totals.get(*field));
    }
}

fn cache_domains(rows: &mut Vec<Row>, status: &Value) {
    let scopes = status.get("vhost_cache_domains").and_then(Value::as_object);
    for (vhost, domains) in scopes.into_iter().flatten() {
        for (domain, totals) in domains.as_object().into_iter().flatten() {
            let id = format!("{vhost}{CACHE_DOMAIN_SEPARATOR}{domain}");
            let mut row = Row::new(Kind::CacheDomain, &id);
            cache_counters(&mut row, totals);
            // Requests = every cache decision, so generic sorting and sparklines work.
            row.counters[0] = row.counters[CACHE_SLOTS..CACHE_SLOTS + 3]
                .iter()
                .try_fold(0i64, |sum, value| {
                    value.map(|value| sum.saturating_add(value))
                });
            rows.push(row);
        }
    }
}

pub fn extract(status: &Value, kinds: Kinds) -> Vec<Row> {
    let mut rows = Vec::new();
    let vhosts = status.get("vhost_metrics").and_then(Value::as_object);
    if kinds.vhosts {
        // Nested `cache` / `transform` (local metrics snapshot); the top-level maps of the
        // live status payload are accepted as a fallback.
        let cache = status.get("vhost_cache_totals");
        let transform = status.get("vhost_transform_totals");
        for (id, metrics) in vhosts.into_iter().flatten() {
            let mut row = Row::new(Kind::Vhost, id);
            traffic(&mut row, metrics);
            row.gauges[0] = gauge(metrics.get("active"));
            row.gauges[1] = gauge(metrics.get("p95_latency_ms"));
            if let Some(totals) = metrics
                .get("cache")
                .or_else(|| cache.and_then(|all| all.get(id)))
            {
                cache_counters(&mut row, totals);
            }
            if let Some(totals) = metrics
                .get("transform")
                .or_else(|| transform.and_then(|all| all.get(id)))
            {
                row.counters[TRANSFORM_SLOTS] = counter(totals.get("applied"));
                row.counters[TRANSFORM_SLOTS + 1] = counter(totals.get("saved_bytes"));
            }
            rows.push(row);
        }
    }
    if kinds.cache_domains {
        cache_domains(&mut rows, status);
    }
    if kinds.backends {
        let pools = status.get("backend_pools").and_then(Value::as_array);
        for pool in pools.into_iter().flatten() {
            let Some(id) = pool.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut row = Row::new(Kind::Backend, id);
            let mut active = None::<f64>;
            let (mut latency, mut probes) = (0.0, 0u32);
            let members = pool.get("members").and_then(Value::as_array);
            for member in members.into_iter().flatten() {
                traffic(&mut row, member);
                if let Some(value) = gauge(member.get("active")) {
                    active = Some(active.unwrap_or(0.0) + value);
                }
                if member.get("status").and_then(Value::as_str) == Some("up") {
                    if let Some(value) = gauge(member.get("latency_ms")) {
                        latency += value;
                        probes += 1;
                    }
                }
            }
            row.gauges[0] = active;
            row.gauges[1] = (probes > 0).then(|| latency / f64::from(probes));
            rows.push(row);
        }
    }
    if kinds.web {
        let services = status.get("web_server_metrics").and_then(Value::as_object);
        for (id, service) in services.into_iter().flatten() {
            let Some(web) = service.get("web") else {
                continue;
            };
            let mut row = Row::new(Kind::Web, id);
            row.counters[0] = counter(web.get("requests"));
            row.counters[1] = counter(web.get("status_5xx"));
            row.counters[3] = counter(web.get("response_bytes"));
            row.counters[4] = counter(web.get("response_headers_us"));
            row.gauges[0] = gauge(web.get("active_headers"));
            rows.push(row);
        }
    }
    if kinds.docker {
        let agents = status
            .get("docker")
            .and_then(|docker| docker.get("agents"))
            .and_then(Value::as_array);
        for agent in agents.into_iter().flatten() {
            let Some(id) = agent.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut row = Row::new(Kind::Docker, id);
            let pools = agent.get("published_pool_ids").and_then(Value::as_array);
            for pool in pools.into_iter().flatten().filter_map(Value::as_str) {
                if let Some(metrics) = vhosts.and_then(|all| all.get(pool)) {
                    traffic(&mut row, metrics);
                }
            }
            if let Some(system) = agent.get("system") {
                row.gauges[0] = gauge(system.get("containers_running"));
                row.gauges[2] = gauge(system.get("cpu_percent"));
                row.gauges[3] = match (
                    gauge(system.get("memory_total_bytes")),
                    gauge(system.get("memory_available_bytes")),
                ) {
                    (Some(total), Some(available)) => Some((total - available).max(0.0)),
                    _ => None,
                };
                row.gauges[4] = gauge(system.get("network_rx_bytes_per_second"));
                row.gauges[5] = gauge(system.get("network_tx_bytes_per_second"));
            }
            rows.push(row);
        }
    }
    rows
}
