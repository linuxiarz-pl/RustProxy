impl Cache {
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
        let scope_revision = self.scope_revisions
            .lock().unwrap_or_else(|e| e.into_inner())
            .get(&entry.scope).copied().unwrap_or(0);
        self.cold_queue_items.fetch_add(1, Ordering::Relaxed);
        if tx
            .try_send(ColdCommand::Store(ColdDraft {
                key,
                revision,
                scope_revision,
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
                let scope_revision = self.scope_revisions
                    .lock().unwrap_or_else(|e| e.into_inner())
                    .get(&entry.scope).copied().unwrap_or(0);
                ColdDraft {
                    key,
                    revision,
                    scope_revision,
                    generation,
                    scope_generation,
                    key_generation,
                    entry,
                    root: root.clone(),
                    _memory_lease: memory_lease,
                }
            };
            if self.persist_cold_inner(draft).await {
                moved += 1;
            }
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
                                    entry.has_validator,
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
}
