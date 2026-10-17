use super::{
    filesystem::{path_components, secure_open_sync, FilesystemRoot, Opened},
    response::accepts_content_encoding,
    CompiledService,
};
use anyhow::{ensure, Result};
use axum::{body::Body, response::Response};
use http::{header::LOCATION, HeaderMap, HeaderValue, StatusCode};
use std::io;

pub(super) async fn open_components(service: &CompiledService, components: Vec<String>) -> io::Result<Opened> {
    let root = FilesystemRoot::for_service(service);
    tokio::task::spawn_blocking(move || secure_open_sync(&root, &components))
        .await
        .map_err(|_| io::Error::other("Web Server filesystem task failed"))?
}

fn target_path_and_query(
    raw: &str,
    uri_path: &str,
    query: Option<&str>,
) -> Result<(String, Option<String>)> {
    let query_string = query.unwrap_or("");
    let expanded = raw
        .replace("$uri", uri_path)
        .replace("$query_string", query_string);
    let (path, query) = match expanded.split_once('?') {
        Some((path, query)) => (path.to_owned(), Some(query.to_owned())),
        None => (expanded, query.map(str::to_owned)),
    };
    ensure!(path.starts_with('/'), "Web Server internal target must start with /");
    crate::acl::validate_decoded_routing_path(&path)
        .map_err(|_| anyhow::anyhow!("invalid Web Server internal target"))?;
    Ok((path, query))
}

pub(super) enum RewriteOutcome {
    Internal { path: String, query: Option<String> },
    Redirect(Response),
}

pub(super) fn apply_rewrites(
    service: &CompiledService,
    path: &str,
    query: Option<&str>,
) -> Result<RewriteOutcome> {
    let mut path = path.to_owned();
    let mut query = query.map(str::to_owned);
    for rule in &service.rewrites {
        if !rule.pattern.is_match(&path) {
            continue;
        }
        let replacement = rule
            .pattern
            .replace(&path, rule.replacement.as_str())
            .to_string();
        let (next_path, next_query) = target_path_and_query(
            &replacement,
            &path,
            query.as_deref(),
        )?;
        if let Some(status) = rule.status {
            let mut target = next_path;
            if let Some(query) = next_query.filter(|value| !value.is_empty()) {
                target.push('?');
                target.push_str(&query);
            }
            let mut response = Response::new(Body::empty());
            *response.status_mut() = status;
            response
                .headers_mut()
                .insert(LOCATION, HeaderValue::from_str(&target)?);
            return Ok(RewriteOutcome::Redirect(response));
        }
        path = next_path;
        query = next_query;
    }
    Ok(RewriteOutcome::Internal { path, query })
}

pub(super) enum TryFilesOutcome {
    Path { path: String, query: Option<String> },
    Status(StatusCode),
}

pub(super) async fn resolve_try_files(
    service: &CompiledService,
    path: &str,
    query: Option<&str>,
) -> Result<TryFilesOutcome> {
    if service.try_files.is_empty() {
        return Ok(TryFilesOutcome::Path {
            path: path.to_owned(),
            query: query.map(str::to_owned),
        });
    }
    for (index, raw) in service.try_files.iter().enumerate() {
        if let Some(status) = raw.strip_prefix('=') {
            let status = StatusCode::from_u16(status.parse::<u16>()?)?;
            return Ok(TryFilesOutcome::Status(status));
        }
        let (candidate, candidate_query) = target_path_and_query(raw, path, query)?;
        let last = index + 1 == service.try_files.len();
        if last {
            return Ok(TryFilesOutcome::Path {
                path: candidate,
                query: candidate_query,
            });
        }
        let components = path_components(&candidate)?;
        if open_components(service, components).await.is_ok() {
            return Ok(TryFilesOutcome::Path {
                path: candidate,
                query: candidate_query,
            });
        }
    }
    Ok(TryFilesOutcome::Status(StatusCode::NOT_FOUND))
}

pub(super) async fn select_precompressed(
    service: &CompiledService,
    components: &[String],
    headers: &HeaderMap,
) -> Option<(Opened, &'static str)> {
    if !service.precompressed.enabled || components.is_empty() {
        return None;
    }
    // Multipart byte ranges mix MIME boundaries with representation bytes. Keep
    // those responses on the identity representation so Content-Encoding never
    // describes only the individual file fragments.
    if headers
        .get("range")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains(','))
    {
        return None;
    }
    let candidates = [
        (service.precompressed.brotli, "br", ".br"),
        (service.precompressed.gzip, "gzip", ".gz"),
    ];
    for (enabled, encoding, suffix) in candidates {
        if !enabled || !accepts_content_encoding(headers, encoding) {
            continue;
        }
        let mut sidecar = components.to_vec();
        let Some(last) = sidecar.last_mut() else { continue };
        last.push_str(suffix);
        if let Ok(opened) = open_components(service, sidecar).await {
            if opened.metadata.is_file() {
                return Some((opened, encoding));
            }
        }
    }
    None
}

