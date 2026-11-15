pub fn health_router(state: Arc<App>) -> axum::Router {
    axum::Router::new()
        .route("/healthz", axum::routing::get(health_status))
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
