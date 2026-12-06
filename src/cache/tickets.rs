impl Cache {
    pub fn ticket(
        &self,
        revision: u64,
        scheme: &str,
        authority: &str,
        route: &str,
        target: &str,
        headers: &HeaderMap,
    ) -> Option<Ticket> {
        self.ticket_scoped(revision, "", scheme, authority, route, target, headers)
    }
    pub fn ticket_scoped(
        &self,
        revision: u64,
        scope: &str,
        scheme: &str,
        authority: &str,
        _route: &str,
        target: &str,
        headers: &HeaderMap,
    ) -> Option<Ticket> {
        self.ticket_scoped_impl(
            None, revision, scope, scheme, authority, _route, target, headers,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ticket_scoped_for_config(
        &self,
        control_revision: u64,
        revision: u64,
        scope: &str,
        scheme: &str,
        authority: &str,
        route: &str,
        target: &str,
        headers: &HeaderMap,
    ) -> Option<Ticket> {
        self.ticket_scoped_impl(
            Some(control_revision),
            revision,
            scope,
            scheme,
            authority,
            route,
            target,
            headers,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ticket_scoped_for_config_variant(
        &self,
        control_revision: u64,
        revision: u64,
        scope: &str,
        scheme: &str,
        authority: &str,
        route: &str,
        target: &str,
        headers: &HeaderMap,
        variant: &str,
    ) -> Option<Ticket> {
        self.ticket_variant_impl(
            Some(control_revision),
            revision,
            scope,
            scheme,
            authority,
            route,
            target,
            headers,
            variant,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn ticket_scoped_impl(
        &self,
        expected_control_revision: Option<u64>,
        revision: u64,
        scope: &str,
        scheme: &str,
        authority: &str,
        route: &str,
        target: &str,
        headers: &HeaderMap,
    ) -> Option<Ticket> {
        self.ticket_variant_impl(
            expected_control_revision, revision, scope, scheme, authority, route, target, headers, "",
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn ticket_variant_impl(
        &self,
        expected_control_revision: Option<u64>,
        revision: u64,
        scope: &str,
        scheme: &str,
        authority: &str,
        _route: &str,
        target: &str,
        headers: &HeaderMap,
        variant: &str,
    ) -> Option<Ticket> {
        if target.len() > 8192 || scope.len() > 64 || variant.len() > 8192 {
            return None;
        }
        let domain = crate::config::request_host(authority)
            .unwrap_or_else(|_| authority.chars().take(253).collect());
        let hash_scheme = scheme.to_ascii_lowercase();
        let hash_authority = authority.to_ascii_lowercase();
        let mut digest = Sha256::new();
        let mut field = |value: &[u8]| {
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(value);
        };
        let revision_text = revision.to_string();
        for value in [
            revision_text.as_bytes(),
            scope.as_bytes(),
            hash_scheme.as_bytes(),
            hash_authority.as_bytes(),
            target.as_bytes(),
        ] {
            field(value);
        }
        if !variant.is_empty() {
            field(b"rule-variant");
            field(variant.as_bytes());
        }
        let key: Key = digest.finalize().into();
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        (store.revision == revision
            && expected_control_revision.is_none_or(|expected| expected == store.control_revision))
        .then_some(Ticket {
            scheme: hash_scheme,
            authority: hash_authority,
            domain,
            path: target
                .split('?')
                .next()
                .unwrap_or("/")
                .chars()
                .take(512)
                .collect(),
            target: target.to_owned(),
            key,
            request_headers: headers.clone(),
            freshness_headers: None,
            generation: store.generation,
            revision,
            scope: scope.to_owned(),
            scope_generation: store.scope_generations.get(scope).copied().unwrap_or(0),
            key_generation: store.key_generations.get(&key).copied().unwrap_or(0),
            created_at: SystemTime::now(),
        })
    }
    pub fn revalidation(&self, ticket: &Ticket) -> Option<Revalidation> {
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
            return None;
        }
        let storage_key = matching_hot_key(&store, ticket)?;
        if store
            .entries
            .get(&storage_key)
            .is_some_and(|entry| self.hot_entry_banned(&storage_key, entry))
        {
            store.remove(&storage_key);
            drop(store);
            release_allocator_memory();
            return None;
        }
        let entry = store.entries.get(&storage_key)?;
        let age = entry
            .initial_age
            .saturating_add(entry.received.elapsed())
            .as_secs();
        Some(Revalidation {
            headers: entry.headers.as_ref().clone(),
            body: entry.body.clone(),
            body_allocated: entry.body_allocated,
            _transient_leases: Vec::new(),
            hits: entry.hits,
            transformed: entry.transformed,
            storage_key,
            resident_age_at_lookup: hot_resident_age(entry),
            skip_compression: entry.skip_compression,
            reusable_without_validation: age < entry.ttl && !entry.requires_revalidation,
            age,
            ttl: entry.ttl,
            stale_if_error: entry.stale_if_error,
            must_revalidate: entry.must_revalidate,
            proxy_revalidate: entry.proxy_revalidate,
            origin_etag: entry.origin_etag.clone(),
            origin_last_modified: entry.origin_last_modified.clone(),
        })
    }
    async fn cold_revalidation(&self, ticket: &Ticket) -> Option<Revalidation> {
        if !self.ticket_current(ticket) {
            return None;
        }
        let banned = {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            matching_cold_key(&cold, ticket).and_then(|storage_key| {
                let banned = cold
                    .entries
                    .get(&storage_key)
                    .is_some_and(|entry| self.cold_entry_banned(&storage_key, entry));
                banned.then(|| cold.remove(&storage_key)).flatten()
            })
        };
        if let Some(entry) = banned {
            self.delete_cold_entry(entry);
            return None;
        }
        let (storage_key, entry) = {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            let storage_key = matching_cold_key(&cold, ticket)?;
            let old_sequence = {
                let entry = cold.entries.get(&storage_key)?;
                if entry.revision != ticket.revision || entry.scope != ticket.scope {
                    return None;
                }
                let age = cold_age(entry);
                if age
                    >= retention_deadline(
                        entry.ttl,
                        entry.stale_while_revalidate,
                        entry.stale_if_error,
                        entry.has_validator,
                    )
                {
                    return None;
                }
                entry.sequence
            };
            let sequence = cold.next_sequence();
            cold.lru.remove(&old_sequence);
            cold.lru.insert(sequence, storage_key);
            let entry = cold.entries.get_mut(&storage_key)?;
            entry.sequence = sequence;
            entry.last_access = SystemTime::now();
            entry.pinned_reads = entry.pinned_reads.saturating_add(1);
            (storage_key, entry.clone())
        };
        let _pin = ColdReadGuard {
            cache: self,
            key: storage_key,
            generation: entry.generation,
        };
        let Some(metadata) = read_cold_metadata(&storage_key, &entry).await else {
            self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
            if let Some(entry) = self.take_cold(&storage_key) {
                self.delete_cold_entry(entry);
            }
            return None;
        };
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if entry.body_bytes > settings.max_object_bytes {
            self.counters
                .memory_pressure_rejections
                .fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let read_lease = self.try_reserve_transient(entry.body_bytes, &settings)?;
        let _cold_read = ByteGaugeGuard::new(&self.cold_read_bytes_active, entry.body_bytes as u64);
        let body_vec = match tokio::fs::read(&entry.body_path).await {
            Ok(body) if cold_body_matches(&entry, &body) => body,
            _ => {
                self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
                if let Some(entry) = self.take_cold(&storage_key) {
                    self.delete_cold_entry(entry);
                }
                return None;
            }
        };
        let body_allocated = body_vec.capacity().max(body_vec.len());
        let extra = body_allocated.saturating_sub(entry.body_bytes);
        let extra_lease = if extra > 0 {
            Some(self.try_reserve_transient(extra, &settings)?)
        } else {
            None
        };
        let _cold_read_extra = extra_lease
            .as_ref()
            .map(|_| ByteGaugeGuard::new(&self.cold_read_bytes_active, extra as u64));
        let body = Bytes::from(body_vec);
        if !self.ticket_current(ticket) {
            return None;
        }
        let age = cold_age(&entry);
        let resident_age_at_lookup = Duration::from_secs(cold_resident_age(&entry));
        Some(Revalidation {
            headers: metadata.headers,
            body,
            body_allocated,
            _transient_leases: extra_lease
                .into_iter()
                .chain(std::iter::once(read_lease))
                .collect(),
            hits: entry.hits,
            transformed: entry.transformed,
            storage_key,
            resident_age_at_lookup,
            skip_compression: entry.skip_compression,
            reusable_without_validation: age < entry.ttl && !entry.requires_revalidation,
            age,
            ttl: entry.ttl,
            stale_if_error: entry.stale_if_error,
            must_revalidate: entry.must_revalidate,
            proxy_revalidate: entry.proxy_revalidate,
            origin_etag: metadata.origin_etag,
            origin_last_modified: metadata.origin_last_modified,
        })
    }
    pub async fn revalidation_tiered(&self, ticket: &Ticket) -> Option<Revalidation> {
        if let Some(cached) = self.revalidation(ticket) {
            return Some(cached);
        }
        self.cold_revalidation(ticket).await
    }
    pub fn stale_if_error_hit(&self, cached: &Revalidation) -> Option<Hit> {
        if !cached.can_stale_if_error() {
            return None;
        }
        let hits = cached.hits.saturating_add(1);
        let mut headers = cached.headers.clone();
        headers.insert(::http::header::AGE, crate::headers::header_value(&cached.age.to_string()).ok()?);
        headers.append(::http::header::WARNING,
            HeaderValue::from_static("110 RustProxy \"Response is stale\""),
        );
        let response = cached.response(headers);
        let touched_hot = {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = store.entries.get_mut(&cached.storage_key) {
                entry.hits = hits;
                entry.last_access = Instant::now();
                true
            } else {
                false
            }
        };
        if !touched_hot {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut entry) = cold.remove(&cached.storage_key) {
                entry.hits = hits;
                entry.last_access = SystemTime::now();
                entry.sequence = cold.next_sequence();
                cold.bytes = cold.bytes.saturating_add(entry.disk_bytes);
                cold.lru.insert(entry.sequence, cached.storage_key);
                cold.index_variant(entry.base_key, cached.storage_key);
                cold.entries.insert(cached.storage_key, entry);
            }
        }
        self.counters.hits.fetch_add(1, Ordering::Relaxed);
        Some(Hit {
            response,
            body: cached.body.clone(),
            hits,
            transformed: cached.transformed,
            remaining_ttl: 0,
            cache_status_ttl: cache_status_ttl(cached.ttl, cached.age),
            resident_age_seconds: cached.resident_age_at_lookup.as_secs(),
            stale: true,
            background_revalidate: false,
        })
    }

    pub fn begin_background_revalidation(
        self: &Arc<Self>,
        cached: &Revalidation,
    ) -> Option<BackgroundRevalidationGuard> {
        let key = cached.storage_key;
        let mut active = self.revalidating.lock().unwrap_or_else(|e| e.into_inner());
        if active.len() >= BACKGROUND_REVALIDATION_LIMIT && !active.contains(&key) {
            return None;
        }
        if !active.insert(key) {
            return None;
        }
        Some(BackgroundRevalidationGuard {
            cache: Arc::downgrade(self),
            key,
        })
    }
    pub fn ticket_current(&self, ticket: &Ticket) -> bool {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.revision == ticket.revision
            && store.generation == ticket.generation
            && store
                .scope_generations
                .get(&ticket.scope)
                .copied()
                .unwrap_or(0)
                == ticket.scope_generation
            && store.key_generations.get(&ticket.key).copied().unwrap_or(0) == ticket.key_generation
    }
    fn discard_storage_key(&self, key: &Key) {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        if let Some(entry) = self.take_cold(key) {
            self.delete_cold_entry(entry);
        }
    }
    pub fn discard(&self, ticket: &Ticket) {
        let hot_key = {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            (store.revision == ticket.revision)
                .then(|| matching_hot_key(&store, ticket))
                .flatten()
        };
        if let Some(key) = hot_key {
            self.discard_storage_key(&key);
            return;
        }
        let cold_key = {
            let cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            matching_cold_key(&cold, ticket)
        };
        if let Some(key) = cold_key {
            self.discard_storage_key(&key);
        }
    }
}

impl Ticket {
    pub fn with_varnish_compatible(mut self, compatible: bool) -> Self {
        if let std::borrow::Cow::Owned(freshness) =
            compatible_freshness_headers(&self.request_headers, compatible)
        {
            self.freshness_headers = Some(freshness);
        }
        self
    }

    fn freshness_headers(&self) -> &HeaderMap {
        self.freshness_headers
            .as_ref()
            .unwrap_or(&self.request_headers)
    }
}
