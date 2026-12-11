impl App {
    pub async fn reconcile_docker(self: &Arc<Self>) -> Result<(), ApiError> {
        let _lock = self.update_lock.lock().await;
        let previous = self.config.load_full();
        let desired = previous.envelope.config.clone();
        let desired_vhost_count = desired.vhosts.len();
        let observed = self.docker.snapshot().await;
        let policy = self.policy.clone();
        let defaults = self.startup_listeners;
        let active_listeners = self.active_listeners.load_full();
        let revision = previous.envelope.revision;
        let previous_weak = Arc::downgrade(&previous);
        let applied = self
            .docker_applied
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .filter(|(weak, _)| weak.ptr_eq(&previous_weak))
            .map(|(_, digest)| digest);
        let prepared = tokio::task::spawn_blocking(move || {
            let effective = crate::docker::effective_config(desired, &observed)?;
            let digest = effective_digest(&effective, policy.cert_dir.as_deref());
            if digest.is_some() && applied == digest {
                return Ok::<_, anyhow::Error>((None, digest));
            }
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
            Ok((Some(prepared), digest))
        })
        .await
        .map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Docker reconcile task failed".into(),
            )
        })?
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}")))?;
        let (prepared, digest) = prepared;
        let Some(prepared) = prepared else {
            return Ok(());
        };
        self.store_snapshot(prepared, digest);
        crate::acl::dynamic::config_changed();
        Ok(())
    }

    fn store_snapshot(&self, prepared: Snapshot, digest: Option<[u8; 32]>) {
        let prepared = Arc::new(prepared);
        self.config.store(prepared.clone());
        self.listener_changes.notify_one();
        if let Ok(mut slot) = self.docker_applied.lock() {
            *slot = digest.map(|digest| (Arc::downgrade(&prepared), digest));
        }
    }

    pub async fn refresh_docker(
        self: &Arc<Self>,
    ) -> Result<Vec<crate::docker::Observation>, ApiError> {
        let settings = self.config.load().envelope.config.docker_agents.clone();
        let (observations, changed) = self.docker.refresh(&settings, true).await;
        if changed {
            self.reconcile_docker().await?;
        }
        Ok(observations.values().cloned().collect())
    }
}

struct DigestWriter(sha2::Sha256);

impl std::io::Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        sha2::Digest::update(&mut self.0, bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn effective_digest(
    config: &config::Config,
    certificate_dir: Option<&std::path::Path>,
) -> Option<[u8; 32]> {
    let mut writer = DigestWriter(<sha2::Sha256 as sha2::Digest>::new());
    serde_json::to_writer(&mut writer, config).ok()?;
    for stamp in crate::tls::certificate_file_stamps(&config.tls, certificate_dir) {
        for value in stamp {
            sha2::Digest::update(&mut writer.0, value.to_le_bytes());
        }
    }
    Some(sha2::Digest::finalize(writer.0).into())
}
