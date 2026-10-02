//! Bounded administrator-authored responses. No filesystem paths, templates,
//! external fetches, or user input interpolation on the request path.
use anyhow::{ensure, Result};
use axum::{body::Body, response::Response};
use http::{HeaderValue, Method, StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_HTML_BYTES: usize = 32 * 1024;
pub const ERROR_CODES: [u16; 11] = [400, 401, 403, 404, 408, 413, 429, 500, 502, 503, 504];
pub const BUILTIN_ERROR_CODES: [u16; 6] = [401, 403, 404, 429, 503, 504];

/// Built-in operational gateway pages. They are deliberately not marked as
/// `PageServed`, so an administrator-configured vhost/global error page can
/// still replace them in the normal response policy pass.
pub fn builtin_gateway_error(status: StatusCode) -> Option<&'static str> {
    match status {
        StatusCode::UNAUTHORIZED => Some(include_str!("admin/web/error_401.html")),
        StatusCode::FORBIDDEN => Some(include_str!("admin/web/error_403.html")),
        StatusCode::NOT_FOUND => Some(include_str!("admin/web/error_404.html")),
        StatusCode::TOO_MANY_REQUESTS => Some(include_str!("admin/web/error_429.html")),
        StatusCode::SERVICE_UNAVAILABLE => Some(include_str!("admin/web/error_503.html")),
        StatusCode::GATEWAY_TIMEOUT => Some(include_str!("admin/web/error_504.html")),
        _ => None,
    }
}
fn builtin_application_page(status: StatusCode) -> String {
    if let Some(page) = builtin_gateway_error(status) { return page.to_owned(); }
    let reason = status.canonical_reason().unwrap_or("Application response");
    format!(r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{code} {reason}</title><style>body{{font-family:system-ui,sans-serif;max-width:42rem;margin:12vh auto;padding:0 1.5rem;color:#1f2937}}h1{{font-size:4rem;margin:0}}p{{font-size:1.1rem;color:#4b5563}}</style></head><body><h1>{code}</h1><p>{reason}</p><p>RustProxy</p></body></html>"#, code=status.as_u16(), reason=reason)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Welcome,
    Empty,
    Html,
    Builtin,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Page {
    pub kind: Kind,
    /// None retains an error's original status (or 200 for a static vhost).
    pub status: Option<u16>,
    pub html: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalPages {
    pub errors: BTreeMap<u16, Page>,
    pub direct_ip: Option<Page>,
    pub unknown_host: Option<Page>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VhostPages {
    /// A static/maintenance vhost response; no upstream request is made.
    pub response: Option<Page>,
    /// Only when the hostname is bound here but no path route matches.
    pub fallback: Option<Page>,
    pub errors: BTreeMap<u16, Page>,
}
#[derive(Clone)]
pub struct PageServed;
/// Marker for the built-in no-application placeholder. The outer proxy layer
/// keeps this response deliberately minimal: no cache storage and no optional
/// server/diagnostic/security/compression decoration.
#[derive(Clone)]
pub struct MinimalWelcome;

impl Page {
    pub fn validate_local_response(&self) -> Result<()> {
        ensure!(
            self.html.len() <= MAX_HTML_BYTES,
            "custom page HTML exceeds 32 KiB"
        );
        if let Some(status) = self.status {
            ensure!(
                (200..=599).contains(&status) && StatusCode::from_u16(status).is_ok(),
                "local response status must be 200..599"
            );
            ensure!(
                !matches!(status, 204 | 205 | 304) || matches!(self.kind, Kind::Empty),
                "204, 205 and 304 require an empty page"
            );
        }
        ensure!(
            !matches!(self.kind, Kind::Html) || !self.html.trim().is_empty(),
            "HTML page cannot be blank; use empty mode"
        );
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.html.len() <= MAX_HTML_BYTES,
            "custom page HTML exceeds 32 KiB"
        );
        if let Some(status) = self.status {
            ensure!(
                matches!(
                    status,
                    200 | 204
                        | 400
                        | 401
                        | 403
                        | 404
                        | 408
                        | 410
                        | 413
                        | 429
                        | 500
                        | 502
                        | 503
                        | 504
                ),
                "unsupported custom page status"
            );
            ensure!(
                status != 204 || matches!(self.kind, Kind::Empty),
                "204 requires an empty page"
            );
        }
        ensure!(
            !matches!(self.kind, Kind::Html) || !self.html.trim().is_empty(),
            "HTML page cannot be blank; use empty mode"
        );
        Ok(())
    }
    fn body(&self, status: StatusCode) -> String {
        match self.kind {
            Kind::Empty => String::new(),
            Kind::Html => self.html.clone(),
            Kind::Welcome => include_str!("admin/web/demo.html").to_owned(),
            Kind::Builtin => builtin_application_page(status),
        }
    }
    pub fn render(&self, default_status: StatusCode) -> Response {
        let status = self
            .status
            .and_then(|v| StatusCode::from_u16(v).ok())
            .unwrap_or(default_status);
        let bodyless = matches!(status, StatusCode::NO_CONTENT | StatusCode::RESET_CONTENT | StatusCode::NOT_MODIFIED);
        let body = if bodyless { String::new() } else { self.body(status) };
        let length = body.len();
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = status;
        let headers = response.headers_mut();
        headers.insert(
            "content-type",
            HeaderValue::from_static(if matches!(self.kind, Kind::Empty) {
                "text/plain; charset=utf-8"
            } else {
                "text/html; charset=utf-8"
            }),
        );
        if !bodyless {
            if let Ok(value) = HeaderValue::from_str(&length.to_string()) {
                headers.insert("content-length", value);
            }
        }
        // The built-in placeholder is intentionally lean. `no-store` prevents
        // intermediary/browser caching; optional proxy headers are skipped later
        // by the response observer. Custom HTML/empty pages retain nosniff.
        headers.insert("cache-control", HeaderValue::from_static("no-store"));
        if matches!(self.kind, Kind::Welcome) {
            response.extensions_mut().insert(MinimalWelcome);
        } else {
            headers.insert(
                "x-content-type-options",
                HeaderValue::from_static("nosniff"),
            );
        }
        response.extensions_mut().insert(PageServed);
        response
    }
    pub fn serve(&self, method: &Method, default_status: StatusCode) -> Response {
        if !matches!(*method, Method::GET | Method::HEAD) {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
            response
                .headers_mut()
                .insert("allow", HeaderValue::from_static("GET, HEAD"));
            response
                .headers_mut()
                .insert("cache-control", HeaderValue::from_static("no-store"));
            response.extensions_mut().insert(PageServed);
            return response;
        }
        self.render(default_status)
    }
}
fn validate_errors(errors: &BTreeMap<u16, Page>) -> Result<()> {
    ensure!(
        errors.len() <= ERROR_CODES.len(),
        "too many custom error pages"
    );
    for (code, page) in errors {
        ensure!(ERROR_CODES.contains(code), "unsupported error page code");
        page.validate()?;
    }
    Ok(())
}
impl GlobalPages {
    pub fn validate(&self) -> Result<()> {
        validate_errors(&self.errors)?;
        for page in [&self.direct_ip, &self.unknown_host].into_iter().flatten() {
            page.validate()?;
        }
        Ok(())
    }
}
impl VhostPages {
    pub fn validate(&self) -> Result<()> {
        validate_errors(&self.errors)?;
        for page in [&self.response, &self.fallback].into_iter().flatten() {
            page.validate()?;
        }
        Ok(())
    }
}
/// Replace only the representation. Preserve authentication challenges and other
/// protocol headers; remove old representation metadata and untrusted cookies.
pub fn replace_error(response: &mut Response, page: &Page) {
    if response.extensions().get::<PageServed>().is_some() {
        return;
    }
    let mut replacement = page.render(response.status());
    for name in [
        "www-authenticate",
        "proxy-authenticate",
        "allow",
        "retry-after",
    ] {
        for value in response.headers().get_all(name) {
            replacement.headers_mut().append(name, value.clone());
        }
    }
    *response = replacement;
}
pub fn literal_ip_authority(value: &str) -> bool {
    !value.contains('@')
        && value
            .parse::<http::uri::Authority>()
            .ok()
            .is_some_and(|authority| {
                authority
                    .host()
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<std::net::IpAddr>()
                    .is_ok()
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    #[tokio::test]
    async fn error_replacement_drops_encoding_and_retains_challenge() {
        let mut response = Response::new(Body::from("compressed bytes"));
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        response.headers_mut().insert(
            "www-authenticate",
            HeaderValue::from_static("Basic realm=\"app\""),
        );
        response
            .headers_mut()
            .insert("content-encoding", HeaderValue::from_static("gzip"));
        response
            .headers_mut()
            .insert("set-cookie", HeaderValue::from_static("secret=1"));
        replace_error(
            &mut response,
            &Page {
                kind: Kind::Html,
                html: "<h1>Sign in</h1>".into(),
                status: None,
            },
        );
        assert_eq!(response.status(), 401);
        assert!(response.headers().contains_key("www-authenticate"));
        assert!(!response.headers().contains_key("content-encoding"));
        assert!(!response.headers().contains_key("set-cookie"));
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            "<h1>Sign in</h1>"
        );
    }
    #[test]
    fn local_page_method_rejection_is_still_marked_non_cacheable() {
        let page = Page::default();
        let response = page.serve(&Method::POST, StatusCode::NOT_FOUND);
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        assert!(response.extensions().get::<PageServed>().is_some());
    }

    #[test]
    fn builtin_gateway_pages_cover_edge_policy_and_gateway_errors() {
        assert!(builtin_gateway_error(StatusCode::UNAUTHORIZED)
            .unwrap()
            .contains("401 - Authentication required"));
        assert!(builtin_gateway_error(StatusCode::FORBIDDEN)
            .unwrap()
            .contains("403 - Access denied"));
        assert!(builtin_gateway_error(StatusCode::NOT_FOUND)
            .unwrap()
            .contains("404 - Not found"));
        assert!(builtin_gateway_error(StatusCode::TOO_MANY_REQUESTS)
            .unwrap()
            .contains("429 - Too many requests"));
        assert!(builtin_gateway_error(StatusCode::SERVICE_UNAVAILABLE)
            .unwrap()
            .contains("503 - Service unavailable"));
        assert!(builtin_gateway_error(StatusCode::GATEWAY_TIMEOUT)
            .unwrap()
            .contains("504 - Gateway timeout"));
        assert!(builtin_gateway_error(StatusCode::BAD_GATEWAY).is_none());
    }
    #[test]
    fn validated_bounded_pages_and_ip_detection() {
        assert!(Page {
            html: "x".repeat(MAX_HTML_BYTES + 1),
            ..Page::default()
        }
        .validate()
        .is_err());
        assert!(Page {
            status: Some(204),
            ..Page::default()
        }
        .validate()
        .is_err());
        assert!(Page {
            kind: Kind::Empty,
            status: Some(204),
            html: String::new()
        }
        .validate()
        .is_ok());
        assert!(Page {
            status: Some(302),
            ..Page::default()
        }
        .validate()
        .is_err());
        for authority in ["127.0.0.1:8080", "[::1]:8443", "10.0.0.1"] {
            assert!(literal_ip_authority(authority));
        }
        for authority in ["app.test:80", "evil@127.0.0.1", "not-an-ip"] {
            assert!(!literal_ip_authority(authority));
        }
    }
    #[test]
    fn local_response_accepts_full_final_status_range_with_bodyless_guards() {
        assert!(Page {
            kind: Kind::Html,
            status: Some(418),
            html: "teapot".into(),
        }
        .validate_local_response()
        .is_ok());
        assert!(Page {
            kind: Kind::Empty,
            status: Some(599),
            html: String::new(),
        }
        .validate_local_response()
        .is_ok());
        assert!(Page {
            kind: Kind::Html,
            status: Some(304),
            html: "not allowed".into(),
        }
        .validate_local_response()
        .is_err());
        assert!(Page {
            kind: Kind::Empty,
            status: Some(600),
            html: String::new(),
        }
        .validate_local_response()
        .is_err());
    }

    #[test]
    fn builtin_welcome_is_minimal_and_never_cacheable() {
        let page = Page::default();
        let response = page.render(StatusCode::OK);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        assert!(!response.headers().contains_key("x-content-type-options"));
        assert!(response.extensions().get::<MinimalWelcome>().is_some());
    }

    #[test]
    fn static_pages_do_not_accept_writes() {
        let page = Page::default();
        assert_eq!(page.serve(&Method::POST, StatusCode::OK).status(), 405);
        assert_eq!(page.serve(&Method::GET, StatusCode::OK).status(), 200);
    }
}
