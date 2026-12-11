impl Manager {
    pub fn renewal_view(&self) -> std::collections::BTreeMap<String, RenewalState> {
        self.renewals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn restore_renewals(&self, values: std::collections::BTreeMap<String, RenewalState>) {
        let mut observations = self.renewals.lock().unwrap_or_else(|e| e.into_inner());
        *observations = values
            .into_iter()
            .filter(|(id, _)| crate::config::valid_id(id))
            .take(64)
            .collect();
    }
    async fn persist(&self, store: &crate::db::Store) {
        let value = self.renewal_view();
        if let Err(error) = store.replace_certificate_renewals(&value).await {
            tracing::warn!(%error, "certificate renewal observation could not be saved to SQLite");
        }
    }
    pub async fn renew(
        state: Arc<App>,
        id: &str,
        actor: String,
        dry_run: bool,
        force: bool,
        automatic: bool,
        change_key_type: Option<AcmeCertificateKeyType>,
    ) -> Result<Job, ApiError> {
        if change_key_type.is_some() && (!force || dry_run || automatic) {
            return Err(ApiError(StatusCode::BAD_REQUEST, "acme.key_change_requires_force".into()));
        }
        if force && (dry_run || automatic) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "acme.force_invalid".into(),
            ));
        }
        let directory = state.policy.cert_dir.clone().ok_or_else(|| {
            ApiError(StatusCode::CONFLICT, "acme.no_certificate_directory".into())
        })?;
        let cert = state
            .config
            .load()
            .envelope
            .config
            .tls
            .certificates
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "acme.certificate_not_found".into()))?;
        let issuer = cert
            .issuer
            .clone()
            .ok_or_else(|| ApiError(StatusCode::CONFLICT, "acme.not_managed".into()))?;
        if automatic && !issuer.auto_renew {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "acme.renewal_disabled".into(),
            ));
        }
        if let Some(key_type) = change_key_type {
            let dir = directory.clone();
            let file = cert.cert_file.clone();
            let actual = tokio::task::spawn_blocking(move ||
                crate::tls::certificate_metadata(&dir, &file)
                    .ok().and_then(|metadata| metadata.key_algorithm)
            ).await.map_err(crate::auth::internal)?;
            if actual.as_deref() == Some(key_type.public_key_algorithm()) {
                return Err(ApiError(StatusCode::CONFLICT, "acme.key_change_same".into()));
            }
        }
        let slot = state
            .acme
            .slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "acme.job_busy".into()))?;
        let copy = cert.clone();
        let dir = directory.clone();
        let domains = tokio::task::spawn_blocking(move || profile_domains(&dir, &copy))
            .await
            .map_err(crate::auth::internal)?
            .map_err(|_| ApiError(StatusCode::CONFLICT, "acme.renewal_profile_missing".into()))?;
        if issuer.provider == "http01" && !state.active_listeners.load().iter().any(|l| !l.tls) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "acme.http01_listener_required".into(),
            ));
        }
        let job = Job {
            id: format!("{:032x}", rand::random::<u128>()),
            certificate_id: cert.id.clone(),
            status: "running",
            kind: if change_key_type.is_some() {
                "renewal-key-change"
            } else if dry_run {
                "renewal-dry-run"
            } else if force {
                "renewal-forced"
            } else {
                "renewal"
            },
            log_directory: certbot_log_directory(
                &directory,
                &issuer.provider,
                &issuer.environment,
                &cert.id,
            ),
            provider: issuer.provider.clone(),
            domains,
            environment: issuer.environment.clone(),
            message: if change_key_type.is_some() {
                "acme.changing_key"
            } else if force {
                "acme.renewing_forced"
            } else {
                "acme.renewing"
            }
            .into(),
            certificate: None,
        };
        state
            .store
            .audit(
                &actor,
                if change_key_type.is_some() {
                    "acme.key_change"
                } else if dry_run {
                    "acme.renew_dry_run"
                } else if force {
                    "acme.renew_forced"
                } else {
                    "acme.renew"
                },
                &cert.id,
            )
            .await
            .map_err(crate::auth::internal)?;
        *state.acme.job.lock().unwrap_or_else(|e| e.into_inner()) = Some(job.clone());
        let mut request = serde_json::json!({"action":"renew","certificate_id":cert.id,"provider":issuer.provider,
            "environment":issuer.environment,"cert_file":cert.cert_file,"key_file":cert.key_file,"dry_run":dry_run,"force":force,
            "change_key_type":change_key_type.is_some()});
        if let Some(key_type) = change_key_type.or(issuer.certificate_key_type) {
            request["certificate_key_type"] = serde_json::to_value(key_type)
                .map_err(crate::auth::internal)?;
        }
        if issuer.provider != "http01" {
            let data_dir = state.policy.data_dir.as_ref().ok_or_else(|| {
                ApiError(StatusCode::CONFLICT, "acme.secret_store_unavailable".into())
            })?;
            let credential = crate::secret_store::get(
                &state.store,
                data_dir,
                &crate::secret_store::acme_secret_id(&cert.id, &issuer.provider),
                Some(&issuer.provider),
            )
            .await
            .map_err(|_| ApiError(StatusCode::CONFLICT, "acme.secret_missing".into()))?;
            request["credential_ini_b64"] = Value::String(
                base64::engine::general_purpose::STANDARD.encode(credential.as_slice()),
            );
        }
        let raw = Zeroizing::new(request.to_string());
        if let Some(Value::String(secret)) = request.get_mut("credential_ini_b64") {
            secret.zeroize();
        }
        let task_job = job.clone();
        let tasks = state.tunnels.clone();
        tasks.spawn(async move {
            let _slot = slot;
            let result = async {
                let output = worker(&state, directory.clone(), raw).await?;
                let changed = output.get("changed") == Some(&Value::Bool(true));
                if change_key_type.is_some() && !changed {
                    return Err("acme.key_change_unchanged".into());
                }
                if !dry_run && changed {
                    deploy_renewal(&state, &cert, &output, automatic, change_key_type).await?;
                }
                Ok::<_, String>(output)
            }
            .await;
            let mut finished = task_job;
            let now = crate::auth::now();
            {
                let mut observations = state
                    .acme
                    .renewals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let entry = observations.entry(cert.id.clone()).or_default();
                entry.last_checked = now;
                match result {
                    Ok(output) => {
                        let changed = !dry_run && output.get("changed") == Some(&Value::Bool(true));
                        finished.status = "complete";
                        finished.message = if change_key_type.is_some() && changed {
                            "acme.key_changed"
                        } else if dry_run {
                            "acme.renewal_test_ok"
                        } else if changed {
                            "acme.renewed"
                        } else if force {
                            "acme.force_unchanged"
                        } else {
                            "acme.not_due"
                        }
                        .into();
                        if !dry_run {
                            entry.failures = 0;
                            entry.next_check = now + 43200 + (rand::random::<u16>() as i64 % 1800);
                        }
                        entry.not_after = output
                            .get("not_after_unix")
                            .and_then(Value::as_i64)
                            .or(entry.not_after);
                        if changed {
                            entry.last_renewed = Some(now);
                        }
                    }
                    Err(message) => {
                        finished.status = "failed";
                        finished.message = message;
                        entry.failures = entry.failures.saturating_add(1);
                        if !dry_run {
                            entry.next_check = now + 3600 * i64::from(entry.failures.min(6));
                        }
                    }
                }
                entry.status = finished.status.into();
                entry.message = finished.message.clone();
            }
            *state.acme.job.lock().unwrap_or_else(|e| e.into_inner()) = Some(finished.clone());
            state.acme.persist(&state.store).await;
            let _ = state
                .store
                .audit(
                    &actor,
                    "acme.renew_result",
                    &format!("{} {}", cert.id, finished.message),
                )
                .await;
        });
        Ok(job)
    }
}
async fn deploy_renewal(
    state: &Arc<App>,
    original: &Certificate,
    value: &Value,
    automatic: bool,
    change_key_type: Option<AcmeCertificateKeyType>,
) -> Result<(), String> {
    let data: Output = serde_json::from_value(value.clone())
        .map_err(|_| "acme.invalid_worker_response".to_owned())?;
    if data.certificate_id != original.id
        || original
            .issuer
            .as_ref()
            .is_none_or(|i| i.provider != data.provider || i.environment != data.environment)
    {
        return Err("acme.renewal_profile_mismatch".into());
    }
    let dir = state
        .policy
        .cert_dir
        .clone()
        .ok_or("acme.no_certificate_directory")?;
    let mut renewed = tokio::task::spawn_blocking(move || {
        crate::tls::validate_acme(
            &dir,
            data.certificate_id,
            data.cert_file,
            data.key_file,
            &data.domains,
        )
    })
    .await
    .map_err(|_| "acme.validation_worker_failed".to_owned())?
    .map_err(|_| "acme.certificate_validation_failed".to_owned())?;
    // Never deploy an unexpected key algorithm or RSA key size, even if Certbot succeeded.
    let expected_key_type = change_key_type.or(original.issuer.as_ref().and_then(|i| i.certificate_key_type));
    if let Some(expected) = expected_key_type {
        let dir = state.policy.cert_dir.clone().ok_or("acme.no_certificate_directory")?;
        let file = renewed.cert_file.clone();
        let actual = tokio::task::spawn_blocking(move ||
            crate::tls::certificate_metadata(&dir, &file)
                .ok().and_then(|metadata| metadata.key_algorithm)
        ).await.map_err(|_| "acme.validation_worker_failed".to_owned())?;
        if actual.as_deref() != Some(expected.public_key_algorithm()) {
            return Err("acme.certificate_key_mismatch".into());
        }
    }
    for _ in 0..3 {
        let snapshot = state.config.load_full();
        let Some(current) = snapshot
            .envelope
            .config
            .tls
            .certificates
            .iter()
            .find(|c| c.id == original.id)
        else {
            return Err("acme.configuration_changed".into());
        };
        if current.cert_file != original.cert_file
            || current.key_file != original.key_file
            || current.issuer.as_ref().is_none_or(|i| {
                original.issuer.as_ref().is_none_or(|old| {
                    i.provider != old.provider || i.environment != old.environment
                        || i.certificate_key_type != old.certificate_key_type
                }) || (automatic && !i.auto_renew)
            })
        {
            return Err("acme.configuration_changed".into());
        }
        renewed.hosts = current.hosts.clone();
        renewed.issuer = current.issuer.clone();
        if let Some(key_type) = change_key_type {
            if let Some(issuer) = renewed.issuer.as_mut() {
                issuer.certificate_key_type = Some(key_type);
            }
        }
        let mut config = snapshot.envelope.config.clone();
        let slot = config
            .tls
            .certificates
            .iter_mut()
            .find(|c| c.id == original.id)
            .ok_or("acme.configuration_changed")?;
        *slot = renewed.clone();
        let update = crate::config::Update {
            expected_revision: snapshot.envelope.revision,
            config,
        };
        match state
            .update_as(update, "system:certificate-renewal".into())
            .await
        {
            Ok(_) => return Ok(()),
            Err(ApiError(StatusCode::CONFLICT, _)) => continue,
            Err(_) => return Err("acme.deployment_failed".into()),
        }
    }
    Err("acme.configuration_changed".into())
}
pub async fn renewal_loop(
    weak: std::sync::Weak<App>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let delay = 300 + (rand::random::<u16>() as u64 % 300);
    tokio::select! { _ = shutdown.cancelled() => return, _ = tokio::time::sleep(Duration::from_secs(delay)) => {} }
    loop {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let certificates = state.config.load().envelope.config.tls.certificates.clone();
        {
            let mut observations = state
                .acme
                .renewals
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            observations.retain(|id, _| certificates.iter().any(|c| &c.id == id));
        }
        let view = state.acme.renewal_view();
        let now = crate::auth::now();
        for cert in certificates
            .iter()
            .filter(|c| c.issuer.as_ref().is_some_and(|i| i.auto_renew))
        {
            if view
                .get(&cert.id)
                .is_some_and(|r| r.next_check > now && r.next_check <= now + 86400)
            {
                continue;
            }
            match Manager::renew(
                state.clone(),
                &cert.id,
                "system:certificate-renewal".into(),
                false,
                false,
                true,
                None,
            )
            .await
            {
                Ok(_) => break,
                Err(ApiError(StatusCode::TOO_MANY_REQUESTS, _)) => break,
                Err(error) => {
                    state
                        .acme
                        .renewals
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(
                            cert.id.clone(),
                            RenewalState {
                                last_checked: now,
                                next_check: now + 3600,
                                failures: 1,
                                status: "failed".into(),
                                message: error.1,
                                ..Default::default()
                            },
                        );
                    state.acme.persist(&state.store).await;
                }
            }
        }
        drop(state);
        tokio::select! { _ = shutdown.cancelled() => return, _ = tokio::time::sleep(Duration::from_secs(60)) => {} }
    }
}
