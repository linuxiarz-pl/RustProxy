use std::collections::BTreeMap;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DashboardPresetLayout {
    dashboard_widgets: Vec<String>,
    dashboard_hidden_widgets: Vec<String>,
    dashboard_widget_sizes: Option<BTreeMap<String, u8>>,
    #[serde(default)]
    dashboard_widget_heights: Option<BTreeMap<String, u8>>,
    dashboard_density: String,
    overview_samples: u16,
}

#[derive(serde::Serialize)]
struct NamedDashboardPreset {
    name: String,
    #[serde(flatten)]
    layout: DashboardPresetLayout,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DashboardPresetRename {
    name: String,
}

fn valid_dashboard_preset_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.trim() == value
        && !value.chars().any(|ch| ch.is_control() || ch == '/')
}

fn validate_dashboard_preset_layout(layout: &DashboardPresetLayout) -> Result<(), ApiError> {
    if !matches!(layout.overview_samples, 60 | 120 | 300 | 600) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid Overview history samples".into(),
        ));
    }
    let mut pref = AdminPreferences::default();
    pref.dashboard_widgets.clone_from(&layout.dashboard_widgets);
    pref.dashboard_hidden_widgets
        .clone_from(&layout.dashboard_hidden_widgets);
    pref.dashboard_widget_sizes
        .clone_from(&layout.dashboard_widget_sizes);
    pref.dashboard_widget_heights
        .clone_from(&layout.dashboard_widget_heights);
    pref.dashboard_density.clone_from(&layout.dashboard_density);
    validate_admin_preferences(&pref)
}

async fn dashboard_presets(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Result<Json<Vec<NamedDashboardPreset>>, ApiError> {
    let entries = state
        .store
        .list_admin_dashboard_presets(&session.username)
        .await
        .map_err(auth::internal)?;
    let mut presets = Vec::with_capacity(entries.len());
    for (name, document) in entries {
        let Ok(mut layout) = serde_json::from_str::<DashboardPresetLayout>(&document) else {
            tracing::warn!("skipped invalid saved Overview preset");
            continue;
        };
        let mut prefs = AdminPreferences {
            dashboard_widgets: layout.dashboard_widgets,
            dashboard_hidden_widgets: layout.dashboard_hidden_widgets,
            dashboard_widget_sizes: layout.dashboard_widget_sizes,
            dashboard_widget_heights: layout.dashboard_widget_heights,
            ..Default::default()
        };
        reconcile_dashboard_widgets(&mut prefs);
        layout.dashboard_widgets = prefs.dashboard_widgets;
        layout.dashboard_hidden_widgets = prefs.dashboard_hidden_widgets;
        layout.dashboard_widget_sizes = prefs.dashboard_widget_sizes;
        layout.dashboard_widget_heights = prefs.dashboard_widget_heights;
        if validate_dashboard_preset_layout(&layout).is_ok() {
            presets.push(NamedDashboardPreset { name, layout });
        }
    }
    Ok(Json(presets))
}

async fn save_dashboard_preset(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(name): Path<String>,
    Json(layout): Json<DashboardPresetLayout>,
) -> Result<StatusCode, ApiError> {
    if !valid_dashboard_preset_name(&name) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid dashboard preset name".into(),
        ));
    }
    validate_dashboard_preset_layout(&layout)?;
    let document = serde_json::to_string(&layout).map_err(auth::internal)?;
    if !state
        .store
        .save_admin_dashboard_preset(&session.username, &name, &document)
        .await
        .map_err(auth::internal)?
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "dashboard preset limit (16) reached".into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_dashboard_preset(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !state
        .store
        .delete_admin_dashboard_preset(&session.username, &name)
        .await
        .map_err(auth::internal)?
    {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "dashboard preset not found".into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn rename_dashboard_preset(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(name): Path<String>,
    Json(rename): Json<DashboardPresetRename>,
) -> Result<StatusCode, ApiError> {
    if !valid_dashboard_preset_name(&rename.name) || !valid_dashboard_preset_name(&name) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid dashboard preset name".into(),
        ));
    }
    if !state
        .store
        .rename_admin_dashboard_preset(&session.username, &name, &rename.name)
        .await
        .map_err(auth::internal)?
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "dashboard preset missing or name in use".into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod dashboard_preset_validation_tests {
    use super::*;
    #[test]
    fn names_are_bounded_and_paths_are_not_accepted() {
        assert!(valid_dashboard_preset_name("Work layout"));
        assert!(valid_dashboard_preset_name("Układ na telefon"));
        for invalid in ["", " name", "name ", "bad/name", "bad\nname"] {
            assert!(!valid_dashboard_preset_name(invalid));
        }
        assert!(!valid_dashboard_preset_name(&"X".repeat(65)));
    }
    #[test]
    fn layouts_reject_invalid_history_and_widgets() {
        let mut layout = DashboardPresetLayout {
            dashboard_widgets: default_admin_dashboard_widgets_for_tests(),
            dashboard_hidden_widgets: default_hidden_dashboard_widgets(),
            dashboard_widget_sizes: None,
            dashboard_widget_heights: None,
            dashboard_density: default_admin_dashboard_density(),
            overview_samples: 600,
        };
        assert!(validate_dashboard_preset_layout(&layout).is_ok());
        layout.overview_samples = 601;
        assert!(validate_dashboard_preset_layout(&layout).is_err());
        layout.overview_samples = 600;
        layout.dashboard_widgets.push("undefined-widget".into());
        assert!(validate_dashboard_preset_layout(&layout).is_err());
    }
    fn default_admin_dashboard_widgets_for_tests() -> Vec<String> {
        AdminPreferences::default().dashboard_widgets
    }
}
