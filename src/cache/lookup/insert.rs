impl Cache {
    fn insert(&self, ticket: Ticket, entry: Entry, settings: &Settings) -> bool {
        self.insert_inner(ticket, entry, settings, true)
    }
    fn insert_inner(
        &self,
        ticket: Ticket,
        mut entry: Entry,
        settings: &Settings,
        count_stored: bool,
    ) -> bool {
        entry.base_key = ticket.key;
        let storage_key = variant_key(&ticket.key, &entry.vary, &ticket.request_headers);
        let vary_schema = entry.vary.clone();
        if self.entry_banned_before_insert(&storage_key, &entry) {
            self.counters.ban_matches.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        if entry.cost > settings.max_bytes
            || (!entry.requires_revalidation
                && entry
                    .initial_age
                    .saturating_add(entry.received.elapsed())
                    .as_secs()
                    >= retention_deadline(
                        entry.ttl,
                        entry.stale_while_revalidate,
                        entry.stale_if_error,
                        entry.origin_etag.is_some() || entry.origin_last_modified.is_some(),
                    ))
        {
            return false;
        }
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if store.revision != ticket.revision
            || store.generation != ticket.generation
            || store
                .scope_generations
                .get(&ticket.scope)
                .copied()
                .unwrap_or(0)
                != ticket.scope_generation
            || store.key_generations.get(&ticket.key).copied().unwrap_or(0) != ticket.key_generation
        {
            return false;
        }
        // Do not keep objects for incompatible Vary schemas under the same
        // Varnish-style host+URL hash. A newer representation policy replaces
        // the older schema while preserving sibling values of the same Vary set.
        for key in incompatible_hot_variants(&store, &ticket.key, &vary_schema) {
            store.remove(&key);
        }
        store.remove(&storage_key);
        self.counters
            .expired
            .fetch_add(store.sweep() as u64, Ordering::Relaxed);
        let revision = store.revision;
        let generation = store.generation;
        let mut released_hot = false;
        let mut removed = 0usize;
        while store.entries.len() >= settings.max_entries
            || store.bytes.saturating_add(entry.cost) > settings.max_bytes
        {
            if removed >= settings.hot_eviction_max_objects {
                self.counters
                    .hot_eviction_limited
                    .fetch_add(1, Ordering::Relaxed);
                break;
            }
            let Some((_, key)) = store.lru.first_key_value().map(|(seq, key)| (*seq, *key)) else {
                break;
            };
            if let Some(old) = store.remove(&key) {
                removed = removed.saturating_add(1);
                released_hot = true;
                let scope_generation = store
                    .scope_generations
                    .get(&old.scope)
                    .copied()
                    .unwrap_or(0);
                let key_generation = store
                    .key_generations
                    .get(&old.base_key)
                    .copied()
                    .unwrap_or(0);
                if !(settings.cold_enabled
                    && settings.cold_on_lru
                    && self.enqueue_demotion(
                        key,
                        old,
                        revision,
                        generation,
                        scope_generation,
                        key_generation,
                    ))
                {
                    self.counters.evictions.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        if store.entries.len() >= settings.max_entries
            || store.bytes.saturating_add(entry.cost) > settings.max_bytes
        {
            self.counters
                .memory_pressure_rejections
                .fetch_add(1, Ordering::Relaxed);
            drop(store);
            if released_hot {
                release_allocator_memory();
            }
            return false;
        }
        if count_stored {
            if let Some(c) = store.domain(&entry.scope, &entry.domain) {
                c.stored += 1;
            }
        }
        entry.last_access = Instant::now();
        entry.sequence = store.next_sequence();
        store.bytes = store.bytes.saturating_add(entry.cost);
        store.logical_bytes = store.logical_bytes.saturating_add(entry.body.len());
        store.lru.insert(entry.sequence, storage_key);
        store.index_variant(entry.base_key, storage_key);
        store.entries.insert(storage_key, entry);
        drop(store);
        if released_hot {
            release_allocator_memory();
        }
        let mut cold_delete = Vec::new();
        {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            for key in incompatible_cold_variants(&cold, &ticket.key, &vary_schema) {
                if let Some(old) = cold.remove(&key) {
                    cold_delete.push(old);
                }
            }
            if let Some(old) = cold.remove(&storage_key) {
                cold_delete.push(old);
            }
        }
        for old in cold_delete {
            self.delete_cold_entry(old);
        }
        if count_stored {
            self.counters.stored.fetch_add(1, Ordering::Relaxed);
        }
        true
    }
}
