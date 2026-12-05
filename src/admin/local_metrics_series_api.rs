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
