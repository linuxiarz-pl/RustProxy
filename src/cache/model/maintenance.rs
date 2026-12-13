impl ColdStore {
    fn index_variant(&mut self, base_key: Key, key: Key) {
        let keys = self.variants.entry(base_key).or_default();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    fn next_sequence(&mut self) -> u64 {
        if self.sequence == u64::MAX {
            self.lru.clear();
            self.entries.clear();
            self.variants.clear();
            self.bytes = 0;
            self.sequence = 0;
        }
        self.sequence += 1;
        self.sequence
    }
    fn remove(&mut self, key: &Key) -> Option<ColdEntry> {
        let entry = self.entries.remove(key)?;
        self.lru.remove(&entry.sequence);
        self.bytes = self.bytes.saturating_sub(entry.disk_bytes);
        let empty = if let Some(keys) = self.variants.get_mut(&entry.base_key) {
            keys.retain(|candidate| candidate != key);
            keys.is_empty()
        } else {
            false
        };
        if empty {
            self.variants.remove(&entry.base_key);
        }
        Some(entry)
    }
}
#[derive(Clone)]
struct TransientLease {
    _inner: Arc<TransientLeaseInner>,
}

struct TransientLeaseInner {
    counter: Arc<AtomicU64>,
    bytes: u64,
}

impl Drop for TransientLeaseInner {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

pub struct Cache {
    store: Arc<Mutex<Store>>,
    domain_stats: DomainStatsStore,
    revision: AtomicU64,
    cold: Arc<Mutex<ColdStore>>,
    tier_settings: Mutex<Settings>,
    scope_revisions: Mutex<HashMap<String, u64>>,
    data_root: Option<PathBuf>,
    cold_tx: Option<mpsc::Sender<ColdCommand>>,
    cold_delete_fallbacks: Arc<Semaphore>,
    cleanup_slots: Arc<Semaphore>,
    fills: Arc<Semaphore>,
    fill_bytes_active: AtomicU64,
    transient_bytes_active: Arc<AtomicU64>,
    cold_queue_items: AtomicU64,
    cold_queue_bytes: AtomicU64,
    cold_write_bytes_active: AtomicU64,
    cold_read_bytes_active: AtomicU64,
    revalidating: Mutex<HashSet<Key>>,
    fill_flights: Mutex<HashMap<Key, Arc<FillFlight>>>,
    uncacheable_until: Mutex<HashMap<Key, std::time::Instant>>,
    fill_flight_sequence: AtomicU64,
    collapse_waiters: AtomicU64,
    bans: Mutex<Vec<BanRule>>,
    ban_rule_count: AtomicU64,
    ban_sequence: AtomicU64,
    proactive_scheduled_keys: Mutex<HashSet<Key>>,
    proactive_inflight: AtomicU64,
    cleanup_jobs: Mutex<HashMap<u64, ColdCleanupJob>>,
    cleanup_sequence: AtomicU64,
    counters: Counters,
}
#[derive(Clone)]
pub struct Ticket {
    scheme: String,
    authority: String,
    domain: String,
    path: String,
    target: String,
    key: Key,
    request_headers: HeaderMap,
    freshness_headers: Option<HeaderMap>,
    generation: u64,
    revision: u64,
    scope: String,
    scope_generation: u64,
    key_generation: u64,
    created_at: SystemTime,
}
pub struct BackgroundRevalidationGuard {
    cache: std::sync::Weak<Cache>,
    key: Key,
}
impl Drop for BackgroundRevalidationGuard {
    fn drop(&mut self) {
        if let Some(cache) = self.cache.upgrade() {
            cache
                .revalidating
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.key);
        }
    }
}
struct ColdReadGuard<'a> {
    cache: &'a Cache,
    key: Key,
    generation: u64,
}
impl Drop for ColdReadGuard<'_> {
    fn drop(&mut self) {
        let mut cold = self.cache.cold.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cold.entries.get_mut(&self.key) {
            if entry.generation == self.generation {
                entry.pinned_reads = entry.pinned_reads.saturating_sub(1);
            }
        }
    }
}

fn cache_status_ttl(ttl: u64, age: u64) -> i64 {
    const MAX: i128 = 999_999_999_999_999;
    (i128::from(ttl) - i128::from(age)).clamp(-MAX, MAX) as i64
}

/// Internal header that keeps a stored non-200 origin status inside the cached header map, so
/// HOT, COLD and revalidated copies carry it without a separate on-disk field. It never leaves
/// RustProxy: `restore_cached_status` removes it when a cached response is built.
pub const CACHED_STATUS_HEADER: &str = "x-rustproxy-cached-status";

/// The origin status a cached header map was stored with (200 when no marker is present).
pub fn cached_status(headers: &HeaderMap) -> StatusCode {
    headers
        .get(CACHED_STATUS_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|code| *code != 200 && CACHEABLE_STATUS_CHOICES.contains(code))
        .and_then(|code| StatusCode::from_u16(code).ok())
        .unwrap_or(StatusCode::OK)
}

fn mark_cached_status(headers: &mut HeaderMap, status: StatusCode) {
    headers.remove(CACHED_STATUS_HEADER);
    if status != StatusCode::OK {
        headers.insert(CACHED_STATUS_HEADER, HeaderValue::from(status.as_u16()));
    }
}

fn restore_cached_status(response: &mut Response) {
    let status = cached_status(response.headers());
    response.headers_mut().remove(CACHED_STATUS_HEADER);
    *response.status_mut() = status;
}

pub struct Hit {
    pub response: Response,
    body: Bytes,
    pub hits: u64,
    pub transformed: bool,
    pub remaining_ttl: u64,
    pub cache_status_ttl: i64,
    pub resident_age_seconds: u64,
    pub stale: bool,
    pub background_revalidate: bool,
}
#[derive(Clone)]
pub struct Revalidation {
    headers: HeaderMap,
    body: Bytes,
    body_allocated: usize,
    _transient_leases: Vec<TransientLease>,
    hits: u64,
    transformed: bool,
    storage_key: Key,
    resident_age_at_lookup: Duration,
    skip_compression: bool,
    reusable_without_validation: bool,
    age: u64,
    ttl: u64,
    stale_if_error: u64,
    must_revalidate: bool,
    proxy_revalidate: bool,
    origin_etag: Option<HeaderValue>,
    origin_last_modified: Option<HeaderValue>,
}
impl Revalidation {
    pub fn transformed(&self) -> bool {
        self.transformed
    }
    pub fn reusable_without_validation(&self) -> bool {
        self.reusable_without_validation
    }
    pub fn cache_status_forward_reason(&self, request_forces_validation: bool) -> &'static str {
        if self.age >= self.ttl || !self.reusable_without_validation {
            "stale"
        } else if request_forces_validation {
            "request"
        } else {
            "miss"
        }
    }
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
    pub fn apply_validators(&self, headers: &mut HeaderMap) -> bool {
        if headers.contains_key(::http::header::IF_NONE_MATCH) {
            let Some(public_etag) = self.headers.get(::http::header::ETAG).and_then(|v| v.to_str().ok()) else {
                return false;
            };
            if !single_if_none_match_matches(headers, public_etag) {
                return false;
            }
            if let Some(origin) = self.origin_etag.clone() {
                headers.insert(::http::header::IF_NONE_MATCH, origin);
                headers.remove(::http::header::IF_MODIFIED_SINCE);
                return true;
            }
            if let Some(modified) = self.origin_last_modified.clone() {
                headers.remove(::http::header::IF_NONE_MATCH);
                headers.insert(::http::header::IF_MODIFIED_SINCE, modified);
                return true;
            }
            return false;
        }
        if headers.contains_key(::http::header::IF_MODIFIED_SINCE) {
            let Some(cached) = self
                .headers
                .get(::http::header::LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
            else {
                return false;
            };
            let Some(client) = headers
                .get(::http::header::IF_MODIFIED_SINCE)
                .and_then(|v| v.to_str().ok())
            else {
                return false;
            };
            let same = httpdate::parse_http_date(cached)
                .ok()
                .zip(httpdate::parse_http_date(client).ok())
                .is_some_and(|(cached, client)| cached == client);
            if !same {
                return false;
            }
            let Some(origin) = self.origin_last_modified.clone() else {
                return false;
            };
            headers.insert(::http::header::IF_MODIFIED_SINCE, origin);
            return true;
        }
        if let Some(etag) = self.origin_etag.clone() {
            headers.insert(::http::header::IF_NONE_MATCH, etag);
            headers.remove(::http::header::IF_MODIFIED_SINCE);
            true
        } else if let Some(modified) = self.origin_last_modified.clone() {
            headers.insert(::http::header::IF_MODIFIED_SINCE, modified);
            headers.remove(::http::header::IF_NONE_MATCH);
            true
        } else {
            false
        }
    }
    pub fn reusable_for_request(&self, request_headers: &HeaderMap) -> bool {
        self.reusable_without_validation
            && request_freshness_allows(self.age, self.ttl, request_headers)
    }

    pub fn request_freshness_revalidation_reason(
        &self,
        request_headers: &HeaderMap,
    ) -> Option<&'static str> {
        let control = directives(request_headers)?;
        if let Some(Some(value)) = control.get("max-age") {
            if value
                .parse::<u64>()
                .ok()
                .is_some_and(|limit| self.age > limit)
            {
                return Some("request_max_age");
            }
        }
        if let Some(Some(value)) = control.get("min-fresh") {
            if value
                .parse::<u64>()
                .ok()
                .is_some_and(|required| self.ttl.saturating_sub(self.age) < required)
            {
                return Some("request_min_fresh");
            }
        }
        None
    }

    pub fn can_stale_if_error(&self) -> bool {
        self.age >= self.ttl
            && self.stale_if_error > 0
            && self.age.saturating_sub(self.ttl) <= self.stale_if_error
            && !stale_forbidden(self.must_revalidate, self.proxy_revalidate)
            && !self.reusable_without_validation
    }
    pub fn merge_validation_headers(&self, validation: &HeaderMap) -> HeaderMap {
        let mut merged = merge_revalidated_headers(&self.headers, validation);
        let public_etag = self.headers.get(::http::header::ETAG).cloned();
        let representation_etag_differs = public_etag.as_ref().is_some_and(|public| {
            self.origin_etag
                .as_ref()
                .is_none_or(|origin| public != origin)
        });
        if representation_etag_differs {
            if let Some(public) = public_etag {
                merged.insert(::http::header::ETAG, public);
            }
        }
        merged
    }
    pub fn age(&self) -> u64 {
        self.age
    }
    pub fn remaining_ttl(&self) -> u64 {
        self.ttl.saturating_sub(self.age)
    }
    pub fn response(&self, headers: HeaderMap) -> Response {
        let mut response = Response::new(Body::from(self.body.clone()));
        *response.headers_mut() = headers;
        restore_cached_status(&mut response);
        if self.transformed {
            response
                .extensions_mut()
                .insert(crate::transform::CachedTransformed);
        }
        if self.skip_compression {
            response.extensions_mut().insert(crate::compression::Skip);
        }
        response
    }
}
fn vary_names(headers: &HeaderMap) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for value in headers.get_all(::http::header::VARY) {
        for raw in value.to_str().ok()?.split(',') {
            let raw = raw.trim();
            if raw.is_empty() || raw == "*" {
                return None;
            }
            let name = raw.parse::<http::HeaderName>().ok()?;
            names.push(name.as_str().to_owned());
        }
    }
    names.sort();
    names.dedup();
    (names.len() <= 64).then_some(names)
}

fn trim_vary_ows(mut value: &[u8]) -> &[u8] {
    while value.first().is_some_and(|byte| matches!(*byte, b' ' | b'\t')) {
        value = &value[1..];
    }
    while value.last().is_some_and(|byte| matches!(*byte, b' ' | b'\t')) {
        value = &value[..value.len() - 1];
    }
    value
}

fn split_vary_unquoted(value: &[u8], separator: u8) -> Option<Vec<&[u8]>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, &byte) in value.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else if byte == b'"' {
            quoted = true;
        } else if byte == separator {
            parts.push(trim_vary_ows(&value[start..index]));
            start = index + 1;
        }
    }
    if quoted || escaped {
        return None;
    }
    parts.push(trim_vary_ows(&value[start..]));
    Some(parts)
}

fn is_http_token(value: &[u8]) -> bool {
    !value.is_empty()
        && value.iter().all(|byte| {
            byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(byte)
        })
}

fn is_language_range(value: &[u8]) -> bool {
    if value == b"*" {
        return true;
    }
    let mut parts = value.split(|byte| *byte == b'-');
    let Some(primary) = parts.next() else {
        return false;
    };
    (1..=8).contains(&primary.len())
        && primary.iter().all(u8::is_ascii_alphabetic)
        && parts.all(|subtag| {
            (1..=8).contains(&subtag.len()) && subtag.iter().all(u8::is_ascii_alphanumeric)
        })
}

fn parse_vary_quality(value: &[u8]) -> Option<u16> {
    let (&whole, rest) = value.split_first()?;
    if whole != b'0' && whole != b'1' {
        return None;
    }
    let fraction = if rest.is_empty() {
        rest
    } else if rest[0] == b'.' {
        &rest[1..]
    } else {
        return None;
    };
    if fraction.len() > 3
        || !fraction.iter().all(u8::is_ascii_digit)
        || (whole == b'1' && fraction.iter().any(|digit| *digit != b'0'))
    {
        return None;
    }
    if whole == b'1' {
        return Some(1000);
    }
    let mut result = 0;
    for (digit, factor) in fraction.iter().zip([100, 10, 1]) {
        result += u16::from(*digit - b'0') * factor;
    }
    Some(result)
}

fn normalize_vary_weighted(name: &str, member: &[u8]) -> Option<Vec<u8>> {
    let parts = split_vary_unquoted(member, b';')?;
    if parts.is_empty() || parts.len() > 2 {
        return None;
    }
    let token = parts[0];
    if !(if name == "accept-language" {
        is_language_range(token)
    } else {
        is_http_token(token)
    }) {
        return None;
    }
    let quality = if parts.len() == 2 {
        let weight = parts[1];
        if weight.len() < 2 || !weight[..2].eq_ignore_ascii_case(b"q=") {
            return None;
        }
        parse_vary_quality(&weight[2..])?
    } else {
        1000
    };
    let mut canonical = token.to_ascii_lowercase();
    canonical.extend_from_slice(b";q=");
    canonical.extend_from_slice(quality.to_string().as_bytes());
    Some(canonical)
}

fn normalize_vary_accept(member: &[u8]) -> Option<Vec<u8>> {
    let parts = split_vary_unquoted(member, b';')?;
    let media_range = *parts.first()?;
    let slash = media_range.iter().position(|byte| *byte == b'/')?;
    if !is_http_token(&media_range[..slash]) || !is_http_token(&media_range[slash + 1..]) {
        return None;
    }
    let mut canonical = media_range.to_ascii_lowercase();
    for param in parts.iter().skip(1) {
        if param.is_empty() {
            return None;
        }
        canonical.push(b';');
        canonical.extend_from_slice(param);
    }
    Some(canonical)
}

fn normalize_vary_list(name: &str, values: &[&[u8]]) -> Option<Vec<u8>> {
    let known_list = matches!(
        name,
        "accept" | "accept-charset" | "accept-encoding" | "accept-language"
            | "cache-control" | "if-match" | "if-none-match" | "pragma" | "te"
    );
    if !known_list || values.is_empty() {
        return None;
    }
    let mut canonical = Vec::new();
    let mut first = true;
    for value in values {
        for member in split_vary_unquoted(value, b',')? {
            let normalized = match name {
                "accept-language" | "accept-encoding" | "accept-charset" => {
                    if member.is_empty() {
                        Vec::new()
                    } else {
                        normalize_vary_weighted(name, member)?
                    }
                }
                "accept" if !member.is_empty() => normalize_vary_accept(member)?,
                _ => member.to_vec(),
            };
            if !first {
                canonical.push(b',');
            }
            first = false;
            canonical.extend_from_slice(&normalized);
        }
    }
    Some(canonical)
}

fn variant_key(base_key: &Key, vary: &[String], headers: &HeaderMap) -> Key {
    if vary.is_empty() {
        return *base_key;
    }
    let mut digest = Sha256::new();
    digest.update(b"RustProxy-Vary-v2");
    digest.update(base_key);
    for name in vary {
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name.as_bytes());
        let header_values = headers.get_all(name.as_str());
        let values: Vec<&[u8]> = header_values.iter().map(HeaderValue::as_bytes).collect();
        if let Some(value) = normalize_vary_list(name, &values) {
            digest.update([1_u8]);
            digest.update(1_u64.to_be_bytes());
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(&value);
        } else {
            digest.update([0_u8]);
            digest.update((values.len() as u64).to_be_bytes());
            for value in values {
                let value = trim_vary_ows(value);
                digest.update((value.len() as u64).to_be_bytes());
                digest.update(value);
            }
        }
    }
    digest.finalize().into()
}

fn hot_resident_age(entry: &Entry) -> Duration {
    entry
        .resident_age_base
        .saturating_add(entry.resident_since.elapsed())
}

fn matching_hot_key(store: &Store, ticket: &Ticket) -> Option<Key> {
    if store
        .entries
        .get(&ticket.key)
        .is_some_and(|entry| entry.vary.is_empty())
    {
        return Some(ticket.key);
    }
    store
        .variants
        .get(&ticket.key)?
        .iter()
        .filter_map(|key| {
            let entry = store.entries.get(key)?;
            (variant_key(&ticket.key, &entry.vary, &ticket.request_headers) == *key)
                .then_some((*key, entry.sequence))
        })
        .max_by_key(|(_, sequence)| *sequence)
        .map(|(key, _)| key)
}

fn matching_cold_key(store: &ColdStore, ticket: &Ticket) -> Option<Key> {
    store
        .variants
        .get(&ticket.key)?
        .iter()
        .filter_map(|key| {
            let entry = store.entries.get(key)?;
            (variant_key(&ticket.key, &entry.vary, &ticket.request_headers) == *key)
                .then_some((*key, entry.sequence))
        })
        .max_by_key(|(_, sequence)| *sequence)
        .map(|(key, _)| key)
}

fn incompatible_hot_variants(store: &Store, base_key: &Key, vary: &[String]) -> Vec<Key> {
    store
        .variants
        .get(base_key)
        .into_iter()
        .flatten()
        .filter_map(|key| {
            store
                .entries
                .get(key)
                .filter(|entry| entry.vary.as_slice() != vary)
                .map(|_| *key)
        })
        .collect()
}

fn incompatible_cold_variants(store: &ColdStore, base_key: &Key, vary: &[String]) -> Vec<Key> {
    store
        .variants
        .get(base_key)
        .into_iter()
        .flatten()
        .filter_map(|key| {
            store
                .entries
                .get(key)
                .filter(|entry| entry.vary.as_slice() != vary)
                .map(|_| *key)
        })
        .collect()
}

fn body_sha256_bytes(body: &[u8]) -> Key {
    let digest = Sha256::digest(body);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn cold_body_matches(entry: &ColdEntry, body: &[u8]) -> bool {
    body.len() == entry.body_bytes && body_sha256_bytes(body) == entry.body_sha256
}

fn key_hex(key: &Key) -> String {
    let mut out = String::with_capacity(64);
    for byte in key {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
