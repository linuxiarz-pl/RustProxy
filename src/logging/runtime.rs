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

fn append_jsonl(entry: &LogEntry, format: &JsonFormat, buffer: &mut Vec<u8>) {
    if format.fields.is_empty()
        && format.static_fields.is_empty()
        && !entry_requires_redaction(entry)
    {
        serde_json::to_writer(&mut *buffer, entry).expect("LogEntry JSON serialization");
    } else {
        let mut payload = format_entry(entry, format);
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
    rotation: RotationCheck,
}

/// Identity of an open log file, used to notice external rotation (logrotate
/// `create`, mv, rm): the path then names a different file or none at all.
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
    /// True when `path` no longer refers to the open file. Checked at most once per
    /// second, so a busy log costs one `stat` per second.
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

/// File name (without `.jsonl`) of a per-site access log: the vhost id, or
/// `<id>.redirect` / `<id>.host404` for redirect and local 404 hosts (ids cannot
/// contain dots, so these never collide with a vhost), else `_unmatched`.
fn entry_log_name(entry: &LogEntry) -> String {
    if let Some(id) = entry.redirect_host.as_deref().filter(|id| crate::config::valid_id(id)) {
        return format!("{id}.redirect");
    }
    if let Some(id) = entry.local_host.as_deref().filter(|id| crate::config::valid_id(id)) {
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
    let (file, identity) = tokio::task::spawn_blocking(move || -> Result<(std::fs::File, Option<FileIdentity>)> {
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
    let client = loki_client().ok();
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
        if config.file.enabled
            && !config.file.per_vhost
            && !config.logstash.enabled
            && !config.loki.enabled
        {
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
                append_jsonl(&item, &config.format, &mut file_batch);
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
        if config.file.enabled || config.logstash.enabled {
            append_jsonl(&entry, &config.format, &mut jsonl_line);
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
            let event_json = if jsonl_line.is_empty() {
                let mut payload = format_entry(&entry, &config.format);
                redact_value(&mut payload);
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
