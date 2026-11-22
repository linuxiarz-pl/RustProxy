async fn read_external_pem(file: PathBuf, private: bool) -> Result<Zeroizing<Vec<u8>>> {
    tokio::task::spawn_blocking(move || {
        let canonical = std::fs::canonicalize(&file)
            .with_context(|| format!("cannot resolve external PEM {}", file.display()))?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let opened = options
            .open(&canonical)
            .with_context(|| format!("cannot open external PEM {}", canonical.display()))?;
        let metadata = opened.metadata()?;
        ensure!(
            metadata.is_file() && metadata.len() <= 131_072,
            "external PEM must be a regular file up to 128 KiB"
        );
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                metadata.permissions().mode() & 0o077 == 0,
                "external private key permissions must not allow group/world access: {}",
                canonical.display()
            );
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut bytes = Zeroizing::new(Vec::new());
        opened
            .take(131_073)
            .read_to_end(&mut bytes)
            .context("cannot read external PEM")?;
        ensure!(bytes.len() <= 131_072, "external PEM grew beyond 128 KiB");
        Ok::<_, anyhow::Error>(bytes)
    })
    .await?
}
async fn config_command(dir: PathBuf, addr: SocketAddr, action: ConfigCommand) -> Result<()> {
    let action = match action {
        ConfigCommand::Validate { file, tls } => {
            tls.resolve(false)?;
            let config = read_config_file(file).await?;
            let proxy_addr = std::env::var("RUST_PROXY_PROXY_LISTEN")
                .unwrap_or_else(|_| "127.0.0.1:8080".into())
                .parse()?;
            let tls_addr = std::env::var("RUST_PROXY_TLS_LISTEN")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|s| s.parse())
                .transpose()?;
            let cert_path = dir.join("certs");
            let cert_dir = cert_path.is_dir().then_some(cert_path);
            let policy = ValidationPolicy {
                proxy_addr,
                admin_addr: addr,
                tls_addr,
                cert_dir,
                data_dir: Some(dir.clone()),
            };
            tokio::task::spawn_blocking(move || config::compile(config, 0, &policy)).await??;
            println!("Configuration valid. No database or runtime changes made.");
            return Ok(());
        }
        action => action,
    };
    auth::prepare_directory(&dir)?;
    let path = dir.join("config.sqlite3");
    ensure!(
        path.is_file(),
        "database does not exist at {}; start rust-proxy serve first",
        path.display()
    );
    auth::prepare_database(&path)?;
    let store = Store::open(&path, &Config::default()).await?;
    let admin = LocalAdminClient::connect(&dir, addr).await?;
    let result = async {
        let record = store.admin_record().await?.context("create the administrator first")?;
        let session = store.create_session(record.generation, "cli", None).await?.context("credentials changed; retry CLI operation")?;
        let result = async {
            let current: Envelope = serde_json::from_str(&api(&admin, &session, Method::GET, "/api/config", None).await?)?;
            match action {
                ConfigCommand::Get => println!("{}", serde_json::to_string_pretty(&current.config)?),
                ConfigCommand::Reload => {
                    let body = serde_json::json!({"expected_revision":current.revision}).to_string();
                    let updated: Envelope = serde_json::from_str(&api(&admin, &session, Method::POST, "/api/config/reload", Some(body)).await?)?;
                    println!("Reloaded configuration and certificates at revision {}.", updated.revision);
                },
                ConfigCommand::Apply { file } => {
                    let config = read_config_file(file).await?;
                    let body = serde_json::json!({"expected_revision":current.revision,"config":config}).to_string();
                    let updated: Envelope = serde_json::from_str(&api(&admin, &session, Method::PUT, "/api/config", Some(body)).await?)?;
                    println!("Saved revision {}. Routing/pool policies are live; listener or ALPN changes require a restart (see /api/status).", updated.revision);
                },
                ConfigCommand::Validate { .. } => unreachable!("handled before opening SQLite"),
            }
            Ok::<_, anyhow::Error>(())
        }.await;
        if let Err(error) = store.end_session(&session.session).await {
            tracing::warn!(%error, "CLI session cleanup failed; the capability expires after 60 seconds");
        }
        result
    }.await;
    store.close().await;
    result
}

async fn tls_command(dir: PathBuf, addr: SocketAddr, action: TlsCommand) -> Result<()> {
    if let TlsCommand::Renew { ids, force, dry_run } = &action {
        ensure!(
            ids.len() == 1,
            "panel mode renews one managed certificate: pass exactly one --id (see Settings → Certificates → Automatic renewal)"
        );
        let id = ids[0].clone();
        auth::prepare_directory(&dir)?;
        let path = dir.join("config.sqlite3");
        ensure!(
            path.is_file(),
            "database does not exist at {}; start rust-proxy serve first",
            path.display()
        );
        auth::prepare_database(&path)?;
        let store = Store::open(&path, &Config::default()).await?;
        let admin = LocalAdminClient::connect(&dir, addr).await?;
        let (force, dry_run) = (*force, *dry_run);
        let result = async {
            let record = store.admin_record().await?.context("create the administrator first")?;
            let session = store.create_session(record.generation, "cli", None).await?.context("credentials changed; retry CLI operation")?;
            let body = serde_json::json!({"certificate_id": id, "dry_run": dry_run, "force": force}).to_string();
            let response = api(&admin, &session, Method::POST, "/api/acme/renew", Some(body)).await;
            if let Err(error) = store.end_session(&session.session).await {
                tracing::warn!(%error, "CLI session cleanup failed; the capability expires after 60 seconds");
            }
            let payload: serde_json::Value = serde_json::from_str(&response?)?;
            let what = if dry_run {
                "Renewal validation (dry run)"
            } else if force {
                "Forced renewal"
            } else {
                "Renewal check"
            };
            println!(
                "{what} of certificate {id} started (job {}). Certbot runs in the background; the result appears in the panel under Automatic renewal and in the audit log.",
                payload["job"]["id"].as_str().unwrap_or("?")
            );
            Ok::<_, anyhow::Error>(())
        }
        .await;
        store.close().await;
        return result;
    }
    if matches!(&action, TlsCommand::Reload) {
        auth::prepare_directory(&dir)?;
        let path = dir.join("config.sqlite3");
        ensure!(
            path.is_file(),
            "database does not exist at {}; start rust-proxy serve first",
            path.display()
        );
        auth::prepare_database(&path)?;
        let store = Store::open(&path, &Config::default()).await?;
        let admin = LocalAdminClient::connect(&dir, addr).await?;
        let result = async {
            let record = store.admin_record().await?.context("create the administrator first")?;
            let session = store.create_session(record.generation, "cli", None).await?.context("credentials changed; retry CLI operation")?;
            let response = api(&admin, &session, Method::POST, "/api/certificates/reload", Some("{}".into())).await;
            if let Err(error) = store.end_session(&session.session).await {
                tracing::warn!(%error, "CLI session cleanup failed; the capability expires after 60 seconds");
            }
            let payload: serde_json::Value = serde_json::from_str(&response?)?;
            println!(
                "Reloaded configured certificate files at revision {}. New public TLS/H2/H3 handshakes use the refreshed keys.",
                payload["revision"]
            );
            if payload["administration_restart_required"].as_bool() == Some(true) {
                println!("Administration TLS uses a startup-fixed listener and requires a service restart for its selected certificate.");
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        store.close().await;
        return result;
    }

    if let TlsCommand::Deploy { id, cert, key } = &action {
        let id = id.clone();
        let certificate = read_external_pem(cert.clone(), false).await?;
        let private_key = read_external_pem(key.clone(), true).await?;
        let cert_pem = std::str::from_utf8(certificate.as_slice())
            .context("external certificate PEM is not UTF-8")?;
        let key_pem = std::str::from_utf8(private_key.as_slice())
            .context("external private key PEM is not UTF-8")?;

        auth::prepare_directory(&dir)?;
        let database = dir.join("config.sqlite3");
        ensure!(
            database.is_file(),
            "database does not exist at {}; start rust-proxy serve first",
            database.display()
        );
        auth::prepare_database(&database)?;
        let store = Store::open(&database, &Config::default()).await?;
        let admin = LocalAdminClient::connect(&dir, addr).await?;
        let result = async {
            let record = store.admin_record().await?.context("create the administrator first")?;
            let session = store.create_session(record.generation, "cli", None).await?.context("credentials changed; retry CLI operation")?;
            let body = serde_json::json!({
                "certificate_id": id,
                "cert_pem": cert_pem,
                "key_pem": key_pem,
            })
            .to_string();
            let response = api(
                &admin,
                &session,
                Method::POST,
                "/api/certificates/deploy",
                Some(body),
            )
            .await;
            if let Err(error) = store.end_session(&session.session).await {
                tracing::warn!(%error, "CLI session cleanup failed; the capability expires after 60 seconds");
            }
            let payload: serde_json::Value = serde_json::from_str(&response?)?;
            let operation = payload["operation"].as_str().unwrap_or("updated");
            println!(
                "External certificate {} reconciliation: {} at revision {} using {} / {}.",
                payload["certificate_id"],
                operation,
                payload["revision"],
                payload["cert_file"],
                payload["key_file"]
            );
            if payload["changed"].as_bool() == Some(true) {
                println!("New public TLS/H2/H3 handshakes use the reconciled certificate without a listener restart.");
            } else {
                println!("Certificate material already matched the configured RustProxy generation; no revision was published.");
            }
            if payload["administration_restart_required"].as_bool() == Some(true) {
                println!("Administration TLS selects this certificate; restart RustProxy to refresh that startup-fixed listener.");
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        store.close().await;
        return result;
    }

    auth::prepare_directory(&dir)?;
    let directory = dir.join("certs");
    tokio::task::spawn_blocking(move || {
        match action {
            TlsCommand::Generate { name, hosts } => {
                rust_proxy::tls::generate(&directory, &name, hosts)?;
                println!(
                    "Created {name}.pem and {name}.key in {}.",
                    directory.display()
                );
                println!(
                    "Self-signed development certificate. Add its binding in the panel TLS page."
                );
            }
            TlsCommand::Import { name, cert, key } => {
                rust_proxy::tls::import(&directory, &name, cert, key)?;
                println!(
                    "Imported {name}.pem and {name}.key. Add the binding in the panel TLS page."
                );
            }
            TlsCommand::Deploy { .. } => unreachable!("handled above"),
            TlsCommand::Reload => unreachable!("handled above"),
            TlsCommand::Renew { .. } => unreachable!("handled above"),
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?
}
#[cfg(test)]
include!("tests.rs");
