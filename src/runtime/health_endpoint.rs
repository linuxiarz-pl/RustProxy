pub fn health_router(state: Arc<App>) -> axum::Router {
    axum::Router::new()
        .route("/healthz", axum::routing::get(health_status))
        .route("/certificates", axum::routing::get(certificate_status))
        .with_state(state)
}

async fn health_status(axum::extract::State(state): axum::extract::State<Arc<App>>) -> Response {
    let snapshot = state.config.load();
    let pools: Vec<_> = snapshot
        .pools
        .iter()
        .map(|pool| {
            let enabled: Vec<_> = pool
                .members
                .iter()
                .filter(|member| member.definition.enabled)
                .collect();
            let healthy = enabled
                .iter()
                .filter(|member| member.state.healthy())
                .count();
            (pool.id.clone(), healthy, enabled.len())
        })
        .collect();
    let degraded: Vec<_> = pools
        .iter()
        .filter(|(_, healthy, total)| *total > 0 && *healthy == 0)
        .map(|(id, _, _)| id.clone())
        .collect();
    let status = if degraded.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let body = json!({
        "status": if degraded.is_empty() { "ok" } else { "degraded" },
        "version": env!("CARGO_PKG_VERSION"),
        "mode": if headless_enabled() { "headless" } else { "panel" },
        "revision": snapshot.envelope.revision,
        "last_reload": last_headless_reload(),
        "uptime_seconds": state.started.elapsed().as_secs(),
        "vhosts_without_healthy_backends": degraded,
        "pools": pools
            .iter()
            .map(|(id, healthy, total)| json!({ "vhost": id, "healthy": healthy, "backends": total }))
            .collect::<Vec<_>>(),
    });
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    response
}

/// Read-only certificate inventory (like Envoy's admin `/certs`): every
/// active certificate with its source, names and expiry, plus the state of the
/// headless ACME requests. Only public certificate data is shown.
async fn certificate_status(
    axum::extract::State(state): axum::extract::State<Arc<App>>,
) -> Response {
    let snapshot = state.config.load_full();
    let directory = state.policy.cert_dir.clone();
    let acme = crate::acme::headless_acme_status();
    let auto_ids: std::collections::HashSet<String> = acme
        .iter()
        .filter(|(_, status)| status.auto)
        .map(|(id, _)| id.clone())
        .collect();
    let certificates = tokio::task::spawn_blocking(move || {
        let config = &snapshot.envelope.config;
        config
            .tls
            .certificates
            .iter()
            .map(|certificate| {
                let source = if certificate.id.starts_with("hl-acme-") {
                    if auto_ids.contains(&certificate.id) {
                        "acme-auto"
                    } else {
                        "acme"
                    }
                } else if certificate.id.starts_with("hl-file-") {
                    "file"
                } else {
                    "configuration"
                };
                let metadata = directory
                    .as_deref()
                    .and_then(|dir| crate::tls::certificate_metadata(dir, &certificate.cert_file).ok());
                json!({
                    "id": certificate.id,
                    "source": source,
                    "default": config.tls.default_certificate.as_deref() == Some(certificate.id.as_str()),
                    "hosts": certificate.hosts,
                    "covered_hosts": metadata.as_ref().map(|m| m.covered_hosts.clone()).unwrap_or_default(),
                    "issuer": metadata.as_ref().and_then(|m| m.issuer.clone()),
                    "not_after": metadata.as_ref().and_then(|m| m.not_after.clone()),
                    "days_remaining": metadata.as_ref().and_then(|m| m.days_remaining),
                    "expiry_status": metadata.as_ref().map(|m| m.expiry_status).unwrap_or("unreadable"),
                })
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let mut response = (
        StatusCode::OK,
        Json(json!({ "certificates": certificates, "acme": acme })),
    )
        .into_response();
    response.headers_mut().insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    response
}
