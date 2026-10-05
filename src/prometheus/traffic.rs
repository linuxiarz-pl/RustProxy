fn safe_country(value: &str) -> bool {
    value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_uppercase())
}

fn safe_traffic_state(value: &str, allowed: &[&str]) -> bool {
    allowed.contains(&value)
}

fn render_traffic(app: &App, snapshot: &crate::config::Snapshot, f: &mut Families) {
    let config = &snapshot.envelope.config;
    if !config.prometheus.include_traffic {
        return;
    }

    let overall = app.traffic.view(None);
    f.add(
        "rust_proxy_traffic_user_agent_capture_enabled",
        "gauge",
        "Whether Traffic/logging User-Agent capture is enabled.",
        "",
        u8::from(config.logging.capture_user_agent),
    );
    f.add(
        "rust_proxy_traffic_country_capture_enabled",
        "gauge",
        "Whether Traffic/logging country capture is enabled.",
        "",
        u8::from(config.logging.capture_country),
    );
    f.add(
        "rust_proxy_traffic_queue_capacity",
        "gauge",
        "Bounded asynchronous Traffic analytics queue capacity.",
        "",
        overall.queue_capacity,
    );
    f.add(
        "rust_proxy_traffic_queue_dropped_total",
        "counter",
        "Traffic analytics samples dropped because the bounded queue was full.",
        "",
        overall.queue_dropped,
    );

    let summaries = app.traffic.summaries();
    for host in &config.vhosts {
        let Some(data) = summaries.get(&host.id) else {
            continue;
        };
        let base = labels(&[("vhost", &host.id)]);
        for (name, help, value) in [
            (
                "rust_proxy_traffic_requests_total",
                "Completed requests retained by bounded Traffic analytics.",
                data.requests,
            ),
            (
                "rust_proxy_traffic_errors_total",
                "Completed 5xx requests retained by bounded Traffic analytics.",
                data.errors,
            ),
            (
                "rust_proxy_traffic_request_bytes_total",
                "Request body bytes retained by bounded Traffic analytics.",
                data.request_bytes,
            ),
            (
                "rust_proxy_traffic_response_bytes_total",
                "Response body bytes retained by bounded Traffic analytics.",
                data.response_bytes,
            ),
            (
                "rust_proxy_traffic_duration_milliseconds_total",
                "Accumulated request duration retained by bounded Traffic analytics.",
                data.duration_ms,
            ),
        ] {
            f.add(name, "counter", help, &base, value);
        }

        for entry in &data.countries {
            if safe_country(&entry.value) {
                f.add(
                    "rust_proxy_traffic_country_requests",
                    "gauge",
                    "Approximate bounded top-country request counts since Traffic analytics reset.",
                    &format!("{base},country=\"{}\"", escaped(&entry.value)),
                    entry.count,
                );
            }
        }
        for entry in &data.user_agent_families {
            if safe_traffic_state(
                &entry.value,
                &[
                    "bot", "curl", "wget", "python", "go", "java", "postman", "edge", "opera",
                    "chrome", "firefox", "safari", "other",
                ],
            ) {
                f.add(
                    "rust_proxy_traffic_user_agent_family_requests_total",
                    "counter",
                    "Requests grouped into a fixed User-Agent family set; raw User-Agent values are never Prometheus labels.",
                    &format!("{base},family=\"{}\"", entry.value),
                    entry.count,
                );
            }
        }
        for entry in &data.method_families {
            if safe_traffic_state(
                &entry.value,
                &[
                    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
                    "OTHER",
                ],
            ) {
                f.add(
                    "rust_proxy_traffic_method_requests_total",
                    "counter",
                    "Requests grouped into a fixed HTTP method set.",
                    &format!("{base},method=\"{}\"", entry.value),
                    entry.count,
                );
            }
        }
        for entry in &data.sources {
            if safe_traffic_state(
                &entry.value,
                &[
                    "reverse_proxy",
                    "web_server",
                    "local_response",
                    "unresolved",
                ],
            ) {
                f.add(
                    "rust_proxy_traffic_source_requests_total",
                    "counter",
                    "Requests grouped by bounded serving source, including the built-in Web Server.",
                    &format!("{base},source=\"{}\"", entry.value),
                    entry.count,
                );
            }
        }
        for entry in &data.statuses {
            if safe_traffic_state(&entry.value, &["1xx", "2xx", "3xx", "4xx", "5xx"]) {
                f.add(
                    "rust_proxy_traffic_status_class_requests_total",
                    "counter",
                    "Requests grouped by HTTP response status class.",
                    &format!("{base},class=\"{}\"", entry.value),
                    entry.count,
                );
            }
        }
        for entry in &data.cache {
            if safe_traffic_state(&entry.value, &["HIT", "MISS", "BYPASS", "-"]) {
                f.add(
                    "rust_proxy_traffic_cache_requests_total",
                    "counter",
                    "Requests grouped by bounded cache outcome.",
                    &format!("{base},cache=\"{}\"", escaped(&entry.value)),
                    entry.count,
                );
            }
        }
        for entry in &data.routes {
            let configured = entry.value == "(main)"
                || host
                    .routes
                    .iter()
                    .any(|route| route.enabled && route.id == entry.value);
            if configured {
                f.add(
                    "rust_proxy_traffic_route_requests",
                    "gauge",
                    "Approximate bounded top-route request counts for currently configured route identifiers.",
                    &format!("{base},route=\"{}\"", escaped(&entry.value)),
                    entry.count,
                );
            }
        }
    }
}
