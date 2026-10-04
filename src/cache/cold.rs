impl Cache {
    fn cold_root_for(&self, settings: &Settings) -> Option<PathBuf> {
        settings
            .cold_enabled
            .then(|| {
                self.data_root
                    .as_ref()
                    .map(|root| root.join(&settings.cold_path))
            })
            .flatten()
    }
    fn load_cold_startup(&self) {
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(root) = self.cold_root_for(&settings) else {
            return;
        };
        let revision = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision;
        let Ok(read_dir) = std::fs::read_dir(&root) else {
            return;
        };

        // v0.21 intentionally does not migrate the legacy flat cold-cache layout.
        // Remove only known cache artifacts from the old root and rebuild naturally.
        let mut shard_dirs = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            if path.is_file() {
                let extension = path
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or_default();
                if matches!(extension, "json" | "body" | "tmp") {
                    let _ = std::fs::remove_file(path);
                }
                continue;
            }
            let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
                shard_dirs.push(path);
            }
        }

        let mut loaded = Vec::new();
        for shard in shard_dirs {
            let Some(shard_name) = shard.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            let Ok(items) = std::fs::read_dir(&shard) else {
                continue;
            };
            for item in items.flatten() {
                let path = item.path();
                if path.extension().and_then(|v| v.to_str()) != Some("json") {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let Ok(file) = serde_json::from_slice::<ColdFile>(&bytes) else {
                    self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let body_path = shard.join(&file.body_file);
                if file.format != COLD_FORMAT_VERSION || file.revision != revision {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_file(&body_path);
                    continue;
                }
                let Some(key) = parse_key_hex(&file.key) else {
                    continue;
                };
                if !file.key[..2].eq_ignore_ascii_case(shard_name) {
                    continue;
                }
                let Some(base_key) = parse_key_hex(&file.base_key) else {
                    continue;
                };
                let mut vary = file.vary.clone();
                if vary.len() > 64
                    || vary
                        .iter()
                        .any(|name| name.parse::<http::HeaderName>().is_err())
                {
                    continue;
                }
                vary.sort();
                vary.dedup();
                if path.file_stem().and_then(|v| v.to_str()) != Some(file.key.as_str()) {
                    continue;
                }
                let Some(headers) = pairs_to_headers(&file.headers) else {
                    continue;
                };
                if body_path.parent() != Some(shard.as_path()) {
                    continue;
                }
                let Ok(body_meta) = std::fs::metadata(&body_path) else {
                    continue;
                };
                if body_meta.len() != file.body_bytes as u64
                    || file.body_sha256.len() != 64
                    || !file.body_sha256.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    continue;
                }
                let origin_etag = file
                    .origin_etag
                    .as_deref()
                    .and_then(|v| HeaderValue::from_str(v).ok());
                let origin_last_modified = file
                    .origin_last_modified
                    .as_deref()
                    .and_then(|v| HeaderValue::from_str(v).ok());
                let stored_at = system_time_ms(file.stored_at_ms);
                let current_age = file
                    .age_at_store_seconds
                    .saturating_add(stored_at.elapsed().unwrap_or_default().as_secs());
                if current_age
                    >= retention_deadline(
                        file.ttl,
                        file.stale_while_revalidate,
                        file.stale_if_error,
                        origin_etag.is_some() || origin_last_modified.is_some(),
                    )
                {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_file(&body_path);
                    continue;
                }
                loaded.push(ColdEntry {
                    key,
                    base_key,
                    vary,
                    revision,
                    scope: file.scope,
                    scheme: file.scheme,
                    authority: if file.authority.is_empty() {
                        file.domain.clone()
                    } else {
                        file.authority
                    },
                    domain: file.domain,
                    path: file.path.clone(),
                    target: if file.target.is_empty() {
                        file.path
                    } else {
                        file.target
                    },
                    tags: file.tags,
                    created_at: if file.created_at_ms == 0 {
                        stored_at
                    } else {
                        system_time_ms(file.created_at_ms)
                    },
                    headers,
                    body_path,
                    meta_path: path,
                    body_bytes: file.body_bytes,
                    body_sha256: file.body_sha256,
                    disk_bytes: body_meta.len().saturating_add(bytes.len() as u64),
                    stored_at,
                    last_access: if file.last_access_ms == 0 {
                        stored_at
                    } else {
                        system_time_ms(file.last_access_ms)
                    },
                    age_at_store_seconds: file.age_at_store_seconds,
                    resident_age_at_store_seconds: file.resident_age_at_store_seconds,
                    ttl: file.ttl,
                    stale_while_revalidate: file.stale_while_revalidate,
                    stale_if_error: file.stale_if_error,
                    must_revalidate: file.must_revalidate,
                    proxy_revalidate: file.proxy_revalidate,
                    origin_etag,
                    origin_last_modified,
                    hits: file.hits,
                    transformed: file.transformed,
                    sequence: 0,
                    generation: 0,
                    skip_compression: file.skip_compression,
                    requires_revalidation: file.requires_revalidation,
                    pinned_reads: 0,
                });
            }
        }
        loaded.sort_by_key(|entry| entry.last_access);
        let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
        for mut entry in loaded {
            for key in incompatible_cold_variants(&cold, &entry.base_key, &entry.vary) {
                if let Some(old) = cold.remove(&key) {
                    let _ = std::fs::remove_file(old.meta_path);
                    let _ = std::fs::remove_file(old.body_path);
                }
            }
            while cold.entries.len() >= settings.cold_max_entries
                || cold.bytes.saturating_add(entry.disk_bytes) > settings.cold_max_bytes
            {
                let Some((_, key)) = cold.lru.first_key_value().map(|(seq, key)| (*seq, *key))
                else {
                    break;
                };
                if let Some(old) = cold.remove(&key) {
                    let _ = std::fs::remove_file(old.meta_path);
                    let _ = std::fs::remove_file(old.body_path);
                }
            }
            entry.sequence = cold.next_sequence();
            entry.generation = entry.sequence;
            cold.bytes = cold.bytes.saturating_add(entry.disk_bytes);
            cold.lru.insert(entry.sequence, entry.key);
            cold.index_variant(entry.base_key, entry.key);
            cold.entries.insert(entry.key, entry);
        }
    }
    async fn handle_cold_command(&self, command: ColdCommand) {
        match command {
            ColdCommand::Store(draft) => {
                let bytes = draft.entry.cost as u64;
                self.cold_queue_items.fetch_sub(1, Ordering::Relaxed);
                self.cold_queue_bytes.fetch_sub(bytes, Ordering::Relaxed);
                self.persist_cold(draft).await;
            }
            ColdCommand::Delete(paths) => {
                for path in paths {
                    let _ = tokio::fs::remove_file(path).await;
                }
            }
            ColdCommand::PurgeDirectory(path) => {
                if let Err(error) = tokio::fs::remove_dir_all(&path).await {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }
    async fn cold_worker(
        weak: std::sync::Weak<Self>,
        mut rx: mpsc::Receiver<ColdCommand>,
        shutdown: CancellationToken,
    ) {
        loop {
            let command = tokio::select! {
                _ = shutdown.cancelled() => {
                    // The listener shutdown token is shared with the cache. Drain
                    // already accepted demotions before exiting so a restart does
                    // not discard buffers that were already handed to cold storage.
                    rx.close();
                    while let Ok(command) = rx.try_recv() {
                        let Some(cache) = weak.upgrade() else { return; };
                        cache.handle_cold_command(command).await;
                    }
                    break;
                },
                command = rx.recv() => command,
            };
            let Some(command) = command else {
                break;
            };
            let Some(cache) = weak.upgrade() else {
                break;
            };
            cache.handle_cold_command(command).await;
        }
    }
    async fn persist_cold(&self, draft: ColdDraft) {
        let bytes = draft.entry.cost as u64;
        self.cold_write_bytes_active
            .fetch_add(bytes, Ordering::Relaxed);
        self.persist_cold_inner(draft).await;
        self.cold_write_bytes_active
            .fetch_sub(bytes, Ordering::Relaxed);
        self.cold_gc_pass().await;
        // The draft body is out of scope before trimming. `Bytes` has released its
        // reference and glibc is explicitly asked to return releasable pages.
        release_allocator_memory();
    }
    async fn persist_cold_inner(&self, draft: ColdDraft) {
        let current = {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            store.revision == draft.revision
                && store.generation == draft.generation
                && !store.entries.contains_key(&draft.key)
                && incompatible_hot_variants(&store, &draft.entry.base_key, &draft.entry.vary)
                    .is_empty()
                && store
                    .scope_generations
                    .get(&draft.entry.scope)
                    .copied()
                    .unwrap_or(0)
                    == draft.scope_generation
                && store
                    .key_generations
                    .get(&draft.entry.base_key)
                    .copied()
                    .unwrap_or(0)
                    == draft.key_generation
        };
        if !current {
            return;
        }
        let Some(headers) = cold_header_pairs(&draft.entry.headers) else {
            self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !settings.cold_enabled || self.cold_root_for(&settings).as_ref() != Some(&draft.root) {
            return;
        }
        let key = key_hex(&draft.key);
        let body_name = format!("{key}.body");
        let (body_path, meta_path, body_tmp, meta_tmp) = cold_paths(&draft.root, &draft.key);
        let Some(shard) = body_path.parent() else {
            return;
        };
        if tokio::fs::create_dir_all(shard).await.is_err() {
            self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let age_at_store = draft
            .entry
            .initial_age
            .saturating_add(draft.entry.received.elapsed())
            .as_secs();
        let resident_age_at_store = hot_resident_age(&draft.entry).as_secs();
        let file = ColdFile {
            format: COLD_FORMAT_VERSION,
            key: key.clone(),
            base_key: key_hex(&draft.entry.base_key),
            vary: draft.entry.vary.clone(),
            revision: draft.revision,
            scope: draft.entry.scope.clone(),
            scheme: draft.entry.scheme.clone(),
            authority: draft.entry.authority.clone(),
            domain: draft.entry.domain.clone(),
            path: draft.entry.path.clone(),
            target: draft.entry.target.clone(),
            tags: draft.entry.tags.clone(),
            created_at_ms: draft
                .entry
                .created_at
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64,
            headers,
            body_file: body_name,
            body_bytes: draft.entry.body.len(),
            body_sha256: body_sha256(&draft.entry.body),
            stored_at_ms: now_ms(),
            age_at_store_seconds: age_at_store,
            resident_age_at_store_seconds: resident_age_at_store,
            ttl: draft.entry.ttl,
            stale_while_revalidate: draft.entry.stale_while_revalidate,
            stale_if_error: draft.entry.stale_if_error,
            must_revalidate: draft.entry.must_revalidate,
            proxy_revalidate: draft.entry.proxy_revalidate,
            origin_etag: draft
                .entry
                .origin_etag
                .as_ref()
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            origin_last_modified: draft
                .entry
                .origin_last_modified
                .as_ref()
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            last_access_ms: now_ms(),
            hits: draft.entry.hits,
            transformed: draft.entry.transformed,
            skip_compression: draft.entry.skip_compression,
            requires_revalidation: draft.entry.requires_revalidation,
        };
        let Ok(metadata) = serde_json::to_vec_pretty(&file) else {
            self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let write_ok = tokio::fs::write(&body_tmp, &draft.entry.body).await.is_ok()
            && tokio::fs::write(&meta_tmp, &metadata).await.is_ok()
            && tokio::fs::rename(&body_tmp, &body_path).await.is_ok()
            && tokio::fs::rename(&meta_tmp, &meta_path).await.is_ok();
        if !write_ok {
            let _ = tokio::fs::remove_file(&body_tmp).await;
            let _ = tokio::fs::remove_file(&meta_tmp).await;
            self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let still_current = {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            store.revision == draft.revision
                && store.generation == draft.generation
                && !store.entries.contains_key(&draft.key)
                && incompatible_hot_variants(&store, &draft.entry.base_key, &draft.entry.vary)
                    .is_empty()
                && store
                    .scope_generations
                    .get(&draft.entry.scope)
                    .copied()
                    .unwrap_or(0)
                    == draft.scope_generation
                && store
                    .key_generations
                    .get(&draft.entry.base_key)
                    .copied()
                    .unwrap_or(0)
                    == draft.key_generation
        };
        if !still_current {
            let _ = tokio::fs::remove_file(&body_path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
            return;
        }
        let disk_bytes = draft.entry.body.len() as u64 + metadata.len() as u64;
        let mut delete = Vec::new();
        {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            for key in incompatible_cold_variants(&cold, &draft.entry.base_key, &draft.entry.vary) {
                if let Some(old) = cold.remove(&key) {
                    delete.extend([old.meta_path, old.body_path]);
                }
            }
            if let Some(old) = cold.remove(&draft.key) {
                if old.meta_path != meta_path {
                    delete.push(old.meta_path);
                }
                if old.body_path != body_path {
                    delete.push(old.body_path);
                }
            }
            while cold.entries.len() >= settings.cold_max_entries
                || cold.bytes.saturating_add(disk_bytes) > settings.cold_max_bytes
            {
                let Some((_, key)) = cold.lru.first_key_value().map(|(seq, key)| (*seq, *key))
                else {
                    break;
                };
                if let Some(old) = cold.remove(&key) {
                    delete.extend([old.meta_path, old.body_path]);
                    self.counters.cold_evictions.fetch_add(1, Ordering::Relaxed);
                }
            }
            if disk_bytes > settings.cold_max_bytes {
                delete.extend([meta_path.clone(), body_path.clone()]);
            } else {
                let sequence = cold.next_sequence();
                let entry = ColdEntry {
                    key: draft.key,
                    base_key: draft.entry.base_key,
                    vary: draft.entry.vary,
                    revision: draft.revision,
                    scope: draft.entry.scope,
                    scheme: draft.entry.scheme,
                    authority: draft.entry.authority,
                    domain: draft.entry.domain,
                    path: draft.entry.path,
                    target: draft.entry.target,
                    tags: draft.entry.tags,
                    created_at: draft.entry.created_at,
                    headers: draft.entry.headers,
                    body_path: body_path.clone(),
                    meta_path: meta_path.clone(),
                    body_bytes: draft.entry.body.len(),
                    body_sha256: file.body_sha256,
                    disk_bytes,
                    stored_at: SystemTime::now(),
                    age_at_store_seconds: age_at_store,
                    resident_age_at_store_seconds: resident_age_at_store,
                    ttl: draft.entry.ttl,
                    stale_while_revalidate: draft.entry.stale_while_revalidate,
                    stale_if_error: draft.entry.stale_if_error,
                    must_revalidate: draft.entry.must_revalidate,
                    proxy_revalidate: draft.entry.proxy_revalidate,
                    origin_etag: draft.entry.origin_etag,
                    origin_last_modified: draft.entry.origin_last_modified,
                    last_access: SystemTime::now(),
                    hits: draft.entry.hits,
                    transformed: draft.entry.transformed,
                    sequence,
                    generation: sequence,
                    skip_compression: draft.entry.skip_compression,
                    requires_revalidation: draft.entry.requires_revalidation,
                    pinned_reads: 0,
                };
                cold.bytes = cold.bytes.saturating_add(disk_bytes);
                cold.lru.insert(sequence, draft.key);
                cold.index_variant(entry.base_key, draft.key);
                cold.entries.insert(draft.key, entry);
                self.counters.hot_demotions.fetch_add(1, Ordering::Relaxed);
            }
        }
        for path in delete {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    fn enqueue_demotion(
        &self,
        key: Key,
        entry: Entry,
        revision: u64,
        generation: u64,
        scope_generation: u64,
        key_generation: u64,
    ) -> bool {
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(root) = self.cold_root_for(&settings) else {
            return false;
        };
        let Some(tx) = &self.cold_tx else {
            return false;
        };
        let queued_bytes = entry.cost as u64;
        let queue_limit = u64::try_from(settings.cold_queue_max_bytes).unwrap_or(u64::MAX);
        loop {
            let current = self.cold_queue_bytes.load(Ordering::Relaxed);
            let Some(next) = current.checked_add(queued_bytes) else {
                self.counters
                    .cold_queue_dropped
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            };
            if next > queue_limit {
                self.counters
                    .cold_queue_dropped
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
            if self
                .cold_queue_bytes
                .compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                break;
            }
        }
        let Some(memory_lease) = self.try_reserve_transient(entry.cost, &settings) else {
            self.cold_queue_bytes
                .fetch_sub(queued_bytes, Ordering::Relaxed);
            self.counters
                .cold_queue_dropped
                .fetch_add(1, Ordering::Relaxed);
            return false;
        };
        self.cold_queue_items.fetch_add(1, Ordering::Relaxed);
        if tx
            .try_send(ColdCommand::Store(ColdDraft {
                key,
                revision,
                generation,
                scope_generation,
                key_generation,
                entry,
                root,
                _memory_lease: memory_lease,
            }))
            .is_err()
        {
            self.cold_queue_items.fetch_sub(1, Ordering::Relaxed);
            self.cold_queue_bytes
                .fetch_sub(queued_bytes, Ordering::Relaxed);
            self.counters
                .cold_queue_dropped
                .fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }
    fn demote_idle(&self) {
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !settings.cold_enabled
            || (!settings.cold_on_idle && !settings.cold_on_age)
            || self.cold_root_for(&settings).is_none()
        {
            return;
        }
        let available = self.cold_tx.as_ref().map(|tx| tx.capacity()).unwrap_or(0);
        if available == 0 {
            return;
        }
        let idle_cutoff = Duration::from_secs(settings.cold_after_seconds);
        let age_cutoff = Duration::from_secs(settings.cold_max_hot_seconds);
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let revision = store.revision;
        let generation = store.generation;
        let keys: Vec<_> = store
            .entries
            .iter()
            .filter(|(_, entry)| {
                (settings.cold_on_idle && entry.last_access.elapsed() >= idle_cutoff)
                    || (settings.cold_on_age && entry.resident_since.elapsed() >= age_cutoff)
            })
            .map(|(key, _)| *key)
            .take(available)
            .collect();
        for key in keys {
            let Some(entry) = store.remove(&key) else {
                continue;
            };
            let scope_generation = store
                .scope_generations
                .get(&entry.scope)
                .copied()
                .unwrap_or(0);
            let key_generation = store
                .key_generations
                .get(&entry.base_key)
                .copied()
                .unwrap_or(0);
            if !self.enqueue_demotion(
                key,
                entry,
                revision,
                generation,
                scope_generation,
                key_generation,
            ) {
                self.counters.evictions.fetch_add(1, Ordering::Relaxed);
            }
        }
        drop(store);
        release_allocator_memory();
    }
    /// Best-effort graceful shutdown handoff from RAM to the persistent cold
    /// tier. The cold worker shares the process shutdown token, so this path
    /// writes directly instead of depending on the background queue.
    async fn flush_hot_to_cold_inner(&self, force_shutdown_policy: bool) -> usize {
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(root) = self.cold_root_for(&settings) else {
            return 0;
        };
        if !force_shutdown_policy && !settings.cold_on_shutdown {
            return 0;
        }
        let mut moved = 0usize;
        loop {
            let draft = {
                let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                let revision = store.revision;
                let generation = store.generation;
                let Some((_, key)) = store.lru.first_key_value().map(|(seq, key)| (*seq, *key))
                else {
                    break;
                };
                let Some(entry) = store.remove(&key) else {
                    continue;
                };
                let scope_generation = store
                    .scope_generations
                    .get(&entry.scope)
                    .copied()
                    .unwrap_or(0);
                let key_generation = store
                    .key_generations
                    .get(&entry.base_key)
                    .copied()
                    .unwrap_or(0);
                let bytes = entry.cost;
                let memory_lease =
                    self.try_reserve_transient(bytes, &settings)
                        .unwrap_or_else(|| {
                            let bytes = bytes as u64;
                            self.transient_bytes_active
                                .fetch_add(bytes, Ordering::Relaxed);
                            TransientLease {
                                _inner: Arc::new(TransientLeaseInner {
                                    counter: self.transient_bytes_active.clone(),
                                    bytes,
                                }),
                            }
                        });
                ColdDraft {
                    key,
                    revision,
                    generation,
                    scope_generation,
                    key_generation,
                    entry,
                    root: root.clone(),
                    _memory_lease: memory_lease,
                }
            };
            self.persist_cold_inner(draft).await;
            moved += 1;
        }
        release_allocator_memory();
        moved
    }
    pub async fn flush_hot_to_cold(&self) -> usize {
        self.flush_hot_to_cold_inner(false).await
    }
    /// Managed software updates explicitly request a hot-to-cold handoff. The
    /// cold tier must still be enabled, but the ordinary cold_on_shutdown toggle
    /// does not disable update preservation.
    pub async fn flush_hot_to_cold_for_update(&self) -> usize {
        self.flush_hot_to_cold_inner(true).await
    }
    async fn sweep_cold(&self) {
        const BATCH: usize = 256;
        let mut after_sequence = 0u64;
        loop {
            let batch: Vec<_> = {
                let cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
                cold.lru
                    .range((
                        std::ops::Bound::Excluded(after_sequence),
                        std::ops::Bound::Unbounded,
                    ))
                    .take(BATCH)
                    .map(|(sequence, key)| (*sequence, *key))
                    .collect()
            };
            if batch.is_empty() {
                break;
            }
            after_sequence = batch.last().map(|value| value.0).unwrap_or(after_sequence);
            let mut delete = Vec::new();
            let mut expired = 0u64;
            {
                let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
                for (_, key) in &batch {
                    let should_remove = cold.entries.get(key).is_some_and(|entry| {
                        entry.pinned_reads == 0
                            && cold_age(entry)
                                >= retention_deadline(
                                    entry.ttl,
                                    entry.stale_while_revalidate,
                                    entry.stale_if_error,
                                    entry.origin_etag.is_some()
                                        || entry.origin_last_modified.is_some(),
                                )
                    });
                    if should_remove {
                        if let Some(entry) = cold.remove(key) {
                            delete.extend([entry.meta_path, entry.body_path]);
                            expired = expired.saturating_add(1);
                        }
                    }
                }
            }
            if expired > 0 {
                self.counters.expired.fetch_add(expired, Ordering::Relaxed);
            }
            self.enqueue_cold_delete(delete);
            tokio::task::yield_now().await;
        }
    }

    fn enqueue_cold_delete(&self, mut paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if let Some(tx) = &self.cold_tx {
            match tx.try_send(ColdCommand::Delete(paths)) {
                Ok(()) => return,
                Err(error) => {
                    paths = match error.into_inner() {
                        ColdCommand::Delete(paths) => paths,
                        _ => unreachable!("enqueue_cold_delete only sends delete commands"),
                    };
                }
            }
        }
        // Do not create an unbounded number of detached delete tasks when the
        // writer queue is saturated. A tiny fallback pool absorbs short bursts;
        // sustained saturation falls back to synchronous removal so stale files
        // cannot be resurrected on restart at the cost of bounded backpressure.
        if let Ok(permit) = self.cold_delete_fallbacks.clone().try_acquire_owned() {
            tokio::spawn(async move {
                let _permit = permit;
                for path in paths {
                    let _ = tokio::fs::remove_file(path).await;
                }
            });
        } else {
            for path in paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    async fn remove_cold_candidates(
        &self,
        request: Option<&ColdCleanupRequest>,
        target_bytes: Option<u64>,
        target_entries: Option<usize>,
        max_delete: usize,
    ) -> ColdCleanupResult {
        const SNAPSHOT_BATCH: usize = 256;
        const DELETE_BATCH: usize = 32;

        let requested_limit = request
            .and_then(|value| value.oldest)
            .unwrap_or(max_delete)
            .min(max_delete);
        let manual = request.is_some();
        let now = SystemTime::now();
        let mut candidates = BinaryHeap::with_capacity(requested_limit.saturating_add(1));
        let mut after_sequence = 0u64;

        // Copy candidate metadata in bounded chunks. Request-path lookups only
        // contend with this mutex for a small snapshot, never for sorting or I/O.
        loop {
            let batch: Vec<_> = {
                let cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
                cold.lru
                    .range((
                        std::ops::Bound::Excluded(after_sequence),
                        std::ops::Bound::Unbounded,
                    ))
                    .take(SNAPSHOT_BATCH)
                    .filter_map(|(sequence, key)| {
                        cold.entries.get(key).map(|entry| {
                            (
                                *sequence,
                                *key,
                                entry.hits,
                                entry.last_access,
                                entry.stored_at,
                            )
                        })
                    })
                    .collect()
            };
            if batch.is_empty() {
                break;
            }
            after_sequence = batch.last().map(|value| value.0).unwrap_or(after_sequence);
            for (sequence, key, hits, last_access, stored_at) in batch {
                let matches = request.is_none_or(|request| {
                    (!request.hits_zero || hits == 0)
                        && request.unused_for_seconds.is_none_or(|seconds| {
                            now.duration_since(last_access)
                                .unwrap_or_default()
                                .as_secs()
                                >= seconds
                        })
                });
                if matches {
                    let priority = if manual {
                        CleanupPriority::Manual(stored_at, last_access, hits)
                    } else {
                        CleanupPriority::Automatic(hits, last_access, stored_at)
                    };
                    let candidate = CleanupCandidate {
                        priority,
                        sequence,
                        key,
                    };
                    if candidates.len() < requested_limit {
                        candidates.push(candidate);
                    } else if candidates
                        .peek()
                        .is_some_and(|worst| candidate.cmp(worst).is_lt())
                    {
                        candidates.pop();
                        candidates.push(candidate);
                    }
                }
            }
            tokio::task::yield_now().await;
        }

        let mut candidates = candidates.into_vec();
        candidates.sort_unstable();
        let mut result = ColdCleanupResult::default();
        let mut delete = Vec::new();

        for chunk in candidates.chunks(DELETE_BATCH) {
            if result.removed_entries >= requested_limit {
                break;
            }
            {
                let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
                for candidate in chunk {
                    if result.removed_entries >= requested_limit {
                        break;
                    }
                    if let Some(target) = target_bytes {
                        if cold.bytes <= target
                            && target_entries.is_none_or(|entries| cold.entries.len() <= entries)
                        {
                            break;
                        }
                    } else if let Some(entries) = target_entries {
                        if cold.entries.len() <= entries {
                            break;
                        }
                    }
                    if !cold.entries.get(&candidate.key).is_some_and(|entry| {
                        entry.sequence == candidate.sequence && entry.pinned_reads == 0
                    }) {
                        continue;
                    }
                    if let Some(entry) = cold.remove(&candidate.key) {
                        result.removed_entries += 1;
                        result.freed_bytes = result.freed_bytes.saturating_add(entry.disk_bytes);
                        delete.extend([entry.meta_path, entry.body_path]);
                    }
                }
            }
            // Keep pending deletion metadata bounded to one selection batch; a
            // 10k-entry manual cleanup must not build one large Vec<PathBuf>.
            self.enqueue_cold_delete(std::mem::take(&mut delete));
            tokio::task::yield_now().await;
        }

        if result.removed_entries > 0 {
            self.counters
                .cold_evictions
                .fetch_add(result.removed_entries as u64, Ordering::Relaxed);
        }
        result
    }

    async fn cold_gc_pass(&self) -> ColdCleanupResult {
        let Ok(_cleanup_slot) = self.cleanup_slots.clone().try_acquire_owned() else {
            return ColdCleanupResult::default();
        };
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !settings.cold_enabled {
            return ColdCleanupResult::default();
        }
        let (bytes, entries) = {
            let cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            (cold.bytes, cold.entries.len())
        };
        let high_bytes = settings.cold_max_bytes.saturating_mul(90) / 100;
        let target_bytes = settings.cold_max_bytes.saturating_mul(80) / 100;
        let high_entries = settings
            .cold_max_entries
            .saturating_mul(90)
            .saturating_add(99)
            / 100;
        let target_entries = settings.cold_max_entries.saturating_mul(80) / 100;
        if bytes < high_bytes && entries < high_entries {
            return ColdCleanupResult::default();
        }
        self.remove_cold_candidates(
            None,
            Some(target_bytes),
            Some(target_entries),
            settings.cold_gc_max_delete,
        )
        .await
    }

    pub fn start_cold_cleanup(
        self: &Arc<Self>,
        request: ColdCleanupRequest,
    ) -> Result<ColdCleanupJob> {
        request.validate()?;
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        ensure!(settings.cold_enabled, "cold cache is disabled");
        let cleanup_slot = self
            .cleanup_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow::anyhow!("cold cache cleanup is already running"))?;
        let id = self
            .cleanup_sequence
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let job = ColdCleanupJob {
            id,
            status: "queued",
            removed_entries: 0,
            freed_bytes: 0,
            error: None,
        };
        {
            let mut jobs = self.cleanup_jobs.lock().unwrap_or_else(|e| e.into_inner());
            if jobs.len() >= 64 {
                let mut ids: Vec<_> = jobs.keys().copied().collect();
                ids.sort_unstable();
                for old in ids.into_iter().take(jobs.len().saturating_sub(63)) {
                    jobs.remove(&old);
                }
            }
            jobs.insert(id, job.clone());
        }
        let cache = self.clone();
        tokio::spawn(async move {
            let _cleanup_slot = cleanup_slot;
            {
                let mut jobs = cache.cleanup_jobs.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = jobs.get_mut(&id) {
                    job.status = "running";
                }
            }
            let settings = cache
                .tier_settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let result = cache
                .remove_cold_candidates(Some(&request), None, None, settings.cold_gc_max_delete)
                .await;
            let mut jobs = cache.cleanup_jobs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = jobs.get_mut(&id) {
                job.status = "done";
                job.removed_entries = result.removed_entries;
                job.freed_bytes = result.freed_bytes;
            }
        });
        Ok(job)
    }

    pub fn cold_cleanup_job(&self, id: u64) -> Option<ColdCleanupJob> {
        self.cleanup_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
    }
    fn take_cold(&self, key: &Key) -> Option<ColdEntry> {
        self.cold
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key)
    }
    fn delete_cold_entry(&self, entry: ColdEntry) {
        if let Some(tx) = &self.cold_tx {
            let _ = tx.try_send(ColdCommand::Delete(vec![entry.meta_path, entry.body_path]));
        }
    }
}
