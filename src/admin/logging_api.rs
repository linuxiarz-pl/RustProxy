fn logs_payload(state: &App) -> Value {
    json!({
        "entries": state.logs.recent_limit(crate::logging::LIVE_WINDOW),
        "capacity": crate::logging::HISTORY_CAPACITY,
        "window": crate::logging::LIVE_WINDOW,
        "dropped": state.logs.dropped.load(Ordering::Relaxed)
    })
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LogFilter {
    vhost: Option<String>,
    q: Option<String>,
    status: Option<u16>,
    cache: Option<String>,
    limit: Option<usize>,
}
async fn logs(
    State(state): State<Arc<App>>,
    Query(filter): Query<LogFilter>,
) -> Result<Json<Value>, ApiError> {
    if filter.q.as_ref().is_some_and(|q| q.len() > 256)
        || filter
            .vhost
            .as_ref()
            .is_some_and(|v| !crate::config::valid_id(v))
        || filter.cache.as_ref().is_some_and(|v| {
            !matches!(
                v.as_str(),
                "HIT" | "STALE" | "REVALIDATED" | "MISS" | "BYPASS" | "-"
            )
        })
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid log filter".into(),
        ));
    }
    let q = filter.q.unwrap_or_default().to_ascii_lowercase();
    let limit = filter
        .limit
        .unwrap_or(crate::logging::LIVE_WINDOW)
        .clamp(1, crate::logging::HISTORY_CAPACITY);
    let entries: Vec<_> = state
        .logs
        .recent()
        .into_iter()
        .filter(|e| {
            filter
                .vhost
                .as_ref()
                .is_none_or(|v| e.vhost.as_ref() == Some(v))
                && filter.status.is_none_or(|v| e.status == v)
                && filter.cache.as_ref().is_none_or(|v| e.cache == v.as_str())
                && (q.is_empty()
                    || format!(
                        "{} {} {} {}",
                        e.method,
                        e.host,
                        e.path,
                        e.backend.as_deref().unwrap_or("")
                    )
                    .to_ascii_lowercase()
                    .contains(&q))
        })
        .take(limit)
        .collect();
    Ok(Json(json!({
        "entries": entries,
        "capacity": crate::logging::HISTORY_CAPACITY,
        "window": crate::logging::LIVE_WINDOW,
        "dropped": state.logs.dropped.load(Ordering::Relaxed)
    })))
}

async fn live_logs_stream(
    State(state): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let secret = auth::cookie_secret(&headers)
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "auth.required".into()))?;
    let permit = state
        .viewer_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "events.too_many_viewers".into(),
            )
        })?;
    let receiver = state.logs.subscribe();
    let next_auth_check = tokio::time::Instant::now() + Duration::from_secs(10);
    let stream = futures_util::stream::unfold(
        (state, secret, permit, receiver, next_auth_check),
        |(state, secret, permit, mut receiver, mut next_auth_check)| async move {
            if tokio::time::Instant::now() >= next_auth_check {
                let session_seconds = state
                    .config
                    .load()
                    .envelope
                    .config
                    .administration
                    .session_seconds();
                match state
                    .store
                    .session_at_with_browser_lifetime(&secret, auth::now(), session_seconds)
                    .await
                {
                    Ok(Some(_)) => {
                        next_auth_check = tokio::time::Instant::now() + Duration::from_secs(10);
                    }
                    _ => return None,
                }
            }
            let event = tokio::select! {
                received = receiver.recv() => match received {
                    Ok(entry) => Event::default()
                        .event("log")
                        .data(serde_json::to_string(&entry).unwrap_or_else(|_| "{}".into())),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                        Event::default().event("gap").data(json!({"dropped": dropped}).to_string())
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                },
                _ = tokio::time::sleep_until(next_auth_check) => {
                    let session_seconds = state
                        .config
                        .load()
                        .envelope
                        .config
                        .administration
                        .session_seconds();
                    match state
                        .store
                        .session_at_with_browser_lifetime(&secret, auth::now(), session_seconds)
                        .await
                    {
                        Ok(Some(_)) => {
                            next_auth_check = tokio::time::Instant::now() + Duration::from_secs(10);
                            Event::default().event("heartbeat").data("{}")
                        }
                        _ => return None,
                    }
                }
            };
            Some((
                Ok::<Event, Infallible>(event),
                (state, secret, permit, receiver, next_auth_check),
            ))
        },
    );
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(5)))
        .into_response())
}

async fn audit(State(state): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"entries":state.store.recent_audit().await.map_err(auth::internal)?,"capacity":crate::db::AUDIT_CAPACITY}),
    ))
}
async fn metrics(State(state): State<Arc<App>>) -> Response {
    crate::prometheus::response(&state)
}
async fn metrics_json(State(state): State<Arc<App>>) -> Response {
    crate::prometheus::json_response(&state)
}
async fn metrics_summary(State(state): State<Arc<App>>) -> Response {
    crate::prometheus::summary_response(&state)
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct EventsQuery {
    interval: Option<u64>,
    logs: Option<bool>,
}

async fn events(
    State(state): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<EventsQuery>,
) -> Result<Response, ApiError> {
    let interval = query.interval.unwrap_or(3);
    let include_logs = query.logs.unwrap_or(true);
    if ![1, 2, 3, 5, 10].contains(&interval) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid SSE interval".into(),
        ));
    }
    let secret = auth::cookie_secret(&headers)
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "auth.required".into()))?;
    let permit = state
        .viewer_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "events.too_many_viewers".into(),
            )
        })?;
    let stream = futures_util::stream::unfold(
        (state, secret, permit, false, interval, include_logs),
        |(state, secret, permit, delayed, interval, include_logs)| async move {
            if delayed {
                tokio::time::sleep(Duration::from_secs(interval)).await;
            }
            let session_seconds = state
                .config
                .load()
                .envelope
                .config
                .administration
                .session_seconds();
            match state
                .store
                .session_at_with_browser_lifetime(&secret, auth::now(), session_seconds)
                .await
            {
                Ok(Some(_)) => {}
                _ => return None,
            }
            let payload = if include_logs {
                json!({"status":live_status_payload(&state), "logs":logs_payload(&state)})
            } else {
                json!({"status":live_status_payload(&state)})
            }
            .to_string();
            let event = Event::default().event("snapshot").data(payload);
            Some((
                Ok::<Event, Infallible>(event),
                (state, secret, permit, true, interval, include_logs),
            ))
        },
    );
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response())
}

/// List the effective (compiled) reverse-proxy vhosts, including Docker
/// assignments. The persisted config deliberately excludes generated routes.
/// Catalog fingerprints also change when Docker inventory changes without
/// increasing the persisted configuration revision.
fn monitored_vhost_catalog(state: &Arc<App>) -> (Vec<crate::vhost::Vhost>, Vec<Value>, String) {
    let snapshot = state.config.load_full();
    let desired = &snapshot.envelope.config;
    let observed = state.docker.latest();
    let (publications, _) = crate::docker::label_publications(desired, &observed);
    let mut docker_labels = std::collections::HashMap::new();
    for agent in &desired.docker_agents.agents {
        let inventory = observed
            .get(&agent.id)
            .and_then(|item| item.inventory.as_ref());
        let assignments = agent
            .assignments
            .iter()
            .filter(|assignment| assignment.enabled)
            .chain(
                publications
                    .iter()
                    .filter(|entry| entry.agent_id == agent.id)
                    .map(|entry| &entry.assignment),
            );
        for assignment in assignments {
            let service = inventory.and_then(|inventory| {
                inventory
                    .services
                    .iter()
                    .find(|service| service.key == assignment.service_key)
            });
            let name = service
                .map(|service| service.container_name.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or(assignment.hostname.as_str());
            docker_labels.insert(
                crate::docker::generated_id(&agent.id, &assignment.service_key),
                (name.to_owned(), agent.name.clone()),
            );
        }
    }
    let vhosts: Vec<_> = cache_rule_vhosts(state)
        .into_iter()
        .filter(|vhost| snapshot.vhost_metrics.contains_key(&vhost.id))
        .collect();
    let options: Vec<Value> = vhosts
        .iter()
        .map(|vhost| {
            let host = vhost
                .frontend
                .hosts
                .first()
                .map(String::as_str)
                .unwrap_or(&vhost.id);
            let docker = docker_labels.get(&vhost.id);
            let label = match docker {
                Some((name, agent)) => format!("{name} - {host} (Docker: {agent})"),
                None => format!("{} / {}", vhost.id, vhost.frontend.hosts.join(", ")),
            };
            json!({"id": vhost.id, "hosts": vhost.frontend.hosts,
            "docker": docker.is_some(), "label": label})
        })
        .collect();
    let bytes = serde_json::to_vec(&options).unwrap_or_default();
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&bytes);
    let catalog_version: String = digest[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    (vhosts, options, catalog_version)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TrafficQuery {
    vhost: Option<String>,
    view: Option<String>,
}
async fn traffic_status(
    State(state): State<Arc<App>>,
    Query(query): Query<TrafficQuery>,
) -> Result<Json<Value>, ApiError> {
    let live = match query.view.as_deref() {
        None => false,
        Some("live") => true,
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "invalid traffic view".into(),
            ));
        }
    };
    let snapshot = state.config.load_full();
    let (vhosts, options, catalog_version) = monitored_vhost_catalog(&state);
    if query
        .vhost
        .as_ref()
        .is_some_and(|id| id != "*" && !vhosts.iter().any(|vhost| &vhost.id == id))
    {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown vhost traffic scope".into(),
        ));
    }
    let scope = query.vhost.as_deref().unwrap_or("*");
    let mut payload = json!({
        "revision": snapshot.envelope.revision,
        "catalog_version": catalog_version,
        "scope": scope,
        "since": "process_start",
        "settings": {
            "capture_user_agent": snapshot.envelope.config.logging.capture_user_agent,
            "capture_country": snapshot.envelope.config.logging.capture_country
        },
        "geoip": state.geoip.load().view(),
        "analytics": state.traffic.view(Some(scope))
    });
    if live {
        return Ok(Json(payload));
    }
    payload["vhosts"] = json!(options);
    Ok(Json(payload))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CacheQuery {
    vhost: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
    view: Option<String>,
}
async fn cache_status(
    State(state): State<Arc<App>>,
    Query(query): Query<CacheQuery>,
) -> Result<Json<Value>, ApiError> {
    let live = match query.view.as_deref() {
        None => false,
        Some("live") => true,
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "invalid cache view".into(),
            ));
        }
    };
    let snapshot = state.config.load_full();
    let (vhosts, options, catalog_version) = monitored_vhost_catalog(&state);
    if query
        .vhost
        .as_ref()
        .is_some_and(|id| !vhosts.iter().any(|vhost| &vhost.id == id))
    {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown vhost cache scope".into(),
        ));
    }
    let dashboard = state.cache.dashboard(
        query.vhost.as_deref(),
        query.offset.unwrap_or(0).min(16384),
        query.limit.unwrap_or(50),
    );
    let mut payload = json!({
        "revision": snapshot.envelope.revision,
        "catalog_version": catalog_version,
        "metrics": state.cache.view(),
        "request_outcomes": state.metrics.cache_request_outcomes(),
        "dashboard": dashboard,
        "bans": state.cache.bans()
    });
    if live {
        return Ok(Json(payload));
    }
    payload["settings"] = json!(snapshot.envelope.config.cache);
    payload["vhosts"] = json!(vhosts
        .iter()
        .zip(options.iter())
        .map(|(vhost, option)| {
            let mut item = option.clone();
            item["metrics"] = json!(state.cache.scope_view(&vhost.id));
            item["settings"] = json!(vhost.cache.resolve(&snapshot.envelope.config.cache).ok());
            item
        })
        .collect::<Vec<_>>());
    Ok(Json(payload))
}
