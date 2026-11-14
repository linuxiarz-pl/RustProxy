const GENERAL_ALERTS_TTL: Duration = Duration::from_secs(30);
type GeneralAlertsCache = std::sync::Mutex<Option<(std::time::Instant, u64, Vec<Value>)>>;

fn general_alert(
    kind: &'static str,
    severity: &'static str,
    subject: impl Into<String>,
    value: Option<String>,
    threshold: Option<String>,
    message: Option<String>,
) -> Value {
    let subject = subject.into();
    json!({
        "key": format!("{kind}|{subject}"),
        "kind": kind,
        "severity": severity,
        "subject": subject,
        "value": value,
        "threshold": threshold,
        "message": message,
    })
}

fn certificate_alerts(state: &App, config: &crate::config::Config, out: &mut Vec<Value>) {
    let settings = &config.alerts;
    let warning_days = i64::from(settings.certificate_warning_days);
    let error_days = i64::from(settings.certificate_error_days);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or_default();
    let renewals = state.acme.renewal_view();
    for certificate in &config.tls.certificates {
        let not_after = state
            .policy
            .cert_dir
            .as_deref()
            .and_then(|directory| {
                crate::tls::certificate_metadata(directory, &certificate.cert_file).ok()
            })
            .and_then(|metadata| metadata.not_after_unix)
            .or_else(|| {
                renewals
                    .get(&certificate.id)
                    .and_then(|item| item.not_after)
            });
        if let Some(not_after) = not_after.filter(|_| settings.certificate_expiry) {
            let days = (not_after - now).div_euclid(86_400);
            if not_after <= now {
                out.push(general_alert(
                    "certificate_expired",
                    "error",
                    &certificate.id,
                    None,
                    None,
                    None,
                ));
            } else if days < warning_days {
                out.push(general_alert(
                    "certificate_expiring",
                    if days < error_days {
                        "error"
                    } else {
                        "warning"
                    },
                    &certificate.id,
                    Some(days.to_string()),
                    Some(warning_days.to_string()),
                    None,
                ));
            }
        }
        if let Some(renewal) = renewals
            .get(&certificate.id)
            .filter(|_| settings.certificate_renewal)
        {
            if renewal.failures > 0 {
                out.push(general_alert(
                    "certificate_renewal_failed",
                    "error",
                    &certificate.id,
                    Some(renewal.failures.to_string()),
                    None,
                    (!renewal.message.is_empty()).then(|| renewal.message.clone()),
                ));
            }
        }
    }
    if settings.acme_runtime
        && config
            .tls
            .certificates
            .iter()
            .any(|item| item.issuer.is_some())
    {
        let runtime = state.acme.runtime_view();
        if runtime.status != "ready" {
            out.push(general_alert(
                "acme_runtime",
                "warning",
                "acme",
                Some(runtime.status.to_owned()),
                None,
                Some(runtime.message.to_owned()),
            ));
        }
    }
}

fn resource_alerts(state: &App, settings: &crate::alerts::Settings, out: &mut Vec<Value>) {
    if !settings.file_descriptors {
        return;
    }
    let system = state.diagnostics.view();
    if let (Some(open), Some(max)) = (system.open_fds, system.max_fds) {
        if max > 0 {
            let percent = (open as f64 / max as f64 * 100.0).round() as u64;
            if percent >= u64::from(settings.file_descriptors_warning_percent) {
                out.push(general_alert(
                    "file_descriptors_high",
                    if percent >= u64::from(settings.file_descriptors_error_percent) {
                        "error"
                    } else {
                        "warning"
                    },
                    "process",
                    Some(format!("{open}/{max}")),
                    Some(format!("{}%", settings.file_descriptors_warning_percent)),
                    None,
                ));
            }
        }
    }
}

fn policy_alerts(state: &App, config: &crate::config::Config, out: &mut Vec<Value>) {
    let settings = &config.alerts;
    let country_rules = config.global_security.country_access.mode
        != crate::rate_limit::CountryMode::Off
        || config.vhosts.iter().any(|vhost| {
            vhost.rate_limit.country_access.mode != crate::rate_limit::CountryMode::Off
        });
    if settings.geoip && country_rules && !state.geoip.load().view().loaded {
        out.push(general_alert(
            "geoip_missing",
            "warning",
            "geoip",
            None,
            None,
            None,
        ));
    }
    let prometheus = &state.active_prometheus;
    if settings.prometheus
        && prometheus.enabled
        && !prometheus.listen.ip().is_loopback()
        && state.prometheus_token_hash.load().is_none()
        && prometheus.allowed_cidrs.is_empty()
    {
        out.push(general_alert(
            "prometheus_exposed",
            "warning",
            prometheus.listen.to_string(),
            None,
            None,
            None,
        ));
    }
    let update = state.software_update.snapshot();
    if settings.update && update.update_available {
        out.push(general_alert(
            "update_available",
            "info",
            "rustproxy",
            update.latest_version.clone(),
            Some(update.current_version.clone()),
            None,
        ));
    }
}

fn compute_general_alerts(state: &App) -> Vec<Value> {
    let snapshot = state.config.load_full();
    let config = &snapshot.envelope.config;
    let mut out = Vec::new();
    if !config.alerts.enabled {
        return out;
    }
    certificate_alerts(state, config, &mut out);
    resource_alerts(state, &config.alerts, &mut out);
    policy_alerts(state, config, &mut out);
    out.truncate(64);
    out
}

fn general_alerts(state: &App) -> Vec<Value> {
    static CACHE: std::sync::OnceLock<GeneralAlertsCache> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|error| error.into_inner());
    let revision = state.config.load().envelope.revision;
    if let Some((at, cached_revision, alerts)) = guard.as_ref() {
        if at.elapsed() < GENERAL_ALERTS_TTL && *cached_revision == revision {
            return alerts.clone();
        }
    }
    let alerts = compute_general_alerts(state);
    *guard = Some((std::time::Instant::now(), revision, alerts.clone()));
    alerts
}

async fn alerts_status(State(state): State<Arc<App>>) -> Json<Value> {
    let alerts = tokio::task::spawn_blocking({
        let state = state.clone();
        move || general_alerts(&state)
    })
    .await
    .unwrap_or_default();
    let docker = {
        let snapshot = state.config.load_full();
        crate::docker::alerts(&snapshot.envelope.config, &state.docker.latest())
    };
    Json(json!({ "alerts": alerts, "docker": docker }))
}
