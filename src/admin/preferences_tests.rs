#[test]
fn overview_factory_preset_matches_registry_and_operator_visibility() {
    let order = default_admin_dashboard_widgets();
    let hidden = default_hidden_dashboard_widgets();
    let unique: std::collections::HashSet<&str> = order.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), order.len());
    assert_eq!(order.len(), DASHBOARD_WIDGETS.len());
    assert_eq!(order.first().map(String::as_str), Some("requests"));
    assert_eq!(order, DASHBOARD_DEFAULT_PRESET.dashboard_widgets);
    assert_eq!(hidden, DASHBOARD_DEFAULT_PRESET.dashboard_hidden_widgets);
    assert_eq!(default_admin_dashboard_density(), "compact");
    assert_eq!(DASHBOARD_DEFAULT_PRESET.overview_samples, 600);
    for id in [
        "backend_traffic",
        "backend_latency",
        "extra_response_latency",
        "wide_transform_activity",
        "wide_compression_activity",
        "cache",
        "backend_table",
        "process_diagnostics",
    ] {
        assert!(order.contains(&id.to_owned()), "not registered: {id}");
        assert!(
            !hidden.contains(&id.to_owned()),
            "should start visible: {id}"
        );
    }
    for id in [
        "bandwidth",
        "backend_health",
        "backend_tiny",
        "process_simple",
        "memory_breakdown",
        "extra_process_cpu",
        "stream_traffic",
        "wide_cache_activity",
        "cache_outcomes",
        "www_status",
        "www_requests",
        "www_top_services",
    ] {
        assert!(hidden.contains(&id.to_owned()), "should start hidden: {id}");
    }
    assert!(hidden.iter().all(|id| order.contains(id)));
    assert!(validate_admin_preferences(&AdminPreferences::default()).is_ok());
    assert!(!AdminPreferences::default().chart_axes);
    assert!(!AdminPreferences::default().chart_tooltips);
    assert!(!AdminPreferences::default().interface_icons);
    assert!(!AdminPreferences::default().logo_animation);
    assert!(AdminPreferences::default().stable_dialog_position);
    assert!(AdminPreferences::default().switch_controls);
}

#[test]
fn switch_controls_default_on_for_new_and_legacy_documents() {
    assert!(AdminPreferences::default().switch_controls);
    let legacy: AdminPreferences = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
    assert!(legacy.switch_controls);
    let mut disabled = legacy.clone();
    disabled.switch_controls = false;
    assert!(validate_admin_preferences(&disabled).is_ok());
    let stored = serde_json::to_string(&disabled).unwrap();
    assert!(stored.contains("\"switch_controls\":false"));
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert!(!recovered.switch_controls);
}

#[test]
fn stable_dialog_position_defaults_on_for_new_and_legacy_documents() {
    assert!(AdminPreferences::default().stable_dialog_position);
    let legacy: AdminPreferences = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
    assert!(legacy.stable_dialog_position);
    let mut disabled = legacy.clone();
    disabled.stable_dialog_position = false;
    assert!(validate_admin_preferences(&disabled).is_ok());
    let stored = serde_json::to_string(&disabled).unwrap();
    assert!(stored.contains("\"stable_dialog_position\":false"));
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert!(!recovered.stable_dialog_position);
}

#[test]
fn optional_logo_animation_preference_is_backward_compatible_and_off_by_default() {
    let legacy: AdminPreferences = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
    assert!(!legacy.logo_animation);
    let mut enabled = legacy.clone();
    enabled.logo_animation = true;
    assert!(validate_admin_preferences(&enabled).is_ok());
    let stored = serde_json::to_string(&enabled).unwrap();
    assert!(stored.contains("\"logo_animation\":true"));
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert!(recovered.logo_animation);
}

#[test]
fn optional_interface_icons_preference_is_backward_compatible_and_off_by_default() {
    let legacy: AdminPreferences = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
    assert!(!legacy.interface_icons);
    let mut enabled = legacy.clone();
    enabled.interface_icons = true;
    assert!(validate_admin_preferences(&enabled).is_ok());
    let stored = serde_json::to_string(&enabled).unwrap();
    assert!(stored.contains("\"interface_icons\":true"));
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert!(recovered.interface_icons);
}

#[test]
fn optional_chart_tooltips_preference_is_backward_compatible_and_off_by_default() {
    let legacy: AdminPreferences = serde_json::from_str(r#"{"chart_axes":true}"#).unwrap();
    assert!(!legacy.chart_tooltips);
    let mut enabled = legacy.clone();
    enabled.chart_tooltips = true;
    assert!(validate_admin_preferences(&enabled).is_ok());
    let stored = serde_json::to_string(&enabled).unwrap();
    assert!(stored.contains("\"chart_tooltips\":true"));
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert!(recovered.chart_tooltips);
}

#[test]
fn optional_chart_axes_preference_is_backward_compatible() {
    let legacy: AdminPreferences = serde_json::from_str(r#"{"chart_style":"neon"}"#).unwrap();
    assert!(!legacy.chart_axes);
    let mut enabled = legacy.clone();
    enabled.chart_axes = true;
    assert!(validate_admin_preferences(&enabled).is_ok());
    let stored = serde_json::to_string(&enabled).unwrap();
    assert!(stored.contains("\"chart_axes\":true"));
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert!(recovered.chart_axes);
}

#[test]
fn interface_themes_include_optional_black_and_cream_without_changing_default() {
    let mut preferences = AdminPreferences::default();
    assert_eq!(preferences.theme, "dark");
    for theme in ["dark", "ultra_dark", "light", "cream"] {
        preferences.theme = theme.to_owned();
        assert!(validate_admin_preferences(&preferences).is_ok(), "{theme}");
    }
    preferences.theme = "sepia".to_owned();
    assert!(validate_admin_preferences(&preferences).is_err());
}

#[test]
fn corner_style_defaults_and_rejects_unknown_presets() {
    let mut prefs = AdminPreferences::default();
    assert_eq!(prefs.corner_style, "default");
    for preset in ["default", "square", "subtle", "rounded", "extra"] {
        prefs.corner_style = preset.to_string();
        assert!(validate_admin_preferences(&prefs).is_ok(), "{preset}");
    }
    prefs.corner_style = "oversized".to_string();
    assert!(validate_admin_preferences(&prefs).is_err());
    let old_json = r#"{"theme":"ultra_dark"}"#;
    let old: AdminPreferences = serde_json::from_str(old_json).unwrap();
    assert_eq!(old.corner_style, "default");
    assert!(validate_admin_preferences(&old).is_ok());
}

#[test]
fn old_widget_preferences_preserve_order_opt_in_and_survive_unknown_ids() {
    let mut prefs = AdminPreferences {
        dashboard_widgets: vec![
            "errors".into(),
            "from_future_release".into(),
            "requests".into(),
            "errors".into(),
        ],
        dashboard_hidden_widgets: vec![
            "errors".into(),
            "from_future_release".into(),
            "errors".into(),
        ],
        ..Default::default()
    };
    reconcile_dashboard_widgets(&mut prefs);
    assert_eq!(prefs.dashboard_widgets[0], "errors");
    assert_eq!(prefs.dashboard_widgets[1], "requests");
    assert!(!prefs
        .dashboard_widgets
        .contains(&"from_future_release".into()));
    assert!(!prefs
        .dashboard_hidden_widgets
        .contains(&"from_future_release".into()));
    assert_eq!(
        prefs
            .dashboard_hidden_widgets
            .iter()
            .filter(|id| *id == "errors")
            .count(),
        1
    );
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"stream_overview".into()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"stream_backend_health".into()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"backend_health".into()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"backend_protocols".into()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"backend_requests".into()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"backend_capacity".into()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"extra_process_cpu".into()));
    assert!(prefs.dashboard_widgets.contains(&"backend_table".into()));
    for id in [
        "www_status",
        "www_kind",
        "www_capacity",
        "www_methods",
        "www_error_rate",
        "www_php_requests",
        "www_requests",
        "www_latency",
        "www_failures",
        "www_traffic",
        "www_top_services",
        "www_status_trend",
    ] {
        assert!(prefs.dashboard_widgets.contains(&id.into()), "missing {id}");
        assert!(
            prefs.dashboard_hidden_widgets.contains(&id.into()),
            "visible on upgrade: {id}"
        );
    }

    assert!(!prefs
        .dashboard_hidden_widgets
        .contains(&"backend_table".into()));
    for id in [
        "backend_http5xx",
        "backend_timeouts",
        "backend_network",
        "backend_retries",
        "backend_queue",
        "backend_rotations",
    ] {
        assert!(prefs.dashboard_hidden_widgets.contains(&id.into()));
    }
    assert!(validate_admin_preferences(&prefs).is_ok());
}

#[test]
fn saved_dashboard_order_and_visibility_survive_new_factory_preset() {
    let mut prefs: AdminPreferences = serde_json::from_str(
        r#"{
        "dashboard_density":"normal",
        "dashboard_widgets":["errors","requests","backend_traffic"],
        "dashboard_hidden_widgets":["backend_traffic"]
    }"#,
    )
    .unwrap();
    reconcile_dashboard_widgets(&mut prefs);
    assert_eq!(prefs.dashboard_density, "normal");
    assert_eq!(
        &prefs.dashboard_widgets[..3],
        &["errors", "requests", "backend_traffic"]
    );
    assert!(!prefs
        .dashboard_hidden_widgets
        .contains(&"errors".to_owned()));
    assert!(!prefs
        .dashboard_hidden_widgets
        .contains(&"requests".to_owned()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"backend_traffic".to_owned()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"www_status".to_owned()));
    assert!(prefs
        .dashboard_hidden_widgets
        .contains(&"cache_outcomes".to_owned()));
    assert!(validate_admin_preferences(&prefs).is_ok());
}

#[test]
fn explicit_visible_stream_opt_in_is_not_reset_when_normalizing_saved_order() {
    let mut prefs = AdminPreferences {
        dashboard_widgets: default_admin_dashboard_widgets(),
        dashboard_hidden_widgets: Vec::new(),
        ..Default::default()
    };
    reconcile_dashboard_widgets(&mut prefs);
    assert!(prefs.dashboard_hidden_widgets.is_empty());
    assert!(prefs.dashboard_widgets.contains(&"cache_outcomes".into()));
    assert_eq!(prefs.dashboard_widgets, default_admin_dashboard_widgets());
    assert!(validate_admin_preferences(&prefs).is_ok());
}

#[test]
fn dashboard_width_preferences_preserve_legacy_and_allow_custom_grids() {
    let old: AdminPreferences = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
    assert!(old.dashboard_widget_sizes.is_none());
    let mut prefs = AdminPreferences {
        dashboard_widget_sizes: Some(std::collections::BTreeMap::new()),
        ..Default::default()
    };
    assert!(validate_admin_preferences(&prefs).is_ok());
    for (id, span) in [
        ("http_protocol", 4),
        ("http_protocol", 3),
        ("requests", 4),
        ("www_requests", 3),
        ("backend_table", 6),
    ] {
        prefs
            .dashboard_widget_sizes
            .as_mut()
            .unwrap()
            .insert(id.into(), span);
    }
    assert!(validate_admin_preferences(&prefs).is_ok());
    let saved = serde_json::to_string(&prefs).unwrap();
    let restored: AdminPreferences = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        restored.dashboard_widget_sizes,
        prefs.dashboard_widget_sizes
    );
    prefs
        .dashboard_widget_sizes
        .as_mut()
        .unwrap()
        .insert("backend_table".into(), 2);
    assert!(validate_admin_preferences(&prefs).is_err());
    prefs
        .dashboard_widget_sizes
        .as_mut()
        .unwrap()
        .insert("backend_table".into(), 12);
    prefs
        .dashboard_widget_sizes
        .as_mut()
        .unwrap()
        .insert("not_a_card".into(), 3);
    assert!(validate_admin_preferences(&prefs).is_err());
    reconcile_dashboard_widgets(&mut prefs);
    assert!(!prefs
        .dashboard_widget_sizes
        .as_ref()
        .unwrap()
        .contains_key("not_a_card"));
    assert!(validate_admin_preferences(&prefs).is_ok());
}

#[test]
fn customized_dashboard_preferences_fit_persistent_storage_limit() {
    let mut prefs = AdminPreferences {
        dashboard_widget_sizes: Some(std::collections::BTreeMap::new()),
        ..Default::default()
    };
    for widget in DASHBOARD_WIDGETS.iter() {
        prefs
            .dashboard_widget_sizes
            .as_mut()
            .unwrap()
            .insert(widget.id.clone(), 12);
    }
    assert!(validate_admin_preferences(&prefs).is_ok());
    let document = serde_json::to_string(&prefs).unwrap();
    assert!(document.len() > 4096);
    assert!(document.len() <= crate::db::ADMIN_PREFERENCES_MAX_BYTES);
}

#[test]
fn dashboard_height_preferences_are_optional_bounded_and_reconciled() {
    let old: AdminPreferences = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
    assert!(old.dashboard_widget_heights.is_none());
    let mut prefs = AdminPreferences {
        dashboard_widget_sizes: Some(std::collections::BTreeMap::new()),
        dashboard_widget_heights: Some(std::collections::BTreeMap::from([
            ("process_diagnostics".to_owned(), 6),
            ("requests".to_owned(), 1),
            ("memory_breakdown".to_owned(), 32),
        ])),
        ..Default::default()
    };
    assert!(validate_admin_preferences(&prefs).is_ok());
    let stored = serde_json::to_string(&prefs).unwrap();
    let recovered: AdminPreferences = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        recovered.dashboard_widget_heights,
        prefs.dashboard_widget_heights
    );
    for rows in [0, 33] {
        prefs
            .dashboard_widget_heights
            .as_mut()
            .unwrap()
            .insert("requests".to_owned(), rows);
        assert!(validate_admin_preferences(&prefs).is_err(), "rows {rows}");
    }
    prefs
        .dashboard_widget_heights
        .as_mut()
        .unwrap()
        .insert("requests".to_owned(), 2);
    prefs
        .dashboard_widget_heights
        .as_mut()
        .unwrap()
        .insert("undefined-widget".to_owned(), 3);
    assert!(validate_admin_preferences(&prefs).is_err());
    reconcile_dashboard_widgets(&mut prefs);
    let heights = prefs.dashboard_widget_heights.as_ref().unwrap();
    assert!(!heights.contains_key("undefined-widget"));
    assert_eq!(heights.get("requests"), Some(&2));
    assert!(validate_admin_preferences(&prefs).is_ok());
}

#[test]
fn dashboard_auto_fit_defaults_on_for_new_and_legacy_documents() {
    assert!(AdminPreferences::default().dashboard_auto_fit);
    let legacy: AdminPreferences = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
    assert!(legacy.dashboard_auto_fit);
    let off: AdminPreferences = serde_json::from_str(r#"{"dashboard_auto_fit":false}"#).unwrap();
    assert!(!off.dashboard_auto_fit);
    assert!(validate_admin_preferences(&off).is_ok());
}

#[test]
fn sidebar_collapsed_defaults_off_for_new_and_legacy_documents() {
    assert!(!AdminPreferences::default().sidebar_collapsed);
    let legacy: AdminPreferences = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
    assert!(!legacy.sidebar_collapsed);
    let on: AdminPreferences = serde_json::from_str(r#"{"sidebar_collapsed":true}"#).unwrap();
    assert!(on.sidebar_collapsed);
    assert!(validate_admin_preferences(&on).is_ok());
}

#[test]
fn docker_widget_agents_accept_only_docker_cards_and_valid_ids() {
    let legacy: AdminPreferences = serde_json::from_str("{}").unwrap();
    assert!(legacy.docker_widget_agents.is_empty());
    let mut prefs = AdminPreferences::default();
    prefs
        .docker_widget_agents
        .insert("docker_host_load".into(), "node1".into());
    assert!(validate_admin_preferences(&prefs).is_ok());
    prefs
        .docker_widget_agents
        .insert("requests".into(), "node1".into());
    assert!(validate_admin_preferences(&prefs).is_err());
    prefs.docker_widget_agents.remove("requests");
    prefs
        .docker_widget_agents
        .insert("docker_apps".into(), "bad id!".into());
    assert!(validate_admin_preferences(&prefs).is_err());
}

#[test]
fn builtin_dashboard_presets_are_valid_layouts_with_translations() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct BuiltinPreset {
        id: String,
        form: String,
        name_key: String,
        description_key: String,
        dashboard_density: String,
        overview_samples: u16,
        widgets: Vec<(String, u8)>,
        #[serde(default)]
        dashboard_widget_heights: Option<std::collections::BTreeMap<String, u8>>,
    }
    let presets: Vec<BuiltinPreset> =
        serde_json::from_str(include_str!("web/dashboard-builtin-presets.json")).unwrap();
    assert!(presets.len() >= 18);
    assert!(presets.iter().any(|preset| preset.form == "mobile"));
    let mut ids = std::collections::HashSet::new();
    let languages: Vec<serde_json::Value> = [
        include_str!("../../langs/en_US.json"),
        include_str!("../../langs/pl_pl.json"),
    ]
    .into_iter()
    .map(|pack| serde_json::from_str(pack).unwrap())
    .collect();
    for preset in &presets {
        assert!(ids.insert(preset.id.as_str()), "{}", preset.id);
        assert!(matches!(preset.form.as_str(), "desktop" | "mobile"));
        for language in &languages {
            for key in [&preset.name_key, &preset.description_key] {
                assert!(
                    language["translations"][key.as_str()].is_string(),
                    "{} missing translation {key}",
                    preset.id
                );
            }
        }
        let visible: Vec<String> = preset.widgets.iter().map(|(id, _)| id.clone()).collect();
        let unique: std::collections::HashSet<&String> = visible.iter().collect();
        assert_eq!(unique.len(), visible.len(), "{}", preset.id);
        if let Some(heights) = &preset.dashboard_widget_heights {
            assert!(heights.keys().all(|id| visible.contains(id)), "{}", preset.id);
        }
        let hidden: Vec<String> = DASHBOARD_WIDGETS
            .iter()
            .map(|widget| widget.id.clone())
            .filter(|id| !visible.contains(id))
            .collect();
        let mut order = visible.clone();
        order.extend(hidden.iter().cloned());
        let layout = DashboardPresetLayout {
            dashboard_widgets: order,
            dashboard_hidden_widgets: hidden,
            dashboard_widget_sizes: Some(preset.widgets.iter().cloned().collect()),
            dashboard_widget_heights: preset.dashboard_widget_heights.clone(),
            dashboard_density: preset.dashboard_density.clone(),
            overview_samples: preset.overview_samples,
        };
        assert!(
            validate_dashboard_preset_layout(&layout).is_ok(),
            "invalid built-in preset {}",
            preset.id
        );
    }
}
