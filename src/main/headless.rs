const HEADLESS_PID_FILE: &str = "rustproxy.pid";

struct HeadlessPidFile(PathBuf);

impl HeadlessPidFile {
    fn create(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join(HEADLESS_PID_FILE);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options
            .open(&path)
            .with_context(|| format!("cannot write {}", path.display()))?;
        writeln!(file, "{}", std::process::id())?;
        Ok(Self(path))
    }
}

impl Drop for HeadlessPidFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn headless_reload_loop(
    state: Arc<App>,
    shutdown: tokio_util::sync::CancellationToken,
) -> Result<()> {
    #[cfg(unix)]
    {
        let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
        // SIGUSR1: `rust-proxy --headless tls renew` left a renewal request.
        let mut renew =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1())?;
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => return Ok(()),
                _ = renew.recv() => rust_proxy::acme::request_headless_acme_renewal(),
                _ = hangup.recv() => {
                    let revision = state.config.load().envelope.revision;
                    match state.reload_from_file(revision).await {
                        Ok(envelope) => {
                            rust_proxy::runtime::record_headless_reload(None);
                            tracing::info!(
                                revision = envelope.revision,
                                "headless configuration reloaded; listener changes need a restart"
                            )
                        }
                        Err(error) => {
                            rust_proxy::runtime::record_headless_reload(Some(error.1.clone()));
                            tracing::error!(
                                error = %error.1,
                                "headless configuration reload rejected; the running configuration is unchanged"
                            )
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        shutdown.cancelled().await;
        Ok(())
    }
}

/// Process id of the running headless service, from `<data-dir>/rustproxy.pid`.
fn headless_service_pid(data_dir: &Path) -> Result<i32> {
    let path = data_dir.join(HEADLESS_PID_FILE);
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "{} not found; is rust-proxy serve --headless running with --data-dir {}?",
            path.display(),
            data_dir.display()
        )
    })?;
    let pid: i32 = text
        .trim()
        .parse()
        .with_context(|| format!("invalid process id in {}", path.display()))?;
    ensure!(pid > 0, "invalid process id in {}", path.display());
    #[cfg(target_os = "linux")]
    {
        let command = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        ensure!(
            String::from_utf8_lossy(&command).contains("rust-proxy"),
            "process {pid} from {} is not a running RustProxy; remove the stale file",
            path.display()
        );
    }
    Ok(pid)
}

#[cfg(unix)]
fn signal_headless_service(pid: i32, signal: libc::c_int) -> Result<()> {
    let result = unsafe { libc::kill(pid, signal) };
    ensure!(
        result == 0,
        "cannot signal RustProxy process {pid}: {}",
        io::Error::last_os_error()
    );
    Ok(())
}

fn signal_headless_reload(data_dir: &Path) -> Result<()> {
    let pid = headless_service_pid(data_dir)?;
    #[cfg(unix)]
    {
        signal_headless_service(pid, libc::SIGHUP)?;
        println!(
            "Reload requested (SIGHUP to process {pid}); the result is written to the service log."
        );
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        bail!("headless reload by signal is only available on Unix")
    }
}

/// Whether the process handles SIGUSR1 (0.40.1+). Older services would be
/// terminated by it, so the request is refused instead.
#[cfg(target_os = "linux")]
fn headless_service_handles_renew(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("SigCgt:"))
                .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        })
        .is_some_and(|mask| mask & (1 << (libc::SIGUSR1 - 1)) != 0)
}

/// `rust-proxy --headless tls renew [--force] [--id ID|DOMAIN ...]`: asks the
/// running headless service to check (or re-issue) its ACME certificates now.
fn signal_headless_renew(data_dir: &Path, targets: Vec<String>, force: bool) -> Result<()> {
    let pid = headless_service_pid(data_dir)?;
    #[cfg(target_os = "linux")]
    ensure!(
        headless_service_handles_renew(pid),
        "the running RustProxy (process {pid}) does not accept renewal requests; restart it with version 0.40.1 or newer"
    );
    #[cfg(unix)]
    {
        let targets: Vec<String> = targets
            .into_iter()
            .map(|target| target.trim().to_ascii_lowercase())
            .filter(|target| !target.is_empty())
            .collect();
        let request = rust_proxy::acme::HeadlessRenewRequest {
            force,
            targets: targets.clone(),
            requested_at: rust_proxy::auth::now(),
        };
        let path = rust_proxy::acme::write_headless_renew_request(data_dir, &request)?;
        if let Err(error) = signal_headless_service(pid, libc::SIGUSR1) {
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        let scope = if targets.is_empty() {
            "all headless ACME certificates".to_owned()
        } else {
            targets.join(", ")
        };
        if force {
            println!(
                "Forced renewal requested for {scope} (SIGUSR1 to process {pid}). New certificates are requested from the CA even if not due; progress is written to the service log and /certificates on the health listener."
            );
        } else {
            println!(
                "Renewal check requested for {scope} (SIGUSR1 to process {pid}). Certificates that are due are renewed; progress is written to the service log and /certificates on the health listener."
            );
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, targets, force);
        bail!("headless renewal requests are only available on Unix")
    }
}

async fn validate_headless_file(
    data_dir: PathBuf,
    admin_addr: SocketAddr,
    file: PathBuf,
    headless: rust_proxy::runtime::HeadlessOptions,
) -> Result<()> {
    let proxy_addr: SocketAddr = std::env::var("RUST_PROXY_PROXY_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()?;
    let tls_addr: Option<SocketAddr> = std::env::var("RUST_PROXY_TLS_LISTEN")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| value.parse())
        .transpose()?;
    let listeners = rust_proxy::settings::Listeners::from_startup(proxy_addr, tls_addr);
    let file = if file.is_absolute() {
        file
    } else {
        std::env::current_dir()?.join(file)
    };
    let cert_path = data_dir.join("certs");
    let state_dir = cert_path.clone();
    let options = headless.clone();
    let load = tokio::task::spawn_blocking(move || {
        rust_proxy::runtime::external_config::load_headless_with(
            Some(&file),
            &listeners,
            &options,
            Some(&state_dir),
        )
    })
    .await??;
    let (config, added, tls, watch) = (load.config, load.added_certificates, load.tls, load.watch);
    rust_proxy::runtime::ensure_headless_supported(&config)?;
    let scratch = if cert_path.is_dir() {
        None
    } else {
        let scratch = std::env::temp_dir().join(format!(
            "rustproxy-validate-{}",
            rust_proxy::auth::random_secret()
        ));
        let directory = scratch.clone();
        tokio::task::spawn_blocking(move || rust_proxy::tls::initialize_default(&directory))
            .await??;
        Some(scratch)
    };
    let policy = ValidationPolicy {
        proxy_addr,
        admin_addr,
        tls_addr,
        cert_dir: Some(scratch.clone().unwrap_or(cert_path)),
        data_dir: Some(data_dir),
    };
    let compiled = tokio::task::spawn_blocking(move || config::compile(config, 0, &policy)).await?;
    if let Some(scratch) = scratch {
        let _ = std::fs::remove_dir_all(scratch);
    }
    let snapshot = compiled?;
    let config = &snapshot.envelope.config;
    println!(
        "Headless configuration valid: {} listener(s), {} vhost(s), {} backend(s). Nothing was changed.",
        config.listeners.endpoints.len(),
        config.vhosts.len(),
        config.vhosts.iter().map(|vhost| vhost.backends.len()).sum::<usize>()
    );
    if !headless.routes.is_empty() {
        println!("Routes from --route: {}.", headless.routes.len());
    }
    if !tls.is_empty() {
        println!("Headless TLS sources: {added} certificate(s) loaded from files or issued earlier.");
        if let Some(acme) = &tls.acme {
            println!(
                "ACME: {} certificate(s) requested{} ({}, {}); missing ones are issued when the service starts.",
                acme.certificates.len(),
                if acme.auto { " + automatic for vhost hosts" } else { "" },
                acme.provider,
                acme.environment
            );
        }
    }
    if watch {
        println!("Watch: the service reloads automatically when these files change.");
    }
    Ok(())
}

/// Fingerprint of everything a headless reload reads from disk: the
/// configuration file, certificate files and the contents of certificate
/// directories (symbolic links are followed, so a Certbot renewal is seen).
async fn headless_watch_stamp(state: &Arc<App>) -> Vec<(PathBuf, [i64; 4])> {
    let file = state
        .config_file
        .lock()
        .await
        .as_ref()
        .map(|(path, _)| path.clone());
    let tls = rust_proxy::runtime::headless_tls().unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        fn stamp(path: &Path) -> [i64; 4] {
            match std::fs::metadata(path) {
                Ok(meta) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        [meta.mtime(), meta.mtime_nsec(), meta.size() as i64, meta.ino() as i64]
                    }
                    #[cfg(not(unix))]
                    {
                        let modified = meta
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|time| time.as_nanos() as i64)
                            .unwrap_or(0);
                        [modified, 0, meta.len() as i64, 0]
                    }
                }
                Err(_) => [0; 4],
            }
        }
        let mut paths: Vec<PathBuf> = file.into_iter().collect();
        for (cert, key) in &tls.cert_files {
            paths.push(cert.clone());
            paths.push(key.clone());
        }
        paths.extend(tls.cert_dirs.iter().cloned());
        let files_only = rust_proxy::runtime::HeadlessTls {
            cert_dirs: tls.cert_dirs.clone(),
            ..Default::default()
        };
        if let Ok(found) = rust_proxy::runtime::headless_tls_certificates(&files_only, None) {
            for certificate in found {
                paths.push(PathBuf::from(certificate.cert_file));
                paths.push(PathBuf::from(certificate.key_file));
            }
        }
        paths.sort();
        paths.dedup();
        paths
            .into_iter()
            .map(|path| {
                let value = stamp(&path);
                (path, value)
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// `--watch`: reloads when a watched file has changed and then stayed
/// unchanged for one more poll (so half-written files are not applied).
async fn headless_watch_loop(state: Arc<App>, shutdown: tokio_util::sync::CancellationToken) {
    let mut applied = headless_watch_stamp(&state).await;
    let mut pending: Option<Vec<(PathBuf, [i64; 4])>> = None;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
        }
        let current = headless_watch_stamp(&state).await;
        if current == applied {
            pending = None;
            continue;
        }
        if pending.as_ref() != Some(&current) {
            pending = Some(current);
            continue;
        }
        pending = None;
        let revision = state.config.load().envelope.revision;
        match state.reload_from_file(revision).await {
            Ok(envelope) => {
                rust_proxy::runtime::record_headless_reload(None);
                tracing::info!(
                    revision = envelope.revision,
                    "file change detected; headless configuration reloaded"
                );
            }
            Err(error) => {
                rust_proxy::runtime::record_headless_reload(Some(error.1.clone()));
                tracing::error!(
                    error = %error.1,
                    "file change detected but the reload was rejected; the running configuration is unchanged"
                );
            }
        }
        // Re-read after the reload: the watched set may have changed.
        applied = headless_watch_stamp(&state).await;
    }
}
