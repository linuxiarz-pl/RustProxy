#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReloadRequest {
    expected_revision: u64,
}

async fn reload_configuration(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(request): Json<ReloadRequest>,
) -> Result<Json<crate::config::Envelope>, ApiError> {
    state
        .store
        .audit(&session.username, "config.reload", "reload requested")
        .await
        .map_err(auth::internal)?;
    state
        .reload_from_file(request.expected_revision)
        .await
        .map(Json)
}
