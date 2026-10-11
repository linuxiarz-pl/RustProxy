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
    let sources = configured_file_log_sources(&config);
    let access = sources.iter().find(|source| source.id == "access").unwrap();
    assert!(!access.enabled);
    assert!(access.exists);
    assert!(access.size > 0);
    assert_eq!(access.path, path);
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
    let sources = configured_file_log_sources(&config);
    assert!(sources.iter().any(|item| item.path == rotated && item.compressed));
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
    let sources = configured_file_log_sources(&config);
    let app = sources.iter().filter(|source| source.group_id == "vhost:app").collect::<Vec<_>>();
    assert_eq!(app.len(), 2);
    assert!(app.iter().any(|source| source.id == "vhost:app"));
    assert!(app.iter().any(|source| source.compressed));
}

#[test]
fn stored_log_aggregate_values_support_scalars_and_bounded_arrays() {
    let value = json!(["BadBot/1", "BadBot/1", 503, true, {"ignored":"object"}]);
    let mut values = Vec::new();
    file_log_aggregate_values(&value, &mut values);
    assert_eq!(values, vec!["BadBot/1".to_string(), "BadBot/1".to_string(), "503".to_string(), "true".to_string()]);
}

#[test]
fn stored_log_query_validates_aggregation_controls() {
    assert!(validate_file_log_query(&FileLogQuery {
        aggregate_field: Some("user_agent".into()),
        aggregate_min_count: Some(2),
        aggregate_limit: Some(50),
        ..FileLogQuery::default()
    }).is_ok());
    assert!(validate_file_log_query(&FileLogQuery {
        aggregate_field: Some("bad field".into()),
        ..FileLogQuery::default()
    }).is_err());
}
