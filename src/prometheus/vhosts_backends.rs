fn render_backends(
    snapshot: &crate::config::Snapshot,
    docker_targets: &DockerTargets<'_>,
    f: &mut Families,
) {
    let config = &snapshot.envelope.config;
    let settings = &config.prometheus;
    if settings.include_backends {
        for pool in &snapshot.pools {
            if docker_targets.contains_key(&pool.id) {
                continue;
            }
            let view = pool.view();
            if let (Some(algorithm), Some(health_mode), Some(sticky_mode)) = (
                view["algorithm"].as_str(),
                view["health_mode"].as_str(),
                view["sticky_mode"].as_str(),
            ) {
                f.add(
                    "rust_proxy_backend_pool_info",
                    "gauge",
                    "Bounded backend-pool selection and health policy.",
                    &labels(&[
                        ("vhost", &pool.id),
                        ("algorithm", algorithm),
                        ("health_mode", health_mode),
                        ("sticky_mode", sticky_mode),
                    ]),
                    1,
                );
            }
            f.add(
                "rust_proxy_backend_pool_ready",
                "gauge",
                "At least one healthy eligible pool member.",
                &labels(&[("vhost", &pool.id)]),
                u8::from(pool.ready()),
            );
            if let Some(members) = view["members"].as_array() {
                for member in members {
                    let l = labels(&[
                        ("vhost", &pool.id),
                        ("backend", member["id"].as_str().unwrap_or("unknown")),
                    ]);
                    let status = member["status"].as_str().unwrap_or("unknown");
                    f.add(
                        "rust_proxy_backend_status_info",
                        "gauge",
                        "Latest bounded backend selection/health state.",
                        &format!("{l},status=\"{}\"", escaped(status)),
                        1,
                    );
                    for (name, flag) in [
                        (
                            "up",
                            status != "disabled" && member["healthy"].as_bool().unwrap_or(false),
                        ),
                        ("draining", status == "draining"),
                        ("backup", member["backup"].as_bool().unwrap_or(false)),
                    ] {
                        f.add(
                            &format!("rust_proxy_backend_{name}"),
                            "gauge",
                            "Backend health or selection state.",
                            &l,
                            u8::from(flag),
                        );
                    }
                    for (field, metric, kind) in [
                        ("active", "active_exchanges", "gauge"),
                        ("requests", "requests_total", "counter"),
                        ("errors", "errors_total", "counter"),
                        ("bytes_in", "bytes_in_total", "counter"),
                        ("bytes_out", "bytes_out_total", "counter"),
                        ("weight", "weight", "gauge"),
                        ("failures", "consecutive_failures", "gauge"),
                        ("passive_failures", "passive_failures", "gauge"),
                        ("successes", "consecutive_successes", "gauge"),
                        ("passive_successes", "passive_successes", "gauge"),
                        ("transitions", "health_transitions_total", "counter"),
                        (
                            "active_health_failures_total",
                            "active_health_failures_total",
                            "counter",
                        ),
                        (
                            "passive_health_failures_total",
                            "passive_health_failures_total",
                            "counter",
                        ),
                        ("http_5xx_total", "http_5xx_total", "counter"),
                        ("http_5xx_total", "passive_http_5xx_total", "counter"),
                        ("timeouts_total", "timeouts_total", "counter"),
                        ("timeouts_total", "passive_timeouts_total", "counter"),
                        ("connect_errors_total", "connect_errors_total", "counter"),
                        (
                            "connect_errors_total",
                            "passive_connect_errors_total",
                            "counter",
                        ),
                        ("io_errors_total", "io_errors_total", "counter"),
                        ("io_errors_total", "passive_io_errors_total", "counter"),
                        ("slow_responses_total", "slow_responses_total", "counter"),
                        ("slow_responses_total", "passive_slow_total", "counter"),
                        ("retry_attempts_total", "retry_attempts_total", "counter"),
                        ("retry_successes_total", "retry_successes_total", "counter"),
                        (
                            "capacity_rejections_total",
                            "capacity_rejections_total",
                            "counter",
                        ),
                        ("queue_timeouts_total", "queue_timeouts_total", "counter"),
                        ("dns_errors_total", "dns_errors_total", "counter"),
                        ("tls_errors_total", "tls_errors_total", "counter"),
                        (
                            "response_header_timeouts_total",
                            "response_header_timeouts_total",
                            "counter",
                        ),
                        ("read_timeouts_total", "read_timeouts_total", "counter"),
                        ("send_timeouts_total", "send_timeouts_total", "counter"),
                        (
                            "upstream_client_generation",
                            "upstream_client_generation",
                            "gauge",
                        ),
                        (
                            "upstream_client_generation_requests",
                            "upstream_client_generation_requests",
                            "gauge",
                        ),
                        (
                            "upstream_client_rotations_total",
                            "upstream_client_rotations_total",
                            "counter",
                        ),
                        (
                            "max_concurrent_requests",
                            "max_concurrent_requests",
                            "gauge",
                        ),
                        ("queue_timeout_ms", "queue_timeout_milliseconds", "gauge"),
                        ("last_status", "last_http_status", "gauge"),
                    ] {
                        if let Some(n) = member[field].as_u64() {
                            f.add(
                                &format!("rust_proxy_backend_{metric}"),
                                kind,
                                "Backend observation.",
                                &l,
                                n,
                            );
                        }
                    }
                    for (field, metric, divisor) in [
                        ("latency_ms", "latency_seconds", 1000.0),
                        ("ewma_latency_ms", "ewma_latency_seconds", 1000.0),
                        ("last_probe_ms", "last_probe_timestamp_seconds", 1000.0),
                        (
                            "last_failure_at_ms",
                            "last_failure_timestamp_seconds",
                            1000.0,
                        ),
                        ("last_ejected_ms", "last_ejected_timestamp_seconds", 1000.0),
                        (
                            "last_recovered_ms",
                            "last_recovered_timestamp_seconds",
                            1000.0,
                        ),
                        ("traffic_bytes_per_second", "traffic_bytes_per_second", 1.0),
                        (
                            "upstream_client_generation_age_seconds",
                            "upstream_client_generation_age_seconds",
                            1.0,
                        ),
                    ] {
                        if let Some(n) = member[field].as_f64() {
                            f.add(
                                &format!("rust_proxy_backend_{metric}"),
                                "gauge",
                                "Backend moving observation.",
                                &l,
                                n / divisor,
                            );
                        }
                    }
                    if let Some(result) = member["last_result"]
                        .as_str()
                        .filter(|value| !value.is_empty())
                    {
                        f.add(
                            "rust_proxy_backend_last_probe_result_info",
                            "gauge",
                            "Latest bounded backend health-probe result.",
                            &format!("{l},result=\"{}\"", escaped(result)),
                            1,
                        );
                    }
                }
            }
        }
    }
}

fn render_docker_hosts(
    config: &crate::config::Config,
    observed: &BTreeMap<String, crate::docker::Observation>,
    f: &mut Families,
) {
    for agent in &config.docker_agents.agents {
        let Some(observation) = observed.get(&agent.id) else {
            continue;
        };
        let agent_labels = labels(&[("agent", &agent.id)]);
        f.add(
            "rust_proxy_docker_agent_up",
            "gauge",
            "Last Docker agent poll succeeded.",
            &agent_labels,
            u8::from(observation.ok),
        );
        if let Some(last) = observation.last_ok_unix_ms {
            f.add(
                "rust_proxy_docker_agent_last_success_timestamp_seconds",
                "gauge",
                "Unix time of the last successful Docker agent poll.",
                &agent_labels,
                last / 1000,
            );
        }
        let Some(inventory) = observation.inventory.as_ref() else {
            continue;
        };
        f.add(
            "rust_proxy_docker_agent_services",
            "gauge",
            "Published TCP services reported by the Docker agent.",
            &agent_labels,
            inventory.services.len(),
        );
        if let Some(system) = inventory.system.as_ref() {
            f.add(
                "rust_proxy_docker_host_info",
                "gauge",
                "Docker host operating system and container runtime.",
                &labels(&[
                    ("agent", &agent.id),
                    ("os", &system.os),
                    ("kernel", &system.kernel),
                    ("arch", &system.arch),
                    ("runtime", &system.runtime),
                    ("runtime_version", &system.runtime_version),
                ]),
                1,
            );
            let gauges: [(&str, &'static str, Option<f64>); 13] = [
                (
                    "rust_proxy_docker_host_uptime_seconds",
                    "Docker host uptime.",
                    system.uptime_seconds.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_cpu_count",
                    "Docker host logical CPUs.",
                    system.cpu_count.map(f64::from),
                ),
                (
                    "rust_proxy_docker_host_cpu_percent",
                    "Docker host CPU usage between two polls.",
                    system.cpu_percent,
                ),
                (
                    "rust_proxy_docker_host_memory_total_bytes",
                    "Docker host memory size.",
                    system.memory_total_bytes.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_memory_available_bytes",
                    "Docker host available memory.",
                    system.memory_available_bytes.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_swap_total_bytes",
                    "Docker host swap size.",
                    system.swap_total_bytes.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_swap_free_bytes",
                    "Docker host free swap.",
                    system.swap_free_bytes.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_disk_total_bytes",
                    "Container data filesystem size.",
                    system.disk_total_bytes.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_disk_free_bytes",
                    "Container data filesystem free space.",
                    system.disk_free_bytes.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_network_receive_bytes_per_second",
                    "Docker host network receive rate.",
                    system.network_rx_bytes_per_second,
                ),
                (
                    "rust_proxy_docker_host_network_transmit_bytes_per_second",
                    "Docker host network transmit rate.",
                    system.network_tx_bytes_per_second,
                ),
                (
                    "rust_proxy_docker_host_containers_running",
                    "Running containers on the Docker host.",
                    system.containers_running.map(|v| v as f64),
                ),
                (
                    "rust_proxy_docker_host_containers",
                    "All containers on the Docker host.",
                    system.containers_total.map(|v| v as f64),
                ),
            ];
            for (name, help, value) in gauges {
                if let Some(value) = value {
                    f.add(name, "gauge", help, &agent_labels, value);
                }
            }
            if let Some(images) = system.images {
                f.add(
                    "rust_proxy_docker_host_images",
                    "gauge",
                    "Container images on the Docker host.",
                    &agent_labels,
                    images,
                );
            }
            for (period, value) in [
                ("1m", system.load1),
                ("5m", system.load5),
                ("15m", system.load15),
            ] {
                if let Some(value) = value {
                    f.add(
                        "rust_proxy_docker_host_load",
                        "gauge",
                        "Docker host load average.",
                        &format!("{agent_labels},period=\"{period}\""),
                        value,
                    );
                }
            }
            for (name, value) in [
                (
                    "rust_proxy_docker_host_network_receive_bytes_total",
                    system.network_rx_bytes,
                ),
                (
                    "rust_proxy_docker_host_network_transmit_bytes_total",
                    system.network_tx_bytes,
                ),
            ] {
                if let Some(value) = value {
                    f.add(
                        name,
                        "counter",
                        "Docker host network bytes since boot (container links excluded).",
                        &agent_labels,
                        value,
                    );
                }
            }
        }
        for service in &inventory.services {
            let Some(container) = service.container.as_ref() else {
                continue;
            };
            let service_labels = labels(&[
                ("agent", &agent.id),
                ("service", &service.key),
                ("container", &service.container_name),
            ]);
            f.add(
                "rust_proxy_docker_container_state_info",
                "gauge",
                "Container state and health reported by the Docker agent.",
                &format!(
                    "{service_labels},state=\"{}\",health=\"{}\"",
                    escaped(&container.state),
                    escaped(&container.health)
                ),
                1,
            );
            if let Some(value) = container.cpu_percent {
                f.add(
                    "rust_proxy_docker_container_cpu_percent",
                    "gauge",
                    "Container CPU usage (100 = one CPU).",
                    &service_labels,
                    value,
                );
            }
            if let Some(value) = container.memory_bytes {
                f.add(
                    "rust_proxy_docker_container_memory_bytes",
                    "gauge",
                    "Container memory usage without page cache.",
                    &service_labels,
                    value,
                );
            }
            if let Some(value) = container.memory_limit_bytes {
                f.add(
                    "rust_proxy_docker_container_memory_limit_bytes",
                    "gauge",
                    "Container memory limit.",
                    &service_labels,
                    value,
                );
            }
            if let Some(value) = container.restart_count {
                f.add(
                    "rust_proxy_docker_container_restarts",
                    "gauge",
                    "Container restart count reported by the runtime.",
                    &service_labels,
                    value,
                );
            }
        }
    }
    let alerts = crate::docker::alerts(config, observed);
    f.add(
        "rust_proxy_docker_alerts_active",
        "gauge",
        "Active Docker alerts.",
        "",
        alerts.len(),
    );
    for alert in alerts {
        f.add(
            "rust_proxy_docker_alert",
            "gauge",
            "Active Docker alert (agent offline, host resources, missing or unhealthy service, invalid labels).",
            &labels(&[
                ("agent", &alert.agent_id),
                ("kind", alert.kind),
                ("severity", alert.severity),
                ("service", alert.service.as_deref().unwrap_or("")),
            ]),
            1,
        );
    }
}

fn render_docker(
    snapshot: &crate::config::Snapshot,
    docker_targets: &DockerTargets<'_>,
    observed: &BTreeMap<String, crate::docker::Observation>,
    f: &mut Families,
) {
    let config = &snapshot.envelope.config;
    let settings = &config.prometheus;
    if settings.include_docker_vhosts {
        render_docker_hosts(config, observed, f);
        let (publications, _) = crate::docker::label_publications(config, observed);
        f.add(
            "rust_proxy_docker_agents_configured",
            "gauge",
            "Configured Docker discovery agents including disabled agents.",
            "",
            config.docker_agents.agents.len(),
        );
        f.add(
            "rust_proxy_docker_vhosts_configured",
            "gauge",
            "Configured Docker vhost assignments including disabled assignments.",
            "",
            docker_targets.len(),
        );
        for agent in &config.docker_agents.agents {
            let agent_labels = labels(&[("agent", &agent.id)]);
            f.add(
                "rust_proxy_docker_agent_enabled",
                "gauge",
                "Desired Docker agent enable flag.",
                &agent_labels,
                u8::from(agent.enabled),
            );
            f.add(
                "rust_proxy_docker_agent_assignments",
                "gauge",
                "Configured Docker vhost assignments for an agent.",
                &agent_labels,
                agent.assignments.len(),
            );
            let labelled: Vec<crate::docker::Assignment> = publications
                .iter()
                .filter(|item| item.agent_id == agent.id)
                .map(|item| item.assignment.clone())
                .collect();
            for assignment in &labelled {
                let vhost = crate::docker::generated_id(&agent.id, &assignment.service_key);
                f.add(
                    "rust_proxy_docker_vhost_label_published",
                    "gauge",
                    "Docker vhost published automatically from rustproxy.* container labels.",
                    &labels(&[
                        ("agent", &agent.id),
                        ("vhost", &vhost),
                        ("service", &assignment.service_key),
                    ]),
                    1,
                );
            }
            for assignment in agent.assignments.iter().chain(labelled.iter()) {
                let vhost = crate::docker::generated_id(&agent.id, &assignment.service_key);
                let base_labels = labels(&[
                    ("agent", &agent.id),
                    ("vhost", &vhost),
                    ("service", &assignment.service_key),
                ]);
                let domains =
                    crate::docker::assignment_hosts(assignment, agent).unwrap_or_default();
                f.add(
                    "rust_proxy_docker_vhost_enabled",
                    "gauge",
                    "Desired Docker vhost assignment enable flag.",
                    &base_labels,
                    u8::from(agent.enabled && assignment.enabled),
                );
                f.add(
                    "rust_proxy_docker_vhost_domains",
                    "gauge",
                    "Configured DNS names for a Docker vhost assignment.",
                    &base_labels,
                    domains.len(),
                );
                for domain in domains {
                    f.add(
                        "rust_proxy_docker_vhost_domain_info",
                        "gauge",
                        "Configured Docker vhost name ownership.",
                        &format!("{base_labels},domain=\"{}\"", escaped(&domain)),
                        1,
                    );
                }
                if let Some(m) = snapshot.vhost_metrics.get(&vhost) {
                    for (name, counter) in [
                        ("requests_total", &m.requests),
                        ("completed_total", &m.completed),
                        ("errors_total", &m.errors),
                        ("rejected_total", &m.rejected),
                        ("request_bytes_total", &m.bytes_in),
                        ("response_bytes_total", &m.bytes_out),
                    ] {
                        f.add(
                        &format!("rust_proxy_docker_vhost_{name}"),
                        "counter",
                        "Docker vhost exchange counter; reset on process restart or assignment removal.",
                        &base_labels,
                        counter.load(Ordering::Relaxed),
                    );
                    }
                    f.add(
                        "rust_proxy_docker_vhost_active",
                        "gauge",
                        "Admitted unfinished Docker-vhost exchanges.",
                        &base_labels,
                        m.active.load(Ordering::Relaxed),
                    );
                    for (index, counter) in m.status.iter().enumerate() {
                        f.add(
                            "rust_proxy_docker_vhost_responses_total",
                            "counter",
                            "Completed Docker-vhost exchanges by status class.",
                            &format!("{base_labels},class=\"{}xx\"", index + 1),
                            counter.load(Ordering::Relaxed),
                        );
                    }
                }
                let Some(pool) = snapshot.pools.iter().find(|pool| pool.id == vhost) else {
                    continue;
                };
                let view = pool.view();
                if let (Some(algorithm), Some(health_mode), Some(sticky_mode)) = (
                    view["algorithm"].as_str(),
                    view["health_mode"].as_str(),
                    view["sticky_mode"].as_str(),
                ) {
                    f.add(
                        "rust_proxy_docker_backend_pool_info",
                        "gauge",
                        "Bounded Docker backend-pool selection and health policy.",
                        &format!(
                            "{base_labels},algorithm=\"{}\",health_mode=\"{}\",sticky_mode=\"{}\"",
                            escaped(algorithm),
                            escaped(health_mode),
                            escaped(sticky_mode)
                        ),
                        1,
                    );
                }
                f.add(
                    "rust_proxy_docker_backend_pool_ready",
                    "gauge",
                    "At least one healthy eligible Docker backend member.",
                    &base_labels,
                    u8::from(pool.ready()),
                );
                if let Some(members) = view["members"].as_array() {
                    for member in members {
                        let backend = member["id"].as_str().unwrap_or("unknown");
                        let member_labels =
                            format!("{base_labels},backend=\"{}\"", escaped(backend));
                        let status = member["status"].as_str().unwrap_or("unknown");
                        f.add(
                            "rust_proxy_docker_backend_status_info",
                            "gauge",
                            "Latest bounded Docker backend selection/health state.",
                            &format!("{member_labels},status=\"{}\"", escaped(status)),
                            1,
                        );
                        for (name, flag) in [
                            (
                                "up",
                                status != "disabled"
                                    && member["healthy"].as_bool().unwrap_or(false),
                            ),
                            ("draining", status == "draining"),
                            ("backup", member["backup"].as_bool().unwrap_or(false)),
                        ] {
                            f.add(
                                &format!("rust_proxy_docker_backend_{name}"),
                                "gauge",
                                "Docker backend health or selection state.",
                                &member_labels,
                                u8::from(flag),
                            );
                        }
                        for (field, metric, kind) in [
                            ("active", "active_exchanges", "gauge"),
                            ("requests", "requests_total", "counter"),
                            ("errors", "errors_total", "counter"),
                            ("bytes_in", "bytes_in_total", "counter"),
                            ("bytes_out", "bytes_out_total", "counter"),
                            ("weight", "weight", "gauge"),
                            ("failures", "consecutive_failures", "gauge"),
                            ("passive_failures", "passive_failures", "gauge"),
                            ("successes", "consecutive_successes", "gauge"),
                            ("passive_successes", "passive_successes", "gauge"),
                            ("transitions", "health_transitions_total", "counter"),
                            (
                                "active_health_failures_total",
                                "active_health_failures_total",
                                "counter",
                            ),
                            (
                                "passive_health_failures_total",
                                "passive_health_failures_total",
                                "counter",
                            ),
                            ("http_5xx_total", "http_5xx_total", "counter"),
                            ("http_5xx_total", "passive_http_5xx_total", "counter"),
                            ("timeouts_total", "timeouts_total", "counter"),
                            ("timeouts_total", "passive_timeouts_total", "counter"),
                            ("connect_errors_total", "connect_errors_total", "counter"),
                            (
                                "connect_errors_total",
                                "passive_connect_errors_total",
                                "counter",
                            ),
                            ("io_errors_total", "io_errors_total", "counter"),
                            ("io_errors_total", "passive_io_errors_total", "counter"),
                            ("slow_responses_total", "slow_responses_total", "counter"),
                            ("slow_responses_total", "passive_slow_total", "counter"),
                            ("retry_attempts_total", "retry_attempts_total", "counter"),
                            ("retry_successes_total", "retry_successes_total", "counter"),
                            (
                                "capacity_rejections_total",
                                "capacity_rejections_total",
                                "counter",
                            ),
                            ("queue_timeouts_total", "queue_timeouts_total", "counter"),
                            ("dns_errors_total", "dns_errors_total", "counter"),
                            ("tls_errors_total", "tls_errors_total", "counter"),
                            (
                                "response_header_timeouts_total",
                                "response_header_timeouts_total",
                                "counter",
                            ),
                            ("read_timeouts_total", "read_timeouts_total", "counter"),
                            ("send_timeouts_total", "send_timeouts_total", "counter"),
                            (
                                "upstream_client_generation",
                                "upstream_client_generation",
                                "gauge",
                            ),
                            (
                                "upstream_client_generation_requests",
                                "upstream_client_generation_requests",
                                "gauge",
                            ),
                            (
                                "upstream_client_rotations_total",
                                "upstream_client_rotations_total",
                                "counter",
                            ),
                            (
                                "max_concurrent_requests",
                                "max_concurrent_requests",
                                "gauge",
                            ),
                            ("queue_timeout_ms", "queue_timeout_milliseconds", "gauge"),
                            ("last_status", "last_http_status", "gauge"),
                        ] {
                            if let Some(n) = member[field].as_u64() {
                                f.add(
                                    &format!("rust_proxy_docker_backend_{metric}"),
                                    kind,
                                    "Docker backend observation.",
                                    &member_labels,
                                    n,
                                );
                            }
                        }
                        for (field, metric, divisor) in [
                            ("latency_ms", "latency_seconds", 1000.0),
                            ("ewma_latency_ms", "ewma_latency_seconds", 1000.0),
                            ("last_probe_ms", "last_probe_timestamp_seconds", 1000.0),
                            (
                                "last_failure_at_ms",
                                "last_failure_timestamp_seconds",
                                1000.0,
                            ),
                            ("last_ejected_ms", "last_ejected_timestamp_seconds", 1000.0),
                            (
                                "last_recovered_ms",
                                "last_recovered_timestamp_seconds",
                                1000.0,
                            ),
                            ("traffic_bytes_per_second", "traffic_bytes_per_second", 1.0),
                            (
                                "upstream_client_generation_age_seconds",
                                "upstream_client_generation_age_seconds",
                                1.0,
                            ),
                        ] {
                            if let Some(n) = member[field].as_f64() {
                                f.add(
                                    &format!("rust_proxy_docker_backend_{metric}"),
                                    "gauge",
                                    "Docker backend moving observation.",
                                    &member_labels,
                                    n / divisor,
                                );
                            }
                        }
                        if let Some(result) = member["last_result"]
                            .as_str()
                            .filter(|value| !value.is_empty())
                        {
                            f.add(
                                "rust_proxy_docker_backend_last_probe_result_info",
                                "gauge",
                                "Latest bounded Docker backend health-probe result.",
                                &format!("{member_labels},result=\"{}\"", escaped(result)),
                                1,
                            );
                        }
                    }
                }
            }
        }
    }
}
