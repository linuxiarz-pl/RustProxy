use anyhow::{ensure, Result};
use axum::{body::Body, response::Response};
use http::{HeaderMap, HeaderValue, Method, Request};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use tower::{service_fn, ServiceExt};
use tower_http::compression::{
    predicate::{DefaultPredicate, Predicate},
    Compression, CompressionLevel,
};

#[derive(Clone, Copy)]
struct MinimumSize(u64);
impl Predicate for MinimumSize {
    fn should_compress<B: http_body::Body>(&self, response: &http::Response<B>) -> bool {
        let size = response
            .headers()
            .get(::http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .or_else(|| response.body().size_hint().exact());
        size.is_none_or(|size| size >= self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub gzip: bool,
    pub br: bool,
    pub zstd: bool,
    pub deflate: bool,
    pub min_bytes: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            gzip: true,
            br: true,
            zstd: true,
            deflate: false,
            min_bytes: 1024,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (32..=1_048_576).contains(&self.min_bytes),
            "compression.min_bytes must be 32..1048576"
        );
        Ok(())
    }
    pub fn enabled(&self) -> bool {
        self.gzip || self.br || self.zstd || self.deflate
    }
    pub fn scoped(&self, enabled: bool) -> Self {
        if enabled {
            return self.clone();
        }
        let mut disabled = self.clone();
        disabled.gzip = false;
        disabled.br = false;
        disabled.zstd = false;
        disabled.deflate = false;
        disabled
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    pub enabled: Option<bool>,
    pub gzip: Option<bool>,
    pub br: Option<bool>,
    pub zstd: Option<bool>,
    pub deflate: Option<bool>,
}
impl Overrides {
    pub fn resolve(&self, global: &Settings, inherited: &Settings) -> Settings {
        if self.enabled == Some(false) {
            return global.scoped(false);
        }
        let mut resolved = if self.enabled == Some(true) {
            global.clone()
        } else {
            inherited.clone()
        };
        if let Some(enabled) = self.gzip {
            resolved.gzip = enabled && global.gzip;
        }
        if let Some(enabled) = self.br {
            resolved.br = enabled && global.br;
        }
        if let Some(enabled) = self.zstd {
            resolved.zstd = enabled && global.zstd;
        }
        if let Some(enabled) = self.deflate {
            resolved.deflate = enabled && global.deflate;
        }
        resolved.min_bytes = global.min_bytes;
        resolved
    }
}

#[derive(Clone)]
pub struct Skip;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppliedEncoding {
    Gzip,
    Brotli,
    Zstd,
    Deflate,
}
impl AppliedEncoding {
    const PREFERENCE: [Self; 4] = [Self::Zstd, Self::Brotli, Self::Gzip, Self::Deflate];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::Brotli => "br",
            Self::Zstd => "zstd",
            Self::Deflate => "deflate",
        }
    }

    fn enabled(self, settings: &Settings) -> bool {
        match self {
            Self::Gzip => settings.gzip,
            Self::Brotli => settings.br,
            Self::Zstd => settings.zstd,
            Self::Deflate => settings.deflate,
        }
    }

    fn from_header(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "gzip" => Some(Self::Gzip),
            "br" => Some(Self::Brotli),
            "zstd" => Some(Self::Zstd),
            "deflate" => Some(Self::Deflate),
            _ => None,
        }
    }
}

pub fn no_transform(headers: &HeaderMap) -> bool {
    headers
        .get_all(::http::header::CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',').any(|directive| {
                directive
                    .trim()
                    .split('=')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("no-transform")
            })
        })
}

pub(crate) fn request_headers(headers: &HeaderMap) -> HeaderMap {
    let mut selected = HeaderMap::new();
    for name in [
        ::http::header::ACCEPT_ENCODING,
        ::http::header::RANGE,
        ::http::header::CACHE_CONTROL,
    ] {
        for value in headers.get_all(&name) {
            selected.append(name.clone(), value.clone());
        }
    }
    selected
}

fn eligible(
    response: &Response,
    request: &HeaderMap,
    method: &Method,
    settings: &Settings,
) -> bool {
    if response.extensions().get::<Skip>().is_some()
        || !settings.enabled()
        || method == Method::HEAD
        || response.status().is_informational()
        || response.status().as_u16() == 204
        || response.status().as_u16() == 304
        || response
            .headers()
            .contains_key(::http::header::CONTENT_ENCODING)
        || response
            .headers()
            .contains_key(::http::header::CONTENT_RANGE)
        || response.headers().contains_key(::http::header::UPGRADE)
        || request.contains_key(::http::header::RANGE)
        || no_transform(request)
        || no_transform(response.headers())
    {
        return false;
    }
    !response
        .headers()
        .get(::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("text/event-stream")
        })
}

fn quality(raw: &str) -> Option<u16> {
    let value = raw.trim().parse::<f32>().ok()?;
    if !(0.0..=1.0).contains(&value) {
        return None;
    }
    Some((value * 1000.0).round() as u16)
}

pub(crate) fn preferred_encoding(
    headers: &HeaderMap,
    settings: &Settings,
) -> Option<AppliedEncoding> {
    let mut explicit = [None; 4];
    let mut wildcard = None;
    for line in headers.get_all(::http::header::ACCEPT_ENCODING).iter() {
        let Ok(line) = line.to_str() else { continue };
        for item in line.split(',') {
            let mut parts = item.split(';');
            let coding = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            if coding.is_empty() {
                continue;
            }
            let mut q = 1000;
            let mut valid = true;
            for parameter in parts {
                let Some((name, value)) = parameter.trim().split_once('=') else {
                    continue;
                };
                if name.trim().eq_ignore_ascii_case("q") {
                    if let Some(parsed) = quality(value) {
                        q = parsed;
                    } else {
                        valid = false;
                    }
                }
            }
            if !valid {
                continue;
            }
            if coding == "*" {
                wildcard = Some(wildcard.map_or(q, |current: u16| current.max(q)));
                continue;
            }
            if let Some(encoding) = AppliedEncoding::from_header(&coding) {
                let index = match encoding {
                    AppliedEncoding::Zstd => 0,
                    AppliedEncoding::Brotli => 1,
                    AppliedEncoding::Gzip => 2,
                    AppliedEncoding::Deflate => 3,
                };
                explicit[index] = Some(explicit[index].map_or(q, |current: u16| current.max(q)));
            }
        }
    }

    let mut best = None;
    let mut best_q = 0;
    for (index, encoding) in AppliedEncoding::PREFERENCE.into_iter().enumerate() {
        if !encoding.enabled(settings) {
            continue;
        }
        let q = explicit[index].or(wildcard).unwrap_or(0);
        if q > best_q {
            best = Some(encoding);
            best_q = q;
        }
    }
    best.filter(|_| best_q > 0)
}

pub async fn encode(
    response: Response,
    headers: &HeaderMap,
    method: &Method,
    settings: &Settings,
) -> Response {
    if !eligible(&response, headers, method, settings) {
        return response;
    }
    let Some(selected) = preferred_encoding(headers, settings) else {
        return response;
    };
    let mut response = Some(response);
    let service = service_fn(move |_: Request<Body>| {
        let response = response.take().expect("one-shot compression service");
        async move { Ok::<_, Infallible>(response) }
    });
    let compression = Compression::new(service)
        .gzip(settings.gzip)
        .br(settings.br)
        .zstd(settings.zstd)
        .deflate(settings.deflate)
        .quality(CompressionLevel::Fastest)
        .compress_when(DefaultPredicate::new().and(MinimumSize(settings.min_bytes)));
    let mut request = Request::new(Body::empty());
    *request.method_mut() = method.clone();
    request.headers_mut().insert(
        ::http::header::ACCEPT_ENCODING,
        HeaderValue::from_static(selected.as_str()),
    );
    let mut response = match compression.oneshot(request).await {
        Ok(response) => response.map(Body::new),
        Err(never) => match never {},
    };
    if response
        .headers()
        .contains_key(::http::header::CONTENT_ENCODING)
    {
        if let Some(applied) = response
            .headers()
            .get(::http::header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
            .and_then(AppliedEncoding::from_header)
        {
            response.extensions_mut().insert(applied);
        }
        if let Some(value) = response
            .headers()
            .get(::http::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
        {
            if !value.starts_with("W/") {
                if let Ok(weak) = crate::headers::header_value(&format!("W/{value}")) {
                    response.headers_mut().insert(::http::header::ETAG, weak);
                } else {
                    response.headers_mut().remove(::http::header::ETAG);
                }
            }
        }
        for field in ["content-md5", "digest", "content-digest", "accept-ranges"] {
            response.headers_mut().remove(field);
        }
    }
    response
}

/// How the cache stores a response body (Varnish `beresp.do_gzip` / `do_gunzip`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StoreEncoding {
    /// Store the body exactly as received (previous behavior).
    #[default]
    Off,
    /// Decode a compressed backend body and store identity (`do_gunzip`).
    Identity,
    /// Store one gzip representation (`do_gzip`).
    Gzip,
    /// Store one Brotli representation.
    Br,
    /// Store one Zstandard representation.
    Zstd,
}
/// Serde helper: an unset level is omitted so pre-0.51 cache revisions stay stable.
pub fn is_default_level(level: &u8) -> bool {
    *level == 0
}

impl StoreEncoding {
    /// Serde helper: `off` is omitted so pre-0.51 cache revisions stay stable.
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
    pub fn active(self) -> bool {
        self != Self::Off
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Identity => "identity",
            Self::Gzip => "gzip",
            Self::Br => "br",
            Self::Zstd => "zstd",
        }
    }
    pub fn codec(self) -> Option<AppliedEncoding> {
        match self {
            Self::Gzip => Some(AppliedEncoding::Gzip),
            Self::Br => Some(AppliedEncoding::Brotli),
            Self::Zstd => Some(AppliedEncoding::Zstd),
            Self::Off | Self::Identity => None,
        }
    }
    /// Highest accepted explicit level; `0` always selects the codec default.
    pub fn max_level(self) -> u8 {
        match self {
            Self::Gzip => 9,
            Self::Br => 11,
            Self::Zstd => 19,
            Self::Off | Self::Identity => 0,
        }
    }
    pub fn default_level(self) -> u32 {
        match self {
            Self::Gzip => 6,
            Self::Br => 5,
            Self::Zstd => 6,
            Self::Off | Self::Identity => 0,
        }
    }
    pub fn effective_level(self, configured: u8) -> u32 {
        if configured == 0 {
            self.default_level()
        } else {
            u32::from(configured.min(self.max_level()))
        }
    }
}

/// Internal cache header marking a body normalized by `store_compression`.
/// It is persisted with HOT/COLD headers and removed before delivery.
pub const STORED_ENCODING_HEADER: &str = "x-rustproxy-stored-encoding";

/// Response marker for bodies that came from the cache. Delivery may decode such a
/// body when the client does not accept its stored `Content-Encoding`.
#[derive(Debug, Clone, Copy)]
pub struct CachedRepresentation {
    pub normalized: bool,
}

/// A `Content-Encoding` RustProxy cannot decode (unknown or stacked codings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedEncoding;

/// Parses a single `Content-Encoding`. `Ok(None)` is identity; `Err` means an
/// unknown or stacked coding that RustProxy must not reinterpret.
pub fn content_encoding(
    headers: &HeaderMap,
) -> std::result::Result<Option<AppliedEncoding>, UnsupportedEncoding> {
    let mut found = None;
    for value in headers.get_all(::http::header::CONTENT_ENCODING) {
        let text = value.to_str().map_err(|_| UnsupportedEncoding)?;
        for coding in text.split(',') {
            let coding = coding.trim();
            if coding.is_empty() || coding.eq_ignore_ascii_case("identity") {
                continue;
            }
            if found.is_some() {
                return Err(UnsupportedEncoding);
            }
            found = Some(AppliedEncoding::from_header(coding).ok_or(UnsupportedEncoding)?);
        }
    }
    Ok(found)
}

/// Whether the request's `Accept-Encoding` admits `encoding` (`None` = identity).
/// A missing header admits identity only, matching common proxy practice.
pub fn accepts(headers: &HeaderMap, encoding: Option<AppliedEncoding>) -> bool {
    let wanted = encoding.map_or("identity", AppliedEncoding::as_str);
    let mut explicit = None;
    let mut wildcard = None;
    let mut seen = false;
    for line in headers.get_all(::http::header::ACCEPT_ENCODING).iter() {
        let Ok(line) = line.to_str() else { continue };
        for item in line.split(',') {
            let mut parts = item.split(';');
            let coding = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            if coding.is_empty() {
                continue;
            }
            seen = true;
            let mut q = 1000;
            for parameter in parts {
                if let Some((name, value)) = parameter.trim().split_once('=') {
                    if name.trim().eq_ignore_ascii_case("q") {
                        q = quality(value).unwrap_or(0);
                    }
                }
            }
            let coding = if coding == "x-gzip" { "gzip".to_owned() } else { coding };
            if coding == wanted {
                explicit = Some(explicit.map_or(q, |current: u16| current.max(q)));
            } else if coding == "*" {
                wildcard = Some(wildcard.map_or(q, |current: u16| current.max(q)));
            }
        }
    }
    match encoding {
        None => match explicit {
            Some(q) => q > 0,
            None => wildcard.is_none_or(|q| q > 0) || !seen,
        },
        Some(_) => explicit.or(wildcard).is_some_and(|q| q > 0),
    }
}

/// Content types that are worth compressing before storage.
pub fn store_compressible(headers: &HeaderMap) -> bool {
    let Some(content_type) = headers
        .get(::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if media.is_empty() || media == "text/event-stream" || media.starts_with("application/grpc") {
        return false;
    }
    if media.starts_with("text/") {
        return true;
    }
    if media == "image/svg+xml" || media == "image/x-icon" || media == "image/vnd.microsoft.icon"
        || media == "image/bmp"
    {
        return true;
    }
    if media.starts_with("image/")
        || media.starts_with("video/")
        || media.starts_with("audio/")
        || media == "font/woff"
        || media == "font/woff2"
    {
        return false;
    }
    if media.starts_with("font/") {
        return true;
    }
    matches!(
        media.as_str(),
        "application/javascript"
            | "application/x-javascript"
            | "application/ecmascript"
            | "application/json"
            | "application/ld+json"
            | "application/manifest+json"
            | "application/xml"
            | "application/xhtml+xml"
            | "application/rss+xml"
            | "application/atom+xml"
            | "application/wasm"
            | "application/x-font-ttf"
            | "application/x-font-otf"
            | "application/vnd.ms-fontobject"
            | "application/graphql-response+json"
            | "application/problem+json"
            | "application/geo+json"
    ) || media.ends_with("+json")
        || media.ends_with("+xml")
}

/// Decodes a complete body, refusing output larger than `limit`.
pub fn decode_bytes(body: &[u8], encoding: AppliedEncoding, limit: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    fn read_bounded(mut reader: impl Read, limit: usize) -> Result<Vec<u8>> {
        let mut output = Vec::with_capacity(limit.min(256 * 1024));
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let read = reader.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            ensure!(
                output.len().saturating_add(read) <= limit,
                "decoded body exceeds configured limit"
            );
            output.extend_from_slice(&chunk[..read]);
        }
        Ok(output)
    }
    match encoding {
        AppliedEncoding::Gzip => read_bounded(flate2::read::MultiGzDecoder::new(body), limit),
        AppliedEncoding::Deflate => {
            match read_bounded(flate2::read::ZlibDecoder::new(body), limit) {
                Ok(value) => Ok(value),
                Err(_) => read_bounded(flate2::read::DeflateDecoder::new(body), limit),
            }
        }
        AppliedEncoding::Brotli => read_bounded(brotli::Decompressor::new(body, 16 * 1024), limit),
        AppliedEncoding::Zstd => read_bounded(zstd::stream::read::Decoder::new(body)?, limit),
    }
}

/// Compresses a complete body with an explicit level.
pub fn encode_bytes(body: &[u8], encoding: AppliedEncoding, level: u32) -> Result<Vec<u8>> {
    use std::io::Write;
    match encoding {
        AppliedEncoding::Gzip => {
            let mut encoder = flate2::write::GzEncoder::new(
                Vec::with_capacity(body.len() / 3 + 64),
                flate2::Compression::new(level.clamp(1, 9)),
            );
            encoder.write_all(body)?;
            Ok(encoder.finish()?)
        }
        AppliedEncoding::Deflate => {
            let mut encoder = flate2::write::ZlibEncoder::new(
                Vec::with_capacity(body.len() / 3 + 64),
                flate2::Compression::new(level.clamp(1, 9)),
            );
            encoder.write_all(body)?;
            Ok(encoder.finish()?)
        }
        AppliedEncoding::Brotli => {
            let mut output = Vec::with_capacity(body.len() / 3 + 64);
            {
                let mut writer =
                    brotli::CompressorWriter::new(&mut output, 16 * 1024, level.min(11), 22);
                writer.write_all(body)?;
                writer.flush()?;
            }
            Ok(output)
        }
        AppliedEncoding::Zstd => Ok(zstd::bulk::compress(body, level.clamp(1, 19) as i32)?),
    }
}

fn weaken_etag(headers: &mut HeaderMap) {
    if let Some(value) = headers
        .get(::http::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    {
        if !value.starts_with("W/") {
            if let Ok(weak) = crate::headers::header_value(&format!("W/{value}")) {
                headers.insert(::http::header::ETAG, weak);
            } else {
                headers.remove(::http::header::ETAG);
            }
        }
    }
}

/// Ensures `Vary` names `Accept-Encoding` so downstream caches keep representations apart.
pub fn ensure_vary_accept_encoding(headers: &mut HeaderMap) {
    let present = headers.get_all(::http::header::VARY).iter().any(|value| {
        value.to_str().is_ok_and(|text| {
            text.split(',').any(|name| {
                let name = name.trim();
                name == "*" || name.eq_ignore_ascii_case("accept-encoding")
            })
        })
    });
    if !present {
        headers.append(::http::header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
}

/// Result of normalizing a cache body for storage.
pub struct StoredBody {
    pub body: Vec<u8>,
    pub encoding: Option<AppliedEncoding>,
    pub changed: bool,
}

/// Converts `body` (currently `current`) to the representation chosen by `mode`.
/// Bodies are decoded first, so the decoded size is bounded by `limit`.
pub fn normalize_for_store(
    body: &[u8],
    current: Option<AppliedEncoding>,
    mode: StoreEncoding,
    level: u8,
    compressible: bool,
    limit: usize,
) -> Result<StoredBody> {
    let target = if compressible { mode.codec() } else { None };
    if current == target {
        return Ok(StoredBody {
            body: body.to_vec(),
            encoding: current,
            changed: false,
        });
    }
    let identity: std::borrow::Cow<'_, [u8]> = match current {
        Some(encoding) => std::borrow::Cow::Owned(decode_bytes(body, encoding, limit)?),
        None => std::borrow::Cow::Borrowed(body),
    };
    if let Some(codec) = target {
        if identity.len() >= STORE_MIN_BYTES {
            let encoded = encode_bytes(&identity, codec, mode.effective_level(level))?;
            if encoded.len().saturating_mul(100) < identity.len().saturating_mul(95) {
                return Ok(StoredBody {
                    body: encoded,
                    encoding: Some(codec),
                    changed: true,
                });
            }
        }
    }
    if current.is_none() {
        return Ok(StoredBody {
            body: identity.into_owned(),
            encoding: None,
            changed: false,
        });
    }
    Ok(StoredBody {
        body: identity.into_owned(),
        encoding: None,
        changed: true,
    })
}

/// Bodies below this size are stored without compression.
pub const STORE_MIN_BYTES: usize = 256;

/// Rewrites representation headers after `normalize_for_store`.
pub fn apply_stored_headers(headers: &mut HeaderMap, stored: &StoredBody) {
    if stored.changed {
        headers.remove(::http::header::CONTENT_ENCODING);
        if let Some(encoding) = stored.encoding {
            headers.insert(
                ::http::header::CONTENT_ENCODING,
                HeaderValue::from_static(encoding.as_str()),
            );
        }
        weaken_etag(headers);
        for field in ["content-md5", "digest", "content-digest", "repr-digest"] {
            headers.remove(field);
        }
    }
    headers.insert(::http::header::CONTENT_LENGTH, HeaderValue::from(stored.body.len()));
    ensure_vary_accept_encoding(headers);
    headers.insert(
        STORED_ENCODING_HEADER,
        HeaderValue::from_static(stored.encoding.map_or("identity", AppliedEncoding::as_str)),
    );
}

/// Decodes a cached response for a client that does not accept its stored
/// `Content-Encoding`. Responses the client accepts are returned unchanged.
pub async fn negotiate_cached(
    response: Response,
    request: &HeaderMap,
    limit: usize,
) -> (Response, Option<bool>) {
    let Some(marker) = response.extensions().get::<CachedRepresentation>().copied() else {
        return (response, None);
    };
    let status = response.status();
    if status.is_informational()
        || status == http::StatusCode::NO_CONTENT
        || status == http::StatusCode::NOT_MODIFIED
        || response.headers().contains_key(::http::header::CONTENT_RANGE)
    {
        return (response, None);
    }
    let Ok(Some(encoding)) = content_encoding(response.headers()) else {
        return (response, None);
    };
    if accepts(request, Some(encoding)) {
        return (response, marker.normalized.then_some(false));
    }
    let (mut parts, body) = response.into_parts();
    let Ok(collected) = http_body_util::BodyExt::collect(body).await else {
        return (
            Response::from_parts(parts, Body::empty()),
            None,
        );
    };
    let raw = collected.to_bytes();
    let decoded = if raw.len() > 128 * 1024 {
        let input = raw.clone();
        tokio::task::spawn_blocking(move || decode_bytes(&input, encoding, limit))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("decode task failed")))
    } else {
        decode_bytes(&raw, encoding, limit)
    };
    let Ok(decoded) = decoded else {
        return (Response::from_parts(parts, Body::from(raw)), None);
    };
    parts.headers.remove(::http::header::CONTENT_ENCODING);
    parts
        .headers
        .insert(::http::header::CONTENT_LENGTH, HeaderValue::from(decoded.len()));
    weaken_etag(&mut parts.headers);
    ensure_vary_accept_encoding(&mut parts.headers);
    (Response::from_parts(parts, Body::from(decoded)), Some(true))
}

#[cfg(test)]
include!("tests.rs");
