#[derive(Debug, Clone, Serialize)]
pub struct DomainView {
    pub vhost: String,
    pub domain: String,
    pub entries: usize,
    pub logical_bytes: usize,
    pub resident_bytes: usize,
    pub hot_entries: usize,
    pub cold_entries: usize,
    pub cold_bytes: u64,
    /// Stored HOT+COLD objects of this domain by origin status (200, 301, 404, ...).
    pub status_counts: BTreeMap<u16, usize>,
    pub hit_ratio: f64,
    #[serde(flatten)]
    pub counters: DomainCounters,
}
#[derive(Debug, Clone, Serialize)]
pub struct ObjectView {
    pub vhost: String,
    pub scheme: String,
    pub authority: String,
    pub domain: String,
    pub path: String,
    pub target: String,
    pub cache_key: String,
    pub tags: Vec<String>,
    pub transformed: bool,
    pub body_bytes: usize,
    pub resident_bytes: usize,
    pub storage_bytes: u64,
    pub tier: &'static str,
    pub hits: u64,
    pub age_seconds: u64,
    pub resident_age_seconds: u64,
    pub remaining_ttl_seconds: u64,
}
#[derive(Debug, Clone, Serialize)]
pub struct Dashboard {
    pub domains: Vec<DomainView>,
    pub objects: Vec<ObjectView>,
    pub matching_objects: usize,
    pub matching_body_bytes: usize,
    pub matching_resident_bytes: usize,
    pub matching_cold_bytes: u64,
    pub offset: usize,
    pub limit: usize,
    pub statistics_revision: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColdCleanupRequest {
    pub unused_for_seconds: Option<u64>,
    pub oldest: Option<usize>,
    pub hits_zero: bool,
}
impl Default for ColdCleanupRequest {
    fn default() -> Self {
        Self {
            unused_for_seconds: None,
            oldest: Some(100),
            hits_zero: false,
        }
    }
}
impl ColdCleanupRequest {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.unused_for_seconds.is_some() || self.oldest.is_some() || self.hits_zero,
            "at least one cold-cache cleanup criterion is required"
        );
        if let Some(value) = self.unused_for_seconds {
            ensure!(
                (1..=31_536_000).contains(&value),
                "unused_for_seconds must be 1..31536000"
            );
        }
        if let Some(value) = self.oldest {
            ensure!((1..=10_000).contains(&value), "oldest must be 1..10000");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ColdCleanupResult {
    pub removed_entries: usize,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ColdCleanupJob {
    pub id: u64,
    pub status: &'static str,
    pub removed_entries: usize,
    pub freed_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
struct Entry {
    base_key: Key,
    vary: Vec<String>,
    scope: String,
    scheme: String,
    authority: String,
    domain: String,
    path: String,
    target: String,
    tags: Vec<String>,
    created_at: SystemTime,
    headers: Arc<HeaderMap>,
    body: Bytes,
    body_allocated: usize,
    received: Instant,
    last_access: Instant,
    resident_since: Instant,
    resident_age_base: Duration,
    initial_age: Duration,
    ttl: u64,
    stale_while_revalidate: u64,
    stale_if_error: u64,
    must_revalidate: bool,
    proxy_revalidate: bool,
    origin_etag: Option<HeaderValue>,
    origin_last_modified: Option<HeaderValue>,
    cost: usize,
    sequence: u64,
    hits: u64,
    transformed: bool,
    skip_compression: bool,
    requires_revalidation: bool,
}

#[allow(clippy::ptr_arg)]
fn hot_entry_cost(
    body_allocated: usize,
    headers: &HeaderMap,
    vary: &Vec<String>,
    scope: &String,
    scheme: &String,
    authority: &String,
    domain: &String,
    path: &String,
    target: &String,
    tags: &Vec<String>,
    origin_etag: Option<&HeaderValue>,
    origin_last_modified: Option<&HeaderValue>,
) -> usize {
    let index_heap = std::mem::size_of::<Key>()
        .saturating_add(std::mem::size_of::<(u64, Key)>())
        .saturating_add(32)
        .saturating_add(2usize.saturating_mul(std::mem::size_of::<Key>()))
        .saturating_add(32)
        .saturating_add(32);
    let string_heap = |value: &String| value.capacity();
    let string_vec_heap = |values: &Vec<String>| {
        values
            .capacity()
            .saturating_mul(std::mem::size_of::<String>())
            .saturating_add(values.iter().map(String::capacity).sum::<usize>())
    };
    let header_heap = headers
        .iter()
        .map(|(name, value)| {
            name.as_str()
                .len()
                .saturating_add(value.as_bytes().len())
                .saturating_add(64)
        })
        .sum::<usize>();
    body_allocated
        .saturating_add(std::mem::size_of::<Entry>())
        .saturating_add(std::mem::size_of::<HeaderMap>())
        .saturating_add(2 * std::mem::size_of::<usize>())
        .saturating_add(index_heap)
        .saturating_add(header_heap)
        .saturating_add(string_vec_heap(vary))
        .saturating_add(string_heap(scope))
        .saturating_add(string_heap(scheme))
        .saturating_add(string_heap(authority))
        .saturating_add(string_heap(domain))
        .saturating_add(string_heap(path))
        .saturating_add(string_heap(target))
        .saturating_add(string_vec_heap(tags))
        .saturating_add(origin_etag.map_or(0, |value| value.as_bytes().len()))
        .saturating_add(origin_last_modified.map_or(0, |value| value.as_bytes().len()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ColdFile {
    format: u8,
    key: String,
    #[serde(default)]
    base_key: String,
    #[serde(default)]
    vary: Vec<String>,
    revision: u64,
    #[serde(default)]
    scope_revision: u64,
    scope: String,
    #[serde(default = "default_cache_scheme")]
    scheme: String,
    #[serde(default)]
    authority: String,
    domain: String,
    path: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    created_at_ms: u64,
    headers: Vec<(String, String)>,
    body_file: String,
    body_bytes: usize,
    body_sha256: String,
    stored_at_ms: u64,
    age_at_store_seconds: u64,
    #[serde(default)]
    resident_age_at_store_seconds: u64,
    ttl: u64,
    #[serde(default)]
    stale_while_revalidate: u64,
    #[serde(default)]
    stale_if_error: u64,
    #[serde(default)]
    must_revalidate: bool,
    #[serde(default)]
    proxy_revalidate: bool,
    #[serde(default)]
    origin_etag: Option<String>,
    #[serde(default)]
    origin_last_modified: Option<String>,
    #[serde(default)]
    last_access_ms: u64,
    hits: u64,
    #[serde(default)]
    transformed: bool,
    skip_compression: bool,
    requires_revalidation: bool,
}

#[derive(Clone)]
struct ColdEntry {
    base_key: Key,
    vary: Vec<String>,
    revision: u64,
    scope: String,
    scheme: String,
    authority: String,
    domain: String,
    path: String,
    target: String,
    tags: Vec<String>,
    created_at: SystemTime,
    body_path: PathBuf,
    meta_path: PathBuf,
    body_bytes: usize,
    body_sha256: Key,
    disk_bytes: u64,
    stored_at: SystemTime,
    last_access: SystemTime,
    age_at_store_seconds: u64,
    resident_age_at_store_seconds: u64,
    ttl: u64,
    stale_while_revalidate: u64,
    stale_if_error: u64,
    must_revalidate: bool,
    proxy_revalidate: bool,
    has_validator: bool,
    hits: u64,
    transformed: bool,
    sequence: u64,
    generation: u64,
    skip_compression: bool,
    requires_revalidation: bool,
    /// Origin status the object was stored with (see `cached_status`).
    status: u16,
    pinned_reads: usize,
}

#[derive(Default)]
struct ColdStore {
    entries: KeyMap<ColdEntry>,
    variants: KeyMap<Vec<Key>>,
    lru: BTreeMap<u64, Key>,
    bytes: u64,
    sequence: u64,
}

struct ColdDraft {
    key: Key,
    revision: u64,
    scope_revision: u64,
    generation: u64,
    scope_generation: u64,
    key_generation: u64,
    entry: Entry,
    root: PathBuf,
    _memory_lease: TransientLease,
}

#[allow(clippy::large_enum_variant)]
enum ColdCommand {
    Store(ColdDraft),
    Delete(Vec<PathBuf>),
    PurgeDirectory(PathBuf),
}
#[derive(Default)]
struct Store {
    entries: KeyMap<Entry>,
    variants: KeyMap<Vec<Key>>,
    lru: BTreeMap<u64, Key>,
    bytes: usize,
    logical_bytes: usize,
    sequence: u64,
    generation: u64,
    revision: u64,
    control_revision: u64,
    scope_generations: HashMap<String, u64>,
    key_generations: KeyMap<u64>,
}
impl Store {
    fn index_variant(&mut self, base_key: Key, key: Key) {
        let keys = self.variants.entry(base_key).or_default();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    fn remove(&mut self, key: &Key) -> Option<Entry> {
        let entry = self.entries.remove(key)?;
        self.lru.remove(&entry.sequence);
        self.bytes = self.bytes.saturating_sub(entry.cost);
        self.logical_bytes = self.logical_bytes.saturating_sub(entry.body.len());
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
    fn next_sequence(&mut self) -> u64 {
        if self.sequence == u64::MAX {
            self.entries.clear();
            self.variants.clear();
            self.lru.clear();
            self.bytes = 0;
            self.logical_bytes = 0;
            self.sequence = 0;
        }
        self.sequence += 1;
        self.sequence
    }
}
