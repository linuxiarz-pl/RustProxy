#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LocalMetricsHistoryQuery {
    seconds: Option<u32>,
    step: Option<u32>,
    after: Option<i64>,
    view: Option<crate::local_metrics::HistoryView>,
}

async fn local_metrics_history(
    State(state): State<Arc<App>>,
    Query(query): Query<LocalMetricsHistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.config.load().envelope.config.local_metrics.clone();
    if !settings.enabled {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "local metrics history is disabled".into(),
        ));
    }
    let seconds = query.seconds.unwrap_or(600);
    if seconds < 60 || seconds > settings.retention_seconds() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "requested range exceeds local metrics retention".into(),
        ));
    }
    if query.after.is_some_and(|after| after < 0) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid history cursor".into(),
        ));
    }
    let step = settings
        .effective_step(seconds, query.step)
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    let dir = state.policy.data_dir.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;
    let points = crate::local_metrics::history(
        dir,
        seconds,
        step,
        query.after,
        query.view.unwrap_or_default(),
    )
    .await
    .map_err(|error| {
        tracing::warn!(%error, "cannot read local metrics history");
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "local metrics history unavailable".into(),
        )
    })?;
    Ok(Json(json!({
        "seconds": seconds,
        "step_seconds": step,
        "retention_hours": settings.retention_hours,
        "samples": points,
    })))
}
async fn local_metrics_storage(State(state): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    let dir = state.policy.data_dir.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;

    let database_path = std::path::absolute(crate::local_metrics::path(dir)).map_err(|error| {
        tracing::warn!(%error, "cannot resolve local metrics database path");
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;
    let sizes = crate::local_metrics::storage_sizes(dir)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "cannot inspect local metrics storage");
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "local metrics storage unavailable".into(),
            )
        })?;
    let usage = crate::local_metrics::storage_history(dir)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "cannot read local metrics storage trend");
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "local metrics storage trend unavailable".into(),
            )
        })?;
    Ok(Json(json!({
        "database_path": database_path.to_string_lossy(),
        "database_bytes": sizes.database_bytes,
        "wal_bytes": sizes.wal_bytes,
        "shm_bytes": sizes.shm_bytes,
        "total_bytes": sizes.total_bytes,
        "sample_interval_seconds": 300,
        "samples": usage.samples,
        "oldest_sample_at": usage.oldest_sample_at,
    })))
}
