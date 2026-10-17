impl Cache {
    fn active_bans(&self) -> Vec<BanRule> {
        if self.ban_rule_count.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        let now = SystemTime::now();
        let mut bans = self.bans.lock().unwrap_or_else(|e| e.into_inner());
        bans.retain(|rule| !rule.expired(now));
        self.ban_rule_count.store(bans.len() as u64, Ordering::Release);
        bans.clone()
    }

    fn hot_entry_banned(&self, key: &Key, entry: &Entry) -> bool {
        if self.ban_rule_count.load(Ordering::Acquire) == 0 {
            return false;
        }
        let now = SystemTime::now();
        let mut bans = self.bans.lock().unwrap_or_else(|e| e.into_inner());
        bans.retain(|rule| !rule.expired(now));
        self.ban_rule_count.store(bans.len() as u64, Ordering::Release);
        let banned = bans.iter().any(|rule| rule.matches_hot(key, entry, now));
        if banned {
            self.counters.ban_matches.fetch_add(1, Ordering::Relaxed);
        }
        banned
    }

    fn cold_entry_banned(&self, key: &Key, entry: &ColdEntry) -> bool {
        if self.ban_rule_count.load(Ordering::Acquire) == 0 {
            return false;
        }
        let now = SystemTime::now();
        let mut bans = self.bans.lock().unwrap_or_else(|e| e.into_inner());
        bans.retain(|rule| !rule.expired(now));
        self.ban_rule_count.store(bans.len() as u64, Ordering::Release);
        let banned = bans.iter().any(|rule| rule.matches_cold(key, entry, now));
        if banned {
            self.counters.ban_matches.fetch_add(1, Ordering::Relaxed);
        }
        banned
    }

    fn entry_banned_before_insert(&self, key: &Key, entry: &Entry) -> bool {
        if self.ban_rule_count.load(Ordering::Acquire) == 0 {
            return false;
        }
        let now = SystemTime::now();
        let mut bans = self.bans.lock().unwrap_or_else(|e| e.into_inner());
        bans.retain(|rule| !rule.expired(now));
        self.ban_rule_count.store(bans.len() as u64, Ordering::Release);
        bans.iter().any(|rule| rule.matches_hot(key, entry, now))
    }

    pub fn bans(&self) -> Vec<BanView> {
        self.active_bans().iter().map(BanRule::view).collect()
    }

    pub fn remove_ban(&self, id: u64) -> bool {
        let mut bans = self.bans.lock().unwrap_or_else(|e| e.into_inner());
        let before = bans.len();
        bans.retain(|rule| rule.id != id);
        let removed = bans.len() != before;
        self.ban_rule_count.store(bans.len() as u64, Ordering::Release);
        if removed {
            self.counters.bans_removed.fetch_add(1, Ordering::Relaxed);
        }
        removed
    }

    pub fn invalidate(&self, request: InvalidationRequest) -> Result<InvalidationResult> {
        let started = Instant::now();
        let matcher = normalized_matcher(&request)?;
        if requires_wide_confirmation(&matcher) {
            ensure!(
                request.confirm_wide,
                "wide invalidation requires confirm_wide=true"
            );
        }
        match request.operation {
            InvalidationOperation::Ban => {
                let ttl = request.ttl_seconds.unwrap_or(DEFAULT_BAN_TTL_SECONDS);
                ensure!(
                    (1..=MAX_BAN_TTL_SECONDS).contains(&ttl),
                    "BAN ttl_seconds must be 1..604800"
                );
                let now = SystemTime::now();
                let mut bans = self.bans.lock().unwrap_or_else(|e| e.into_inner());
                bans.retain(|rule| !rule.expired(now));
                ensure!(bans.len() < MAX_BAN_RULES, "active BAN rule limit reached");
                let id = self
                    .ban_sequence
                    .fetch_add(1, Ordering::Relaxed)
                    .wrapping_add(1);
                bans.push(BanRule {
                    id,
                    matcher: matcher.clone(),
                    created_at: now,
                    expires_at: now.checked_add(Duration::from_secs(ttl)).unwrap_or(now),
                });
                self.ban_rule_count.store(bans.len() as u64, Ordering::Release);
                self.counters.bans_created.fetch_add(1, Ordering::Relaxed);
                Ok(InvalidationResult {
                    operation: request.operation,
                    selector: request.selector,
                    value: matcher.value,
                    host: matcher.host,
                    vhost: matcher.vhost,
                    affected_entries: 0,
                    ban_id: Some(id),
                    elapsed_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                    status: "active",
                })
            }
            InvalidationOperation::Purge => {
                // A selective purge is also a publication barrier for every fill that
                // started before this operation. Existing unrelated objects remain
                // reusable, but an old in-flight response cannot repopulate a target
                // that was not yet identifiable (for example Cache-Tag before headers).
                {
                    let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                    store.generation = store.generation.wrapping_add(1);
                    // This global publication barrier invalidates every older
                    // ticket and pending COLD demotion. Per-key generations only
                    // need to cover the current purge, not every key ever
                    // purged over the lifetime of the process. Without clearing
                    // them, repeated PURGEs of distinct URLs grow this map
                    // indefinitely even after the objects have been evicted.
                    // Release an unusually large index's backing allocation
                    // after mass invalidations instead of retaining its peak
                    // bucket capacity for the rest of the process lifetime.
                    if store.key_generations.capacity() > 256 {
                        store.key_generations = Default::default();
                    } else {
                        store.key_generations.clear();
                    }
                }
                let affected = self.purge_matcher(&matcher);
                self.counters.purges.fetch_add(1, Ordering::Relaxed);
                self.counters
                    .purge_entries
                    .fetch_add(affected as u64, Ordering::Relaxed);
                Ok(InvalidationResult {
                    operation: request.operation,
                    selector: request.selector,
                    value: matcher.value,
                    host: matcher.host,
                    vhost: matcher.vhost,
                    affected_entries: affected,
                    ban_id: None,
                    elapsed_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                    status: "completed",
                })
            }
        }
    }

    fn purge_matcher(&self, matcher: &SelectorMatcher) -> usize {
        let mut base_keys = HashSet::new();
        {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            for (key, entry) in &store.entries {
                if matcher_matches(
                    matcher,
                    key,
                    &entry.base_key,
                    &entry.scope,
                    &entry.scheme,
                    &entry.authority,
                    &entry.domain,
                    &entry.target,
                    &entry.tags,
                ) {
                    base_keys.insert(entry.base_key);
                }
            }
        }
        {
            let cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            for (key, entry) in &cold.entries {
                if matcher_matches(
                    matcher,
                    key,
                    &entry.base_key,
                    &entry.scope,
                    &entry.scheme,
                    &entry.authority,
                    &entry.domain,
                    &entry.target,
                    &entry.tags,
                ) {
                    base_keys.insert(entry.base_key);
                }
            }
        }
        let matching_flights = {
            let flights = self.fill_flights.lock().unwrap_or_else(|e| e.into_inner());
            flights
                .iter()
                .filter_map(|(key, flight)| {
                    let empty_tags: &[String] = &[];
                    matcher_matches(
                        matcher,
                        key,
                        key,
                        &flight.scope,
                        &flight.scheme,
                        &flight.authority,
                        &crate::config::request_host(&flight.authority)
                            .unwrap_or_else(|_| flight.authority.clone()),
                        &flight.target,
                        empty_tags,
                    )
                    .then_some((*key, flight.id))
                })
                .collect::<Vec<_>>()
        };
        for (key, _) in &matching_flights {
            base_keys.insert(*key);
        }
        if !base_keys.is_empty() {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            for key in &base_keys {
                let generation = store.key_generations.entry(*key).or_default();
                *generation = generation.wrapping_add(1);
            }
        }

        let hot_removed = {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let keys = store
                .entries
                .iter()
                .filter_map(|(key, entry)| base_keys.contains(&entry.base_key).then_some(*key))
                .collect::<Vec<_>>();
            for key in &keys {
                store.remove(key);
            }
            keys.len()
        };
        let mut delete = Vec::new();
        let cold_removed = {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            let keys = cold
                .entries
                .iter()
                .filter_map(|(key, entry)| base_keys.contains(&entry.base_key).then_some(*key))
                .collect::<Vec<_>>();
            for key in &keys {
                if let Some(entry) = cold.remove(key) {
                    delete.extend([entry.meta_path, entry.body_path]);
                }
            }
            keys.len()
        };
        if !delete.is_empty() {
            if let Some(tx) = &self.cold_tx {
                let _ = tx.try_send(ColdCommand::Delete(delete));
            }
        }
        let flights = {
            let mut flights = self.fill_flights.lock().unwrap_or_else(|e| e.into_inner());
            matching_flights
                .into_iter()
                .filter_map(|(key, id)| {
                    if flights.get(&key).is_some_and(|flight| flight.id == id) {
                        flights.remove(&key)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        for flight in flights {
            flight.done.send_replace(true);
        }
        if hot_removed > 0 {
            release_allocator_memory();
        }
        hot_removed + cold_removed
    }

    pub fn gc_banned(&self, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        let rules = self.active_bans();
        if rules.is_empty() {
            return 0;
        }
        let now = SystemTime::now();
        let mut removed = 0usize;
        {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let keys = store
                .entries
                .iter()
                .filter_map(|(key, entry)| {
                    (removed < limit && rules.iter().any(|rule| rule.matches_hot(key, entry, now)))
                        .then_some(*key)
                })
                .take(limit)
                .collect::<Vec<_>>();
            for key in keys {
                if store.remove(&key).is_some() {
                    removed += 1;
                }
            }
        }
        let mut delete = Vec::new();
        if removed < limit {
            let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
            let keys = cold
                .entries
                .iter()
                .filter_map(|(key, entry)| {
                    rules
                        .iter()
                        .any(|rule| rule.matches_cold(key, entry, now))
                        .then_some(*key)
                })
                .take(limit - removed)
                .collect::<Vec<_>>();
            for key in keys {
                if let Some(entry) = cold.remove(&key) {
                    delete.extend([entry.meta_path, entry.body_path]);
                    removed += 1;
                }
            }
        }
        if !delete.is_empty() {
            if let Some(tx) = &self.cold_tx {
                let _ = tx.try_send(ColdCommand::Delete(delete));
            }
        }
        if removed > 0 {
            self.counters
                .ban_matches
                .fetch_add(removed as u64, Ordering::Relaxed);
            release_allocator_memory();
        }
        removed
    }
}
