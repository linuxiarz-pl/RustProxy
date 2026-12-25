mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    fn entry() -> LogEntry {
        LogEntry {
            event: "request",
            protocol_error: None,
            reason: None,
            error_detail: None,
            error: None,
            local_addr: Some("192.0.2.1:443".into()),
            tls_sni: Some("app.example".into()),
            sni: Some("app.example".into()),
            authority: None,
            matched_by: None,
            vhost: Some("app".into()),
            redirect_host: None,
            local_host: None,
            route: Some("root".into()),
            cache_effective_enabled: Some(true),
            transform_effective_enabled: Some(false),
            backend: Some("origin".into()),
            id: 7,
            request_id: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            time_ms: 1_700_000_000_000,
            method: "GET".into(),
            host: "app.example".into(),
            path: "/health".into(),
            http_version: "3",
            transport: "h3",
            websocket_bootstrap: Some("h3_extended_connect"),
            websocket_phase: Some("tunnel_closed"),
            websocket_error: None,
            h3_reset_code: None,
            upstream_status: Some(101),
            upstream_error: None,
            client_ip: Some("192.0.2.10".into()),
            user_agent: Some("RustProxy-Test/1.0".into()),
            country: Some("PL".into()),
            status: 200,
            duration_ms: 12,
            request_bytes: 10,
            response_bytes: 42,
            outcome: "ok",
            cache: "HIT",
            cache_reason: "cache_hit",
        }
    }

    #[test]
    fn finished_requests_keep_every_field_in_the_small_form() {
        let logs = Logs::default();
        let mut plain = entry();
        for text in [&mut plain.local_addr, &mut plain.tls_sni, &mut plain.sni] {
            *text = None;
        }
        plain.websocket_bootstrap = None;
        plain.websocket_phase = None;
        plain.path = "/żółw?".into();
        let mut sparse = plain.clone();
        (sparse.vhost, sparse.route, sparse.backend) = (None, Some(String::new()), None);
        (sparse.client_ip, sparse.user_agent, sparse.country) = (None, None, None);
        (sparse.upstream_status, sparse.cache_effective_enabled) = (None, None);
        for expected in [plain.clone(), sparse] {
            let record = logs.push_finished(expected.clone());
            assert!(matches!(record, Record::Finished(_)));
            assert_eq!(
                serde_json::to_value(&logs.recent()[0]).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
            let full = Record::Full(Arc::new(expected));
            assert_eq!(
                format!("{:?}", record.facts("HIT", "cache")),
                format!("{:?}", full.facts("HIT", "cache"))
            );
        }
        let rare: [fn(&mut LogEntry); 5] = [
            |entry| entry.upstream_error = Some("refused".into()),
            |entry| entry.websocket_phase = Some("tunnel_closed"),
            |entry| entry.redirect_host = Some("old".into()),
            |entry| entry.method = String::from("PURGE").into(),
            |entry| entry.user_agent = Some("x".repeat(70_000)),
        ];
        for change in rare {
            let mut expected = plain.clone();
            change(&mut expected);
            let record = logs.push_finished(expected.clone());
            assert!(matches!(record, Record::Full(_)));
            assert_eq!(
                serde_json::to_value(&logs.recent()[0]).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
        }
    }

    #[test]
    fn json_format_can_map_and_add_static_fields() {
        let mut format = JsonFormat::default();
        format.fields.insert("http_status".into(), "status".into());
        format.fields.insert("site".into(), "vhost".into());
        format.fields.insert("route".into(), "route".into());
        format.fields.insert("ua".into(), "user_agent".into());
        format.fields.insert("geo_country".into(), "country".into());
        format
            .fields
            .insert("cache_enabled".into(), "cache_effective_enabled".into());
        format.fields.insert(
            "transform_enabled".into(),
            "transform_effective_enabled".into(),
        );
        format.static_fields.insert("service".into(), "edge".into());
        let settings = Settings {
            format: format.clone(),
            ..Default::default()
        };
        settings.validate().unwrap();
        let value = format_entry(&entry(), &format, None);
        assert_eq!(value["http_status"], 200);
        assert_eq!(value["site"], "app");
        assert_eq!(value["route"], "root");
        assert_eq!(value["ua"], "RustProxy-Test/1.0");
        assert_eq!(value["geo_country"], "PL");
        assert_eq!(value["cache_enabled"], true);
        assert_eq!(value["transform_enabled"], false);
        assert_eq!(value["service"], "edge");
        assert!(value.get("method").is_none());
    }

    #[test]
    fn logging_validation_rejects_credentials_unknown_fields_and_bad_endpoints() {
        let mut settings = Settings::default();
        settings.loki.enabled = true;
        settings.loki.url = "https://user:secret@example.invalid/loki/api/v1/push".into();
        assert!(settings.validate().is_err());

        let mut settings = Settings::default();
        settings.logstash.enabled = true;
        settings.logstash.address = "missing-port.example".into();
        assert!(settings.validate().is_err());

        let mut settings = Settings::default();
        settings
            .format
            .fields
            .insert("status".into(), "does_not_exist".into());
        assert!(settings.validate().is_err());
    }

    #[test]
    fn loki_batch_preserves_json_lines_timestamps_and_labels() {
        let mut batch = vec![
            (1_700_000_000_002, r#"{"status":200,"request_uri":"/new"}"#.to_owned()),
            (1_700_000_000_001, r#"{"status":500,"request_uri":"/old"}"#.to_owned()),
        ];
        let payload = loki_request_body(&mut batch, &Settings::default());
        let body: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert!(batch.is_empty());
        assert_eq!(body["streams"][0]["stream"]["job"], "rustproxy");
        assert_eq!(body["streams"][0]["values"][0][0], "1700000000001000000");
        assert_eq!(body["streams"][0]["values"][0][1], r#"{"status":500,"request_uri":"/old"}"#);
        assert_eq!(body["streams"][0]["values"][1][1], r#"{"status":200,"request_uri":"/new"}"#);
    }

    #[test]
    fn loki_tenant_validation_keeps_header_safe() {
        let mut settings = Settings::default();
        settings.loki.tenant_id = Some("tenant-1".into());
        settings.validate().unwrap();
        settings.loki.tenant_id = Some("tenant\nInjected: yes".into());
        assert!(settings.validate().is_err());
    }

    #[test]
    fn optional_server_id_is_in_every_sink_json_and_loki_labels() {
        let mut settings: Settings = serde_json::from_value(json!({
            "server_id": "edge-waw-01",
            "loki": {"enabled": true, "labels": {"job": "rustproxy", "environment": "prod"}},
            "format": {
                "fields": {"request_method": "method", "status": "status"},
                "static_fields": {"environment": "prod"}
            }
        })).unwrap();
        settings.validate().unwrap();
        let value = format_entry(&entry(), &settings.format, settings.server_id.as_deref());
        assert_eq!(value["server_id"], "edge-waw-01");
        assert_eq!(value["request_method"], "GET");
        assert_eq!(value["environment"], "prod");
        let mut jsonl = Vec::new();
        append_jsonl(&entry(), &settings.format, settings.server_id.as_deref(), &mut jsonl);
        let line: Value = serde_json::from_slice(&jsonl).unwrap();
        assert_eq!(line["server_id"], "edge-waw-01");
        let mut batch = vec![(entry().time_ms, String::from_utf8(jsonl).unwrap().trim().into())];
        let payload: Value = serde_json::from_slice(&loki_request_body(&mut batch, &settings)).unwrap();
        assert_eq!(payload["streams"][0]["stream"]["server_id"], "edge-waw-01");
        assert_eq!(payload["streams"][0]["stream"]["environment"], "prod");
        assert_eq!(payload["streams"][0]["values"][0][1].as_str().unwrap(), line.to_string());

        let mut native = JsonFormat::default();
        assert!(format_entry(&entry(), &native, None).get("server_id").is_none());
        assert_eq!(format_entry(&entry(), &native, Some("edge-a"))["server_id"], "edge-a");
        native.fields.insert("instance".into(), "server_id".into());
        assert_eq!(format_entry(&entry(), &native, Some("edge-a"))["instance"], "edge-a");
        assert_eq!(format_entry(&entry(), &native, Some("edge-a"))["server_id"], "edge-a");

        settings.server_id = Some("bad/server".into());
        assert!(settings.validate().is_err());
        settings.server_id = Some("edge-waw-01".into());
        settings.loki.labels.insert("server_id".into(), "other".into());
        assert!(settings.validate().is_err());
    }

    #[test]
    fn sink_specific_mapping_inherits_global_and_supports_explicit_native_json() {
        let mut settings: Settings = serde_json::from_value(json!({
            "server_id": "edge-01",
            "format": {"fields": {"shared_status": "status"}},
            "file": {"format": {"fields": {"file_path": "path"}}},
            "logstash": {"format": {"fields": {"logstash_status": "status"}, "static_fields": {"pipeline": "edge"}}},
            "loki": {"format": {}}
        })).unwrap();
        settings.validate().unwrap();
        let server_id = settings.server_id.clone();
        let output = |format: &JsonFormat| {
            let mut line = Vec::new();
            append_jsonl(&entry(), format, server_id.as_deref(), &mut line);
            serde_json::from_slice::<Value>(&line).unwrap()
        };
        let file = output(settings.file_format());
        assert_eq!(file["file_path"], "/health");
        assert_eq!(file["server_id"], "edge-01");
        assert!(file.get("shared_status").is_none());
        let logstash = output(settings.logstash_format());
        assert_eq!(logstash["logstash_status"], 200);
        assert_eq!(logstash["pipeline"], "edge");
        assert!(logstash.get("file_path").is_none());
        let loki = output(settings.loki_format());
        assert_eq!(loki["method"], "GET");
        assert_eq!(loki["status"], 200);
        assert!(loki.get("shared_status").is_none());
        let mut batch = vec![(entry().time_ms, loki.to_string())];
        let pushed: Value = serde_json::from_slice(&loki_request_body(&mut batch, &settings)).unwrap();
        assert_eq!(pushed["streams"][0]["stream"]["server_id"], "edge-01");
        assert_eq!(serde_json::from_str::<Value>(pushed["streams"][0]["values"][0][1].as_str().unwrap()).unwrap(), loki);

        settings.file.format = None;
        assert_eq!(output(settings.file_format())["shared_status"], 200);
        settings.logstash.format = None;
        assert_eq!(output(settings.logstash_format())["shared_status"], 200);
        settings.loki.format = None;
        assert_eq!(output(settings.loki_format())["shared_status"], 200);
        let legacy: Settings = serde_json::from_value(json!({"format": {"fields": {"legacy": "method"}}})).unwrap();
        assert_eq!(legacy.file_format(), &legacy.format);
        assert_eq!(legacy.logstash_format(), &legacy.format);
        assert_eq!(legacy.loki_format(), &legacy.format);
    }

    #[test]
    fn sink_specific_mapping_rejects_invalid_fields_even_when_disabled() {
        for sink in ["file", "logstash", "loki"] {
            let mut value = json!({});
            value[sink] = json!({"format": {"fields": {"bad_field": "missing_source"}}});
            let settings: Settings = serde_json::from_value(value).unwrap();
            let error = format!("{:#}", settings.validate().unwrap_err());
            assert!(error.contains(&format!("logging.{sink}.format")), "{error}");
            assert!(error.contains("missing_source"), "{error}");
        }
        let settings: Settings = serde_json::from_value(json!({"file": {"format": {"fields": {}}}, "logstash": {"format": null}})).unwrap();
        assert!(settings.file.format.is_some());
        assert!(settings.logstash.format.is_none());
        settings.validate().unwrap();
    }

    #[tokio::test]
    async fn file_and_logstash_deliver_independent_mappings() {
        use tokio::io::AsyncBufReadExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("access.jsonl");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut settings = Settings::default();
        settings.server_id = Some("edge-01".into());
        settings.file.enabled = true;
        settings.file.path = path.to_string_lossy().into_owned();
        settings.file.format = Some(JsonFormat { fields: BTreeMap::from([
            ("file_path".into(), "path".into()),
        ]), ..Default::default() });
        settings.logstash.enabled = true;
        settings.logstash.address = listener.local_addr().unwrap().to_string();
        settings.logstash.format = Some(JsonFormat { fields: BTreeMap::from([
            ("status_from_logstash".into(), "status".into()),
        ]), ..Default::default() });
        settings.validate().unwrap();
        let shutdown = CancellationToken::new();
        let logs = Logs::start(settings, shutdown.clone());
        logs.push(entry());
        let logstash: Value = tokio::time::timeout(Duration::from_secs(5), async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            tokio::io::BufReader::new(stream).read_line(&mut line).await.unwrap();
            serde_json::from_str(&line).unwrap()
        }).await.expect("logstash must receive an entry");
        let file: Value = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(line) = tokio::fs::read_to_string(&path).await {
                    if let Ok(value) = serde_json::from_str(&line) { break value; }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("file must receive an entry");
        shutdown.cancel();
        assert_eq!(file["file_path"], "/health");
        assert!(file.get("status_from_logstash").is_none());
        assert_eq!(file["server_id"], "edge-01");
        assert_eq!(logstash["status_from_logstash"], 200);
        assert!(logstash.get("file_path").is_none());
        assert_eq!(logstash["server_id"], "edge-01");
    }

    #[test]
    fn per_vhost_file_mode_has_safe_names_and_requires_directory() {
        assert_eq!(vhost_log_name(Some("app-1")), "app-1");
        assert_eq!(vhost_log_name(None), "_unmatched");
        assert_eq!(vhost_log_name(Some("bad/name")), "_unmatched");
        let mut settings = Settings::default();
        settings.file.enabled = true;
        settings.file.per_vhost = true;
        settings.file.directory.clear();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn capture_defaults_keep_geoip_off_request_path() {
        let settings = Settings::default();
        assert!(settings.capture_user_agent);
        assert!(!settings.capture_country);
    }

    #[test]
    fn default_json_format_keeps_standard_entry() {
        let value = format_entry(&entry(), &JsonFormat::default(), None);
        assert_eq!(value["event"], "request");
        assert_eq!(value["method"], "GET");
        assert_eq!(value["cache"], "HIT");
        assert_eq!(value["response_bytes"], 42);
    }

    #[test]
    fn protocol_error_keeps_required_diagnostic_fields_with_custom_mapping() {
        let mut item = entry();
        item.event = "protocol_error";
        item.protocol_error = Some("tls_handshake_error");
        item.reason = Some("tls_handshake_error");
        item.error_detail = Some("invalid handshake".into());
        item.error = Some("invalid handshake".into());
        item.sni = Some("app.example".into());
        item.authority = Some("app.example:443".into());
        item.matched_by = Some("sni");
        item.outcome = "protocol_error";
        item.status = 0;
        item.transport = "tls";
        let mut format = JsonFormat::default();
        format.fields.insert("site".into(), "vhost".into());
        format.static_fields.insert("event".into(), "custom".into());
        let value = format_entry(&item, &format, None);
        assert_eq!(value["site"], "app");
        assert_eq!(value["event"], "protocol_error");
        assert_eq!(value["protocol_error"], "tls_handshake_error");
        assert_eq!(value["reason"], "tls_handshake_error");
        assert_eq!(value["error_detail"], "invalid handshake");
        assert_eq!(value["error"], "invalid handshake");
        assert_eq!(value["sni"], "app.example");
        assert_eq!(value["authority"], "app.example:443");
        assert_eq!(value["matched_by"], "sni");
        assert_eq!(value["client_ip"], "192.0.2.10");
        assert_eq!(value["transport"], "tls");
        assert_eq!(value["outcome"], "protocol_error");
    }

    #[test]
    fn protocol_errors_skip_live_history_and_use_persistent_sink_only() {
        let logs = Logs::default();
        let mut settings = Settings::default();
        settings.file.enabled = true;
        logs.configure(settings);
        logs.push_protocol_error(
            "tls_handshake_error",
            "invalid token=topsecret",
            "192.0.2.10:50000".parse().unwrap(),
            "192.0.2.20:443".parse().unwrap(),
            "tls",
            "",
            0,
            Some("app.example".into()),
        );
        assert!(logs.recent().is_empty());
        assert_eq!(logs.sink_dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn protocol_error_detail_is_utf8_safe_bounded_and_redacted() {
        let detail = protocol_error_detail(format!("token=topsecret {}", "€".repeat(300)));
        assert!(!detail.contains("topsecret"));
        assert!(detail.is_char_boundary(detail.len()));
        assert!(detail.len() <= 515);
        assert!(detail.ends_with("..."));
    }

    #[test]
    fn protocol_identity_fields_are_bounded_and_strip_controls() {
        let value = protocol_identity_field(Some(format!("host\n{}", "€".repeat(300)))).unwrap();
        assert!(!value.contains('\n'));
        assert!(value.is_char_boundary(value.len()));
        assert!(value.len() <= 515);
        assert!(value.ends_with("..."));
    }

    #[test]
    fn error_log_defaults_off_and_redacts_common_secret_shapes() {
        let settings = ErrorLogSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.format, ErrorLogFormat::Json);
        let text = redact_text(
            r#"Authorization: Bearer topsecret url=https://x.invalid/?api_token=abc password=hunter2 {\"private_key\":\"pem-data\"}"#,
        );
        assert!(!text.contains("topsecret"));
        assert!(!text.contains("api_token=abc"));
        assert!(!text.contains("hunter2"));
        assert!(!text.contains("pem-data"));
    }

    #[test]
    fn error_redaction_preserves_json_and_debug_escaping_without_leaking_secret_suffixes() {
        for secret in [
            "pem-data",
            "left\"right",
            "left\\right",
            "ending\\",
            "left\\\"right",
            "first\nsecond",
        ] {
            let plain = serde_json::to_string(&serde_json::json!({
                "private_key": secret, "visible": "keep"
            }))
            .unwrap();
            let redacted = redact_text(&plain);
            let value: Value = serde_json::from_str(&redacted).unwrap();
            assert_eq!(value["private_key"], "[REDACTED]");
            assert_eq!(value["visible"], "keep");

            let debug = format!("{plain:?}");
            let debug_redacted = redact_text(&debug);
            let decoded: String = serde_json::from_str(&debug_redacted).unwrap();
            let value: Value = serde_json::from_str(&decoded).unwrap();
            assert_eq!(value["private_key"], "[REDACTED]");
            assert_eq!(value["visible"], "keep");
            assert_eq!(
                redact_text(&format!("before {debug} after")),
                format!("before {debug_redacted} after")
            );
        }
    }

    #[test]
    fn error_redaction_removes_private_pem_and_preserves_public_diagnostics() {
        for label in [
            "PRIVATE KEY",
            "RSA PRIVATE KEY",
            "EC PRIVATE KEY",
            "ENCRYPTED PRIVATE KEY",
        ] {
            let input = format!(
                "before -----BEGIN {label}-----\nsynthetic-secret\n-----END {label}----- after"
            );
            assert_eq!(redact_text(&input), "before [REDACTED PRIVATE KEY] after");
        }
        let public = "-----BEGIN CERTIFICATE-----\npublic-test-data\n-----END CERTIFICATE-----";
        assert_eq!(redact_text(public), public);
    }

    #[test]
    fn error_json_is_one_record_and_reserved_fields_cannot_be_overwritten() {
        let event = ErrorEvent {
            timestamp: "2026-10-03T12:34:56.123Z".into(),
            level: "ERROR".into(),
            target: "rust_proxy::http".into(),
            message: "upstream failed\nsecond line".into(),
            fields: BTreeMap::from([
                ("message".into(), "attacker override".into()),
                ("request_id".into(), "abc".into()),
            ]),
        };
        let line = format_error_event(&event, ErrorLogFormat::Json);
        assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);
        let value: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(value["message"], "upstream failed\nsecond line");
        assert_eq!(value["request_id"], "abc");
        assert_eq!(value["level"], "ERROR");
    }

    #[tokio::test]
    async fn diagnostics_switch_between_console_and_file_without_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("error.log");
        let controller = ErrorLogController::start();
        assert!(controller.console_enabled_for(&Level::WARN));
        assert!(controller.console_enabled_for(&Level::ERROR));

        controller.configure(ErrorLogSettings {
            enabled: true,
            path: path.to_string_lossy().into_owned(),
            format: ErrorLogFormat::Json,
        });
        assert!(!controller.console_enabled_for(&Level::WARN));
        assert!(!controller.console_enabled_for(&Level::ERROR));
        assert!(controller.console_enabled_for(&Level::INFO));

        let subscriber =
            tracing_subscriber::registry().with(ErrorLogLayer::new(controller.clone()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "rust_proxy::tests", "PHP-FPM FastCGI stderr");
            tracing::error!(target: "rust_proxy::tests", "RustProxy worker panicked");
        });

        let content = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if content.lines().count() == 2 {
                        break content;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("diagnostics were not written to the configured error file");
        let entries: Vec<Value> = content
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(entries[0]["level"], "WARN");
        assert_eq!(entries[1]["level"], "ERROR");

        controller.configure(ErrorLogSettings::default());
        assert!(controller.console_enabled_for(&Level::WARN));
        assert!(controller.console_enabled_for(&Level::ERROR));
    }

    #[test]
    fn retained_history_is_larger_than_the_live_snapshot_but_still_bounded() {
        let logs = Logs::default();
        for id in 0..(LIVE_WINDOW + 80) {
            let mut item = entry();
            item.id = id as u64;
            logs.push(item);
        }
        assert_eq!(logs.recent_limit(LIVE_WINDOW).len(), LIVE_WINDOW);
        assert_eq!(logs.recent().len(), LIVE_WINDOW + 80);
        assert_eq!(
            logs.recent_limit(HISTORY_CAPACITY + 1).len(),
            LIVE_WINDOW + 80
        );
    }

    #[test]
    fn full_history_evicts_oldest_keeps_exact_fields_and_does_not_count_eviction_as_drop() {
        fn history_entry(id: usize) -> LogEntry {
            let mut item = entry();
            item.id = id as u64;
            item.time_ms += id as u64;
            item.path = format!("/history/{id}");
            item.authority = Some("app.example:443".into());
            item.matched_by = Some("host");
            item.upstream_error = Some("diagnostic with \"quotes\" and UTF-8: €".into());
            item
        }
        let logs = Logs::default();
        for id in 0..HISTORY_CAPACITY + 3 {
            logs.push(history_entry(id));
        }
        let retained = logs.recent_limit(HISTORY_CAPACITY + 1);
        assert_eq!(retained.len(), HISTORY_CAPACITY);
        assert_eq!(
            retained.iter().map(|item| item.id).collect::<Vec<_>>(),
            (3..HISTORY_CAPACITY + 3)
                .rev()
                .map(|id| id as u64)
                .collect::<Vec<_>>()
        );
        for item in [
            &retained[0],
            &retained[HISTORY_CAPACITY / 2],
            retained.last().unwrap(),
        ] {
            assert_eq!(
                serde_json::to_value(item).unwrap(),
                serde_json::to_value(history_entry(item.id as usize)).unwrap()
            );
        }
        assert_eq!(logs.recent_limit(0).len(), 0);
        assert_eq!(logs.recent_limit(2)[0].id, (HISTORY_CAPACITY + 2) as u64);
        assert_eq!(logs.dropped.load(Ordering::Relaxed), 0);
        let stats = logs.stats();
        assert_eq!(stats.queue_capacity, SINK_QUEUE);
        assert_eq!(stats.queue_dropped, 0, "disabled sinks must not enqueue");
        assert_eq!(stats.sent, 0);
        assert_eq!(stats.errors, 0);
    }

    #[tokio::test]
    async fn history_contention_counts_one_drop_but_preserves_live_and_file_delivery() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("access.jsonl");
        let mut settings = Settings::default();
        settings.file.enabled = true;
        settings.file.path = path.to_string_lossy().into_owned();
        let shutdown = CancellationToken::new();
        let logs = Logs::start(settings, shutdown.clone());
        let mut live = logs.subscribe();
        let mut sentinel = entry();
        sentinel.id = 6;
        let mut item = entry();
        item.path = "/contention/€\"quoted\"".into();
        item.authority = Some("app.example:443".into());
        item.matched_by = Some("host");
        let expected = serde_json::to_value(&item).unwrap();
        let producer = logs.clone();
        let (finished, completion) = std::sync::mpsc::channel();
        let worker = {
            let mut history = logs.entries.lock().unwrap();
            history.push_back(HistoryEntry::Owned(Box::new(sentinel.clone())));
            let worker = std::thread::spawn(move || {
                producer.push(item);
                finished.send(()).unwrap();
            });
            let completed = completion.recv_timeout(Duration::from_secs(2));
            drop(history);
            completed.expect("history contention must not block live/sink delivery");
            worker
        };
        worker.join().unwrap();

        assert_eq!(logs.dropped.load(Ordering::Relaxed), 1);
        assert_eq!(
            serde_json::to_value(logs.recent()).unwrap(),
            json!([sentinel])
        );
        assert_eq!(
            serde_json::to_value(live.try_recv().unwrap()).unwrap(),
            expected
        );
        assert!(matches!(
            live.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        let persisted = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if content.ends_with('\n') && logs.stats().sent == 1 {
                        break content;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("contended history entry must still reach the configured file sink");
        shutdown.cancel();
        assert_eq!(persisted.lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(persisted.trim_end()).unwrap(),
            expected
        );
        let stats = logs.stats();
        assert_eq!(stats.queue_capacity, SINK_QUEUE);
        assert_eq!(stats.queue_dropped, 0);
        assert_eq!(stats.sent, 1);
        assert_eq!(stats.errors, 0);
    }
    #[test]
    fn history_only_mode_preserves_exact_fields_without_any_live_or_sink_copies() {
        let logs = Logs::default();
        let item = entry();
        let expected = serde_json::to_value(&item).unwrap();
        logs.push(item);
        let saved = logs.recent();
        assert_eq!(saved.len(), 1);
        assert_eq!(serde_json::to_value(&saved[0]).unwrap(), expected);
        assert_eq!(logs.stats().queue_dropped, 0);
    }

    #[test]
    fn live_viewers_receive_same_event_as_persisted_history() {
        let logs = Logs::default();
        let mut live = logs.subscribe();
        let item = entry();
        let expected = serde_json::to_value(&item).unwrap();
        logs.push(item);
        assert_eq!(
            serde_json::to_value(live.try_recv().unwrap()).unwrap(),
            expected
        );
        assert_eq!(serde_json::to_value(&logs.recent()[0]).unwrap(), expected);
    }

    #[test]
    fn enabled_external_sink_retains_existing_queue_drop_accounting() {
        let logs = Logs::default();
        let mut settings = Settings::default();
        settings.file.enabled = true;
        logs.configure(settings);
        logs.push(entry());
        assert_eq!(logs.recent().len(), 1);
        assert_eq!(logs.stats().queue_dropped, 1);
    }

    #[test]
    fn redaction_leaves_ordinary_strings_borrowed_and_preserves_secret_matching() {
        use std::borrow::Cow;
        assert!(matches!(
            redact_text_cow("GET /index.html"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(redact_text_cow("hello € world"), Cow::Borrowed(_)));
        assert!(matches!(
            redact_text_cow("?api_token=topsecret"),
            Cow::Owned(_)
        ));
        let mut value = json!({
            "ToKeN": "secret-value",
            "ordinary": "hello € world",
            "nested": {"AUTHORIZATION": "Bearer private"},
            "path": "/index?password=topsecret"
        });
        redact_value(&mut value);
        assert_eq!(value["ToKeN"], "[REDACTED]");
        assert_eq!(value["ordinary"], "hello € world");
        assert_eq!(value["nested"]["AUTHORIZATION"], "[REDACTED]");
        assert_eq!(value["path"], "/index?password=[REDACTED]");
    }

    #[tokio::test]
    async fn local_file_log_batch_keeps_every_jsonl_record_and_counters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("access.jsonl");
        let mut settings = Settings::default();
        settings.file.enabled = true;
        settings.file.path = path.to_string_lossy().into_owned();
        settings.format.fields.insert("ignored_global".into(), "status".into());
        let file_format = settings.file.format.get_or_insert_with(JsonFormat::default);
        file_format.fields.insert("request_number".into(), "id".into());
        file_format.fields.insert("request_path".into(), "path".into());
        file_format.static_fields.insert("service".into(), "rustproxy".into());
        let stop = CancellationToken::new();
        let logs = Logs::start(settings, stop.clone());
        const COUNT: usize = 180;
        for id in 0..COUNT {
            let mut item = entry();
            item.id = id as u64;
            item.path = format!("/test/{id}?token=secret");
            logs.push(item);
        }
        let lines = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if logs.stats().sent == COUNT as u64 {
                    if let Ok(text) = tokio::fs::read_to_string(&path).await {
                        if text.lines().count() == COUNT {
                            break text;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("all accepted local file records must be written");
        stop.cancel();
        assert_eq!(logs.stats().queue_dropped, 0);
        assert_eq!(logs.stats().errors, 0);
        assert_eq!(logs.stats().sent, COUNT as u64);
        for (id, line) in lines.lines().enumerate() {
            let record: Value = serde_json::from_str(line).unwrap();
            assert_eq!(record["request_number"], id as u64);
            assert_eq!(
                record["request_path"],
                format!("/test/{id}?token=[REDACTED]")
            );
            assert_eq!(record["service"], "rustproxy");
            assert_eq!(record.as_object().unwrap().len(), 3);
        }
    }

    #[test]
    fn jsonl_fast_serialization_preserves_values_and_redaction() {
        let clean = entry();
        assert!(!entry_requires_redaction(&clean));
        let mut token = clean.clone();
        token.path = "/download?access_token=private&language=pl".into();
        token.user_agent = Some("Authorization: Bearer example".into());
        assert!(entry_requires_redaction(&token));
        let mut error = clean.clone();
        error.event = "protocol_error";
        error.error_detail = Some("-----BEGIN PRIVATE KEY-----abc-----END PRIVATE KEY-----".into());
        error.error = Some("{\"password\":\"secret\"}".into());
        assert!(entry_requires_redaction(&error));
        let mut mapped = JsonFormat::default();
        mapped.fields.insert("request_path".into(), "path".into());
        mapped.fields.insert("http_status".into(), "status".into());
        mapped.static_fields.insert("service".into(), "edge".into());
        let mut nested = JsonFormat::default();
        nested
            .static_fields
            .insert("token".into(), "secret-value".into());
        let defaults = JsonFormat::default();
        for (record, format) in [
            (&clean, &defaults),
            (&token, &defaults),
            (&error, &defaults),
            (&token, &mapped),
            (&clean, &nested),
        ] {
            let mut previous = format_entry(record, format, None);
            redact_value(&mut previous);
            let mut jsonl = Vec::new();
            append_jsonl(record, format, None, &mut jsonl);
            assert_eq!(jsonl.last(), Some(&b'\n'));
            let got: Value = serde_json::from_slice(&jsonl[..jsonl.len() - 1]).unwrap();
            assert_eq!(got, previous);
        }
        assert!(may_require_redaction("?key_secret=value"));
        assert!(may_require_redaction("\"PASSWORD\":\"value\""));
        assert!(!may_require_redaction("/assets/home.html"));
    }

    #[tokio::test]
    async fn active_sink_shares_immutable_record_with_history() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("access.jsonl");
        let mut settings = Settings::default();
        settings.file.enabled = true;
        settings.file.path = path.to_string_lossy().into_owned();
        let shutdown = CancellationToken::new();
        let logs = Logs::start(settings, shutdown.clone());
        let sample = entry();
        logs.push(sample.clone());
        {
            let history = logs.entries.lock().unwrap();
            assert!(matches!(history.back(), Some(HistoryEntry::Shared(Record::Full(_)))));
            assert_eq!(history.back().unwrap().entry().id, sample.id);
        }
        assert_eq!(
            serde_json::to_value(logs.recent()).unwrap(),
            json!([sample])
        );
        tokio::time::timeout(Duration::from_secs(10), async {
            while logs.stats().sent == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        shutdown.cancel();
        assert_eq!(logs.stats().queue_dropped, 0);
        let jsonl = tokio::fs::read_to_string(path).await.unwrap();
        assert_eq!(jsonl.lines().count(), 1);
    }
    #[tokio::test]
    async fn rotated_log_files_are_detected_for_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.jsonl");
        let (_file, mut check) = open_access_file(path.clone()).await.unwrap();
        check.checked -= ROTATION_CHECK_INTERVAL * 2;
        assert!(!check.rotated(&path).await, "same file is not a rotation");
        std::fs::rename(&path, dir.path().join("app.jsonl.1")).unwrap();
        check.checked -= ROTATION_CHECK_INTERVAL * 2;
        assert!(check.rotated(&path).await, "missing path means rotated");
        std::fs::write(&path, b"").unwrap();
        check.checked -= ROTATION_CHECK_INTERVAL * 2;
        assert!(check.rotated(&path).await, "new file means rotated");
        let (_file, mut fresh) = open_access_file(path.clone()).await.unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(!fresh.rotated(&path).await);
    }

    #[test]
    fn redirect_and_local_hosts_get_their_own_log_files() {
        let mut item = entry();
        assert_eq!(entry_log_name(&item), "app");
        item.vhost = None;
        item.redirect_host = Some("old-site".into());
        assert_eq!(entry_log_name(&item), "old-site.redirect");
        item.redirect_host = None;
        item.local_host = Some("parking".into());
        assert_eq!(entry_log_name(&item), "parking.host404");
        item.local_host = Some("../bad".into());
        assert_eq!(entry_log_name(&item), "_unmatched");
        let json = serde_json::to_value(entry()).unwrap();
        assert!(json.get("redirect_host").is_none() && json.get("local_host").is_none());
    }

    #[test]
    fn error_chain_lists_sources_once_and_backend_log_defaults_stay_off() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("error reading a body from connection")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let error = Outer(std::io::Error::other("connection closed before message completed"));
        assert_eq!(
            error_chain(&error),
            "error reading a body from connection: connection closed before message completed"
        );
        let settings = BackendLogSettings::default();
        assert!(!settings.enabled && settings.http_5xx && !settings.active_probe_failures);
        assert_eq!(settings.path, "/var/log/rustproxy/backends.log");
        assert!(settings.is_default());
        let invalid = BackendLogSettings { enabled: true, path: " ".into(), ..settings };
        assert!(invalid.validate().is_err());
        let line = format_error_event(
            &ErrorEvent {
                timestamp: "2026-12-19T00:00:00.000Z".into(),
                level: "WARN".into(),
                target: "backend".into(),
                message: "backend error".into(),
                fields: BTreeMap::from([("class".into(), "read_error".into())]),
            },
            ErrorLogFormat::Json,
        );
        let value: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(value["target"], "backend");
        assert_eq!(value["class"], "read_error");
    }
}
