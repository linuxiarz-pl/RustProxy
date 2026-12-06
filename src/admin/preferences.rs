include!("preferences_columns.rs");

fn default_admin_theme() -> String {
    "dark".to_owned()
}
fn default_admin_font() -> String {
    "theme".to_owned()
}
fn default_admin_language() -> String {
    "auto".to_owned()
}
fn default_admin_ui_scale() -> u16 {
    100
}
fn default_admin_time_format() -> String {
    "24h".to_owned()
}
fn default_admin_chart_style() -> String {
    "default".to_owned()
}
fn default_admin_button_style() -> String {
    "normal".to_owned()
}
fn default_admin_corner_style() -> String {
    "default".to_owned()
}
fn default_admin_stable_dialog_position() -> bool {
    true
}
fn default_admin_switch_controls() -> bool {
    true
}
fn default_admin_table_density() -> String {
    "normal".to_owned()
}
fn default_admin_dashboard_density() -> String {
    DASHBOARD_DEFAULT_PRESET.dashboard_density.clone()
}
fn reconcile_dashboard_widgets(prefs: &mut AdminPreferences) {
    let mut seen = std::collections::HashSet::new();
    prefs.dashboard_widgets.retain(|id| {
        DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id) && seen.insert(id.clone())
    });
    let mut seen_hidden = std::collections::HashSet::new();
    prefs.dashboard_hidden_widgets.retain(|id| {
        DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id) && seen_hidden.insert(id.clone())
    });
    if let Some(sizes) = prefs.dashboard_widget_sizes.as_mut() {
        sizes.retain(|id, span| {
            DASHBOARD_WIDGETS
                .iter()
                .any(|widget| widget.id == *id && valid_dashboard_span(&widget.display_type, *span))
        });
    }
    if let Some(positions) = prefs.dashboard_widget_positions.as_mut() {
        positions
            .items
            .retain(|id, _| DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id));
    }
    if let Some(heights) = prefs.dashboard_widget_heights.as_mut() {
        heights.retain(|id, rows| {
            valid_dashboard_rows(*rows) && DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id)
        });
    }
    for widget in DASHBOARD_WIDGETS.iter() {
        if !seen.contains(&widget.id) {
            prefs.dashboard_widgets.push(widget.id.clone());
            if widget.default_hidden && seen_hidden.insert(widget.id.clone()) {
                prefs.dashboard_hidden_widgets.push(widget.id.clone());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DashboardWidgetPositions {
    columns: u8,
    items: std::collections::BTreeMap<String, [u16; 2]>,
}

impl DashboardWidgetPositions {
    fn valid(&self) -> bool {
        (1..=24).contains(&self.columns)
            && self.items.len() <= DASHBOARD_WIDGETS.len()
            && self.items.iter().all(|(id, [column, row])| {
                *column < u16::from(self.columns)
                    && *row <= 2048
                    && DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id)
            })
    }
}

fn default_admin_dashboard_auto_fit() -> bool {
    true
}
fn default_file_log_sort() -> String {
    "time".to_owned()
}
fn default_file_log_descending() -> bool {
    true
}
fn default_file_log_columns() -> Vec<String> {
    [
        "time",
        "event",
        "status",
        "client_ip",
        "vhost",
        "record",
        "source",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}
fn default_backend_table_columns() -> Vec<String> {
    BACKEND_TABLE_COLUMNS
        .iter()
        .filter(|value| !BACKEND_TABLE_OPTIONAL_COLUMNS.contains(value))
        .map(|value| (*value).to_owned())
        .collect()
}
fn default_backend_table_sort() -> String {
    "vhost".to_owned()
}
fn default_vhost_list_sort() -> String {
    "id".to_owned()
}
fn default_docker_vhost_sort() -> String {
    "service".to_owned()
}
fn default_redirect_list_sort() -> String {
    "id".to_owned()
}
fn default_notfound_list_sort() -> String {
    "id".to_owned()
}
fn default_stream_list_sort() -> String {
    "name".to_owned()
}

include!("refresh_preferences.rs");
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminPreferences {
    #[serde(default)]
    refresh: RefreshPreferences,
    #[serde(default = "default_live_log_columns")]
    live_log_columns: Vec<String>,
    #[serde(default = "default_admin_theme")]
    theme: String,
    #[serde(default = "default_admin_font")]
    font: String,
    #[serde(default = "default_admin_language")]
    language: String,
    #[serde(default = "default_admin_ui_scale")]
    ui_scale: u16,
    #[serde(default = "default_admin_time_format")]
    time_format: String,
    #[serde(default = "default_admin_chart_style")]
    chart_style: String,
    #[serde(default)]
    chart_axes: bool,
    #[serde(default)]
    chart_tooltips: bool,
    #[serde(default)]
    interface_icons: bool,
    #[serde(default)]
    logo_animation: bool,
    #[serde(default = "default_admin_stable_dialog_position")]
    stable_dialog_position: bool,
    #[serde(default = "default_admin_switch_controls")]
    switch_controls: bool,
    #[serde(default = "default_admin_button_style")]
    button_style: String,
    #[serde(default = "default_admin_corner_style")]
    corner_style: String,
    #[serde(default = "default_admin_table_density")]
    table_density: String,
    #[serde(default = "default_admin_dashboard_density")]
    dashboard_density: String,
    #[serde(default = "default_admin_dashboard_widgets")]
    dashboard_widgets: Vec<String>,
    #[serde(default = "default_hidden_dashboard_widgets")]
    dashboard_hidden_widgets: Vec<String>,
    #[serde(default)]
    dashboard_widget_sizes: Option<std::collections::BTreeMap<String, u8>>,
    #[serde(default = "default_admin_dashboard_auto_fit")]
    dashboard_auto_fit: bool,
    #[serde(default)]
    sidebar_collapsed: bool,
    #[serde(default)]
    dashboard_widget_heights: Option<std::collections::BTreeMap<String, u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dashboard_widget_positions: Option<DashboardWidgetPositions>,
    #[serde(default = "default_file_log_columns")]
    file_log_columns: Vec<String>,
    #[serde(default = "default_file_log_sort")]
    file_log_sort: String,
    #[serde(default = "default_file_log_descending")]
    file_log_descending: bool,
    #[serde(default = "default_backend_table_columns")]
    backend_table_columns: Vec<String>,
    #[serde(default = "default_backend_table_sort")]
    backend_table_sort: String,
    #[serde(default)]
    backend_table_descending: bool,
    #[serde(default)]
    backend_table_responsive_charts: bool,
    #[serde(default = "default_vhost_list_sort")]
    vhost_list_sort: String,
    #[serde(default)]
    vhost_list_descending: bool,
    #[serde(default = "default_docker_vhost_sort")]
    docker_vhost_sort: String,
    #[serde(default)]
    docker_vhost_descending: bool,
    #[serde(default = "default_redirect_list_sort")]
    redirect_list_sort: String,
    #[serde(default)]
    redirect_list_descending: bool,
    #[serde(default = "default_notfound_list_sort")]
    notfound_list_sort: String,
    #[serde(default)]
    notfound_list_descending: bool,
    #[serde(default = "default_stream_list_sort")]
    stream_list_sort: String,
    #[serde(default)]
    stream_list_descending: bool,
    #[serde(default)]
    docker_widget_agents: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    dashboard_bar_widgets: Vec<String>,
}

impl Default for AdminPreferences {
    fn default() -> Self {
        Self {
            refresh: RefreshPreferences::default(),
            live_log_columns: LIVE_LOG_COLUMNS
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            theme: default_admin_theme(),
            font: default_admin_font(),
            language: default_admin_language(),
            ui_scale: default_admin_ui_scale(),
            time_format: default_admin_time_format(),
            chart_style: default_admin_chart_style(),
            chart_axes: false,
            chart_tooltips: false,
            interface_icons: false,
            logo_animation: false,
            stable_dialog_position: default_admin_stable_dialog_position(),
            switch_controls: default_admin_switch_controls(),
            button_style: default_admin_button_style(),
            corner_style: default_admin_corner_style(),
            table_density: default_admin_table_density(),
            dashboard_density: default_admin_dashboard_density(),
            dashboard_widgets: default_admin_dashboard_widgets(),
            dashboard_hidden_widgets: default_hidden_dashboard_widgets(),
            dashboard_widget_sizes: None,
            dashboard_widget_heights: None,
            dashboard_widget_positions: None,
            dashboard_auto_fit: true,
            sidebar_collapsed: false,
            file_log_columns: default_file_log_columns(),
            file_log_sort: default_file_log_sort(),
            file_log_descending: default_file_log_descending(),
            backend_table_columns: default_backend_table_columns(),
            backend_table_sort: default_backend_table_sort(),
            backend_table_descending: false,
            backend_table_responsive_charts: false,
            vhost_list_sort: default_vhost_list_sort(),
            vhost_list_descending: false,
            docker_vhost_sort: default_docker_vhost_sort(),
            docker_vhost_descending: false,
            redirect_list_sort: default_redirect_list_sort(),
            redirect_list_descending: false,
            notfound_list_sort: default_notfound_list_sort(),
            notfound_list_descending: false,
            stream_list_sort: default_stream_list_sort(),
            stream_list_descending: false,
            docker_widget_agents: std::collections::BTreeMap::new(),
            dashboard_bar_widgets: Vec::new(),
        }
    }
}

fn validate_admin_preferences(preferences: &AdminPreferences) -> Result<(), ApiError> {
    validate_refresh_preferences(&preferences.refresh)?;
    if preferences.live_log_columns.is_empty()
        || preferences.live_log_columns.len() > LIVE_LOG_COLUMNS.len()
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "at least one live-log column must be visible".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for column in &preferences.live_log_columns {
        if !LIVE_LOG_COLUMNS.contains(&column.as_str()) || !seen.insert(column.as_str()) {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid live-log column preference".into(),
            ));
        }
    }
    if preferences.file_log_columns.is_empty()
        || preferences.file_log_columns.len() > FILE_LOG_COLUMN_MAX
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "at least one stored-log column must be visible".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for column in &preferences.file_log_columns {
        if column.is_empty()
            || column.len() > 128
            || column.chars().any(char::is_control)
            || !seen.insert(column.as_str())
        {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid stored-log column preference".into(),
            ));
        }
    }
    if !valid_raw_field_key(&preferences.file_log_sort) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid stored-log sort column preference".into(),
        ));
    }
    if !matches!(
        preferences.theme.as_str(),
        "dark"
            | "ultra_dark"
            | "graphite"
            | "espresso"
            | "ink"
            | "oxide"
            | "pine"
            | "concrete"
            | "phosphor"
            | "light"
            | "cream"
            | "mist"
            | "paper"
    ) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration theme preference".into(),
        ));
    }
    if !matches!(
        preferences.font.as_str(),
        "theme" | "system" | "geist" | "plex" | "manrope" | "atkinson" | "jetbrains"
    ) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration font preference".into(),
        ));
    }
    if preferences.language != "auto"
        && (preferences.language.is_empty()
            || preferences.language.len() > 64
            || !preferences
                .language
                .chars()
                .all(|value| value.is_ascii_alphanumeric() || matches!(value, '_' | '-')))
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration language preference".into(),
        ));
    }
    if !(70..=125).contains(&preferences.ui_scale) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration interface scale preference".into(),
        ));
    }
    if !matches!(preferences.time_format.as_str(), "24h" | "12h") {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration time format preference".into(),
        ));
    }
    if !matches!(
        preferences.chart_style.as_str(),
        "default"
            | "soft"
            | "technical"
            | "high_contrast"
            | "neon"
            | "monochrome"
            | "warm"
            | "cool"
            | "sunset"
            | "aurora"
            | "ocean"
            | "forest"
            | "pastel"
            | "terminal"
            | "blueprint"
            | "colorblind"
            | "olive"
            | "mint"
            | "sage"
            | "cream"
            | "graphite"
            | "espresso"
            | "mist"
    ) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration chart style preference".into(),
        ));
    }
    if !matches!(
        preferences.corner_style.as_str(),
        "default" | "square" | "subtle" | "rounded" | "extra"
    ) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration corner style preference".into(),
        ));
    }
    if !matches!(preferences.button_style.as_str(), "normal" | "compact") {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration button style preference".into(),
        ));
    }
    if !matches!(
        preferences.table_density.as_str(),
        "normal" | "compact" | "ultra"
    ) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration table density preference".into(),
        ));
    }
    if !matches!(
        preferences.dashboard_density.as_str(),
        "normal" | "compact" | "ultra"
    ) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration dashboard density preference".into(),
        ));
    }
    if preferences.dashboard_widgets.is_empty()
        || preferences.dashboard_widgets.len() > DASHBOARD_WIDGETS.len()
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration dashboard widget order".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for widget in &preferences.dashboard_widgets {
        if !DASHBOARD_WIDGETS.iter().any(|entry| entry.id == *widget)
            || !seen.insert(widget.as_str())
        {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid administration dashboard widget order".into(),
            ));
        }
    }
    if preferences.dashboard_hidden_widgets.len() > DASHBOARD_WIDGETS.len() {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration hidden dashboard widgets".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for widget in &preferences.dashboard_hidden_widgets {
        if !DASHBOARD_WIDGETS.iter().any(|entry| entry.id == *widget)
            || !seen.insert(widget.as_str())
        {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid administration hidden dashboard widgets".into(),
            ));
        }
    }
    if !valid_dashboard_sizes(&preferences.dashboard_widget_sizes) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid dashboard card width preference".into(),
        ));
    }
    if preferences.docker_widget_agents.len() > DASHBOARD_WIDGETS.len()
        || preferences
            .docker_widget_agents
            .iter()
            .any(|(widget, agent)| {
                !widget.starts_with("docker_")
                    || !DASHBOARD_WIDGETS.iter().any(|entry| entry.id == *widget)
                    || !crate::config::valid_id(agent)
            })
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid Docker dashboard card agent preference".into(),
        ));
    }
    let mut bars = std::collections::HashSet::new();
    if preferences.dashboard_bar_widgets.iter().any(|widget| {
        !DASHBOARD_WIDGETS
            .iter()
            .any(|entry| entry.bars && entry.id == *widget)
            || !bars.insert(widget.as_str())
    }) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid dashboard bar chart preference".into(),
        ));
    }
    if preferences
        .dashboard_widget_positions
        .as_ref()
        .is_some_and(|positions| !positions.valid())
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid dashboard card position preference".into(),
        ));
    }
    if !valid_dashboard_heights(&preferences.dashboard_widget_heights) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid dashboard card height preference".into(),
        ));
    }
    if preferences.backend_table_columns.is_empty()
        || preferences.backend_table_columns.len() > BACKEND_TABLE_COLUMNS.len()
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "at least one backend table column must be visible".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for column in &preferences.backend_table_columns {
        if !BACKEND_TABLE_COLUMNS.contains(&column.as_str()) || !seen.insert(column.as_str()) {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid backend table column preference".into(),
            ));
        }
    }
    if !BACKEND_TABLE_COLUMNS.contains(&preferences.backend_table_sort.as_str()) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid backend table sort preference".into(),
        ));
    }
    for (value, allowed, message) in [
        (
            &preferences.vhost_list_sort,
            VHOST_LIST_SORT_COLUMNS,
            "invalid vhost list sort preference",
        ),
        (
            &preferences.docker_vhost_sort,
            DOCKER_VHOST_SORT_COLUMNS,
            "invalid Docker vhost sort preference",
        ),
        (
            &preferences.redirect_list_sort,
            REDIRECT_LIST_SORT_COLUMNS,
            "invalid redirect list sort preference",
        ),
        (
            &preferences.notfound_list_sort,
            NOTFOUND_LIST_SORT_COLUMNS,
            "invalid 404-host sort preference",
        ),
        (
            &preferences.stream_list_sort,
            STREAM_LIST_SORT_COLUMNS,
            "invalid stream list sort preference",
        ),
    ] {
        if !allowed.contains(&value.as_str()) {
            return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, message.into()));
        }
    }
    Ok(())
}

async fn preferences(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Result<Json<AdminPreferences>, ApiError> {
    let stored = state
        .store
        .admin_preferences(&session.username)
        .await
        .map_err(auth::internal)?;
    let preferences = match stored {
        Some(document) => match serde_json::from_str::<AdminPreferences>(&document) {
            Ok(mut preferences) => {
                reconcile_dashboard_widgets(&mut preferences);
                if validate_admin_preferences(&preferences).is_ok() {
                    preferences
                } else {
                    tracing::warn!(user = %session.username, "invalid admin view preferences ignored");
                    AdminPreferences::default()
                }
            }
            Err(_) => {
                tracing::warn!(user = %session.username, "invalid admin view preferences ignored");
                AdminPreferences::default()
            }
        },
        None => AdminPreferences::default(),
    };
    Ok(Json(preferences))
}

async fn update_preferences(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    input: Result<Json<AdminPreferences>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<AdminPreferences>, ApiError> {
    let Json(mut preferences) = input.map_err(public::invalid_json)?;
    preferences
        .dashboard_widgets
        .retain(|id| DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id));
    preferences
        .dashboard_hidden_widgets
        .retain(|id| DASHBOARD_WIDGETS.iter().any(|widget| widget.id == *id));
    validate_admin_preferences(&preferences)?;
    let document = serde_json::to_string(&preferences).map_err(auth::internal)?;
    if !state
        .store
        .save_admin_preferences(&session.username, &document)
        .await
        .map_err(auth::internal)?
    {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "auth.invalid_credentials".into(),
        ));
    }
    Ok(Json(preferences))
}
