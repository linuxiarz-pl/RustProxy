fn live_chart_system_payload(state: &App) -> Value {
    let view = state.diagnostics.view();
    json!({
        "sampled_at_ms": view.sampled_at_ms,
        "cpu_percent": view.cpu_percent,
        "process_cpu_percent": view.process_cpu_percent,
        "process_rss_bytes": view.process_rss_bytes,
        "network_rx_bytes_per_second": view.network_rx_bytes_per_second,
        "network_tx_bytes_per_second": view.network_tx_bytes_per_second,
        "network_interfaces": view.network_interfaces,
        "open_fds": view.open_fds,
        "process_threads": view.process_threads
    })
}

async fn web_service_htaccess_warnings(State(state): State<Arc<App>>) -> Json<Value> {
    let snapshot = state.config.load();
    let services = snapshot
        .web_php_services
        .iter()
        .filter_map(|(id, service)| {
            let (files_loaded, warnings) = service.htaccess_diagnostics()?;
            Some((
                id.clone(),
                json!({ "files_loaded": files_loaded, "warnings": warnings }),
            ))
        })
        .collect::<serde_json::Map<String, Value>>();
    Json(json!({ "revision": snapshot.envelope.revision, "services": services }))
}

fn web_server_metrics_payload(snapshot: &crate::config::Snapshot) -> Value {
    let mut services = serde_json::Map::new();
    for service in &snapshot.envelope.config.web_services {
        let Some(compiled) = snapshot.web_php_services.get(&service.id) else {
            continue;
        };
        let php = compiled.php.as_ref().map(|handler| {
            let available = handler.permits.available_permits();
            json!({"metrics": handler.metrics.view(), "capacity_limit": handler.max_concurrent,
                "capacity_available": available, "capacity_used": handler.max_concurrent.saturating_sub(available)})
        });
        services.insert(
            service.id.clone(),
            json!({"web": compiled.web_metrics.view(), "php": php}),
        );
    }
    Value::Object(services)
}

pub(crate) fn local_metrics_snapshot(state: &App) -> Value {
    let snapshot = state.config.load_full();
    let streams = state
        .active_streams
        .load()
        .iter()
        .filter_map(|stream| {
            state.stream_metrics.load().get(&stream.id).map(|metrics| {
                let view = metrics.view();
                (
                    stream.id.clone(),
                    json!({
                        "sessions_total": view.sessions_total,
                        "sessions_completed": view.sessions_completed,
                        "active": view.active,
                        "rejected": view.rejected,
                        "errors": view.errors,
                        "bytes_in": view.bytes_in,
                        "bytes_out": view.bytes_out,
                        "packets_in": view.packets_in,
                        "packets_out": view.packets_out,
                        "backends": view.backends.iter().map(|backend| json!({
                            "id": backend.id,
                            "status": backend.status,
                            "enabled": backend.enabled,
                            "drain": backend.drain,
                            "active": backend.active,
                        })).collect::<Vec<_>>()
                    }),
                )
            })
        })
        .collect::<std::collections::BTreeMap<_, _>>();

    let system = state.diagnostics.view();
    let system_charts = json!({
        "platform": system.platform, "environment": system.environment,
        "cpu_percent": system.cpu_percent, "process_cpu_percent": system.process_cpu_percent,
        "process_rss_bytes": system.process_rss_bytes,
        "process_rss_file_bytes": system.process_rss_file_bytes,
        "process_rss_shmem_bytes": system.process_rss_shmem_bytes,
        "open_fds": system.open_fds, "max_fds": system.max_fds,
        "process_threads": system.process_threads,
        "memory_total_bytes": system.memory_total_bytes,
        "memory_used_bytes": system.memory_used_bytes,
        "system_swap_total_bytes": system.system_swap_total_bytes,
        "system_swap_used_bytes": system.system_swap_used_bytes,
        "system_uptime_seconds": system.system_uptime_seconds,
        "load_average": system.load_average,
        "network_rx_bytes_per_second": system.network_rx_bytes_per_second,
        "network_tx_bytes_per_second": system.network_tx_bytes_per_second,
    });
    let backend_pools = snapshot
        .pools
        .iter()
        .map(|pool| {
            let view = pool.view();
            let members = view["members"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|member| {
                    let mut fields = serde_json::Map::new();
                    for name in [
                        "id",
                        "status",
                        "protocol",
                        "health_mode",
                        "active",
                        "requests",
                        "errors",
                        "bytes_in",
                        "bytes_out",
                        "http_5xx_total",
                        "timeouts_total",
                        "connect_errors_total",
                        "dns_errors_total",
                        "tls_errors_total",
                        "io_errors_total",
                        "retry_attempts_total",
                        "retry_successes_total",
                        "queue_timeouts_total",
                        "capacity_rejections_total",
                        "max_concurrent_requests",
                        "last_probe_ms",
                        "latency_ms",
                        "upstream_client_rotations_total",
                        "upstream_client_generation",
                        "upstream_client_generation_age_seconds",
                    ] {
                        if let Some(value) = member.get(name) {
                            fields.insert(name.into(), value.clone());
                        }
                    }
                    if member["url"]
                        .as_str()
                        .is_some_and(|url| url.starts_with("http://"))
                    {
                        fields.insert("url".into(), json!("http://"));
                    }
                    Value::Object(fields)
                })
                .collect::<Vec<_>>();
            json!({"id": pool.id, "members": members})
        })
        .collect::<Vec<_>>();
    let mut docker =
        crate::docker::dashboard_summary(&snapshot.envelope.config, &state.docker.latest());
    if let Some(view) = docker.as_mut().and_then(Value::as_object_mut) {
        view.remove("alerts");
    }
    // Cache and transformation counters are nested under each vhost (`cache` / `transform`)
    // so the Explorer shows them as folders of the vhost and entity rows read them from there.
    let cache_totals = state.cache.scope_totals();
    let transform_totals = state.transform_metrics.scope_totals();
    let vhost_metrics = snapshot
        .vhost_metrics
        .iter()
        .map(|(id, metrics)| {
            let mut view = json!(metrics.view());
            if let Some(fields) = view.as_object_mut() {
                if let Some(totals) = cache_totals.get(id) {
                    fields.insert("cache".into(), json!(totals));
                }
                if let Some(totals) = transform_totals.get(id) {
                    fields.insert("transform".into(), json!(totals));
                }
            }
            (id.clone(), view)
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut cache = json!(state.cache.view());
    let (saved_body_bytes, stale, revalidated) = state.cache.effect_totals();
    if let Some(fields) = cache.as_object_mut() {
        fields.insert("saved_body_bytes".into(), json!(saved_body_bytes));
        fields.insert("stale".into(), json!(stale));
        fields.insert("revalidated".into(), json!(revalidated));
    }
    json!({
        "revision": snapshot.envelope.revision,
        "metrics": state.metrics.view(),
        "system": system_charts,
        "memory_allocator": crate::diagnostics::allocator_stats(),
        "live_system": live_chart_system_payload(state),
        "cache": cache,
        "transform_metrics": state.transform_metrics.total(),
        "backend_pools": backend_pools,
        "web_server_metrics": web_server_metrics_payload(&snapshot),
        "vhost_metrics": vhost_metrics,
        // Removed again before the sample document is stored; see local_metrics::sample.
        "vhost_cache_domains": if snapshot.envelope.config.local_metrics.entities.cache_domains { json!(state.cache.domain_totals()) } else { Value::Null },
        "streams": {
            "active": state.active_streams.load().iter().map(|stream| json!({
                "id": &stream.id, "protocol": stream.protocol, "enabled": stream.enabled
            })).collect::<Vec<_>>(),
            "metrics": streams
        },
        "docker": docker,
    })
}

fn live_status_payload(state: &App) -> Value {
    let snapshot = state.config.load_full();
    let stream_metrics = state
        .active_streams
        .load()
        .iter()
        .filter_map(|stream| {
            state
                .stream_metrics
                .load()
                .get(&stream.id)
                .map(|metrics| (stream.id.clone(), metrics.view()))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_seconds": state.started.elapsed().as_secs(),
        "revision": snapshot.envelope.revision,
        "listeners": {
            "active_endpoints": *state.active_listeners.load_full(),
            "desired_endpoints": snapshot.listeners,
            "restart_required": crate::http3::listeners_require_restart(&state.active_listeners.load(), &snapshot.listeners),
        "apply_errors": state.listener_errors.load().iter().filter(|e| e.kind != "stream").cloned().collect::<Vec<_>>()
        },
        "metrics": state.metrics.view(),
        "web_server_metrics": web_server_metrics_payload(&snapshot),
        "live_system": live_chart_system_payload(state),
        "cache": state.cache.view(),
        "memory_allocator": crate::diagnostics::allocator_stats(),
        "transform_metrics": state.transform_metrics.total(),
        "logs_dropped": state.logs.dropped.load(Ordering::Relaxed),
        "backends": snapshot.envelope.config.vhosts.iter().map(|v| v.backends.len()).sum::<usize>(),
        "backend_pools": snapshot.pools.iter().map(|p| p.view()).collect::<Vec<_>>(),
        "vhost_metrics": snapshot.vhost_metrics.iter().map(|(id, metrics)| (id.clone(), metrics.view())).collect::<std::collections::BTreeMap<_, _>>(),
        "vhost_cache_totals": state.cache.scope_totals(),
        "streams": {
            "active": *state.active_streams.load_full(),
            "desired": snapshot.envelope.config.streams,
            "restart_required": snapshot.envelope.config.streams != **state.active_streams.load(),
        "apply_errors": state.listener_errors.load().iter().filter(|e| e.kind == "stream").cloned().collect::<Vec<_>>(),
            "metrics": stream_metrics
        },
        "docker": crate::docker::dashboard_summary(&snapshot.envelope.config, &state.docker.latest()),
        "alerts": general_alerts(state),
        "logging": {"sinks": state.logs.stats(), "error_file": crate::logging::error_log_stats()}
    })
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct StatusQuery {
    view: Option<String>,
}

async fn status(
    State(state): State<Arc<App>>,
    Query(query): Query<StatusQuery>,
) -> Result<Json<Value>, ApiError> {
    match query.view.as_deref() {
        None => Ok(Json(status_payload(&state))),
        Some("live") => Ok(Json(live_status_payload(&state))),
        _ => Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid status view".into(),
        )),
    }
}

async fn system_info(State(state): State<Arc<App>>) -> Json<Value> {
    Json(system_info_payload(&state))
}
