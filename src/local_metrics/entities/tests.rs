use super::*;
use serde_json::Value;

fn status(requests: u64, cpu: f64) -> Value {
    serde_json::json!({
        "vhost_metrics": {
            "app": {"requests": requests, "errors": 1, "bytes_in": 10, "bytes_out": 20,
                "active": 2, "p95_latency_ms": 12.5},
            "pool-a": {"requests": 5, "errors": 0, "bytes_in": 1, "bytes_out": 2}
        },
        "backend_pools": [{"id": "app", "members": [
            {"requests": 3, "errors": 1, "bytes_in": 4, "bytes_out": 5, "active": 1,
                "status": "up", "latency_ms": 2.0},
            {"requests": 7, "errors": 0, "bytes_in": 6, "bytes_out": 5, "active": 2,
                "status": "up", "latency_ms": 4.0}
        ]}],
        "web_server_metrics": {"site": {"web": {"requests": 9, "status_5xx": 1,
            "response_bytes": 99, "response_headers_us": 900, "active_headers": 0}}},
        "docker": {"agents": [{"id": "d1", "published_pool_ids": ["pool-a"], "system": {
            "cpu_percent": cpu, "memory_total_bytes": 100, "memory_available_bytes": 40,
            "network_rx_bytes_per_second": 3, "network_tx_bytes_per_second": 4,
            "containers_running": 6}}]}
    })
}

#[test]
fn extracts_only_enabled_kinds() {
    assert!(extract(&status(1, 1.0), Kinds::default()).is_empty());
    let only = Kinds {
        vhosts: true,
        ..Kinds::default()
    };
    assert!(extract(&status(1, 1.0), only)
        .iter()
        .all(|row| row.kind == Kind::Vhost));
    let all = Kinds {
        vhosts: true,
        backends: true,
        web: true,
        docker: true,
    };
    let rows = extract(&status(42, 9.0), all);
    let find = |kind, id: &str| {
        rows.iter()
            .find(|row| row.kind == kind && row.id == id)
            .unwrap()
    };
    let vhost = find(Kind::Vhost, "app");
    assert_eq!(vhost.counters[..4], [Some(42), Some(1), Some(10), Some(20)]);
    assert_eq!(vhost.gauges[..2], [Some(2.0), Some(12.5)]);
    let backend = find(Kind::Backend, "app");
    assert_eq!(
        backend.counters[..4],
        [Some(10), Some(1), Some(10), Some(10)]
    );
    assert_eq!(backend.gauges[..2], [Some(3.0), Some(3.0)]);
    let web = find(Kind::Web, "site");
    assert_eq!(web.counters, [Some(9), Some(1), None, Some(99), Some(900)]);
    let docker = find(Kind::Docker, "d1");
    assert_eq!(docker.counters[0], Some(5));
    assert_eq!(
        docker.gauges,
        [Some(6.0), None, Some(9.0), Some(60.0), Some(3.0), Some(4.0)]
    );
}

#[test]
fn idle_entities_are_written_only_around_changes() {
    let kinds = Kinds {
        vhosts: true,
        ..Kinds::default()
    };
    let mut tracker = Tracker::default();
    let rows = |requests| extract(&status(requests, 1.0), kinds);
    assert_eq!(tracker.admit(100, rows(1)).len(), 2);
    assert!(tracker.admit(105, rows(1)).is_empty());
    assert!(tracker.admit(110, rows(1)).is_empty());
    let resumed = tracker.admit(115, rows(4));
    assert_eq!(
        resumed
            .iter()
            .map(|(at, row)| (*at, row.counters[0]))
            .collect::<Vec<_>>(),
        vec![(110, Some(1)), (115, Some(4))]
    );
    let gone = tracker.admit(120, Vec::new());
    assert!(gone.is_empty());
    assert_eq!(tracker.admit(125, rows(4)).len(), 2);
}

#[test]
fn held_observations_are_folded_into_written_gauge_statistics() {
    let kinds = Kinds {
        vhosts: true,
        ..Kinds::default()
    };
    let mut tracker = Tracker::default();
    let row = |requests: u64, latency: f64| {
        extract(
            &serde_json::json!({"vhost_metrics": {"app": {"requests": requests, "active": 1, "p95_latency_ms": latency}}}),
            kinds,
        )
    };
    assert_eq!(tracker.admit(100, row(1, 10.0)).len(), 1);
    assert!(tracker.admit(105, row(1, 20.0)).is_empty());
    assert!(tracker.admit(110, row(1, 30.0)).is_empty());
    let written = tracker.admit(405, row(1, 40.0));
    assert_eq!(written.len(), 1);
    let stats = written[0].1.aggregates[1].unwrap();
    assert_eq!(
        (stats.min, stats.max, stats.sum, stats.count),
        (20.0, 40.0, 90.0, 3)
    );
    assert!(tracker.admit(410, row(1, 60.0)).is_empty());
    let resumed = tracker.admit(415, row(5, 50.0));
    assert_eq!(resumed.len(), 2);
    assert_eq!(resumed[0].0, 410);
    assert_eq!(resumed[0].1.aggregates[1].unwrap().sum, 60.0);
    assert_eq!(resumed[1].1.aggregates[1].unwrap().count, 1);
}
