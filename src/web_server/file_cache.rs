//! Finished answers for small files of a Web Service, kept in memory.
//!
//! An entry holds what `serve_inner` produced for one path, so every rule (MIME type, cache
//! rules, `.htaccess` headers, precompressed variants) has one implementation. A stored answer
//! is used only when the files it came from are unchanged: each request compares the identity
//! (device, inode, size, `mtime`, `ctime`) of every file involved with one `fstatat` call, and
//! once per [`REOPEN_MS`] the files are opened again with all symlink and permission checks.
//! A changed file is therefore never served from memory, not even for a moment.
use super::{
    config::CompiledService,
    fastcgi::php_for_path,
    filesystem::{path_components, secure_open_sync, FilesystemRoot},
    htaccess,
    metrics::ResponseKind,
    response::{accepts_content_encoding, add_service_headers, not_modified},
    security::strip_unnecessary_headers,
    RequestContext, SendfileMode, SymlinkPolicy,
};
use axum::body::Body;
use bytes::Bytes;
use http::{
    header::{
        ACCEPT_ENCODING, CONTENT_LENGTH, ETAG, IF_MATCH, IF_MODIFIED_SINCE, IF_NONE_MATCH,
        IF_RANGE, IF_UNMODIFIED_SINCE, RANGE,
    },
    HeaderMap, HeaderValue, Method, StatusCode, Uri,
};
use std::{
    collections::HashMap,
    ffi::CString,
    fs::Metadata,
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::Path,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, LazyLock, Mutex, RwLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The content of larger files stays on disk; only the headers are kept.
const MAX_BODY: u64 = 256 * 1024;
/// The general path uses `sendfile` from this size when it is enabled.
const SENDFILE_FROM: u64 = 64 * 1024;
/// Memory for all Web Services together.
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
/// The files are opened again after this time, which repeats every check of the path.
const REOPEN_MS: u64 = 1_000;
/// The content is read again after this time. Writes through a memory map can change a file
/// without another `mtime` update.
const REREAD_MS: u64 = 60_000;
const UNUSED_MS: u64 = 300_000;
/// A file changed this recently may change again without a visible new timestamp.
const SETTLED: Duration = Duration::from_secs(2);

static TOTAL: AtomicUsize = AtomicUsize::new(0);
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

fn millis(now: Instant) -> u64 {
    now.saturating_duration_since(*EPOCH).as_millis() as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Identity {
    fn of(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
    #[allow(clippy::unnecessary_cast)] // The field types differ between platforms.
    fn from_stat(stat: &libc::stat) -> Self {
        Self {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
            size: stat.st_size as u64,
            modified: (stat.st_mtime as i64, stat.st_mtime_nsec as i64),
            changed: (stat.st_ctime as i64, stat.st_ctime_nsec as i64),
        }
    }
    fn settled(&self) -> bool {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let limit = now.saturating_sub(SETTLED).as_secs() as i64;
        self.modified.0 < limit && self.changed.0 < limit
    }
}

/// A file the answer depends on; `None` means that it must not exist.
#[derive(Debug)]
struct Probe {
    components: Vec<String>,
    relative: CString,
    identity: Option<Identity>,
}
impl Probe {
    /// Opens the file with every check. `Err` when it exists but cannot be served.
    fn open(service: &CompiledService, components: Vec<String>) -> Result<(Self, bool), ()> {
        let relative = CString::new(components.join("/")).map_err(|_| ())?;
        let (identity, file) = Self::identify(service, &components)?;
        Ok((
            Self {
                components,
                relative,
                identity,
            },
            file,
        ))
    }
    fn identify(
        service: &CompiledService,
        components: &[String],
    ) -> Result<(Option<Identity>, bool), ()> {
        match secure_open_sync(&FilesystemRoot::for_service(service), components) {
            Ok(opened) => Ok((
                Some(Identity::of(&opened.metadata)),
                opened.metadata.is_file(),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((None, false)),
            Err(_) => Err(()),
        }
    }
    fn reopened(&self, service: &CompiledService) -> bool {
        Self::identify(service, &self.components).is_ok_and(|(now, _)| now == self.identity)
    }
    /// The file with the known identity, opened with two system calls.
    fn open_unchanged(&self, service: &CompiledService) -> Option<std::fs::File> {
        use std::os::fd::FromRawFd;
        let root = service.root_handle.opened()?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY;
        if matches!(service.symlink_policy, SymlinkPolicy::Deny) {
            flags |= libc::O_NOFOLLOW;
        }
        let file = match unsafe { libc::openat(root.as_raw_fd(), self.relative.as_ptr(), flags) } {
            // SAFETY: a new descriptor that nothing else owns.
            file @ 0.. => unsafe { std::fs::File::from_raw_fd(file) },
            _ => return None,
        };
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: filled by the successful call.
        let now = Identity::from_stat(&unsafe { stat.assume_init() });
        (self.identity == Some(now)).then_some(file)
    }
    fn unchanged(&self, root: &std::fs::File, flags: libc::c_int) -> bool {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        let result = unsafe {
            libc::fstatat(
                root.as_raw_fd(),
                self.relative.as_ptr(),
                stat.as_mut_ptr(),
                flags,
            )
        };
        if result != 0 {
            return self.identity.is_none()
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound;
        }
        let stat = unsafe { stat.assume_init() };
        self.identity == Some(Identity::from_stat(&stat))
    }
}

pub(crate) struct Entry {
    pub(crate) status: StatusCode,
    /// Headers of the finished Web Service answer, before the rules of the virtual host.
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
    /// Length of a file that is read from disk for every request; `body` is empty then.
    pub(crate) on_disk: Option<u64>,
    /// Wire form for the short request path.
    pub(crate) rendered: RwLock<Vec<Arc<crate::proxy::RenderedFile>>>,
    etag: Option<String>,
    modified: Option<SystemTime>,
    probes: Vec<Probe>,
    created: u64,
    checked: AtomicU64,
    used: AtomicU64,
    charged: AtomicUsize,
}
impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}
impl Entry {
    /// Counts memory kept next to the body. `false` when the common limit does not allow it.
    pub(crate) fn charge(&self, bytes: usize) -> bool {
        if TOTAL.fetch_add(bytes, Ordering::Relaxed) + bytes > MAX_BYTES {
            TOTAL.fetch_sub(bytes, Ordering::Relaxed);
            return false;
        }
        self.charged.fetch_add(bytes, Ordering::Relaxed);
        true
    }
    /// Opens the file of an `on_disk` answer. Every check of the path was made at most
    /// [`REOPEN_MS`] ago for the same file, which the identity of the opened one proves.
    pub(crate) fn open(&self, service: &CompiledService) -> Option<std::fs::File> {
        // The last probe is the file that is sent, see `probes`.
        let probe = self.probes.last()?;
        if let Some(file) = probe.open_unchanged(service) {
            return Some(file);
        }
        let root = FilesystemRoot::for_service(service);
        let opened = secure_open_sync(&root, &probe.components).ok()?;
        (Some(Identity::of(&opened.metadata)) == probe.identity).then_some(opened.file)
    }
    /// With `opened`, the caller compares the file itself when it opens it, see [`Self::open`].
    fn valid(&self, service: &CompiledService, now: u64, opened: bool) -> bool {
        if now.saturating_sub(self.created) > REREAD_MS {
            return false;
        }
        let checked = self.checked.load(Ordering::Relaxed);
        if now.saturating_sub(checked) >= REOPEN_MS {
            if !self.probes.iter().all(|probe| probe.reopened(service)) {
                return false;
            }
            self.checked.store(now, Ordering::Relaxed);
            return true;
        }
        let Some(root) = service.root_handle.opened() else {
            return false;
        };
        let flags = match service.symlink_policy {
            SymlinkPolicy::Deny => libc::AT_SYMLINK_NOFOLLOW,
            SymlinkPolicy::InsideRoot => 0,
        };
        let compared = match opened && self.on_disk.is_some() {
            true => self.probes.len() - 1,
            false => self.probes.len(),
        };
        self.probes[..compared]
            .iter()
            .all(|probe| probe.unchanged(&root, flags))
    }
}
impl Drop for Entry {
    fn drop(&mut self) {
        TOTAL.fetch_sub(self.charged.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

const BROTLI: usize = 1;
const GZIP: usize = 2;
const NOT_MODIFIED: usize = 4;
const VARIANTS: usize = 8;

#[derive(Debug, Default)]
struct Slot {
    entries: [Option<Arc<Entry>>; VARIANTS],
    /// The file is not kept in memory; do not try again before this time.
    skip_until: u64,
}

#[derive(Debug, Default)]
pub(super) struct FileCache {
    /// The answer to a path depends on nothing but the files behind it.
    enabled: bool,
    slots: RwLock<HashMap<Box<str>, Slot>>,
    filling: Mutex<()>,
}

/// Whether two requests for the same path always get the same answer.
pub(super) fn eligible(config: &super::Service, htaccess: Option<&htaccess::Compiled>) -> bool {
    config.file_cache == super::FileCacheMode::Auto
        && config.rewrites.is_empty()
        && (config.try_files.is_empty() || config.try_files[0] == "$uri")
        && htaccess.is_none_or(htaccess::Compiled::answers_depend_on_path_only)
}

impl FileCache {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    fn get(&self, path: &str, variant: usize) -> (Option<Arc<Entry>>, u64) {
        let slots = self.slots.read().unwrap_or_else(|e| e.into_inner());
        match slots.get(path) {
            Some(slot) => (slot.entries[variant].clone(), slot.skip_until),
            None => (None, 0),
        }
    }

    fn remove(&self, path: &str) {
        self.slots
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(path);
    }

    fn skip(&self, path: &str, until: u64) {
        let mut slots = self.slots.write().unwrap_or_else(|e| e.into_inner());
        if slots.len() < MAX_ENTRIES || slots.contains_key(path) {
            slots.entry(path.into()).or_default().skip_until = until;
        }
    }

    /// Makes room (least recently used first) and stores the entry.
    fn insert(&self, path: &str, variant: usize, entry: Arc<Entry>, now: u64) -> bool {
        let size = entry.body.len() + 1024;
        if TOTAL.load(Ordering::Relaxed) + size > MAX_BYTES
            || self.slots.read().unwrap_or_else(|e| e.into_inner()).len() >= MAX_ENTRIES
        {
            // One thread cleans up; the others answer without storing.
            let Ok(_cleaning) = self.filling.try_lock() else {
                return false;
            };
            let mut slots = self.slots.write().unwrap_or_else(|e| e.into_inner());
            let used = |slot: &Slot| {
                slot.entries
                    .iter()
                    .flatten()
                    .map(|entry| entry.used.load(Ordering::Relaxed))
                    .max()
                    .unwrap_or(slot.skip_until)
            };
            slots.retain(|_, slot| now.saturating_sub(used(slot)) < UNUSED_MS);
            let mut order: Vec<_> = slots
                .iter()
                .map(|(path, slot)| (used(slot), path.clone()))
                .collect();
            order.sort_unstable();
            for (_, oldest) in order.into_iter().take(slots.len() / 8 + 1) {
                slots.remove(&oldest);
            }
        }
        if !entry.charge(size) {
            return false;
        }
        self.slots
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .entry(path.into())
            .or_default()
            .entries[variant] = Some(entry);
        true
    }
}

/// The stored answer to a `GET` or `HEAD` request of the general path. Large files are left to
/// `serve_inner`, which streams them.
pub(super) async fn small_answer(
    service: &CompiledService,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
    path: &str,
    now: Instant,
    context: impl Fn() -> RequestContext,
) -> Option<Arc<Entry>> {
    let entry = answer(service, method, headers, uri, path, now, context).await?;
    let sendfile =
        service.sendfile == SendfileMode::Auto && entry.body.len() as u64 >= SENDFILE_FROM;
    (entry.on_disk.is_none() && !sendfile).then_some(entry)
}

/// The stored answer to a `GET` or `HEAD` request, created when the files allow it. `None`
/// leaves the request to `serve_inner`.
pub(crate) async fn answer(
    service: &CompiledService,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
    path: &str,
    now: Instant,
    context: impl Fn() -> RequestContext,
) -> Option<Arc<Entry>> {
    if !service.file_cache.enabled || (method != Method::GET && method != Method::HEAD) {
        return None;
    }
    let mut conditional = false;
    for name in headers.keys() {
        match *name {
            RANGE | IF_RANGE | IF_MATCH | IF_UNMODIFIED_SINCE => return None,
            IF_NONE_MATCH | IF_MODIFIED_SINCE => conditional = true,
            _ => {}
        }
    }
    // A directory without the final slash is redirected.
    if path.ends_with('/') != uri.path().ends_with('/') {
        return None;
    }
    let variant = variant(service, headers);
    // The headers alone, and a `304`, are sent without the file.
    let opened = method == Method::GET && !conditional;
    let entry = get_or_fill(service, uri, path, variant, None, now, opened, &context).await?;
    if !conditional || !not_modified(headers, entry.etag.as_deref(), entry.modified) {
        return Some(entry);
    }
    let validator = entry.headers.get(ETAG)?.clone();
    get_or_fill(
        service,
        uri,
        path,
        variant | NOT_MODIFIED,
        Some(validator),
        now,
        false,
        &context,
    )
    .await
}

/// Sidecar files the client accepts.
fn variant(service: &CompiledService, headers: &HeaderMap) -> usize {
    let mut variant = 0;
    if service.precompressed.enabled {
        if service.precompressed.brotli && accepts_content_encoding(headers, "br") {
            variant |= BROTLI;
        }
        if service.precompressed.gzip && accepts_content_encoding(headers, "gzip") {
            variant |= GZIP;
        }
    }
    variant
}

/// The entry as it is stored, without a look at the file. Never for an answer.
pub(crate) fn peek(
    service: &CompiledService,
    path: &str,
    headers: &HeaderMap,
) -> Option<Arc<Entry>> {
    service.file_cache.get(path, variant(service, headers)).0
}

#[allow(clippy::too_many_arguments)]
async fn get_or_fill(
    service: &CompiledService,
    uri: &Uri,
    path: &str,
    variant: usize,
    validator: Option<HeaderValue>,
    now: Instant,
    opened: bool,
    context: &impl Fn() -> RequestContext,
) -> Option<Arc<Entry>> {
    let cache = &service.file_cache;
    let now = millis(now);
    let (entry, skip_until) = cache.get(path, variant);
    if let Some(entry) = entry {
        if entry.valid(service, now, opened) {
            entry.used.store(now, Ordering::Relaxed);
            return Some(entry);
        }
        cache.remove(path);
    }
    if skip_until > now || php_for_path(service, Path::new(path)).is_some() {
        return None;
    }
    // Rare and large: kept out of the future of every request.
    Box::pin(fill(service, uri, path, variant, validator, now, context)).await
}

async fn fill(
    service: &CompiledService,
    uri: &Uri,
    path: &str,
    variant: usize,
    validator: Option<HeaderValue>,
    now: u64,
    context: &impl Fn() -> RequestContext,
) -> Option<Arc<Entry>> {
    let cache = &service.file_cache;
    let (probes, settled) = probes(service, path, variant)?;
    if !settled {
        cache.skip(path, now + 1_000);
        return None;
    }
    let mut headers = HeaderMap::new();
    let accepted = match variant & (BROTLI | GZIP) {
        0 => None,
        BROTLI => Some("br"),
        GZIP => Some("gzip"),
        _ => Some("br, gzip"),
    };
    if let Some(accepted) = accepted {
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static(accepted));
    }
    let conditional = validator.is_some();
    if let Some(validator) = validator {
        headers.insert(IF_NONE_MATCH, validator);
    }
    let mut response = super::serve::serve_inner(
        service,
        Method::GET,
        headers,
        uri.clone(),
        path,
        Body::empty(),
        context(),
    )
    .await;
    let expected = if conditional {
        StatusCode::NOT_MODIFIED
    } else {
        StatusCode::OK
    };
    if response.status() != expected
        || !matches!(response.extensions().get(), Some(ResponseKind::Static))
    {
        cache.skip(path, now + 1_000);
        return None;
    }
    let length = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if !conditional && length.is_none() {
        return None;
    }
    let on_disk = length.filter(|length| *length > MAX_BODY);
    // The validators of `serve_inner`, before a rule can change the headers.
    let etag = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let modified = response
        .headers()
        .get(http::header::LAST_MODIFIED)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok());
    add_service_headers(&mut response, service);
    htaccess::apply_response(service.htaccess.as_ref(), &mut response, path);
    strip_unnecessary_headers(&mut response, service);
    let (parts, body) = response.into_parts();
    let body = match on_disk {
        Some(_) => Bytes::new(),
        None => http_body_util::BodyExt::collect(body)
            .await
            .ok()?
            .to_bytes(),
    };
    if !conditional && on_disk.is_none() && Some(body.len() as u64) != length
        || !probes.iter().all(|probe| probe.reopened(service))
    {
        return None;
    }
    let entry = Arc::new(Entry {
        status: parts.status,
        headers: parts.headers,
        // The stream buffer can be larger than the file.
        body: Bytes::copy_from_slice(&body),
        on_disk,
        rendered: RwLock::default(),
        etag,
        modified,
        probes,
        created: now,
        checked: AtomicU64::new(now),
        used: AtomicU64::new(now),
        charged: AtomicUsize::new(0),
    });
    cache.insert(path, variant, entry.clone(), now);
    Some(entry)
}

/// The files behind `path`, the one that is sent last, and whether they are old enough to
/// compare timestamps.
fn probes(service: &CompiledService, path: &str, variant: usize) -> Option<(Vec<Probe>, bool)> {
    let mut components = path_components(path).ok()?;
    if path.ends_with('/') {
        // Only the first index file: a later one depends on more missing files.
        let index = htaccess::index_files(service.htaccess.as_ref(), &components, &service.index)
            .first()?;
        components.push(index.clone());
        if php_for_path(service, Path::new(index)).is_some() {
            return None;
        }
    }
    let mut probes = Vec::with_capacity(3);
    let Ok((file, true)) = Probe::open(service, components.clone()) else {
        return None;
    };
    let mut file = Some(file);
    for (bit, suffix) in [(BROTLI, ".br"), (GZIP, ".gz")] {
        if variant & bit == 0 {
            continue;
        }
        let mut sidecar = components.clone();
        if let Some(last) = sidecar.last_mut() {
            last.push_str(suffix);
        }
        let (probe, found) = Probe::open(service, sidecar).ok()?;
        if found {
            probes.extend(file.take());
        }
        probes.push(probe);
        if found {
            break;
        }
    }
    probes.extend(file);
    let settled = probes
        .iter()
        .filter_map(|probe| probe.identity)
        .all(|identity| identity.settled());
    Some((probes, settled))
}

/// Memory held by stored answers of all Web Services.
pub(crate) fn memory_bytes() -> usize {
    TOTAL.load(Ordering::Relaxed)
}
