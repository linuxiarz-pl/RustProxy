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
        cache_domains: false,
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
    assert_eq!(
        web.counters[..5],
        [Some(9), Some(1), None, Some(99), Some(900)]
    );
    assert!(web.counters[5..].iter().all(Option::is_none));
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

#[test]
fn counter_slots_match_extractor_offsets() {
    assert_eq!(
        COUNTERS[5..9],
        [
            "cache_hits",
            "cache_misses",
            "cache_bypasses",
            "cache_saved_bytes"
        ]
    );
    assert_eq!(
        COUNTERS[9..11],
        ["transform_applied", "transform_saved_bytes"]
    );
    assert_eq!(
        COUNTERS[11..],
        [
            "cache_store_saved_bytes",
            "cache_hit_encoded",
            "cache_hit_decoded"
        ]
    );
}

#[test]
fn vhost_rows_carry_cache_and_transform_counters_and_domains_are_opt_in() {
    let mut value = status(10, 1.0);
    value["vhost_cache_totals"] = serde_json::json!({
        "app": {"hits": 7, "misses": 2, "bypasses": 1, "saved_body_bytes": 700,
                "store_saved_bytes": 900, "hit_encoded_passthrough": 6, "hit_decoded": 1}
    });
    value["vhost_transform_totals"] = serde_json::json!({
        "app": {"applied": 4, "cache_hits": 1, "errors": 0, "saved_bytes": 40}
    });
    value["vhost_cache_domains"] = serde_json::json!({
        "app": {
            "a.example": {"hits": 5, "misses": 1, "bypasses": 0, "saved_body_bytes": 500,
                "store_saved_bytes": 300, "hit_encoded_passthrough": 4, "hit_decoded": 1},
            "b.example": {"hits": 2, "misses": 1, "bypasses": 1, "saved_body_bytes": 200}
        }
    });
    let vhosts = Kinds {
        vhosts: true,
        ..Kinds::default()
    };
    let rows = extract(&value, vhosts);
    let app = rows.iter().find(|row| row.id == "app").unwrap();
    assert_eq!(
        app.counters[5..],
        [
            Some(7),
            Some(2),
            Some(1),
            Some(700),
            Some(4),
            Some(40),
            Some(900),
            Some(6),
            Some(1)
        ]
    );
    let pool = rows.iter().find(|row| row.id == "pool-a").unwrap();
    assert!(pool.counters[5..].iter().all(Option::is_none));
    let mut nested = status(10, 1.0);
    nested["vhost_metrics"]["app"]["cache"] =
        serde_json::json!({"hits": 3, "misses": 1, "bypasses": 0, "saved_body_bytes": 30});
    nested["vhost_metrics"]["app"]["transform"] =
        serde_json::json!({"applied": 2, "cache_hits": 0, "errors": 0, "saved_bytes": 20});
    let rows = extract(&nested, vhosts);
    let app = rows.iter().find(|row| row.id == "app").unwrap();
    assert_eq!(
        app.counters[5..11],
        [Some(3), Some(1), Some(0), Some(30), Some(2), Some(20)]
    );
    assert!(app.counters[11..].iter().all(Option::is_none));
    let rows = extract(&value, vhosts);
    assert!(rows.iter().all(|row| row.kind != Kind::CacheDomain));

    let domains = Kinds {
        cache_domains: true,
        ..Kinds::default()
    };
    let rows = extract(&value, domains);
    assert_eq!(rows.len(), 2);
    let a = rows.iter().find(|row| row.id == "app/a.example").unwrap();
    assert_eq!(a.kind, Kind::CacheDomain);
    assert_eq!(a.counters[0], Some(6));
    assert_eq!(a.counters[5..9], [Some(5), Some(1), Some(0), Some(500)]);
    assert_eq!(a.counters[11..], [Some(300), Some(4), Some(1)]);
}

#[tokio::test]
async fn create_adds_new_counter_columns_to_an_existing_history() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let legacy = COUNTERS[..5]
        .iter()
        .map(|name| format!("{name} INTEGER"))
        .chain(GAUGES.iter().map(|name| format!("{name} REAL")))
        .chain(GAUGES.iter().flat_map(|name| {
            ["min REAL", "max REAL", "sum REAL", "n INTEGER"].map(|part| format!("{name}_{part}"))
        }))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE entity_samples (kind TEXT NOT NULL, id TEXT NOT NULL, at INTEGER NOT NULL, \
         {legacy}, PRIMARY KEY (kind, id, at)) WITHOUT ROWID"
    )))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO entity_samples (kind, id, at, requests) VALUES ('vhost', 'app', 1, 5)",
    )
    .execute(&pool)
    .await
    .unwrap();
    super::create(&pool).await.unwrap();
    super::create(&pool).await.unwrap();
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('entity_samples')")
            .fetch_all(&pool)
            .await
            .unwrap();
    for name in COUNTERS {
        assert!(columns.iter().any(|column| column == name), "{name}");
    }
    let kept: i64 = sqlx::query_scalar("SELECT requests FROM entity_samples WHERE id = 'app'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 5);
}
