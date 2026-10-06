//! Streaming content negotiation. No compression of private, ranged, upgraded,
//! event-stream or no-transform responses. No full-body aggregation.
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

/// A u64 predicate independent of tower-http's version-specific SizeAbove type.
/// Unknown-size streams are compressed without buffering, like tower-http.
#[derive(Clone, Copy)]
struct MinimumSize(u64);
impl Predicate for MinimumSize {
    fn should_compress<B: http_body::Body>(&self, response: &http::Response<B>) -> bool {
        let size = response
            .headers()
            .get(http::header::CONTENT_LENGTH)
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
            gzip: false,
            br: false,
            zstd: false,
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
}
#[derive(Clone)]
pub struct Skip;

/// Internal proof that a request carrying Cookie may still be compressed.
/// Only shared-cache HITs accepted by cache policy and local static Web Server
/// responses set this marker; arbitrary authenticated/dynamic responses do not.
#[derive(Clone, Copy)]
pub struct AllowCookie;

/// Encoding applied by RustProxy itself. This marker is kept in response
/// extensions so accounting never has to infer the selected codec from a
/// header that later response rules may rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppliedEncoding {
    Gzip,
    Brotli,
    Zstd,
    Deflate,
}
impl AppliedEncoding {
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
pub fn private_or_no_transform(headers: &HeaderMap) -> bool {
    headers.contains_key("set-cookie")
        || headers
            .get_all("cache-control")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| {
                v.split(',').any(|d| {
                    matches!(
                        d.trim()
                            .split('=')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase()
                            .as_str(),
                        "no-store" | "private" | "no-transform"
                    )
                })
            })
}
fn no_transform(headers: &HeaderMap) -> bool {
    headers
        .get_all("cache-control")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|v| v.trim().eq_ignore_ascii_case("no-transform"))
        })
}
fn eligible(
    response: &Response,
    request: &HeaderMap,
    method: &Method,
    settings: &Settings,
) -> bool {
    if response.extensions().get::<Skip>().is_some()
        || private_or_no_transform(response.headers())
        || !settings.enabled()
        || method == Method::HEAD
        || response.status().is_informational()
        || response.status().as_u16() == 204
        || response.status().as_u16() == 304
        || response.headers().contains_key("content-encoding")
        || response.headers().contains_key("content-range")
        || response.headers().contains_key("set-cookie")
        || response.headers().contains_key("upgrade")
        || request.contains_key("range")
        || request.contains_key("authorization")
        || (request.contains_key("cookie")
            && response.extensions().get::<AllowCookie>().is_none())
        || no_transform(request)
        || no_transform(response.headers())
    {
        return false;
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.starts_with("text/event-stream") {
        return false;
    }
    content_type.starts_with("text/")
        || content_type.starts_with("application/json")
        || content_type.starts_with("application/javascript")
        || content_type.starts_with("application/xml")
        || content_type.starts_with("image/svg+xml")
        || content_type.starts_with("application/wasm")
        || content_type
            .split(';')
            .next()
            .is_some_and(|v| v.ends_with("+json") || v.ends_with("+xml"))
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
    // Multiple Accept-Encoding lines are meaningful and must all be retained.
    for value in headers.get_all("accept-encoding") {
        request
            .headers_mut()
            .append("accept-encoding", value.clone());
    }
    let mut response = match compression.oneshot(request).await {
        Ok(response) => response.map(Body::new),
        Err(never) => match never {},
    };
    if response.headers().contains_key("content-encoding") {
        if let Some(applied) = response
            .headers()
            .get("content-encoding")
            .and_then(|value| value.to_str().ok())
            .and_then(AppliedEncoding::from_header)
        {
            response.extensions_mut().insert(applied);
        }
        // A strong validator for identity bytes is not a strong validator of the
        // compressed bytes. Preserve semantic validation as a weak ETag.
        if let Some(value) = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
        {
            if !value.starts_with("W/") {
                if let Ok(weak) = HeaderValue::from_str(&format!("W/{value}")) {
                    response.headers_mut().insert("etag", weak);
                } else {
                    response.headers_mut().remove("etag");
                }
            }
        }
        for field in ["content-md5", "digest", "content-digest", "accept-ranges"] {
            response.headers_mut().remove(field);
        }
    }
    response
}
#[cfg(test)]
include!("compression/tests.rs");
