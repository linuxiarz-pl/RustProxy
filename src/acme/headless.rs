// Headless ACME: issues and renews the certificates requested with
// `--acme-domains` through the same Certbot worker as the panel. Results are
// kept in `<data-dir>/certs/headless-acme.json` and merged into the
// configuration on reload, so the configuration file stays read-only.

const HEADLESS_ACME_ACTOR: &str = "system:headless-acme";
const HEADLESS_ACME_CHECK_SECONDS: i64 = 12 * 3600;
const HEADLESS_ACME_RETRY_SECONDS: [i64; 6] = [600, 1800, 3600, 3 * 3600, 6 * 3600, 12 * 3600];
/// Renewal request left in the data directory by `rust-proxy --headless tls renew`.
pub const HEADLESS_ACME_RENEW_FILE: &str = "headless-acme-renew.json";
/// Requests older than this (for example written while the service was down)
/// are discarded instead of forcing a renewal after a later restart.
const HEADLESS_ACME_RENEW_MAX_AGE: i64 = 600;
const HEADLESS_ACME_RENEW_MAX_TARGETS: usize = 64;

static HEADLESS_ACME_RENEW: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

/// Operator request to check (or, with `force`, re-issue) headless ACME
/// certificates now. An empty target list means every headless ACME certificate;
/// a target is a certificate id (`hl-acme-…`) or one of its domain names.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadlessRenewRequest {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub targets: Vec<String>,
    pub requested_at: i64,
}

impl HeadlessRenewRequest {
    fn validate(&self) -> Result<(), String> {
        if self.targets.len() > HEADLESS_ACME_RENEW_MAX_TARGETS {
            return Err("too many renewal targets".into());
        }
        for target in &self.targets {
            if target.is_empty()
                || target.len() > 253
                || !target
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'*'))
            {
                return Err(format!("invalid renewal target {target:?}"));
            }
        }
        Ok(())
    }

    /// Whether this request selects the certificate `id` covering `names`.
    pub fn selects(&self, id: &str, names: &[String]) -> bool {
        self.targets.is_empty()
            || self.targets.iter().any(|target| {
                target == id || names.iter().any(|name| name.eq_ignore_ascii_case(target))
            })
    }
}

/// Writes a renewal request for the running headless service (atomically,
/// mode 0600, owned by the owner of the data directory).
pub fn write_headless_renew_request(
    data_dir: &std::path::Path,
    request: &HeadlessRenewRequest,
) -> anyhow::Result<std::path::PathBuf> {
    request.validate().map_err(anyhow::Error::msg)?;
    let path = data_dir.join(HEADLESS_ACME_RENEW_FILE);
    let temporary = data_dir.join(format!(".{HEADLESS_ACME_RENEW_FILE}.{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let _ = std::fs::remove_file(&temporary);
    let result = (|| {
        let mut file = options.open(&temporary)?;
        std::io::Write::write_all(&mut file, &serde_json::to_vec(request)?)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            // The CLI usually runs as root while the service runs as its own user.
            use std::os::unix::fs::MetadataExt;
            let owner = std::fs::metadata(data_dir)?;
            if owner.uid() != unsafe { libc::geteuid() } {
                std::os::unix::fs::chown(&temporary, Some(owner.uid()), Some(owner.gid()))?;
            }
        }
        std::fs::rename(&temporary, &path)?;
        Ok::<_, anyhow::Error>(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map(|()| path)
}

/// Reads and removes a pending renewal request. Invalid or stale requests are
/// removed and reported as errors.
pub fn take_headless_renew_request(
    data_dir: &std::path::Path,
    now: i64,
) -> Result<Option<HeadlessRenewRequest>, String> {
    let path = data_dir.join(HEADLESS_ACME_RENEW_FILE);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            return Err(format!("cannot read {}: {error}", path.display()));
        }
    };
    let mut text = Vec::new();
    let read = std::io::Read::read_to_end(&mut std::io::Read::take(file, 65_537), &mut text);
    let _ = std::fs::remove_file(&path);
    read.map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if text.len() > 65_536 {
        return Err("renewal request is too large".into());
    }
    let request: HeadlessRenewRequest =
        serde_json::from_slice(&text).map_err(|error| format!("invalid renewal request: {error}"))?;
    request.validate()?;
    if request.requested_at + HEADLESS_ACME_RENEW_MAX_AGE < now || request.requested_at > now + 60 {
        return Err("renewal request is stale (written while the service was not running?)".into());
    }
    Ok(Some(request))
}

/// Wakes the headless ACME task to process a renewal request (SIGUSR1).
pub fn request_headless_acme_renewal() {
    HEADLESS_ACME_RENEW.notify_one();
}

fn headless_acme_due(
    directory: &std::path::Path,
    acme: &crate::runtime::HeadlessAcme,
    id: &str,
    names: &[String],
) -> Result<bool, String> {
    let state = crate::runtime::read_headless_acme_state(directory).map_err(|e| format!("{e:#}"))?;
    let Some(entry) = state.get(id).filter(|entry| entry.matches(acme, names)) else {
        return Ok(true);
    };
    match crate::tls::certificate_metadata(directory, &entry.cert_file) {
        Ok(metadata) => Ok(metadata
            .days_remaining
            .is_none_or(|days| days <= acme.renew_before_days)),
        Err(_) => Ok(true),
    }
}

fn headless_acme_request(
    acme: &crate::runtime::HeadlessAcme,
    id: &str,
    names: &[String],
) -> Result<Value, String> {
    let mut request = serde_json::json!({
        "certificate_id": id,
        "provider": acme.provider,
        "environment": acme.environment,
        "email": acme.email,
        "domains": names,
        "agree_tos": true,
        "confirm_production": acme.environment == "production",
        "propagation_seconds": acme.propagation_seconds,
    });
    if acme.provider != "http01" {
        let path = acme
            .dns_credentials
            .as_deref()
            .ok_or_else(|| "acme.secret_missing".to_owned())?;
        let fields = crate::runtime::headless_dns_credential_fields(&acme.provider, path)
            .map_err(|error| format!("{error:#}"))?;
        if let Some(object) = request.as_object_mut() {
            object.extend(fields);
        }
    }
    Ok(request)
}

fn zeroize_request(request: &mut Value) {
    for key in [
        "key_secret",
        "api_token",
        "application_key",
        "application_secret",
        "consumer_key",
    ] {
        if let Some(Value::String(secret)) = request.get_mut(key) {
            secret.zeroize();
        }
    }
}

async fn headless_acme_issue(
    state: &Arc<App>,
    acme: &crate::runtime::HeadlessAcme,
    id: &str,
    names: &[String],
) -> Result<Certificate, String> {
    let mut request = headless_acme_request(acme, id, names)?;
    let started = Manager::start(state.clone(), request.clone(), HEADLESS_ACME_ACTOR.into()).await;
    zeroize_request(&mut request);
    let job = started.map_err(|error| error.1)?;
    tracing::info!(certificate = id, domains = ?names, provider = %acme.provider,
        environment = %acme.environment, "requesting ACME certificate");
    loop {
        tokio::select! {
            _ = state.shutdown.cancelled() => return Err("acme.cancelled".into()),
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
        let Some(view) = state.acme.view().filter(|view| view.id == job.id) else {
            return Err("acme.job_lost".into());
        };
        match view.status {
            "running" => continue,
            "ready" => {
                return view
                    .certificate
                    .ok_or_else(|| "acme.invalid_worker_response".to_owned())
            }
            _ => {
                return Err(format!(
                    "{} (Certbot log: {})",
                    view.message, view.log_directory
                ))
            }
        }
    }
}

async fn headless_acme_deploy(
    state: &Arc<App>,
    directory: &std::path::Path,
    acme: &crate::runtime::HeadlessAcme,
    names: &[String],
    auto: bool,
    certificate: Certificate,
) -> Result<(), String> {
    let id = certificate.id.clone();
    let entry = crate::runtime::HeadlessAcmeEntry {
        provider: acme.provider.clone(),
        environment: acme.environment.clone(),
        domains: names.to_vec(),
        cert_file: certificate.cert_file.clone(),
        key_file: certificate.key_file.clone(),
        issued_at: crate::auth::now(),
        auto,
    };
    let dir = directory.to_owned();
    let record = entry.clone();
    let key = id.clone();
    let previous = tokio::task::spawn_blocking(move || {
        let mut state = crate::runtime::read_headless_acme_state(&dir)?;
        let previous = state.insert(key, record);
        crate::runtime::write_headless_acme_state(&dir, &state)?;
        Ok::<_, anyhow::Error>(previous)
    })
    .await
    .map_err(|_| "acme.validation_worker_failed".to_owned())?
    .map_err(|error| format!("{error:#}"))?;
    let mut reloaded = Err("acme.configuration_changed".to_owned());
    for _ in 0..3 {
        let revision = state.config.load().envelope.revision;
        match state.reload_from_file(revision).await {
            Ok(envelope) => {
                crate::runtime::record_headless_reload(None);
                tracing::info!(certificate = %id, revision = envelope.revision,
                    "ACME certificate installed; configuration reloaded");
                reloaded = Ok(());
                break;
            }
            Err(ApiError(StatusCode::CONFLICT, _)) | Err(ApiError(StatusCode::TOO_MANY_REQUESTS, _)) => {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Err(error) => {
                crate::runtime::record_headless_reload(Some(error.1.clone()));
                reloaded = Err(format!(
                    "certificate issued and stored, but the configuration reload failed ({}); it is applied with the next successful reload",
                    error.1
                ));
                break;
            }
        }
    }
    if let Some(old) = previous.filter(|old| old.cert_file != entry.cert_file) {
        let in_use = state
            .config
            .load()
            .envelope
            .config
            .tls
            .certificates
            .iter()
            .any(|c| c.cert_file == old.cert_file || c.key_file == old.key_file);
        if reloaded.is_ok() && !in_use {
            for name in [old.cert_file, old.key_file] {
                if name.starts_with("acme-") && crate::tls::safe_name(&name).is_ok() {
                    let _ = std::fs::remove_file(directory.join(name));
                }
            }
        }
    }
    reloaded
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct HeadlessAcmeStatus {
    pub domains: Vec<String>,
    pub auto: bool,
    pub status: &'static str,
    pub message: String,
    pub last_attempt: Option<i64>,
    pub next_check: i64,
    pub failures: usize,
}

static HEADLESS_ACME_STATUS: std::sync::Mutex<std::collections::BTreeMap<String, HeadlessAcmeStatus>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Status of the headless ACME certificates for the health listener.
pub fn headless_acme_status() -> std::collections::BTreeMap<String, HeadlessAcmeStatus> {
    HEADLESS_ACME_STATUS
        .lock()
        .map(|status| status.clone())
        .unwrap_or_default()
}

fn set_headless_status(id: &str, update: impl FnOnce(&mut HeadlessAcmeStatus)) {
    if let Ok(mut status) = HEADLESS_ACME_STATUS.lock() {
        update(status.entry(id.to_owned()).or_default());
    }
}

/// Removes automatic certificates that are no longer wanted: their served
/// names are gone, or every served name already has an issued replacement.
async fn headless_acme_prune(
    state: &Arc<App>,
    directory: &std::path::Path,
    wanted: Vec<Vec<String>>,
) {
    let served = crate::runtime::headless_served_hosts(&state.config.load().envelope.config);
    let dir = directory.to_owned();
    let removed = tokio::task::spawn_blocking(move || {
        let mut acme_state = crate::runtime::read_headless_acme_state(&dir)?;
        let wanted_ids: std::collections::HashSet<String> = wanted
            .iter()
            .map(|names| crate::runtime::headless_acme_certificate_id(names))
            .collect();
        let replaced = |name: &String| {
            wanted.iter().any(|names| {
                names.contains(name)
                    && acme_state.contains_key(&crate::runtime::headless_acme_certificate_id(names))
            })
        };
        let stale: Vec<String> = acme_state
            .iter()
            .filter(|(id, entry)| {
                entry.auto
                    && !wanted_ids.contains(*id)
                    && entry
                        .domains
                        .iter()
                        .filter(|name| served.contains(*name))
                        .all(&replaced)
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut files = Vec::new();
        for id in &stale {
            if let Some(entry) = acme_state.remove(id) {
                files.push(entry.cert_file);
                files.push(entry.key_file);
            }
        }
        if !stale.is_empty() {
            crate::runtime::write_headless_acme_state(&dir, &acme_state)?;
        }
        Ok::<_, anyhow::Error>((stale, files))
    })
    .await;
    let Ok(Ok((stale, files))) = removed else {
        return;
    };
    if stale.is_empty() {
        return;
    }
    let revision = state.config.load().envelope.revision;
    if state.reload_from_file(revision).await.is_ok() {
        for name in files {
            if name.starts_with("acme-") && crate::tls::safe_name(&name).is_ok() {
                let _ = std::fs::remove_file(directory.join(name));
            }
        }
    }
    if let Ok(mut status) = HEADLESS_ACME_STATUS.lock() {
        for id in &stale {
            status.remove(id);
        }
    }
    tracing::info!(certificates = ?stale, "automatic ACME certificates no longer needed (hosts removed or replaced) were deleted");
}

/// Background task of headless mode: issues and renews the certificates of
/// `--acme-domains` / `headless.acme.domains` and, with `auto`, of every
/// vhost host without a certificate. Settings are re-read after each reload.
pub async fn headless_loop(
    weak: std::sync::Weak<App>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    // Give the listeners a moment so the HTTP-01 challenge can be answered.
    tokio::select! { _ = shutdown.cancelled() => return, _ = tokio::time::sleep(Duration::from_secs(3)) => {} }
    let mut next: std::collections::HashMap<String, i64> = Default::default();
    let mut failures: std::collections::HashMap<String, usize> = Default::default();
    let mut fingerprint: Option<(String, String)> = None;
    let mut forced: std::collections::HashSet<String> = Default::default();
    loop {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let Some(directory) = state.policy.cert_dir.clone() else {
            tracing::error!("headless ACME needs the certificate directory; disabled");
            return;
        };
        let acme = crate::runtime::headless_tls().and_then(|tls| tls.acme);
        let renew_request = match state.policy.data_dir.clone() {
            Some(data_dir) => {
                let now = crate::auth::now();
                tokio::task::spawn_blocking(move || take_headless_renew_request(&data_dir, now))
                    .await
                    .unwrap_or_else(|_| Err("acme.validation_worker_failed".into()))
            }
            None => Ok(None),
        };
        let renew_request = match renew_request {
            Ok(request) => request,
            Err(error) => {
                tracing::error!(%error, "headless ACME renewal request ignored");
                None
            }
        };
        if renew_request.is_some() && acme.is_none() {
            tracing::warn!("headless ACME renewal requested, but no ACME certificates are configured");
        }
        if let Some(acme) = acme.clone() {
            // A changed provider/environment makes every certificate due again.
            let current = (acme.provider.clone(), acme.environment.clone());
            if fingerprint.as_ref() != Some(&current) {
                next.clear();
                failures.clear();
                fingerprint = Some(current);
            }
            let mut wanted: Vec<(Vec<String>, bool)> = acme
                .certificates
                .iter()
                .map(|names| (names.clone(), false))
                .collect();
            if acme.auto {
                let config = state.config.load_full();
                let dir = directory.clone();
                let options = acme.clone();
                let auto = tokio::task::spawn_blocking(move || {
                    crate::runtime::headless_auto_acme_groups(&config.envelope.config, &options, &dir)
                })
                .await
                .unwrap_or_default();
                for names in auto {
                    wanted.push((names, true));
                }
            }
            let mut ids = std::collections::HashSet::new();
            wanted.retain(|(names, _)| ids.insert(crate::runtime::headless_acme_certificate_id(names)));
            if let Ok(mut status) = HEADLESS_ACME_STATUS.lock() {
                status.retain(|id, _| ids.contains(id));
            }
            forced.retain(|id| ids.contains(id));
            if let Some(request) = &renew_request {
                let selected: Vec<String> = wanted
                    .iter()
                    .map(|(names, _)| (crate::runtime::headless_acme_certificate_id(names), names))
                    .filter(|(id, names)| request.selects(id, names))
                    .map(|(id, _)| id)
                    .collect();
                for target in &request.targets {
                    let known = wanted.iter().any(|(names, _)| {
                        HeadlessRenewRequest {
                            targets: vec![target.clone()],
                            ..Default::default()
                        }
                        .selects(&crate::runtime::headless_acme_certificate_id(names), names)
                    });
                    if !known {
                        tracing::warn!(%target, "headless ACME renewal target matches no ACME certificate");
                    }
                }
                for id in &selected {
                    next.remove(id);
                    failures.remove(id);
                    if request.force {
                        forced.insert(id.clone());
                    }
                }
                tracing::info!(certificates = ?selected, force = request.force,
                    "headless ACME renewal requested by the operator");
            }
            for (names, auto) in &wanted {
                if shutdown.is_cancelled() {
                    return;
                }
                let id = crate::runtime::headless_acme_certificate_id(names);
                let now = crate::auth::now();
                set_headless_status(&id, |entry| {
                    entry.domains = names.clone();
                    entry.auto = *auto;
                });
                if next.get(&id).is_some_and(|at| *at > now) {
                    continue;
                }
                let force = forced.contains(&id);
                let dir = directory.clone();
                let check_acme = acme.clone();
                let check_id = id.clone();
                let check_names = names.clone();
                let due = if force {
                    tracing::info!(certificate = %id, domains = ?names, "forced ACME renewal");
                    Ok(true)
                } else {
                    tokio::task::spawn_blocking(move || {
                        headless_acme_due(&dir, &check_acme, &check_id, &check_names)
                    })
                    .await
                    .unwrap_or_else(|_| Err("acme.validation_worker_failed".into()))
                };
                match due {
                    Ok(false) => {
                        next.insert(id.clone(), now + HEADLESS_ACME_CHECK_SECONDS);
                        set_headless_status(&id, |entry| {
                            entry.status = "valid";
                            entry.message.clear();
                            entry.next_check = now + HEADLESS_ACME_CHECK_SECONDS;
                        });
                        continue;
                    }
                    Ok(true) => {}
                    Err(error) => {
                        tracing::warn!(certificate = %id, %error, "cannot read the headless ACME state; requesting a new certificate");
                    }
                }
                set_headless_status(&id, |entry| {
                    entry.status = "issuing";
                    entry.last_attempt = Some(now);
                });
                let result = match headless_acme_issue(&state, &acme, &id, names).await {
                    Ok(certificate) => {
                        headless_acme_deploy(&state, &directory, &acme, names, *auto, certificate).await
                    }
                    Err(error) => Err(error),
                };
                let now = crate::auth::now();
                if result.as_ref().err().is_none_or(|error| error != "acme.job_busy") {
                    forced.remove(&id);
                }
                match result {
                    Ok(()) => {
                        failures.remove(&id);
                        next.insert(id.clone(), now + HEADLESS_ACME_CHECK_SECONDS);
                        set_headless_status(&id, |entry| {
                            entry.status = "valid";
                            entry.message.clear();
                            entry.failures = 0;
                            entry.next_check = now + HEADLESS_ACME_CHECK_SECONDS;
                        });
                    }
                    Err(error) if error == "acme.cancelled" => return,
                    Err(error) if error == "acme.job_busy" => {
                        next.insert(id.clone(), now + 60);
                        set_headless_status(&id, |entry| {
                            entry.status = "waiting";
                            entry.next_check = now + 60;
                        });
                    }
                    Err(error) => {
                        let count = failures.entry(id.clone()).or_default();
                        let delay = HEADLESS_ACME_RETRY_SECONDS
                            [(*count).min(HEADLESS_ACME_RETRY_SECONDS.len() - 1)];
                        *count += 1;
                        let failed = *count;
                        tracing::error!(certificate = %id, domains = ?names, %error, retry_in_seconds = delay,
                            "headless ACME certificate request failed");
                        next.insert(id.clone(), now + delay);
                        set_headless_status(&id, |entry| {
                            entry.status = "failed";
                            entry.message = error.clone();
                            entry.failures = failed;
                            entry.next_check = now + delay;
                        });
                    }
                }
            }
            if acme.auto {
                let auto_groups = wanted
                    .iter()
                    .filter(|(_, auto)| *auto)
                    .map(|(names, _)| names.clone())
                    .collect();
                headless_acme_prune(&state, &directory, auto_groups).await;
            }
        }
        drop(state);
        let now = crate::auth::now();
        let wait = if acme.is_some() {
            next.values()
                .map(|at| at.saturating_sub(now))
                .min()
                .unwrap_or(HEADLESS_ACME_CHECK_SECONDS)
                .clamp(30, HEADLESS_ACME_CHECK_SECONDS)
        } else {
            HEADLESS_ACME_CHECK_SECONDS
        };
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = crate::runtime::headless_changed() => {}
            _ = HEADLESS_ACME_RENEW.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(wait as u64)) => {}
        }
    }
}
