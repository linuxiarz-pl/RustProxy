#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TransformQuery {
    view: Option<String>,
}

async fn transform_status(
    State(state): State<Arc<App>>,
    Query(query): Query<TransformQuery>,
) -> Result<Json<Value>, ApiError> {
    let live = match query.view.as_deref() {
        None => false,
        Some("live") => true,
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "invalid transform view".into(),
            ));
        }
    };
    let snapshot = state.config.load_full();
    let global = &snapshot.envelope.config.transform;
    let resources = crate::transform::resource_usage(global);
    let metrics = state.transform_metrics.view();
    if live {
        return Ok(Json(json!({
            "revision": snapshot.envelope.revision,
            "resources": resources,
            "metrics": metrics
        })));
    }
    let vhosts: Vec<_> = snapshot
        .envelope
        .config
        .vhosts
        .iter()
        .map(|vhost| {
            json!({
                "id": vhost.id,
                "hosts": vhost.frontend.hosts,
                "settings": vhost.transform.resolve(global).ok()
            })
        })
        .collect();
    Ok(Json(json!({
        "revision": snapshot.envelope.revision,
        "settings": global,
        "resources": resources,
        "metrics": metrics,
        "vhosts": vhosts
    })))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PurgeScope {
    vhost: Option<String>,
}
async fn cache_purge(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Query(scope): Query<PurgeScope>,
) -> Result<Json<Value>, ApiError> {
    if let Some(id) = &scope.vhost {
        if !cache_rule_vhosts(&state).iter().any(|host| &host.id == id)
        {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "unknown vhost cache scope".into(),
            ));
        }
    }
    let permit = state
        .cache_invalidation_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "cache maintenance busy".into(),
            )
        })?;
    let detail = format!(
        "scope={}; in-flight fills invalidated",
        scope.vhost.as_deref().unwrap_or("all")
    );
    state
        .store
        .audit(&session.username, "cache.purge", &detail)
        .await
        .map_err(auth::internal)?;
    let cache = state.cache.clone();
    let vhost = scope.vhost.clone();
    let purged = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match &vhost {
            Some(id) => cache.purge_scope(id),
            None => cache.purge(None),
        }
    })
    .await
    .map_err(auth::internal)?;
    Ok(Json(
        json!({"purged_entries":purged, "vhost":scope.vhost, "metrics":state.cache.view()}),
    ))
}

async fn cache_invalidate(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    input: Result<Json<crate::cache::InvalidationRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = input.map_err(public::invalid_json)?;
    if let Some(id) = &request.vhost {
        if !cache_rule_vhosts(&state).iter().any(|host| &host.id == id)
        {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "unknown vhost cache scope".into(),
            ));
        }
    }
    let permit = state
        .cache_invalidation_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "cache maintenance busy".into(),
            )
        })?;
    let detail = format!(
        "operation={:?}; selector={:?}; vhost={}; host={}; value={:?}",
        request.operation,
        request.selector,
        request.vhost.as_deref().unwrap_or("all"),
        request.host.as_deref().unwrap_or("any"),
        request.value
    );
    state
        .store
        .audit(&session.username, "cache.invalidate", &detail)
        .await
        .map_err(auth::internal)?;
    let cache = state.cache.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        cache.invalidate(request)
    })
    .await
    .map_err(auth::internal)?
    .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    Ok(Json(json!({
        "result": result,
        "metrics": state.cache.view(),
        "bans": state.cache.bans()
    })))
}

async fn cache_bans(State(state): State<Arc<App>>) -> Json<Value> {
    Json(json!({"bans": state.cache.bans()}))
}

async fn cache_ban_delete(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, ApiError> {
    if !state.cache.bans().iter().any(|rule| rule.id == id) {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown cache BAN rule".into(),
        ));
    }
    state
        .store
        .audit(
            &session.username,
            "cache.ban.remove",
            &format!("ban_id={id}"),
        )
        .await
        .map_err(auth::internal)?;
    if !state.cache.remove_ban(id) {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown cache BAN rule".into(),
        ));
    }
    Ok(Json(json!({"removed": id, "bans": state.cache.bans()})))
}

async fn active_tunnels(State(state): State<Arc<App>>) -> Json<Value> {
    Json(json!({"tunnels": state.tunnel_registry.list()}))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KillTunnelRequest {
    #[serde(default)]
    reason: Option<String>,
}

async fn kill_tunnel(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<u64>,
    input: Result<Json<KillTunnelRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(input) = input.map_err(public::invalid_json)?;
    let reason = input
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("administrator request");
    if reason.len() > 256 || reason.chars().any(char::is_control) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid tunnel close reason".into(),
        ));
    }
    let Some(tunnel) = state.tunnel_registry.kill(id) else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown active tunnel".into(),
        ));
    };
    state
        .store
        .audit(
            &session.username,
            "tunnel.kill",
            &format!(
                "tunnel_id={}; client={}; host={}; upstream={}; protocol={}; reason={}",
                tunnel.id, tunnel.client, tunnel.host, tunnel.upstream, tunnel.protocol, reason
            ),
        )
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({"closed": tunnel, "reason": reason})))
}

async fn cache_cold_cleanup(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    input: Result<Json<crate::cache::ColdCleanupRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(request) = input.map_err(public::invalid_json)?;
    let detail = format!(
        "unused_for_seconds={:?}; oldest={:?}; hits_zero={}",
        request.unused_for_seconds, request.oldest, request.hits_zero
    );
    let job = state
        .cache
        .start_cold_cleanup(request)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    state
        .store
        .audit(&session.username, "cache.cold_cleanup", &detail)
        .await
        .map_err(auth::internal)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"job": job}))))
}

async fn cache_cold_cleanup_job(
    State(state): State<Arc<App>>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, ApiError> {
    let job = state.cache.cold_cleanup_job(id).ok_or_else(|| {
        ApiError(
            StatusCode::NOT_FOUND,
            "unknown cold-cache cleanup job".into(),
        )
    })?;
    Ok(Json(json!({"job": job})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateUpload {
    cert_pem: String,
    key_pem: String,
    hosts: Vec<String>,
}
async fn certificate_upload(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<CertificateUpload>,
) -> Result<Json<Value>, ApiError> {
    let key = zeroize::Zeroizing::new(input.key_pem);
    let directory = state.policy.cert_dir.clone().ok_or_else(|| {
        ApiError(
            StatusCode::CONFLICT,
            "certificate storage is unavailable; configure the certificate directory".into(),
        )
    })?;
    let permit = state
        .certificate_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "certificate upload queue is full".into(),
            )
        })?;
    let certificate = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::tls::upload(
            &directory,
            input.cert_pem.as_bytes(),
            key.as_bytes(),
            input.hosts,
        )
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "certificate upload task failed".into(),
        )
    })?
    .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
    state
        .store
        .audit(&session.username, "certificate.upload", &certificate.id)
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({"certificate":certificate, "staged":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateDeploy {
    certificate_id: String,
    cert_pem: String,
    key_pem: String,
}

/// Query for the local page preview used by the 404 host editor.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PagePreviewQuery {
    kind: String,
    status: Option<u16>,
    /// 404 host ID whose saved custom HTML is previewed.
    host: Option<String>,
    /// Saved custom HTML of a default response: `direct_ip`, `unknown_host`,
    /// `response`, `fallback` or `error-<code>`; with `vhost` for per-vhost pages.
    slot: Option<String>,
    vhost: Option<String>,
}

/// Renders a built-in local page (or the saved custom HTML of a 404 host)
/// exactly as `Page::render` serves it. The session guard sends this response
/// with a sandbox CSP, so the document runs in an opaque origin without
/// scripts and may only be framed by the panel itself.
async fn page_preview(
    State(state): State<Arc<App>>,
    Query(query): Query<PagePreviewQuery>,
) -> Result<Response, ApiError> {
    let kind: crate::pages::Kind = serde_json::from_value(Value::String(query.kind.clone()))
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid page kind".into()))?;
    let html = if matches!(kind, crate::pages::Kind::Html) {
        let snapshot = state.config.load_full();
        let config = &snapshot.envelope.config;
        let saved = if let Some(id) = query.host.as_deref() {
            config
                .not_found_hosts
                .iter()
                .find(|host| host.id == id)
                .map(|host| &host.page)
        } else {
            let slot = query.slot.as_deref().unwrap_or_default();
            let error = slot
                .strip_prefix("error-")
                .and_then(|code| code.parse::<u16>().ok());
            match query.vhost.as_deref() {
                Some(id) => config.vhosts.iter().find(|vhost| vhost.id == id).and_then(|vhost| {
                    match (slot, error) {
                        ("response", _) => vhost.pages.response.as_ref(),
                        ("fallback", _) => vhost.pages.fallback.as_ref(),
                        (_, Some(code)) => vhost.pages.errors.get(&code),
                        _ => None,
                    }
                }),
                None => match (slot, error) {
                    ("direct_ip", _) => config.pages.direct_ip.as_ref(),
                    ("unknown_host", _) => config.pages.unknown_host.as_ref(),
                    (_, Some(code)) => config.pages.errors.get(&code),
                    _ => None,
                },
            }
        };
        saved
            .filter(|page| matches!(page.kind, crate::pages::Kind::Html))
            .map(|page| page.html.clone())
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "saved custom page not found".into()))?
    } else {
        String::new()
    };
    let page = crate::pages::Page {
        kind,
        status: Some(query.status.unwrap_or(404)),
        html,
    };
    page.validate_local_response()
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    let mut response = page.render(StatusCode::NOT_FOUND);
    *response.status_mut() = StatusCode::OK;
    response.extensions_mut().insert(PagePreview);
    Ok(response)
}

/// Marks a sandboxed page preview for the session guard.
#[derive(Clone, Copy)]
struct PagePreview;
