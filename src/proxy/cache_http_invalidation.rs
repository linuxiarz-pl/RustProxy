fn cache_http_invalidation_method(method: &Method) -> bool {
    method.as_str() == "BAN" || method.as_str() == "PURGE"
}

fn cache_http_invalidation_request(
    method: &Method,
    host: &str,
    vhost: &str,
    scheme: &str,
    request: &Request,
) -> Result<crate::cache::InvalidationRequest, &'static str> {
    let mut lengths = request
        .headers()
        .get_all(::http::header::CONTENT_LENGTH)
        .iter();
    if let Some(length) = lengths.next() {
        if lengths.next().is_some() || length.as_bytes() != b"0" {
            return Err("BAN/PURGE must not contain a request body");
        }
    }
    if request.headers().contains_key(::http::header::UPGRADE)
        || request
            .headers()
            .contains_key(::http::header::TRANSFER_ENCODING)
        || !request.body().is_end_stream()
    {
        return Err("BAN/PURGE must not contain a request body or upgrade");
    }
    let target = request
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    if target.len() > 4096 || !target.starts_with('/') {
        return Err("invalid BAN/PURGE target");
    }
    let operation = if method.as_str() == "BAN" {
        crate::cache::InvalidationOperation::Ban
    } else {
        crate::cache::InvalidationOperation::Purge
    };
    let selector = if method.as_str() == "BAN" {
        crate::cache::InvalidationSelector::Prefix
    } else {
        crate::cache::InvalidationSelector::Exact
    };
    if request
        .headers()
        .get_all("x-rustproxy-ban-ttl")
        .iter()
        .count()
        > 1
        || request
            .headers()
            .get_all("x-rustproxy-confirm-wide")
            .iter()
            .count()
            > 1
    {
        return Err("duplicate BAN/PURGE control header");
    }
    let mut ttl_seconds = None;
    if method.as_str() == "BAN" {
        if let Some(value) = request.headers().get("x-rustproxy-ban-ttl") {
            let seconds = value
                .to_str()
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or("invalid BAN TTL")?;
            if !(1..=604_800).contains(&seconds) {
                return Err("BAN TTL must be 1..604800");
            }
            ttl_seconds = Some(seconds);
        }
    } else if request.headers().contains_key("x-rustproxy-ban-ttl") {
        return Err("BAN TTL is only supported for BAN");
    }
    let confirm_wide = request
        .headers()
        .get("x-rustproxy-confirm-wide")
        .is_some_and(|value| value == "1");
    if target == "/" && method.as_str() == "BAN" && !confirm_wide {
        return Err("BAN / requires X-RustProxy-Confirm-Wide: 1");
    }
    if request.headers().contains_key("x-rustproxy-confirm-wide") && !confirm_wide {
        return Err("invalid wide confirmation header");
    }
    if method.as_str() != "BAN" && request.headers().contains_key("x-rustproxy-confirm-wide") {
        return Err("wide confirmation is only supported for BAN");
    }
    if !matches!(scheme, "http" | "https") {
        return Err("invalid request scheme");
    }
    let authority = if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    Ok(crate::cache::InvalidationRequest {
        operation,
        selector,
        value: format!("{scheme}://{authority}{target}"),
        host: Some(host.to_owned()),
        vhost: Some(vhost.to_owned()),
        ttl_seconds,
        confirm_wide,
    })
}

/// Request headers that select cache tags for HTTP PURGE/BAN, compatible with the Varnish xkey
/// module (`xkey-purge`) and Fastly (`Surrogate-Key`). Values are space- or comma-separated tags.
const CACHE_HTTP_TAG_HEADERS: [&str; 2] = ["xkey-purge", "surrogate-key"];
const CACHE_HTTP_MAX_TAGS: usize = 64;

/// PURGE/BAN by cache tag: returns `None` when the request carries no tag header (then the URL
/// target is used as before). With tags the target path is ignored and every tag is invalidated
/// across all hosts of the vhost: PURGE removes tagged objects now, BAN adds one tag ban each.
fn cache_http_tag_invalidation_requests(
    method: &Method,
    vhost: &str,
    request: &Request,
) -> Result<Option<Vec<crate::cache::InvalidationRequest>>, &'static str> {
    let mut values = Vec::new();
    for name in CACHE_HTTP_TAG_HEADERS {
        for value in request.headers().get_all(name) {
            values.push(value.to_str().map_err(|_| "invalid cache tag header")?);
        }
    }
    if values.is_empty() {
        return Ok(None);
    }
    let mut lengths = request
        .headers()
        .get_all(::http::header::CONTENT_LENGTH)
        .iter();
    if let Some(length) = lengths.next() {
        if lengths.next().is_some() || length.as_bytes() != b"0" {
            return Err("BAN/PURGE must not contain a request body");
        }
    }
    if request.headers().contains_key(::http::header::UPGRADE)
        || request
            .headers()
            .contains_key(::http::header::TRANSFER_ENCODING)
        || !request.body().is_end_stream()
    {
        return Err("BAN/PURGE must not contain a request body or upgrade");
    }
    if request.headers().contains_key("x-rustproxy-confirm-wide") {
        return Err("wide confirmation is not used with cache tags");
    }
    let ban = method.as_str() == "BAN";
    let mut ttl_seconds = None;
    if request.headers().get_all("x-rustproxy-ban-ttl").iter().count() > 1 {
        return Err("duplicate BAN/PURGE control header");
    }
    if let Some(value) = request.headers().get("x-rustproxy-ban-ttl") {
        if !ban {
            return Err("BAN TTL is only supported for BAN");
        }
        let seconds = value
            .to_str()
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or("invalid BAN TTL")?;
        if !(1..=604_800).contains(&seconds) {
            return Err("BAN TTL must be 1..604800");
        }
        ttl_seconds = Some(seconds);
    }
    let mut tags: Vec<String> = Vec::new();
    for raw in values
        .iter()
        .flat_map(|value| value.split(|c: char| c == ',' || c.is_ascii_whitespace()))
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
    {
        if raw.len() > 128
            || !raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/'))
        {
            return Err("invalid cache tag");
        }
        if !tags.iter().any(|tag| tag == raw) {
            if tags.len() >= CACHE_HTTP_MAX_TAGS {
                return Err("too many cache tags (at most 64 per request)");
            }
            tags.push(raw.to_owned());
        }
    }
    if tags.is_empty() {
        return Err("cache tag header is empty");
    }
    let operation = if ban {
        crate::cache::InvalidationOperation::Ban
    } else {
        crate::cache::InvalidationOperation::Purge
    };
    Ok(Some(
        tags.into_iter()
            .map(|tag| crate::cache::InvalidationRequest {
                operation,
                selector: crate::cache::InvalidationSelector::Tag,
                value: tag,
                host: None,
                vhost: Some(vhost.to_owned()),
                ttl_seconds,
                confirm_wide: false,
            })
            .collect(),
    ))
}

async fn cache_http_invalidation(
    state: &Arc<App>,
    snapshot: &crate::config::Snapshot,
    frontend: Option<&Arc<crate::config::CompiledFrontend>>,
    host: &str,
    request: Request,
    client_ip: std::net::IpAddr,
    peer_ip: std::net::IpAddr,
    scheme: &str,
) -> Response {
    let Some(frontend) = frontend else {
        return error(
            StatusCode::NOT_FOUND,
            "RustProxy: no matching vhost for cache invalidation\n",
        );
    };
    if snapshot.forwarding.trusted(peer_ip) && crate::vhost::canonical_ip(peer_ip) == client_ip {
        return error(
            StatusCode::FORBIDDEN,
            "RustProxy: missing trusted proxy client identity\n",
        );
    }
    // The resolved vhost cache settings carry the per-vhost allowlist when
    // configured, otherwise the inherited global allowlist.
    if !frontend.cache.permits_http_invalidation(client_ip) {
        return error(
            StatusCode::FORBIDDEN,
            "RustProxy: BAN/PURGE client IP is not allowed\n",
        );
    }
    let requested = match cache_http_tag_invalidation_requests(
        request.method(),
        &frontend.id,
        &request,
    ) {
        Ok(Some(tags)) => tags,
        Ok(None) => match cache_http_invalidation_request(
            request.method(),
            host,
            &frontend.id,
            scheme,
            &request,
        ) {
            Ok(requested) => vec![requested],
            Err(reason) => return error(StatusCode::BAD_REQUEST, reason),
        },
        Err(reason) => return error(StatusCode::BAD_REQUEST, reason),
    };
    let tag_request = requested
        .first()
        .is_some_and(|first| first.selector == crate::cache::InvalidationSelector::Tag);
    let method = request.method().clone();
    drop(request);
    let limits = crate::cache::MaintenanceLimits::from_settings(&snapshot.envelope.config.cache);
    let permit = match state.cache_invalidation.acquire(limits).await {
        Ok(permit) => permit,
        Err(busy) => {
            tracing::warn!(
                ?busy,
                %client_ip,
                host,
                waiting = state.cache_invalidation.waiting(),
                "cache HTTP invalidation rejected: maintenance busy"
            );
            let mut response = error(
                StatusCode::TOO_MANY_REQUESTS,
                "RustProxy: cache maintenance busy\n",
            );
            response.headers_mut().insert(
                ::http::header::RETRY_AFTER,
                HeaderValue::from(limits.retry_after_seconds()),
            );
            return response;
        }
    };
    let targets = requested
        .iter()
        .map(|item| item.value.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let detail = if tag_request {
        format!(
            "client_ip={client_ip}; method={}; host={host}; vhost={}; tags={targets:?}",
            method, frontend.id
        )
    } else {
        format!(
            "client_ip={client_ip}; method={}; host={host}; vhost={}; target={targets:?}",
            method, frontend.id
        )
    };
    if let Err(audit_error) = state
        .store
        .audit(
            &format!("http:{client_ip}"),
            "cache.http_invalidate",
            &detail,
        )
        .await
    {
        tracing::error!(error = %audit_error, "cache HTTP invalidation audit failed");
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "RustProxy: cache maintenance unavailable\n",
        );
    }
    let cache = state.cache.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        requested
            .into_iter()
            .map(|item| cache.invalidate(item))
            .collect::<anyhow::Result<Vec<_>>>()
    })
    .await;
    let mut results = match result {
        Ok(Ok(results)) => results,
        Ok(Err(invalid)) => {
            tracing::warn!(reason = %invalid, "cache HTTP invalidation rejected");
            return error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "RustProxy: invalid cache maintenance request\n",
            );
        }
        Err(_) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RustProxy: cache maintenance failed\n",
            )
        }
    };
    let code = if results
        .first()
        .is_some_and(|result| result.operation == crate::cache::InvalidationOperation::Ban)
    {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    let body = if tag_request {
        let affected: usize = results.iter().map(|result| result.affected_entries).sum();
        serde_json::json!({"results": results, "affected_entries": affected})
    } else {
        serde_json::json!({"result": results.pop()})
    };
    let mut response = (code, axum::Json(body)).into_response();
    response
        .headers_mut()
        .insert(::http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
