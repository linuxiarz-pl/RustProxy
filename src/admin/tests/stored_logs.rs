use super::*;

#[test]
fn stored_log_inventory_keeps_existing_files_visible_when_writer_is_disabled() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("access.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    writeln!(file, r#"{{"event":"request","status":200}}"#).unwrap();

    let mut config = Config::default();
    config.logging.file.enabled = false;
    config.logging.file.per_vhost = false;
    config.logging.file.path = path.to_string_lossy().into_owned();
    let sources = configured_file_log_sources(&config, &Default::default());
    let access = sources.iter().find(|source| source.id == "access").unwrap();
    assert!(!access.enabled);
    assert!(access.exists);
    assert!(access.size > 0);
    assert_eq!(access.path, path);
}
#[test]
fn stored_log_domains_cover_configured_sites_docker_and_rotations() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = config::demo_config("127.0.0.1:9000".parse().unwrap());
    config.vhosts[0].id = "app".into();
    config.vhosts[0].frontend.hosts = vec!["app.example.test".into(), "*.app.example.test".into()];
    config.vhosts[0].enabled = false;
    config.redirects.push(
        serde_json::from_value(json!({
            "id": "app", "frontend": {"hosts": ["old.example.test"], "listener_ids": ["http"]}
        }))
        .unwrap(),
    );
    config.not_found_hosts.push(
        serde_json::from_value(json!({
            "id": "app", "frontend": {"hosts": ["park.example.test"], "listener_ids": ["http"]}
        }))
        .unwrap(),
    );
    config.docker_agents.agents.push(crate::docker::Agent {
        id: "node1".into(),
        domains: vec!["example.test".into()],
        label_publish: true,
        assignments: vec![crate::docker::Assignment {
            service_key: "container:manual:80/tcp".into(),
            hostname: "manual".into(),
            aliases: vec!["manual-alias".into()],
            enabled: false,
            ..Default::default()
        }],
        ..Default::default()
    });
    let manual = crate::docker::generated_id("node1", "container:manual:80/tcp");
    let labelled = crate::docker::generated_id("node1", "container:label:80/tcp");
    let inventory: crate::docker::Inventory = serde_json::from_value(json!({
        "agent_version": "test", "hostname": "node1", "observed_at": "now",
        "services": [{
            "key": "container:label:80/tcp", "technical_name": "label",
            "container_id": "test", "container_name": "label", "image": "test",
            "private_port": 80, "protocol": "tcp",
            "labels": {"rustproxy.enable": "true", "rustproxy.host": "label", "rustproxy.aliases": "label-alias"}
        }]
    })).unwrap();
    let observed = std::collections::BTreeMap::from([(
        "node1".into(),
        crate::docker::Observation {
            agent_id: "node1".into(),
            ok: true,
            checked_at_unix_ms: 1,
            last_ok_unix_ms: Some(1),
            error: None,
            inventory: Some(inventory),
        },
    )]);
    config.logging.file.per_vhost = true;
    config.logging.file.directory = dir.path().to_string_lossy().into_owned();
    config.error_log.path = dir.path().join("error.log").to_string_lossy().into_owned();
    for name in [
        "app.jsonl",
        "app.jsonl.1",
        "app.redirect.jsonl",
        "app.host404.jsonl",
        "deleted.jsonl",
        "_unmatched.jsonl",
        &format!("{manual}.jsonl"),
        &format!("{labelled}.jsonl"),
    ] {
        std::fs::write(dir.path().join(name), records(1, 2).join("\n")).unwrap();
    }
    write_gz(&dir.path().join("app.jsonl.2.gz"), &records(1, 2));
    let sources = configured_file_log_sources(&config, &observed);
    let domains = |id: &str| sources.iter().find(|s| s.id == id).unwrap().domains.clone();
    let app_domains = vec![
        "app.example.test".to_owned(),
        "*.app.example.test".to_owned(),
    ];
    assert_eq!(domains("vhost:app"), app_domains);
    assert_eq!(domains("vhost-file:app.jsonl.1"), app_domains);
    assert_eq!(domains("vhost-gz:app.jsonl.2.gz"), app_domains);
    assert_eq!(domains("vhost:app.redirect"), vec!["old.example.test"]);
    assert_eq!(domains("vhost:app.host404"), vec!["park.example.test"]);
    assert_eq!(
        domains(&format!("vhost:{manual}")),
        vec!["manual.example.test", "manual-alias.example.test"]
    );
    assert_eq!(
        domains(&format!("vhost:{labelled}")),
        vec!["label.example.test", "label-alias.example.test"]
    );
    for id in ["vhost:deleted", "vhost:_unmatched", "error"] {
        assert!(domains(id).is_empty(), "{id}");
    }
    let inventory = file_log_sources_json(&sources);
    let source = inventory
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "vhost:app")
        .unwrap();
    assert_eq!(source["domains"], json!(app_domains));
    let query = FileLogQuery {
        source: Some("vhost:app".into()),
        consolidate_vhosts: Some(true),
        ..Default::default()
    };
    let result = file_log_query_blocking(&config, &observed, &query, &[])
        .unwrap()
        .0;
    assert_eq!(result["sources"].as_array().unwrap().len(), 3);
    assert!(result["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["domains"] == json!(app_domains)));
    config.logging.file.per_vhost = false;
    config.logging.file.path = dir
        .path()
        .join("access.jsonl")
        .to_string_lossy()
        .into_owned();
    assert!(configured_file_log_sources(&config, &observed)
        .iter()
        .all(|s| s.domains.is_empty()));
}
#[test]
fn stored_log_tail_enforces_line_budget() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("access.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    for id in 0..10 {
        writeln!(file, r#"{{"time_ms":{id},"event":"request"}}"#).unwrap();
    }
    drop(file);

    let source = source_from_path(
        "access".into(),
        "Access log".into(),
        "access".into(),
        "access",
        path,
        false,
        "JSONL",
    );
    let (lines, _bytes, truncated) = read_tail(&source, 1024 * 1024, 3).unwrap();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains(r#""time_ms":9"#));
    assert!(lines[2].contains(r#""time_ms":7"#));
    assert!(truncated);
}
#[test]
fn stored_log_query_rejects_oversized_source_identifier() {
    let query = FileLogQuery {
        source: Some("x".repeat(193)),
        ..FileLogQuery::default()
    };
    assert!(validate_file_log_query(&query).is_err());
}
#[test]
fn stored_log_normalizes_mapped_client_ip_and_searches_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let source = source_from_path(
        "vhost:app".into(),
        "app.jsonl".into(),
        "vhost:app".into(),
        "access",
        dir.path().join("app.jsonl"),
        true,
        "JSONL",
    );
    let mut format = crate::logging::JsonFormat::default();
    format.fields.remove("client_ip");
    format
        .fields
        .insert("remote_addr".into(), "client_ip".into());
    let record = normalized_record(
        &source,
        r#"{"event":"protocol_error","remote_addr":"192.0.2.10","reason":"tls_handshake_error","error":"HTTP parser error","sni":"app.example.test","matched_by":"sni","vhost":"app"}"#,
        &format,
    );
    assert_eq!(record["client_ip"], "192.0.2.10");
    assert_eq!(record["sni"], "app.example.test");

    let query = FileLogQuery::default();
    assert!(record_matches(
        &record,
        &query,
        &parse_file_log_search("error").unwrap()
    ));
    assert!(record_matches(
        &record,
        &query,
        &parse_file_log_search(r#"error:"HTTP parser""#).unwrap()
    ));
    assert!(record_matches(
        &record,
        &query,
        &parse_file_log_search("sni:app.example.test AND !country:Poland").unwrap()
    ));
    assert!(!record_matches(
        &record,
        &query,
        &parse_file_log_search("sni:missing").unwrap()
    ));
}
#[test]
fn stored_log_search_supports_field_aliases_negation_and_numeric_filters() {
    let record = json!({
        "method":"GET",
        "country":"Germany",
        "status":503,
        "path":"/api/users"
    });
    assert!(record_matches_search(
        &record,
        &parse_file_log_search("req: GET AND !country: Poland AND status:>=500").unwrap()
    ));
    assert!(record_matches_search(
        &record,
        &parse_file_log_search("status:5xx path:/api/*").unwrap()
    ));
    assert!(!record_matches_search(
        &record,
        &parse_file_log_search("country:Poland").unwrap()
    ));
}
#[test]
fn stored_log_raw_error_parser_extracts_basic_fields() {
    let record = parse_raw_error_record(
        "2026-10-05T19:00:00.000Z ERROR rust_proxy::http upstream failed client_ip=192.0.2.10 status=502 error=connection reset",
    );
    assert_eq!(record["timestamp"], "2026-10-05T19:00:00.000Z");
    assert_eq!(record["level"], "ERROR");
    assert_eq!(record["target"], "rust_proxy::http");
    assert_eq!(record["message"], "upstream failed");
    assert_eq!(record["client_ip"], "192.0.2.10");
    assert_eq!(record["status"], "502");
    assert_eq!(record["error"], "connection reset");
}
#[cfg(unix)]
#[test]
fn stored_log_reader_refuses_symlink_targets() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.jsonl");
    let link = dir.path().join("link.jsonl");
    std::fs::write(&real, b"{}\n").unwrap();
    symlink(&real, &link).unwrap();
    assert!(open_file_log(&link).is_err());
}
#[test]
fn stored_log_tail_reads_rotated_gzip_and_inventory_discovers_it() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let active = dir.path().join("access.jsonl");
    std::fs::write(&active, b"{\"event\":\"request\",\"time_ms\":3}\n").unwrap();
    let rotated = dir.path().join("access.jsonl.1.gz");
    let file = std::fs::File::create(&rotated).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    writeln!(encoder, r#"{{"event":"request","time_ms":1}}"#).unwrap();
    writeln!(encoder, r#"{{"event":"request","time_ms":2}}"#).unwrap();
    encoder.finish().unwrap();

    let source = source_from_path(
        "access:gz:access.jsonl.1.gz".into(),
        "Access log · access.jsonl.1.gz".into(),
        "access".into(),
        "access",
        rotated.clone(),
        true,
        "JSONL",
    );
    assert!(source.compressed);
    let (lines, bytes, truncated) = read_tail(&source, FILE_LOG_SCAN_BYTES_TOTAL, 10).unwrap();
    assert_eq!(bytes, std::fs::metadata(&rotated).unwrap().len());
    assert!(!truncated);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains(r#""time_ms":2"#));

    let mut config = Config::default();
    config.logging.file.per_vhost = false;
    config.logging.file.path = active.to_string_lossy().into_owned();
    let sources = configured_file_log_sources(&config, &Default::default());
    assert!(sources
        .iter()
        .any(|item| item.path == rotated && item.compressed));
}
#[test]
fn stored_log_per_vhost_inventory_groups_active_and_rotated_files() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let active = dir.path().join("app.jsonl");
    std::fs::write(&active, b"{\"event\":\"request\"}\n").unwrap();
    let rotated = dir.path().join("app.jsonl.1.gz");
    let file = std::fs::File::create(&rotated).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    writeln!(encoder, r#"{{"event":"request"}}"#).unwrap();
    encoder.finish().unwrap();

    let mut config = Config::default();
    config.logging.file.per_vhost = true;
    config.logging.file.directory = dir.path().to_string_lossy().into_owned();
    let sources = configured_file_log_sources(&config, &Default::default());
    let app = sources
        .iter()
        .filter(|source| source.group_id == "vhost:app")
        .collect::<Vec<_>>();
    assert_eq!(app.len(), 2);
    assert!(app.iter().any(|source| source.id == "vhost:app"));
    assert!(app.iter().any(|source| source.compressed));
}
fn write_gz(path: &std::path::Path, lines: &[String]) {
    use std::io::Write;
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    for line in lines {
        writeln!(encoder, "{line}").unwrap();
    }
    encoder.finish().unwrap();
}
fn records(from: u64, to: u64) -> Vec<String> {
    (from..to)
        .map(|time| {
            format!(r#"{{"event":"request","time_ms":{time},"status":200,"path":"/p{time}"}}"#)
        })
        .collect()
}
#[test]
fn stored_log_rotations_are_read_newest_first_regardless_of_mtime() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("mail.jsonl"),
        records(400, 410).join("\n") + "\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("mail.jsonl.1"),
        records(300, 310).join("\n") + "\n",
    )
    .unwrap();
    write_gz(&dir.path().join("mail.jsonl.2.gz"), &records(200, 210));
    write_gz(&dir.path().join("mail.jsonl.10.gz"), &records(100, 110));
    std::fs::File::options()
        .append(true)
        .open(dir.path().join("mail.jsonl.10.gz"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600))
        .unwrap();
    std::fs::write(
        dir.path().join("old.redirect.jsonl"),
        records(1, 2).join("\n"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("park.host404.jsonl"),
        records(1, 2).join("\n"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("_unmatched.jsonl"),
        records(1, 2).join("\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("mail.jsonl-20261113.gz"), b"ignored").unwrap();

    let mut config = Config::default();
    config.logging.file.per_vhost = true;
    config.logging.file.directory = dir.path().to_string_lossy().into_owned();
    config.error_log.path = dir
        .path()
        .join("none/error.log")
        .to_string_lossy()
        .into_owned();
    let sources = configured_file_log_sources(&config, &Default::default());
    let mail: Vec<_> = sources
        .iter()
        .filter(|s| s.group_id == "vhost:mail")
        .collect();
    assert_eq!(
        mail.iter()
            .map(|s| (s.id.as_str(), s.rotation))
            .collect::<Vec<_>>(),
        vec![
            ("vhost:mail", 0),
            ("vhost-file:mail.jsonl.1", 1),
            ("vhost-gz:mail.jsonl.2.gz", 2),
            ("vhost-gz:mail.jsonl.10.gz", 10)
        ]
    );
    let scope = |id: &str| {
        sources
            .iter()
            .find(|s| s.id == id)
            .map(|s| (s.scope, s.site.clone()))
    };
    assert_eq!(
        scope("vhost:old.redirect"),
        Some(("redirect", "old".into()))
    );
    assert_eq!(
        scope("vhost:park.host404"),
        Some(("host404", "park".into()))
    );
    assert_eq!(
        scope("vhost:_unmatched"),
        Some(("unmatched", String::new()))
    );
    assert_eq!(scope("vhost:mail"), Some(("vhost", "mail".into())));

    let query = |extra: FileLogQuery| {
        let query = FileLogQuery {
            source: Some("vhost:mail".into()),
            consolidate_vhosts: Some(true),
            limit: Some(5),
            ..extra
        };
        file_log_query_blocking(&config, &Default::default(), &query, &[])
            .unwrap()
            .0
    };
    let value = query(FileLogQuery::default());
    let times: Vec<u64> = value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["time_ms"].as_u64().unwrap())
        .collect();
    assert_eq!(times, vec![409, 408, 407, 406, 405]);
    assert_eq!(value["total"], 40);
    assert_eq!(value["newest_ms"], 409);
    assert_eq!(value["oldest_ms"], 100);
    let files: Vec<_> = value["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rotation"].as_u64().unwrap())
        .collect();
    assert_eq!(files, vec![0, 1, 2, 10]);

    let value = query(FileLogQuery {
        since_ms: Some(305),
        ..FileLogQuery::default()
    });
    assert_eq!(value["total"], 15);
    assert_eq!(value["oldest_ms"], 305);
    assert_eq!(value["files"].as_array().unwrap().len(), 3);
    assert_eq!(value["files_skipped"], 1);

    let value = file_log_query_blocking(
        &config,
        &Default::default(),
        &FileLogQuery {
            source: Some("vhost-gz:mail.jsonl.10.gz".into()),
            ..FileLogQuery::default()
        },
        &[],
    )
    .unwrap()
    .0;
    assert_eq!(value["newest_ms"], 109);
    assert_eq!(value["total"], 10);
}
#[test]
fn stored_log_global_rotations_include_uncompressed_copies() {
    let dir = tempfile::tempdir().unwrap();
    let active = dir.path().join("access.jsonl");
    std::fs::write(&active, records(30, 31).join("\n")).unwrap();
    std::fs::write(
        dir.path().join("access.jsonl.1"),
        records(20, 21).join("\n"),
    )
    .unwrap();
    write_gz(&dir.path().join("access.jsonl.2.gz"), &records(10, 11));
    let mut config = Config::default();
    config.logging.file.per_vhost = false;
    config.logging.file.path = active.to_string_lossy().into_owned();
    let sources = configured_file_log_sources(&config, &Default::default());
    let access: Vec<_> = sources
        .iter()
        .filter(|s| s.group_id == "access")
        .map(|s| (s.id.clone(), s.rotation))
        .collect();
    assert_eq!(
        access,
        vec![
            ("access".to_string(), 0),
            ("access:file:access.jsonl.1".to_string(), 1),
            ("access:gz:access.jsonl.2.gz".to_string(), 2)
        ]
    );
    let value = file_log_query_blocking(
        &config,
        &Default::default(),
        &FileLogQuery {
            source: Some("access".into()),
            consolidate_vhosts: Some(true),
            ..FileLogQuery::default()
        },
        &[],
    )
    .unwrap()
    .0;
    assert_eq!(value["total"], 3);
    assert_eq!(value["entries"][0]["time_ms"], 30);
}
#[test]
fn stored_log_aggregate_values_support_scalars_and_bounded_arrays() {
    let value = json!(["BadBot/1", "BadBot/1", 503, true, {"ignored":"object"}]);
    let mut values = Vec::new();
    file_log_aggregate_values(&value, &mut values);
    assert_eq!(
        values,
        vec![
            "BadBot/1".to_string(),
            "BadBot/1".to_string(),
            "503".to_string(),
            "true".to_string()
        ]
    );
}
#[test]
fn stored_log_query_validates_aggregation_controls() {
    assert!(validate_file_log_query(&FileLogQuery {
        aggregate_field: Some("user_agent".into()),
        aggregate_min_count: Some(2),
        aggregate_limit: Some(50),
        ..FileLogQuery::default()
    })
    .is_ok());
    assert!(validate_file_log_query(&FileLogQuery {
        aggregate_field: Some("bad field".into()),
        ..FileLogQuery::default()
    })
    .is_err());
}
#[test]
fn stored_logs_sort_globally_before_pagination_and_keep_missing_last() {
    let original = vec![
        json!({"time_ms": 200, "status": 500, "nested": {"count": 9}, "method": "POST", "path": "/z"}),
        json!({"time_ms": 300, "status": 200, "nested": {"count": 2}, "method": "GET", "path": "/a"}),
        json!({"time_ms": 100, "status": 404, "nested": {"count": 5}, "method": "GET", "path": "/b"}),
        json!({"time_ms": 400, "nested": {}, "message": "missing status"}),
    ];
    let mut records = original.clone();
    sort_file_log_records(&mut records, "status", false);
    assert_eq!(
        records
            .iter()
            .map(|v| v["status"].as_u64())
            .collect::<Vec<_>>(),
        vec![Some(200), Some(404), Some(500), None]
    );
    assert_eq!(records[1]["status"], 404);
    sort_file_log_records(&mut records, "status", true);
    assert_eq!(
        records
            .iter()
            .map(|v| v["status"].as_u64())
            .collect::<Vec<_>>(),
        vec![Some(500), Some(404), Some(200), None]
    );
    sort_file_log_records(&mut records, "nested.count", false);
    assert_eq!(
        records
            .iter()
            .map(|v| v["nested"]["count"].as_u64())
            .collect::<Vec<_>>(),
        vec![Some(2), Some(5), Some(9), None]
    );
    sort_file_log_records(&mut records, "time", true);
    assert_eq!(
        records
            .iter()
            .map(|v| v["time_ms"].as_u64())
            .collect::<Vec<_>>(),
        vec![Some(400), Some(300), Some(200), Some(100)]
    );
    sort_file_log_records(&mut records, "record", false);
    assert_eq!(records[0]["path"], "/a");
    assert_eq!(records[3]["path"], "/z");
    assert!(validate_file_log_query(&FileLogQuery {
        sort_by: Some("bad field".into()),
        ..FileLogQuery::default()
    })
    .is_err());
    assert!(validate_file_log_query(&FileLogQuery {
        sort_by: Some("nested.count".into()),
        ..FileLogQuery::default()
    })
    .is_ok());
}
#[test]
fn directory_inventory_retains_newest_with_deterministic_ties() {
    let candidates = (0..10_000).map(|index| {
        let name = format!("{index:05}.jsonl.gz");
        (
            name.clone(),
            std::path::PathBuf::from(name),
            (index / 10) as u64,
        )
    });
    let files = newest_log_files(candidates, 5);
    assert_eq!(files.len(), 5);
    let names: Vec<_> = files.iter().map(|entry| entry.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "09990.jsonl.gz",
            "09991.jsonl.gz",
            "09992.jsonl.gz",
            "09993.jsonl.gz",
            "09994.jsonl.gz"
        ]
    );
    assert!(newest_log_files(std::iter::once(("x".into(), "x".into(), 1)), 0).is_empty());
}
