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
    let seconds = query.seconds.unwrap_or(3600);
    let (settings, dir) = local_metrics_window(&state, seconds)?;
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
            crate::local_metrics::entities::Kind::CacheDomain => settings.entities.cache_domains,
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
    let seconds = query.seconds.unwrap_or(86400);
    let (settings, dir) = local_metrics_window(&state, seconds)?;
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
        Kind::CacheDomain => settings.entities.cache_domains,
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
