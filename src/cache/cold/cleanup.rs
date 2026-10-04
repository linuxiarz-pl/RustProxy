impl Cache {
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
                    .range((std::ops::Bound::Excluded(after_sequence), std::ops::Bound::Unbounded))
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
                    if !cold
                        .entries
                        .get(&candidate.key)
                        .is_some_and(|entry| entry.sequence == candidate.sequence && entry.pinned_reads == 0)
                    {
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
        let id = self.cleanup_sequence.fetch_add(1, Ordering::Relaxed).saturating_add(1);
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
                .remove_cold_candidates(
                    Some(&request),
                    None,
                    None,
                    settings.cold_gc_max_delete,
                )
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
