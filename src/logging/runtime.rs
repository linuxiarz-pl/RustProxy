fn format_entry(entry: &LogEntry, format: &JsonFormat) -> Value {
    if format.fields.is_empty() && format.static_fields.is_empty() {
        return serde_json::to_value(entry).unwrap_or(Value::Null);
    }
    let mut object = Map::new();
    if format.fields.is_empty() {
        if let Value::Object(defaults) = serde_json::to_value(entry).unwrap_or(Value::Null) {
            object.extend(defaults);
        }
    } else {
        for (output, source) in &format.fields {
            object.insert(output.clone(), value_for(entry, source));
        }
    }
    for (key, value) in &format.static_fields {
        object.insert(key.clone(), Value::String(value.clone()));
    }
    if entry.event == "protocol_error" {
        for name in [
            "event",
            "protocol_error",
            "reason",
            "error_detail",
            "error",
            "time_ms",
            "client_ip",
            "local_addr",
            "tls_sni",
            "sni",
            "authority",
            "matched_by",
            "vhost",
            "transport",
            "http_version",
            "status",
            "outcome",
        ] {
            object.insert(name.into(), value_for(entry, name));
        }
    }
    Value::Object(object)
}

// Bound both write size and event count; never wait for the batch to fill.
const FILE_BATCH_EVENTS: u64 = 64;
const FILE_BATCH_BYTES: usize = 128 * 1024;

type LokiClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Body>;
fn loki_client() -> Result<LokiClient> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_connect_timeout(Some(SINK_TIMEOUT));
    http.set_nodelay(true);
    let connector = HttpsConnectorBuilder::new()
        .with_tls_config(config)
        .https_or_http()
        .enable_http1()
        .wrap_connector(http);
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

struct FileState {
    path: PathBuf,
    file: File,
}
const PER_VHOST_OPEN_FILES: usize = 64;

fn vhost_log_name(vhost: Option<&str>) -> String {
    vhost
        .filter(|value| crate::config::valid_id(value))
        .unwrap_or("_unmatched")
        .to_owned()
}
struct LogstashState {
    address: String,
    stream: TcpStream,
}

async fn open_access_file(path: PathBuf) -> Result<File> {
    let file = tokio::task::spawn_blocking(move || -> Result<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path)?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "access log path is not a regular file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(file)
    })
    .await
    .map_err(|_| anyhow::anyhow!("access log open worker failed"))??;
    Ok(File::from_std(file))
}
async fn sink_loop(
    mut rx: mpsc::Receiver<LogEntry>,
    settings: Arc<ArcSwap<Settings>>,
    sent: Arc<AtomicU64>,
    errors: Arc<AtomicU64>,
    shutdown: CancellationToken,
) {
    let client = loki_client().ok();
    let mut file: Option<FileState> = None;
    let mut vhost_files: BTreeMap<PathBuf, File> = BTreeMap::new();
    let mut vhost_directory: Option<PathBuf> = None;
    let mut logstash: Option<LogstashState> = None;
    let mut deferred_entry: Option<LogEntry> = None;
    let mut file_batch = Vec::with_capacity(8 * 1024);
    loop {
        let entry = if let Some(entry) = deferred_entry.take() {
            entry
        } else {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                entry = rx.recv() => match entry { Some(entry) => entry, None => break },
            }
        };
        let config = settings.load_full();
        // The common local-file-only sink has no per-event network or routing
        // dependency. Coalesce consecutive JSONL records into one bounded write.
        // Other sink combinations retain their original per-event semantics.
        if config.file.enabled && !config.file.per_vhost
            && !config.logstash.enabled && !config.loki.enabled
        {
            vhost_files.clear();
            vhost_directory = None;
            let path = PathBuf::from(&config.file.path);
            if file.as_ref().is_none_or(|state| state.path != path) {
                file = match open_access_file(path.clone()).await {
                    Ok(opened) => Some(FileState { path: path.clone(), file: opened }),
                    Err(error) => {
                        tracing::warn!(%error, path=%path.display(), "access log file unavailable");
                        None
                    }
                };
            }
            file_batch.clear();
            let mut count = 0u64;
            let mut next = Some(entry);
            while let Some(item) = next.take() {
                let mut payload = format_entry(&item, &config.format);
                redact_value(&mut payload);
                let mut line = serde_json::to_vec(&payload).unwrap_or_default();
                line.push(b'\n');
                file_batch.extend_from_slice(&line);
                count += 1;
                if count >= FILE_BATCH_EVENTS || file_batch.len() >= FILE_BATCH_BYTES {
                    break;
                }
                match rx.try_recv() {
                    Ok(item) if Arc::ptr_eq(&settings.load_full(), &config) => {
                        next = Some(item);
                    }
                    Ok(item) => {
                        // A pending entry must be handled with the new snapshot;
                        // a batch never silently crosses a configuration change.
                        deferred_entry = Some(item);
                        break;
                    }
                    Err(_) => break,
                }
            }
            let written = match file.as_mut() {
                Some(state) => state.file.write_all(&file_batch).await.is_ok(),
                None => false,
            };
            if written {
                sent.fetch_add(count, Ordering::Relaxed);
            } else {
                errors.fetch_add(count, Ordering::Relaxed);
                file = None;
            }
            continue;
        }
        let mut payload = format_entry(&entry, &config.format);
        redact_value(&mut payload);
        // File and Logstash consume the same JSONL record. Serialize once and
        // keep no JSONL buffer at all for Loki-only configurations.
        let mut jsonl_line = Vec::new();
        if config.file.enabled || config.logstash.enabled {
            jsonl_line = serde_json::to_vec(&payload).unwrap_or_default();
            jsonl_line.push(b'\n');
        }
        let mut attempted = false;
        let mut failed = false;
        if config.file.enabled {
            attempted = true;
            if config.file.per_vhost {
                file = None;
                let directory = PathBuf::from(&config.file.directory);
                if vhost_directory.as_ref() != Some(&directory) {
                    vhost_files.clear();
                    vhost_directory = Some(directory.clone());
                }
                if tokio::fs::create_dir_all(&directory).await.is_err() {
                    failed = true;
                } else {
                    let path =
                        directory.join(format!("{}.jsonl", vhost_log_name(entry.vhost.as_deref())));
                    if !vhost_files.contains_key(&path) {
                        if vhost_files.len() >= PER_VHOST_OPEN_FILES {
                            if let Some(path) = vhost_files.keys().next().cloned() {
                                vhost_files.remove(&path);
                            }
                        }
                        match open_access_file(path.clone()).await {
                            Ok(opened) => {
                                vhost_files.insert(path.clone(), opened);
                            }
                            Err(error) => {
                                tracing::warn!(%error, path=%path.display(), "per-vhost access log file unavailable");
                                failed = true;
                            }
                        }
                    }
                    let write_failed = match vhost_files.get_mut(&path) {
                        Some(opened) => opened.write_all(&jsonl_line).await.is_err(),
                        None => true,
                    };
                    if write_failed {
                        failed = true;
                        vhost_files.remove(&path);
                    }
                }
            } else {
                vhost_files.clear();
                vhost_directory = None;
                let path = PathBuf::from(&config.file.path);
                if file.as_ref().is_none_or(|state| state.path != path) {
                    file = match open_access_file(path.clone()).await {
                        Ok(opened) => Some(FileState {
                            path: path.clone(),
                            file: opened,
                        }),
                        Err(error) => {
                            tracing::warn!(%error, path=%path.display(), "access log file unavailable");
                            None
                        }
                    };
                }
                if let Some(state) = file.as_mut() {
                    if state.file.write_all(&jsonl_line).await.is_err() {
                        failed = true;
                        file = None;
                    }
                } else {
                    failed = true;
                }
            }
        } else {
            file = None;
            vhost_files.clear();
            vhost_directory = None;
        }
        if config.logstash.enabled {
            attempted = true;
            let address = config.logstash.address.clone();
            if logstash
                .as_ref()
                .is_none_or(|state| state.address != address)
            {
                logstash =
                    match tokio::time::timeout(SINK_TIMEOUT, TcpStream::connect(&address)).await {
                        Ok(Ok(stream)) => Some(LogstashState {
                            address: address.clone(),
                            stream,
                        }),
                        _ => None,
                    };
            }
            if let Some(state) = logstash.as_mut() {
                if !matches!(
                    tokio::time::timeout(SINK_TIMEOUT, state.stream.write_all(&jsonl_line)).await,
                    Ok(Ok(()))
                ) {
                    failed = true;
                    logstash = None;
                }
            } else {
                failed = true;
            }
        } else {
            logstash = None;
        }
        if config.loki.enabled {
            attempted = true;
            let labels = if config.loki.labels.is_empty() {
                BTreeMap::from([("job".to_owned(), "rustproxy".to_owned())])
            } else {
                config.loki.labels.clone()
            };
            // Loki needs the same redacted JSON event as the file/Logstash
            // sinks, only without the JSONL terminator. Reuse the already
            // serialized record when another sink is active; avoid a second
            // full serde_json pass for every high-volume access event.
            let event_json = if jsonl_line.is_empty() {
                payload.to_string()
            } else {
                String::from_utf8_lossy(&jsonl_line[..jsonl_line.len() - 1]).into_owned()
            };
            let body = json!({"streams":[{"stream":labels,"values":[[(entry.time_ms as u128 * 1_000_000).to_string(), event_json]]}]});
            let result = async {
                let uri: Uri = config.loki.url.parse()?;
                let mut request = Request::post(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body)?))?;
                if let Some(env) = &config.loki.bearer_token_env {
                    if let Ok(token) = std::env::var(env) {
                        if !token.is_empty() {
                            request
                                .headers_mut()
                                .insert("authorization", format!("Bearer {token}").parse()?);
                        }
                    }
                }
                let client = client.as_ref().context("Loki HTTP client unavailable")?;
                let response = client.request(request).await?;
                let status = response.status();
                let _ = Limited::new(response.into_body(), 64 * 1024)
                    .collect()
                    .await;
                ensure!(status.is_success(), "Loki returned {status}");
                Ok::<(), anyhow::Error>(())
            };
            if !matches!(tokio::time::timeout(SINK_TIMEOUT, result).await, Ok(Ok(()))) {
                failed = true;
            }
        }
        if attempted {
            if failed {
                errors.fetch_add(1, Ordering::Relaxed);
            } else {
                sent.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
