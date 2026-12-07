fn format_entry(entry: &LogEntry, format: &JsonFormat, server_id: Option<&str>) -> Value {
    if format.fields.is_empty() && format.static_fields.is_empty() {
        let mut value = serde_json::to_value(entry).unwrap_or(Value::Null);
        if let (Some(id), Value::Object(object)) = (server_id, &mut value) {
            object.insert("server_id".into(), json!(id));
        }
        return value;
    }
    let mut object = Map::new();
    if format.fields.is_empty() {
        if let Value::Object(defaults) = serde_json::to_value(entry).unwrap_or(Value::Null) {
            object.extend(defaults);
        }
    } else {
        for (output, source) in &format.fields {
            object.insert(output.clone(), value_for(entry, source, server_id));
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
            object.insert(name.into(), value_for(entry, name, server_id));
        }
    }

    if let Some(id) = server_id {
        object.insert("server_id".into(), json!(id));
    }
    Value::Object(object)
}

fn may_require_redaction(text: &str) -> bool {
    let data = text.as_bytes();
    for (i, byte) in data.iter().enumerate() {
        let marker: &[u8] = match byte.to_ascii_lowercase() {
            b'k' => b"key",
            b'a' => b"auth",
            b'p' => b"pass",
            b't' => b"token",
            b's' => b"secret",
            b'c' => b"credential",
            _ => continue,
        };
        if data
            .get(i..i + marker.len())
            .is_some_and(|value| value.eq_ignore_ascii_case(marker))
        {
            return true;
        }
    }
    false
}

fn entry_requires_redaction(entry: &LogEntry) -> bool {
    [
        entry.event,
        entry.protocol_error.unwrap_or(""),
        entry.reason.unwrap_or(""),
        entry.error_detail.as_deref().unwrap_or(""),
        entry.error.as_deref().unwrap_or(""),
        entry.local_addr.as_deref().unwrap_or(""),
        entry.tls_sni.as_deref().unwrap_or(""),
        entry.sni.as_deref().unwrap_or(""),
        entry.authority.as_deref().unwrap_or(""),
        entry.matched_by.unwrap_or(""),
        entry.vhost.as_deref().unwrap_or(""),
        entry.route.as_deref().unwrap_or(""),
        entry.backend.as_deref().unwrap_or(""),
        &entry.request_id,
        &entry.method,
        &entry.host,
        &entry.path,
        entry.http_version,
        entry.transport,
        entry.websocket_bootstrap.unwrap_or(""),
        entry.websocket_phase.unwrap_or(""),
        entry.websocket_error.unwrap_or(""),
        entry.h3_reset_code.unwrap_or(""),
        entry.upstream_error.as_deref().unwrap_or(""),
        entry.client_ip.as_deref().unwrap_or(""),
        entry.user_agent.as_deref().unwrap_or(""),
        entry.country.as_deref().unwrap_or(""),
        entry.outcome,
        entry.cache,
        entry.cache_reason,
    ]
    .iter()
    .any(|value| may_require_redaction(value))
}

fn append_jsonl(
    entry: &LogEntry,
    format: &JsonFormat,
    server_id: Option<&str>,
    buffer: &mut Vec<u8>,
) {
    if format.fields.is_empty()
        && format.static_fields.is_empty()
        && server_id.is_none()
        && !entry_requires_redaction(entry)
    {
        serde_json::to_writer(&mut *buffer, entry).expect("LogEntry JSON serialization");
    } else {
        let mut payload = format_entry(entry, format, server_id);
        redact_value(&mut payload);
        serde_json::to_writer(&mut *buffer, &payload).expect("log Value JSON serialization");
    }
    buffer.push(b'\n');
}

const FILE_BATCH_EVENTS: u64 = 64;
const FILE_BATCH_BYTES: usize = 128 * 1024;

type LokiClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Body>;
fn loki_client() -> Result<LokiClient> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder_with_provider(Arc::new(crate::tls::ring_provider()))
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
    rotation: RotationCheck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}
fn file_identity(metadata: &std::fs::Metadata) -> Option<FileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(FileIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}
const ROTATION_CHECK_INTERVAL: Duration = Duration::from_secs(1);
#[derive(Debug)]
struct RotationCheck {
    identity: Option<FileIdentity>,
    checked: Instant,
}
impl RotationCheck {
    fn new(identity: Option<FileIdentity>) -> Self {
        Self {
            identity,
            checked: Instant::now(),
        }
    }
    async fn rotated(&mut self, path: &std::path::Path) -> bool {
        let Some(identity) = self.identity else {
            return false;
        };
        if self.checked.elapsed() < ROTATION_CHECK_INTERVAL {
            return false;
        }
        self.checked = Instant::now();
        match tokio::fs::symlink_metadata(path).await {
            Ok(metadata) => file_identity(&metadata) != Some(identity),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }
}
const PER_VHOST_OPEN_FILES: usize = 64;

fn entry_log_name(entry: &LogEntry) -> String {
    if let Some(id) = entry
        .redirect_host
        .as_deref()
        .filter(|id| crate::config::valid_id(id))
    {
        return format!("{id}.redirect");
    }
    if let Some(id) = entry
        .local_host
        .as_deref()
        .filter(|id| crate::config::valid_id(id))
    {
        return format!("{id}.host404");
    }
    vhost_log_name(entry.vhost.as_deref())
}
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

async fn open_access_file(path: PathBuf) -> Result<(File, RotationCheck)> {
    let (file, identity) =
        tokio::task::spawn_blocking(move || -> Result<(std::fs::File, Option<FileIdentity>)> {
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
            Ok((file, file_identity(&metadata)))
        })
        .await
        .map_err(|_| anyhow::anyhow!("access log open worker failed"))??;
    Ok((File::from_std(file), RotationCheck::new(identity)))
}
async fn sink_loop(
    mut rx: mpsc::Receiver<Arc<LogEntry>>,
    settings: Arc<ArcSwap<Settings>>,
    sent: Arc<AtomicU64>,
    errors: Arc<AtomicU64>,
    shutdown: CancellationToken,
) {
    let mut file: Option<FileState> = None;
    let mut vhost_files: BTreeMap<PathBuf, (File, RotationCheck)> = BTreeMap::new();
    let mut vhost_directory: Option<PathBuf> = None;
    let mut logstash: Option<LogstashState> = None;
    let mut deferred_entry: Option<Arc<LogEntry>> = None;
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
        if config.file.enabled && !config.file.per_vhost && !config.logstash.enabled {
            vhost_files.clear();
            vhost_directory = None;
            let path = PathBuf::from(&config.file.path);
            if let Some(state) = file.as_mut() {
                if state.path == path && state.rotation.rotated(&path).await {
                    file = None;
                }
            }
            if file.as_ref().is_none_or(|state| state.path != path) {
                file = match open_access_file(path.clone()).await {
                    Ok((opened, rotation)) => Some(FileState {
                        path: path.clone(),
                        file: opened,
                        rotation,
                    }),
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
                append_jsonl(
                    &item,
                    config.file_format(),
                    config.server_id.as_deref(),
                    &mut file_batch,
                );
                count += 1;
                if count >= FILE_BATCH_EVENTS || file_batch.len() >= FILE_BATCH_BYTES {
                    break;
                }
                match rx.try_recv() {
                    Ok(item) if Arc::ptr_eq(&settings.load_full(), &config) => {
                        next = Some(item);
                    }
                    Ok(item) => {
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
        let mut jsonl_line = Vec::new();
        let mut logstash_line = Vec::new();
        if config.file.enabled {
            append_jsonl(
                &entry,
                config.file_format(),
                config.server_id.as_deref(),
                &mut jsonl_line,
            );
        }
        if config.logstash.enabled
            && (!config.file.enabled || config.file_format() != config.logstash_format())
        {
            append_jsonl(
                &entry,
                config.logstash_format(),
                config.server_id.as_deref(),
                &mut logstash_line,
            );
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
                    let path = directory.join(format!("{}.jsonl", entry_log_name(&entry)));
                    if let Some((_, rotation)) = vhost_files.get_mut(&path) {
                        if rotation.rotated(&path).await {
                            vhost_files.remove(&path);
                        }
                    }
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
                        Some((opened, _)) => opened.write_all(&jsonl_line).await.is_err(),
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
                if let Some(state) = file.as_mut() {
                    if state.path == path && state.rotation.rotated(&path).await {
                        file = None;
                    }
                }
                if file.as_ref().is_none_or(|state| state.path != path) {
                    file = match open_access_file(path.clone()).await {
                        Ok((opened, rotation)) => Some(FileState {
                            path: path.clone(),
                            file: opened,
                            rotation,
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
                let line = if logstash_line.is_empty() {
                    &jsonl_line
                } else {
                    &logstash_line
                };
                if !matches!(
                    tokio::time::timeout(SINK_TIMEOUT, state.stream.write_all(line)).await,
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
        if attempted {
            if failed {
                errors.fetch_add(1, Ordering::Relaxed);
            } else {
                sent.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

async fn loki_loop(
    mut rx: mpsc::Receiver<Arc<LogEntry>>,
    settings: Arc<ArcSwap<Settings>>,
    sent: Arc<AtomicU64>,
    errors: Arc<AtomicU64>,
    last_error: Arc<Mutex<Option<String>>>,
    shutdown: CancellationToken,
) {
    let client = loki_client();
    let mut batch: Vec<(u64, String)> = Vec::with_capacity(LOKI_BATCH_EVENTS);
    let mut batch_bytes = 0usize;
    let mut active_config: Option<Arc<Settings>> = None;
    let mut interval = tokio::time::interval(LOKI_FLUSH_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let next = tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = interval.tick(), if !batch.is_empty() => {
                if let Some(config) = active_config.as_deref() {
                    deliver_loki_batch(&mut batch, config, client.as_ref().ok(), &sent, &errors, &last_error).await;
                }
                batch_bytes = 0;
                active_config = None;
                continue;
            },
            entry = rx.recv() => entry,
        };
        let Some(entry) = next else {
            break;
        };
        let config = settings.load_full();
        if active_config
            .as_ref()
            .is_some_and(|active| !Arc::ptr_eq(active, &config))
        {
            if let Some(active) = active_config.as_deref() {
                deliver_loki_batch(
                    &mut batch,
                    active,
                    client.as_ref().ok(),
                    &sent,
                    &errors,
                    &last_error,
                )
                .await;
            }
            active_config = None;
            batch_bytes = 0;
        }
        if !config.loki.enabled {
            continue;
        }
        let mut jsonl = Vec::new();
        append_jsonl(
            &entry,
            config.loki_format(),
            config.server_id.as_deref(),
            &mut jsonl,
        );
        jsonl.pop(); // strip the JSONL line terminator; the same redaction is applied
        let line = String::from_utf8(jsonl).expect("valid JSON serialization");
        let size = line.len() + 40;
        if !batch.is_empty() && batch_bytes + size > LOKI_BATCH_BYTES {
            deliver_loki_batch(
                &mut batch,
                &config,
                client.as_ref().ok(),
                &sent,
                &errors,
                &last_error,
            )
            .await;
            batch_bytes = 0;
        }
        batch_bytes += size;
        batch.push((entry.time_ms, line));
        active_config = Some(config);
        if batch.len() >= LOKI_BATCH_EVENTS || batch_bytes >= LOKI_BATCH_BYTES {
            if let Some(active) = active_config.as_deref() {
                deliver_loki_batch(
                    &mut batch,
                    active,
                    client.as_ref().ok(),
                    &sent,
                    &errors,
                    &last_error,
                )
                .await;
            }
            batch_bytes = 0;
            active_config = None;
        }
    }
    if let Some(config) = active_config.as_deref() {
        deliver_loki_batch(
            &mut batch,
            config,
            client.as_ref().ok(),
            &sent,
            &errors,
            &last_error,
        )
        .await;
    }
}

fn loki_request_body(batch: &mut Vec<(u64, String)>, config: &Settings) -> Vec<u8> {
    batch.sort_unstable_by_key(|(timestamp, _)| *timestamp);
    let values: Vec<[String; 2]> = std::mem::take(batch)
        .into_iter()
        .map(|(ms, line)| [(u128::from(ms) * 1_000_000).to_string(), line])
        .collect();
    let mut labels = if config.loki.labels.is_empty() {
        BTreeMap::from([("job".to_owned(), "rustproxy".to_owned())])
    } else {
        config.loki.labels.clone()
    };
    if let Some(id) = &config.server_id {
        labels.insert("server_id".to_owned(), id.clone());
    }
    serde_json::to_vec(&json!({"streams": [{"stream": labels, "values": values}]}))
        .expect("valid Loki JSON envelope")
}

async fn loki_post(
    client: &LokiClient,
    sink: &LokiSink,
    payload: &[u8],
) -> Result<(StatusCode, String)> {
    let uri: Uri = sink.url.parse()?;
    let mut request = Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_vec()))?;
    if let Some(env) = &sink.bearer_token_env {
        let token = std::env::var(env)
            .with_context(|| format!("Loki token environment variable {env} is unset"))?;
        ensure!(
            !token.is_empty(),
            "Loki token environment variable {env} is empty"
        );
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse()?);
    }
    if let Some(id) = &sink.tenant_id {
        request.headers_mut().insert("x-scope-orgid", id.parse()?);
    }
    let response = client.request(request).await?;
    let status = response.status();
    let message = if status.is_success() {
        String::new()
    } else {
        match Limited::new(response.into_body(), 2048).collect().await {
            Ok(body) => String::from_utf8_lossy(&body.to_bytes()).into_owned(),
            Err(_) => "response body exceeded 2048 bytes".to_owned(),
        }
    };
    Ok((status, message))
}

fn loki_diagnostic(text: &str) -> String {
    let text = redact_text(text);
    let text: String = text
        .chars()
        .filter(|ch| !ch.is_control() || *ch == ' ')
        .take(350)
        .collect();
    text.trim().to_owned()
}

async fn deliver_loki_batch(
    batch: &mut Vec<(u64, String)>,
    settings: &Settings,
    client: Option<&LokiClient>,
    sent: &AtomicU64,
    errors: &AtomicU64,
    last_error: &Mutex<Option<String>>,
) {
    if batch.is_empty() {
        return;
    }
    let count = batch.len() as u64;
    let payload = loki_request_body(batch, settings);
    let mut failure = String::new();
    if let Some(client) = client {
        for attempt in 0..2 {
            let response =
                tokio::time::timeout(SINK_TIMEOUT, loki_post(client, &settings.loki, &payload))
                    .await;
            let retryable = match response {
                Ok(Ok((status, _))) if status.is_success() => {
                    sent.fetch_add(count, Ordering::Relaxed);
                    if let Ok(mut last) = last_error.lock() {
                        *last = None;
                    }
                    return;
                }
                Ok(Ok((status, body))) => {
                    failure = format!("Loki HTTP {status}: {}", loki_diagnostic(&body));
                    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
                }
                Ok(Err(err)) => {
                    failure = format!("Loki connection: {}", loki_diagnostic(&format!("{err:#}")));
                    true
                }
                Err(_) => {
                    failure = format!("Loki request timeout after {}s", SINK_TIMEOUT.as_secs());
                    true
                }
            };
            if retryable && attempt == 0 {
                tokio::time::sleep(LOKI_RETRY_DELAY).await;
                continue;
            }
            break;
        }
    } else {
        failure = "Loki TLS/HTTP client initialization failed".to_owned();
    }
    errors.fetch_add(count, Ordering::Relaxed);
    if let Ok(mut last) = last_error.lock() {
        if last.as_deref() != Some(&failure) {
            tracing::warn!(error = %failure, entries = count, "Loki log delivery failed");
        }
        *last = Some(failure);
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
