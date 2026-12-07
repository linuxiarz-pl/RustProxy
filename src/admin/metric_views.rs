#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MetricViewMetric {
    path: String,
    #[serde(default)]
    rate: bool,
    chart: u8,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MetricViewDocument {
    metrics: Vec<MetricViewMetric>,
    #[serde(default)]
    range: Option<u32>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MetricViewInput {
    name: String,
    #[serde(flatten)]
    document: MetricViewDocument,
}

#[derive(serde::Serialize)]
struct MetricViewOutput {
    id: String,
    name: String,
    updated_at: i64,
    #[serde(flatten)]
    document: MetricViewDocument,
}

const METRIC_VIEW_ID_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const MAX_METRIC_VIEW_SERIES: usize = 64;

fn valid_metric_view_id(value: &str) -> bool {
    value.len() == 8
        && value
            .bytes()
            .all(|byte| METRIC_VIEW_ID_ALPHABET.contains(&byte))
}

fn new_metric_view_id() -> String {
    let mut bits = rand::random::<u64>();
    (0..8)
        .map(|_| {
            let index = (bits % METRIC_VIEW_ID_ALPHABET.len() as u64) as usize;
            bits /= METRIC_VIEW_ID_ALPHABET.len() as u64;
            METRIC_VIEW_ID_ALPHABET[index] as char
        })
        .collect()
}

fn validate_metric_view(input: &MetricViewInput) -> Result<(), ApiError> {
    let invalid = |message: &str| ApiError(StatusCode::UNPROCESSABLE_ENTITY, message.into());
    if !valid_dashboard_preset_name(&input.name) {
        return Err(invalid("invalid metric view name"));
    }
    let metrics = &input.document.metrics;
    if metrics.is_empty() || metrics.len() > MAX_METRIC_VIEW_SERIES {
        return Err(invalid(&format!(
            "a metric view needs 1 to {MAX_METRIC_VIEW_SERIES} metrics"
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for metric in metrics {
        if crate::local_metrics::series::parse(&metric.path).is_err()
            || !seen.insert(metric.path.as_str())
            || !(1..=MAX_METRIC_VIEW_SERIES as u8).contains(&metric.chart)
        {
            return Err(invalid("invalid metric path"));
        }
    }
    if input
        .document
        .range
        .is_some_and(|range| !(60..=31_536_000).contains(&range))
    {
        return Err(invalid("invalid metric view range"));
    }
    Ok(())
}

fn metric_view_conflict(write: crate::db::MetricViewWrite) -> Result<(), ApiError> {
    match write {
        crate::db::MetricViewWrite::Saved => Ok(()),
        crate::db::MetricViewWrite::NameTaken => Err(ApiError(
            StatusCode::CONFLICT,
            "a metric view with this name already exists".into(),
        )),
        crate::db::MetricViewWrite::Limit => Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "metric view limit ({}) reached",
                crate::db::MAX_METRIC_VIEWS
            ),
        )),
        crate::db::MetricViewWrite::Missing => Err(ApiError(
            StatusCode::NOT_FOUND,
            "metric view not found".into(),
        )),
    }
}

async fn metric_views(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Result<Json<Vec<MetricViewOutput>>, ApiError> {
    let views = state
        .store
        .list_metric_views(&session.username)
        .await
        .map_err(auth::internal)?;
    Ok(Json(
        views
            .into_iter()
            .filter_map(|view| {
                let document = serde_json::from_str::<MetricViewDocument>(&view.document).ok()?;
                Some(MetricViewOutput {
                    id: view.id,
                    name: view.name,
                    updated_at: view.updated_at,
                    document,
                })
            })
            .collect(),
    ))
}

async fn create_metric_view(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<MetricViewInput>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    validate_metric_view(&input)?;
    let document = serde_json::to_string(&input.document).map_err(auth::internal)?;
    for _ in 0..4 {
        let id = new_metric_view_id();
        match state
            .store
            .create_metric_view(&session.username, &id, &input.name, &document)
            .await
        {
            Ok(write) => {
                metric_view_conflict(write)?;
                return Ok((StatusCode::CREATED, Json(json!({"id": id}))));
            }
            Err(error) if error.to_string().contains("UNIQUE") => continue,
            Err(error) => return Err(auth::internal(error)),
        }
    }
    Err(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "cannot allocate a metric view id".into(),
    ))
}

async fn update_metric_view(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
    Json(input): Json<MetricViewInput>,
) -> Result<StatusCode, ApiError> {
    if !valid_metric_view_id(&id) {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "metric view not found".into(),
        ));
    }
    validate_metric_view(&input)?;
    let document = serde_json::to_string(&input.document).map_err(auth::internal)?;
    metric_view_conflict(
        state
            .store
            .update_metric_view(&session.username, &id, &input.name, &document)
            .await
            .map_err(auth::internal)?,
    )?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_metric_view(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !valid_metric_view_id(&id)
        || !state
            .store
            .delete_metric_view(&session.username, &id)
            .await
            .map_err(auth::internal)?
    {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "metric view not found".into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod metric_view_validation_tests {
    use super::*;

    fn input(name: &str, paths: &[&str], range: Option<u32>) -> MetricViewInput {
        MetricViewInput {
            name: name.into(),
            document: MetricViewDocument {
                metrics: paths
                    .iter()
                    .map(|path| MetricViewMetric {
                        path: (*path).into(),
                        rate: true,
                        chart: 1,
                    })
                    .collect(),
                range,
            },
        }
    }

    #[test]
    fn ids_are_short_and_from_the_link_alphabet() {
        for _ in 0..64 {
            assert!(valid_metric_view_id(&new_metric_view_id()));
        }
        for invalid in ["", "abc", "abcdefgh1", "ABCDEFGH", "abcd/efg", "abcdefg0"] {
            assert!(!valid_metric_view_id(invalid), "{invalid}");
        }
    }

    #[test]
    fn views_need_valid_names_paths_and_ranges() {
        assert!(validate_metric_view(&input("Ruch", &["/metrics/requests"], Some(86400))).is_ok());
        for invalid in [
            input("", &["/metrics/requests"], None),
            input("Ruch", &[], None),
            input("Ruch", &["metrics"], None),
            input("Ruch", &["/metrics/requests", "/metrics/requests"], None),
            input("Ruch", &["/metrics/requests"], Some(10)),
        ] {
            assert!(validate_metric_view(&invalid).is_err());
        }
        let sixty_four: Vec<_> = (0..64).map(|i| format!("/metrics/metric_{i}")).collect();
        let paths: Vec<_> = sixty_four.iter().map(String::as_str).collect();
        let mut valid = input("Ruch", &paths, None);
        valid.document.metrics[63].chart = 64;
        assert!(validate_metric_view(&valid).is_ok());
        valid.document.metrics.push(MetricViewMetric {
            path: "/metrics/metric_64".into(),
            rate: false,
            chart: 64,
        });
        assert!(validate_metric_view(&valid).is_err());
        for chart in [0, 65] {
            let mut view = input("Ruch", &["/metrics/requests"], None);
            view.document.metrics[0].chart = chart;
            assert!(validate_metric_view(&view).is_err());
        }
    }
}
