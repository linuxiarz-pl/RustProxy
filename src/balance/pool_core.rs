impl Pool {
    pub fn new(
        id: String,
        settings: Settings,
        definitions: &[PoolMember],
        backends: Vec<Arc<CompiledBackend>>,
    ) -> Result<Self> {
        ensure!(
            definitions.len() == backends.len() && !backends.is_empty(),
            "invalid compiled pool"
        );
        let fingerprint = Sha256::digest(serde_json::to_vec(&(definitions, &settings))?).to_vec();
        let settings_cookie = settings.sticky.mode == StickyMode::Cookie;
        let cookie_name = settings
            .sticky
            .cookie_name
            .clone()
            .unwrap_or_else(|| format!("RP_AFFINITY_{id}"));
        let members = definitions
            .iter()
            .cloned()
            .zip(backends)
            .map(|(definition, backend)| {
                let health_settings = Arc::new(settings.health_for(&definition));
                let passive_settings = Arc::new(settings.passive_for(&definition));
                Arc::new(Member {
                    state: Arc::new(BackendState::new(health_settings.mode)),
                    health_probe: backend.health_probe.clone(),
                    definition,
                    backend,
                    health_settings,
                    passive_settings,
                    token: rand::rng()
                        .sample_iter(Alphanumeric)
                        .take(32)
                        .map(char::from)
                        .collect(),
                })
            })
            .collect();
        Ok(Self {
            id,
            settings,
            members,
            fingerprint,
            cookie_name,
            cursor: AtomicU64::new(0),
            scheduling: Mutex::new(std::collections::HashMap::new()),
            explicit_members: false,
            route: None,
            affinity_cookies: Arc::new(AtomicBool::new(settings_cookie)),
        })
    }
    /// Builds the pool of one location from this (vhost) pool. Members are shared, so
    /// health checks, passive ejection, concurrency limits and statistics stay common;
    /// only the selection (members, algorithm, hash key, affinity) is location-specific.
    /// `member_ids` empty means every member of the vhost pool.
    pub fn derive(
        &self,
        route_id: &str,
        member_ids: &[String],
        balancing: Option<&RouteBalancing>,
    ) -> Result<Self> {
        let members: Vec<Arc<Member>> = if member_ids.is_empty() {
            self.members.clone()
        } else {
            member_ids
                .iter()
                .map(|id| {
                    self.members
                        .iter()
                        .find(|m| &m.definition.id == id)
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("location {route_id} references unknown backend {id}"))
                })
                .collect::<Result<_>>()?
        };
        ensure!(!members.is_empty(), "location {route_id} has an empty backend group");
        let mut settings = self.settings.clone();
        if let Some(balancing) = balancing {
            balancing.validate()?;
            settings.algorithm = balancing.algorithm;
            settings.hash = balancing.hash.clone();
            settings.sticky.mode = balancing.sticky;
        }
        if settings.sticky.mode == StickyMode::Cookie {
            self.affinity_cookies.store(true, Ordering::Relaxed);
        }
        let fingerprint = Sha256::digest(serde_json::to_vec(&(
            &self.fingerprint,
            route_id,
            member_ids,
            balancing,
        ))?)
        .to_vec();
        Ok(Self {
            id: self.id.clone(),
            settings,
            members,
            fingerprint,
            cookie_name: format!("{}__{}", self.cookie_name, route_id),
            cursor: AtomicU64::new(0),
            scheduling: Mutex::new(std::collections::HashMap::new()),
            explicit_members: !member_ids.is_empty(),
            route: Some(route_id.to_owned()),
            affinity_cookies: self.affinity_cookies.clone(),
        })
    }
    fn affinity_cookie_name(&self, name: &str) -> bool {
        // A location pool strips the vhost cookie too, and the vhost pool strips the
        // cookies of its locations (`<vhost cookie>__<location>`), so affinity tokens
        // never reach an origin.
        let base = self
            .route
            .as_ref()
            .and_then(|route| self.cookie_name.strip_suffix(&format!("__{route}")))
            .unwrap_or(&self.cookie_name);
        name == self.cookie_name
            || name == base
            || name.strip_prefix(base).is_some_and(|rest| rest.starts_with("__"))
    }
    fn member_selectable(&self, m: &Member) -> bool {
        (self.explicit_members || m.definition.pool_eligible)
            && m.definition.enabled
            && !m.definition.drain
            && m.state.healthy()
    }
    pub fn reuse_observations(&mut self, previous: &Pool) {
        for member in &mut self.members {
            let Some(old) = previous
                .members
                .iter()
                .find(|old| old.definition.id == member.definition.id)
            else {
                continue;
            };
            let same_origin = serde_json::to_vec(&member.definition.backend()).ok()
                == serde_json::to_vec(&old.definition.backend()).ok();
            let same_health = serde_json::to_vec(&(
                self.settings.health_for(&member.definition),
                self.settings.passive_for(&member.definition),
            ))
            .ok()
                == serde_json::to_vec(&(
                    previous.settings.health_for(&old.definition),
                    previous.settings.passive_for(&old.definition),
                ))
                .ok();
            let same_clients = member.backend.client.reusable_with(&old.backend.client)
                && member
                    .backend
                    .websocket_client
                    .reusable_with(&old.backend.websocket_client);
            if let Some(member) = Arc::get_mut(member) {
                if same_clients {
                    member.backend = old.backend.clone();
                }
                if same_origin
                    && same_health
                    && (old.definition.enabled || !member.definition.enabled)
                {
                    member.state = old.state.clone();
                    member.token = old.token.clone();
                }
            }
        }
    }
    fn candidates_excluding(&self, excluded: &[String]) -> Vec<&Arc<Member>> {
        let mut eligible: Vec<_> = self
            .members
            .iter()
            .filter(|m| {
                self.member_selectable(m)
                    && m.state.has_capacity(m.definition.max_concurrent_requests)
                    && !excluded.iter().any(|id| id == &m.definition.id)
            })
            .collect();
        if eligible.iter().any(|m| !m.definition.backup) {
            eligible.retain(|m| !m.definition.backup);
        }
        eligible
    }
    pub fn ready(&self) -> bool {
        !self.eligible_healthy_excluding(&[]).is_empty()
    }
    /// Hash key the pool uses for this request (consistent `hash` or `ip_hash`), for
    /// the `%[hash_key]` header variable.
    pub fn balance_key(
        &self,
        peer: IpAddr,
        headers: &HeaderMap,
        uri: Option<&http::Uri>,
    ) -> Option<String> {
        match self.plan(peer, headers, uri) {
            (Algorithm::Hash | Algorithm::IpHash, key) => key,
            _ => None,
        }
    }
    /// Effective algorithm name (`ip_hash` sticky mode reports `ip_hash`).
    pub fn algorithm_name(&self) -> &'static str {
        let algorithm = if self.settings.sticky.mode == StickyMode::IpHash {
            Algorithm::IpHash
        } else {
            self.settings.algorithm
        };
        match algorithm {
            Algorithm::RoundRobin => "round_robin",
            Algorithm::LeastConnections => "least_connections",
            Algorithm::LeastTraffic => "least_traffic",
            Algorithm::Adaptive => "adaptive",
            Algorithm::IpHash => "ip_hash",
            Algorithm::Hash => "hash",
            Algorithm::Random => "random",
        }
    }
    /// True when selection reads the request URI (path, URI, host or query hashing).
    pub fn hashes_request_uri(&self) -> bool {
        self.settings.algorithm == Algorithm::Hash
            && self.settings.sticky.mode != StickyMode::IpHash
            && matches!(
                self.settings.hash.source,
                HashSource::Path | HashSource::Uri | HashSource::Host | HashSource::Query
            )
    }
    pub fn cookie_affinity(&self) -> bool {
        self.settings.sticky.mode == StickyMode::Cookie
    }
    fn affinity<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        let mut values = headers
            .get_all(::http::header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .filter(|(name, _)| *name == self.cookie_name)
            .map(|(_, value)| value);
        let first = values.next()?;
        if values.next().is_some() {
            None
        } else {
            Some(first)
        }
    }
    pub fn strip_affinity_response(&self, headers: &mut HeaderMap) {
        if !self.cookie_affinity() && !self.affinity_cookies.load(Ordering::Relaxed) {
            return;
        }
        let retained: Vec<_> = headers
            .get_all(::http::header::SET_COOKIE)
            .iter()
            .filter(|value| {
                value
                    .to_str()
                    .ok()
                    .and_then(|v| v.split_once('='))
                    .is_none_or(|(name, _)| !self.affinity_cookie_name(name.trim()))
            })
            .cloned()
            .collect();
        headers.remove(::http::header::SET_COOKIE);
        for value in retained {
            headers.append(::http::header::SET_COOKIE, value);
        }
    }
    pub fn strip_affinity(&self, headers: &mut HeaderMap) {
        if !self.cookie_affinity() && !self.affinity_cookies.load(Ordering::Relaxed) {
            return;
        }
        let values: Vec<HeaderValue> = headers
            .get_all(::http::header::COOKIE)
            .iter()
            .filter_map(|value| {
                let Ok(text) = value.to_str() else {
                    return Some(value.clone());
                };
                let clean = text
                    .split(';')
                    .filter(|part| {
                        part.trim()
                            .split_once('=')
                            .is_none_or(|(n, _)| !self.affinity_cookie_name(n))
                    })
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("; ");
                if clean.is_empty() {
                    None
                } else {
                    clean.parse().ok()
                }
            })
            .collect();
        headers.remove(::http::header::COOKIE);
        for value in values {
            headers.append(::http::header::COOKIE, value);
        }
    }
    pub fn select_member(&self, id: &str) -> Option<Selection> {
        let member = self.members.iter().find(|m| {
            m.definition.id == id
                && m.definition.enabled
                && !m.definition.drain
                && m.state.healthy()
        })?;
        if !member
            .state
            .try_acquire_active(member.definition.max_concurrent_requests)
        {
            return None;
        }
        Some(Selection {
            lease: Arc::new(Lease {
                member: member.clone(),
                health: member.health_settings.clone(),
                passive_health: member.passive_settings.clone(),
                error_recorded: AtomicBool::new(false),
            }),
            cookie: None,
        })
    }
    fn select_excluding(
        &self,
        peer: IpAddr,
        headers: &HeaderMap,
        uri: Option<&http::Uri>,
        tls: bool,
        excluded: &[String],
    ) -> Option<Selection> {
        if self.members.len() == 1 && !self.cookie_affinity() {
            let member = &self.members[0];
            if !self.member_selectable(member)
                || excluded.iter().any(|id| id == &member.definition.id)
                || !member
                    .state
                    .try_acquire_active(member.definition.max_concurrent_requests)
            {
                return None;
            }
            return Some(Selection {
                lease: Arc::new(Lease {
                    member: member.clone(),
                    health: member.health_settings.clone(),
                    passive_health: member.passive_settings.clone(),
                    error_recorded: AtomicBool::new(false),
                }),
                cookie: None,
            });
        }
        let members = self.candidates_excluding(excluded);
        let existing = if self.cookie_affinity() {
            self.affinity(headers)
        } else {
            None
        };
        let matched = existing.and_then(|token| {
            self.members.iter().find(|m| {
                m.token == token
                    && (self.explicit_members || m.definition.pool_eligible)
                    && m.definition.enabled
                    && m.state.healthy()
                    && m.state.has_capacity(m.definition.max_concurrent_requests)
                    && !excluded.iter().any(|id| id == &m.definition.id)
            })
        });
        if members.is_empty() && matched.is_none() {
            return None;
        }
        let selected = match matched {
            Some(member) => member,
            None => self.choose(&members, peer, headers, uri)?,
        };
        if !selected
            .state
            .try_acquire_active(selected.definition.max_concurrent_requests)
        {
            return None;
        }
        let cookie = if self.cookie_affinity() && existing != Some(selected.token.as_str()) {
            format!(
                "{}={}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{}",
                self.cookie_name,
                selected.token,
                self.settings.sticky.ttl_seconds,
                if tls { "; Secure" } else { "" }
            )
            .parse()
            .ok()
        } else {
            None
        };
        Some(Selection {
            lease: Arc::new(Lease {
                member: selected.clone(),
                health: selected.health_settings.clone(),
                passive_health: selected.passive_settings.clone(),
                error_recorded: AtomicBool::new(false),
            }),
            cookie,
        })
    }
    /// Effective algorithm and hash key for a request. `ip_hash` affinity overrides the
    /// algorithm; a `hash` request without a key value uses the configured fallback.
    fn plan(
        &self,
        peer: IpAddr,
        headers: &HeaderMap,
        uri: Option<&http::Uri>,
    ) -> (Algorithm, Option<String>) {
        let algorithm = if self.settings.sticky.mode == StickyMode::IpHash {
            Algorithm::IpHash
        } else {
            self.settings.algorithm
        };
        match algorithm {
            Algorithm::IpHash => (
                Algorithm::IpHash,
                Some(crate::vhost::canonical_ip(peer).to_string()),
            ),
            Algorithm::Hash => match self.settings.hash.key(peer, headers, uri) {
                Some(key) => (Algorithm::Hash, Some(key)),
                None => (self.settings.hash.fallback, None),
            },
            other => (other, None),
        }
    }
    /// Members ordered by rendezvous score for `key` (best first).
    fn rendezvous_order<'a>(&self, members: &[&'a Arc<Member>], key: &str) -> Vec<&'a Arc<Member>> {
        let mut ranked: Vec<(f64, &Arc<Member>)> = members
            .iter()
            .map(|m| {
                (
                    rendezvous_score(&self.id, key, &m.definition.id, m.definition.weight),
                    *m,
                )
            })
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
        ranked.into_iter().map(|(_, m)| m).collect()
    }
    fn choose<'a>(
        &self,
        members: &[&'a Arc<Member>],
        peer: IpAddr,
        headers: &HeaderMap,
        uri: Option<&http::Uri>,
    ) -> Option<&'a Arc<Member>> {
        let (algorithm, key) = self.plan(peer, headers, uri);
        let cursor = self.cursor.fetch_add(1, Ordering::Relaxed);
        match algorithm {
            Algorithm::IpHash => {
                let ordered = self.rendezvous_order(members, key.as_deref()?);
                ordered.first().copied()
            }
            Algorithm::Hash => {
                let ordered = self.rendezvous_order(members, key.as_deref()?);
                let factor = self.settings.hash.balance_factor;
                if factor == 0 || ordered.len() < 2 {
                    return ordered.first().copied();
                }
                // Consistent hashing with bounded loads: a member may take a new request
                // only while its in-flight count stays within `factor`% of its weighted
                // share of the pool load; otherwise the next member in the key's
                // rendezvous order is used, so overflow stays deterministic per key.
                let total_active: u64 = members
                    .iter()
                    .map(|m| m.state.active.load(Ordering::Relaxed))
                    .sum();
                let total_weight: f64 = members
                    .iter()
                    .map(|m| f64::from(m.definition.weight.max(1)))
                    .sum();
                let load = (total_active + 1) as f64 * f64::from(factor) / 100.0;
                ordered
                    .iter()
                    .copied()
                    .find(|m| {
                        let share = f64::from(m.definition.weight.max(1)) / total_weight;
                        let cap = (load * share).ceil().max(1.0);
                        (m.state.active.load(Ordering::Relaxed) + 1) as f64 <= cap
                    })
                    .or_else(|| ordered.first().copied())
            }
            Algorithm::RoundRobin => Some(self.smooth_round_robin(members)),
            Algorithm::Random => {
                let len = members.len();
                if len == 1 {
                    return Some(members[0]);
                }
                let mut rng = rand::rng();
                let first = rng.random_range(0..len);
                let mut second = rng.random_range(0..len - 1);
                if second >= first {
                    second += 1;
                }
                let score = |m: &Arc<Member>| {
                    let weight = m
                        .state
                        .weight(m.definition.weight, self.settings.slow_start_seconds);
                    (m.state.active.load(Ordering::Relaxed) as f64 + 1.0) / weight
                };
                let (a, b) = (members[first], members[second]);
                Some(if score(b) < score(a) { b } else { a })
            }
            Algorithm::LeastConnections | Algorithm::LeastTraffic | Algorithm::Adaptive => {
                let mut chosen = members[(cursor as usize) % members.len()];
                let mut best = f64::INFINITY;
                for offset in 0..members.len() {
                    let index = ((cursor as usize) % members.len() + offset) % members.len();
                    let member = members[index];
                    let active = member.state.active.load(Ordering::Relaxed) as f64;
                    let weight = member
                        .state
                        .weight(member.definition.weight, self.settings.slow_start_seconds);
                    let score = match algorithm {
                        Algorithm::LeastTraffic => {
                            (member.state.traffic_rate() + (active + 1.0) * 1024.0) / weight
                        }
                        Algorithm::Adaptive => {
                            ((active + 1.0) * member.state.latency()
                                + member.state.traffic_rate() / 16_384.0)
                                / weight
                        }
                        _ => (active + 1.0) / weight,
                    };
                    if score < best {
                        best = score;
                        chosen = member;
                    }
                }
                Some(chosen)
            }
        }
    }
    fn smooth_round_robin<'a>(&self, members: &[&'a Arc<Member>]) -> &'a Arc<Member> {
        let mut scheduling = lock(&self.scheduling);
        let mut chosen = members[0];
        let mut best = f64::NEG_INFINITY;
        let mut total = 0.0;
        for member in members {
            let weight = member
                .state
                .weight(member.definition.weight, self.settings.slow_start_seconds);
            let current = if let Some(current) = scheduling.get_mut(member.definition.id.as_str()) {
                current
            } else {
                scheduling
                    .entry(member.definition.id.clone())
                    .or_insert(0.0)
            };
            *current += weight;
            total += weight;
            if *current > best {
                best = *current;
                chosen = *member;
            }
        }
        if let Some(current) = scheduling.get_mut(&chosen.definition.id) {
            *current -= total;
        }
        chosen
    }
    /// Which member would serve a request right now, without taking a lease. Used by
    /// the panel and diagnostics; returns the member id and the hash key (if any).
    pub fn preview(
        &self,
        peer: IpAddr,
        headers: &HeaderMap,
        uri: Option<&http::Uri>,
    ) -> (Option<String>, Option<String>) {
        let members = self.candidates_excluding(&[]);
        if members.is_empty() {
            return (None, None);
        }
        let (algorithm, key) = self.plan(peer, headers, uri);
        let member = match (&algorithm, &key) {
            (Algorithm::Hash | Algorithm::IpHash, Some(key)) => self
                .rendezvous_order(&members, key)
                .first()
                .map(|m| m.definition.id.clone()),
            _ => None,
        };
        (member, key)
    }
}
