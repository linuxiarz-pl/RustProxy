impl App {
    pub async fn set_config_file(
        &self,
        path: std::path::PathBuf,
        hash: external_config::Fingerprint,
    ) {
        *self.config_file.lock().await = Some((path, hash));
    }

    pub async fn reload_from_file(
        self: &Arc<Self>,
        expected_revision: u64,
    ) -> Result<config::Envelope, ApiError> {
        let file = self
            .config_file
            .lock()
            .await
            .as_ref()
            .map(|(path, _)| path.clone());
        if let Some(listeners) = headless_listeners() {
            // Headless: the file (or, with only --route, an empty document)
            // plus the command-line and "headless" TLS sources.
            let load = tokio::task::spawn_blocking(move || {
                external_config::load_headless(file.as_deref(), listeners)
            })
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
            ensure_headless_supported(&load.config)
                .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
            let envelope = self
                .update_as_action(
                    Update {
                        expected_revision,
                        config: load.config,
                    },
                    "file-reload".into(),
                    None,
                    Some(load.fingerprint),
                )
                .await?;
            publish_headless_tls(load.tls, load.watch);
            return Ok(envelope);
        }
        let Some(file) = file else {
            let config = self.config.load().envelope.config.clone();
            return self
                .update_as(
                    Update {
                        expected_revision,
                        config,
                    },
                    "reload".into(),
                )
                .await;
        };
        let (config, fingerprint) =
            tokio::task::spawn_blocking(move || external_config::read(&file))
                .await
                .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        self.update_as_action(
            Update {
                expected_revision,
                config,
            },
            "file-reload".into(),
            None,
            Some(fingerprint),
        )
        .await
    }

    pub fn start_dns_acl_updates(self: &Arc<Self>) {
        self.tunnels.spawn(crate::acl::dynamic::poll_loop(
            Arc::downgrade(self),
            self.shutdown.clone(),
        ));
    }

    pub fn start_geoip_updates(self: &Arc<Self>) {
        self.tunnels.spawn(crate::geoip::update_poll_loop(
            Arc::downgrade(self),
            self.shutdown.clone(),
        ));
    }

    pub fn start_update_check(self: &Arc<Self>, config: crate::update_check::Config) {
        self.software_update.configure(&config);
        self.tunnels.spawn(crate::update_check::poll_loop(
            self.software_update.clone(),
            config,
            self.shutdown.clone(),
        ));
    }

    pub async fn drain_updates(&self) {
        let _all_slots = self.update_slots.clone().acquire_many_owned(8).await;
    }
    pub async fn update(self: &Arc<Self>, update: Update) -> Result<config::Envelope, ApiError> {
        self.update_as(update, "local".into()).await
    }
    pub async fn update_as(
        self: &Arc<Self>,
        update: Update,
        actor: String,
    ) -> Result<config::Envelope, ApiError> {
        self.update_as_action(update, actor, None, None).await
    }
    pub async fn restore_as(
        self: &Arc<Self>,
        update: Update,
        actor: String,
        source_revision: u64,
    ) -> Result<config::Envelope, ApiError> {
        self.update_as_action(update, actor, Some(source_revision), None)
            .await
    }
    async fn update_as_action(
        self: &Arc<Self>,
        update: Update,
        actor: String,
        source_revision: Option<u64>,
        reload_hash: Option<external_config::Fingerprint>,
    ) -> Result<config::Envelope, ApiError> {
        if headless_enabled() && reload_hash.is_none() {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "headless mode: the configuration file is read-only for RustProxy; edit it and reload".into(),
            ));
        }
        let slot = self.update_slots.clone().try_acquire_owned().map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "configuration update queue is full".into(),
            )
        })?;
        let expected_revision = update.expected_revision;
        let revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "revision overflow".into()))?;
        let policy = self.policy.clone();
        let defaults = self.startup_listeners;
        let previous = self.config.load_full();
        let previous_config = previous.envelope.config.clone();
        let active_listeners = self.active_listeners.clone();
        let observed = self.docker.snapshot().await;
        let desired_vhost_count = update.config.vhosts.len();
        let desired_config = update.config;
        self.startup_locks
            .validate(&desired_config, self.policy.admin_addr)
            .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}")))?;
        crate::tls::validate_certificate_removals(&previous_config, &desired_config)
            .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}")))?;
        let ((prepared, digest), invalidation, slot) = tokio::task::spawn_blocking(move || {
            let effective = crate::docker::effective_config(desired_config, &observed)?;
            let digest = effective_digest(&effective, policy.cert_dir.as_deref());
            let mut prepared = config::compile_with_active(
                effective,
                revision,
                &policy,
                defaults,
                Some(&previous),
                &active_listeners,
            )?;
            prepared
                .envelope
                .config
                .vhosts
                .truncate(desired_vhost_count);
            let invalidation = cache_invalidation(&previous_config, &prepared.envelope.config);
            Ok::<_, anyhow::Error>(((prepared, digest), invalidation, slot))
        })
        .await
        .map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "configuration validation task failed".into(),
            )
        })?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        let this = self.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let _lock = this.update_lock.lock().await;
            if this.config.load().envelope.revision != expected_revision {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "configuration changed; reload before saving".into(),
                ));
            }
            let file_updated_hash =
                if let Some((path, last_hash)) = this.config_file.lock().await.as_ref().cloned() {
                    let config = prepared.envelope.config.clone();
                    let target = path.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        if let Some(reloaded) = reload_hash {
                            if external_config::fingerprint(&target)? != reloaded {
                                anyhow::bail!("configuration file changed during reload");
                            }
                            Ok(reloaded)
                        } else {
                            external_config::save(&target, last_hash, &config)
                        }
                    })
                    .await;
                    match result {
                        Ok(Ok(hash)) => Some((path, last_hash, hash)),
                        Ok(Err(error)) => {
                            return Err(ApiError(StatusCode::CONFLICT, format!("{error:#}")))
                        }
                        Err(_) => {
                            return Err(ApiError(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "configuration file writer failed".into(),
                            ))
                        }
                    }
                } else {
                    None
                };
            let persisted = match source_revision {
                Some(source) => {
                    this.store
                        .replace_as_restore(
                            expected_revision,
                            &prepared.envelope.config,
                            &actor,
                            source,
                        )
                        .await
                }
                None => {
                    this.store
                        .replace_as(expected_revision, &prepared.envelope.config, &actor)
                        .await
                }
            };
            if !matches!(&persisted, Ok(true)) {
                if reload_hash.is_none() {
                    if let Some((path, _, new_hash)) = &file_updated_hash {
                        let path = path.clone();
                        let rollback_path = path.clone();
                        let old_config = this.config.load().envelope.config.clone();
                        let new_hash = *new_hash;
                        match tokio::task::spawn_blocking(move || {
                            external_config::save(&rollback_path, new_hash, &old_config)
                        })
                        .await
                        {
                            Ok(Ok(restored_hash)) => {
                                *this.config_file.lock().await = Some((path, restored_hash));
                            }
                            result => tracing::error!(
                                ?result,
                                "configuration file rollback failed; investigate before continuing"
                            ),
                        }
                    }
                }
                return match persisted {
                    Ok(false) => Err(ApiError(
                        StatusCode::CONFLICT,
                        "stored revision differs; external SQLite writes are unsupported".into(),
                    )),
                    Err(error) => {
                        tracing::error!(%error, "configuration persistence failed");
                        Err(ApiError(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "configuration was not saved".into(),
                        ))
                    }
                    Ok(true) => unreachable!(),
                };
            }
            if let Some((path, _, new_hash)) = file_updated_hash.as_ref() {
                *this.config_file.lock().await = Some((path.clone(), *new_hash));
            }
            let envelope = prepared.envelope.clone();
            this.cache.set_control_revision(envelope.revision);
            match invalidation {
                CacheInvalidation::All(cache_revision) => {
                    this.cache.purge(Some(cache_revision));
                }
                CacheInvalidation::Scopes(scopes) => {
                    for scope in scopes {
                        this.cache.purge_scope(&scope);
                    }
                }
                CacheInvalidation::None => {}
            }
            this.cache
                .replace_scope_revisions(vhost_cache_revisions(&envelope.config));
            this.cache.configure(envelope.config.cache.clone());
            this.rate_limiter.reset();
            this.logs.configure(envelope.config.logging.clone());
            crate::logging::configure_error_log(envelope.config.error_log.clone());
            this.store_snapshot(prepared, digest);
            crate::acl::dynamic::config_changed();
            tracing::info!(revision, "configuration applied");
            Ok(envelope)
        })
        .await
        .map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "configuration task failed".into(),
            )
        })?
    }
}
