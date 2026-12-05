#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LocalMetricsHistoryQuery {
    seconds: Option<u32>,
    step: Option<u32>,
    after: Option<i64>,
    view: Option<crate::local_metrics::HistoryView>,
    complete: Option<bool>,
    until: Option<i64>,
}

fn window_end(until: Option<i64>) -> Option<i64> {
    until.map(|until| until.min(crate::local_metrics::now_seconds()))
}

fn window_before(complete_before: Option<i64>, until: Option<i64>) -> Option<i64> {
    match (complete_before, until.map(|until| until + 1)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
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
    if query.after.is_some_and(|after| after < 0) || query.until.is_some_and(|until| until <= 0) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid history cursor".into(),
        ));
    }
    let until = window_end(query.until);
    let step = settings
        .effective_step(seconds, query.step)
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    let dir = state.policy.data_dir.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;
    let complete_before = crate::local_metrics::complete_before(
        crate::local_metrics::now_seconds(),
        step,
        settings.sampling_interval_seconds,
    );
    let complete = query.complete.unwrap_or(false);
    let points = crate::local_metrics::read_history(
        dir,
        crate::local_metrics::HistoryRequest {
            seconds,
            step,
            after: query.after,
            view: query.view.unwrap_or_default(),
            before: window_before(complete.then_some(complete_before), until),
            until,
        },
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
        "sampling_interval_seconds": settings.sampling_interval_seconds,
        "detail_points": settings.detail.points(),
        "until": until,
        "complete": complete,
        "complete_before": complete.then_some(complete_before),
        "samples": points,
    })))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalMetricsEntitiesQuery {
    kind: crate::local_metrics::entities::Kind,
    id: Option<String>,
    seconds: Option<u32>,
    step: Option<u32>,
    after: Option<i64>,
    complete: Option<bool>,
    until: Option<i64>,
}

async fn local_metrics_entities(
    State(state): State<Arc<App>>,
    Query(query): Query<LocalMetricsEntitiesQuery>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.config.load().envelope.config.local_metrics.clone();
    if !settings.enabled {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "local metrics history is disabled".into(),
        ));
    }
    let seconds = query.seconds.unwrap_or(3600);
    if seconds < 60 || seconds > settings.retention_seconds() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "requested range exceeds local metrics retention".into(),
        ));
    }
    if query.after.is_some_and(|after| after < 0)
        || query.until.is_some_and(|until| until <= 0)
        || query
            .id
            .as_ref()
            .is_some_and(|id| id.is_empty() || id.len() > 256)
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid entity history request".into(),
        ));
    }
    let dir = state.policy.data_dir.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;
    let unavailable = |error: anyhow::Error| {
        tracing::warn!(%error, "cannot read local entity history");
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "local metrics history unavailable".into(),
        )
    };
    let Some(id) = query.id.as_deref() else {
        let ids = crate::local_metrics::entity_ids(dir, query.kind, seconds)
            .await
            .map_err(unavailable)?;
        let catalog = match query.kind {
            crate::local_metrics::entities::Kind::Vhost
            | crate::local_metrics::entities::Kind::Backend => monitored_vhost_catalog(&state).1,
            _ => Vec::new(),
        };
        return Ok(Json(
            json!({"kind": query.kind, "seconds": seconds, "ids": ids, "catalog": catalog}),
        ));
    };
    let step = settings
        .effective_step(seconds, query.step)
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    let until = window_end(query.until);
    let complete = query.complete.unwrap_or(false);
    let complete_before = crate::local_metrics::complete_before(
        crate::local_metrics::now_seconds(),
        step,
        settings.sampling_interval_seconds,
    );
    let rows = crate::local_metrics::entity_history(
        dir,
        crate::local_metrics::EntityRequest {
            kind: query.kind,
            id,
            seconds,
            step,
            after: query.after,
            before: window_before(complete.then_some(complete_before), until),
            until,
        },
    )
    .await
    .map_err(unavailable)?;
    let columns = std::iter::once("at")
        .chain(crate::local_metrics::entities::COUNTERS)
        .chain(crate::local_metrics::entities::GAUGES)
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "kind": query.kind,
        "id": id,
        "seconds": seconds,
        "step_seconds": step,
        "collecting": match query.kind {
            crate::local_metrics::entities::Kind::Vhost => settings.entities.vhosts,
            crate::local_metrics::entities::Kind::Backend => settings.entities.backends,
            crate::local_metrics::entities::Kind::Web => settings.entities.web,
            crate::local_metrics::entities::Kind::Docker => settings.entities.docker,
        },
        "until": until,
        "complete": complete,
        "complete_before": complete.then_some(complete_before),
        "columns": columns,
        "rows": rows,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalMetricsSummaryQuery {
    kind: crate::local_metrics::entities::Kind,
    seconds: Option<u32>,
}

async fn local_metrics_entity_summary(
    State(state): State<Arc<App>>,
    Query(query): Query<LocalMetricsSummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    use crate::local_metrics::entities::{Kind, COUNTERS, GAUGES};
    let settings = state.config.load().envelope.config.local_metrics.clone();
    if !settings.enabled {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "local metrics history is disabled".into(),
        ));
    }
    let seconds = query.seconds.unwrap_or(86400);
    if seconds < 60 || seconds > settings.retention_seconds() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "requested range exceeds local metrics retention".into(),
        ));
    }
    let dir = state.policy.data_dir.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;
    let spark_step = crate::local_metrics::snap_step(seconds.div_ceil(24));
    let summaries = crate::local_metrics::entity_summaries(dir, query.kind, seconds, spark_step)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "cannot read local entity summary");
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "local metrics history unavailable".into(),
            )
        })?;
    let items = summaries
        .into_iter()
        .map(|summary| {
            let mut item = serde_json::Map::new();
            item.insert("id".into(), json!(summary.id));
            item.insert("first_at".into(), json!(summary.first_at));
            item.insert("last_at".into(), json!(summary.last_at));
            for (name, value) in COUNTERS.iter().zip(summary.counters) {
                item.insert((*name).into(), json!(value));
            }
            for (name, value) in GAUGES.iter().zip(summary.gauges) {
                item.insert((*name).into(), json!(value));
            }
            item.insert("spark".into(), json!(summary.spark));
            Value::Object(item)
        })
        .collect::<Vec<_>>();
    let catalog = match query.kind {
        Kind::Vhost | Kind::Backend => monitored_vhost_catalog(&state).1,
        _ => Vec::new(),
    };
    let collecting = match query.kind {
        Kind::Vhost => settings.entities.vhosts,
        Kind::Backend => settings.entities.backends,
        Kind::Web => settings.entities.web,
        Kind::Docker => settings.entities.docker,
    };
    Ok(Json(json!({
        "kind": query.kind,
        "seconds": seconds,
        "spark_step_seconds": spark_step,
        "collecting": collecting,
        "catalog": catalog,
        "items": items,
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

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LocalMetricsCatalogQuery {
    seconds: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalMetricsSeriesQuery {
    paths: String,
    seconds: Option<u32>,
    step: Option<u32>,
    until: Option<i64>,
}

fn local_metrics_window(
    state: &App,
    seconds: u32,
) -> Result<(crate::local_metrics::Settings, &std::path::Path), ApiError> {
    let settings = state.config.load().envelope.config.local_metrics.clone();
    if !settings.enabled {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "local metrics history is disabled".into(),
        ));
    }
    if seconds < 60 || seconds > settings.retention_seconds() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "requested range exceeds local metrics retention".into(),
        ));
    }
    let dir = state.policy.data_dir.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics data directory unavailable".into(),
        )
    })?;
    Ok((settings, dir))
}

async fn local_metrics_catalog(
    State(state): State<Arc<App>>,
    Query(query): Query<LocalMetricsCatalogQuery>,
) -> Result<Json<Value>, ApiError> {
    let seconds = query.seconds.unwrap_or(86400);
    let (_, dir) = local_metrics_window(&state, seconds)?;
    let paths = crate::local_metrics::metric_catalog(dir, seconds)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "cannot read local metrics catalog");
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "local metrics history unavailable".into(),
            )
        })?;
    Ok(Json(json!({
        "seconds": seconds,
        "paths": paths,
        "catalog": monitored_vhost_catalog(&state).1,
    })))
}

async fn local_metrics_series(
    State(state): State<Arc<App>>,
    Query(query): Query<LocalMetricsSeriesQuery>,
) -> Result<Json<Value>, ApiError> {
    let seconds = query.seconds.unwrap_or(3600);
    let (settings, dir) = local_metrics_window(&state, seconds)?;
    let invalid = || {
        ApiError(
            StatusCode::BAD_REQUEST,
            "invalid metric series request".into(),
        )
    };
    let paths: Vec<String> = serde_json::from_str(&query.paths).map_err(|_| invalid())?;
    if paths.is_empty()
        || paths.len() > crate::local_metrics::series::MAX_PATHS
        || query.until.is_some_and(|until| until <= 0)
        || paths
            .iter()
            .any(|path| crate::local_metrics::series::parse(path).is_err())
    {
        return Err(invalid());
    }
    let step = settings
        .effective_step(seconds, query.step)
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    let until = window_end(query.until);
    let rows = crate::local_metrics::metric_series(
        dir,
        crate::local_metrics::HistoryRequest {
            seconds,
            step,
            after: None,
            view: crate::local_metrics::HistoryView::Full,
            before: window_before(None, until),
            until,
        },
        &paths,
    )
    .await
    .map_err(|error| {
        tracing::warn!(%error, "cannot read local metric series");
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "local metrics history unavailable".into(),
        )
    })?;
    Ok(Json(json!({
        "seconds": seconds,
        "step_seconds": step,
        "until": until,
        "paths": paths,
        "rows": rows,
    })))
}
