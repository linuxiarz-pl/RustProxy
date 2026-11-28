fn route_target(
    agent: &Agent,
    assignment: &Assignment,
    inventory: &Inventory,
    service: &Service,
) -> Option<(IpAddr, u16)> {
    if let Some(ip) = assignment.target_ip {
        return port_for_ip(service, ip).map(|port| (ip, port));
    }
    if let Some(ip) = agent.default_target_ip {
        return port_for_ip(service, ip).map(|port| (ip, port));
    }
    if let Some(target) = concrete_binding_target(service) {
        return Some(target);
    }
    if let Ok(ip) = inventory.public_ip.parse::<IpAddr>() {
        if let Some(port) = port_for_ip(service, ip) {
            return Some((ip, port));
        }
    }
    inventory.addresses.iter().find_map(|address| {
        let ip = address.ip.parse::<IpAddr>().ok()?;
        port_for_ip(service, ip).map(|port| (ip, port))
    })
}

fn address_cidr(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(_) => format!("{ip}/32"),
        IpAddr::V6(_) => format!("{ip}/128"),
    }
}

pub(crate) fn generated_id(agent_id: &str, service_key: &str) -> String {
    let readable: String = agent_id
        .bytes()
        .filter(|byte| byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_')
        .take(24)
        .map(char::from)
        .collect();
    let readable = if readable.is_empty() {
        "agent"
    } else {
        readable.as_str()
    };
    let mut hasher = Sha256::new();
    hasher.update(agent_id.as_bytes());
    hasher.update([0]);
    hasher.update(service_key.as_bytes());
    let digest = hasher.finalize();
    let suffix: String = digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("docker-{readable}-{suffix}")
}

fn certificate_names(certificate: &crate::tls::Certificate) -> Vec<String> {
    let source = if certificate.covered_hosts.is_empty() {
        &certificate.hosts
    } else {
        &certificate.covered_hosts
    };
    source
        .iter()
        .map(|name| name.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect()
}

fn name_coverage(pattern: &str, host: &str) -> u8 {
    if pattern == host {
        return 2;
    }
    let Some(base) = pattern.strip_prefix("*.") else {
        return 0;
    };
    match host.strip_suffix(base) {
        Some(prefix) => {
            let label = prefix.strip_suffix('.').unwrap_or("");
            u8::from(!label.is_empty() && !label.contains('.') && prefix.ends_with('.'))
        }
        None => 0,
    }
}

pub(crate) fn select_certificate(
    candidates: &[String],
    certificates: &[crate::tls::Certificate],
    hosts: &[String],
) -> Option<String> {
    let mut best: Option<(usize, std::cmp::Reverse<usize>, &str)> = None;
    for id in candidates {
        let Some(certificate) = certificates.iter().find(|item| &item.id == id) else {
            continue;
        };
        let names = certificate_names(certificate);
        let mut exact = 0usize;
        let covered = hosts.iter().all(|host| {
            let score = names
                .iter()
                .map(|name| name_coverage(name, host))
                .max()
                .unwrap_or(0);
            if score == 2 {
                exact += 1;
            }
            score > 0
        });
        if !covered {
            continue;
        }
        let rank = (exact, std::cmp::Reverse(names.len()), id.as_str());
        if best.is_none_or(|current| (rank.0, rank.1) > (current.0, current.1)) {
            best = Some(rank);
        }
    }
    best.map(|(_, _, id)| id.to_string())
}

fn label_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn label_list(value: &str) -> Vec<String> {
    value
        .split([',', ' ', ';'])
        .map(|item| item.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

pub(crate) fn label_assignment(agent: &Agent, service: &Service) -> Result<Option<Assignment>> {
    let labels = &service.labels;
    if labels
        .get("rustproxy.enable")
        .and_then(|value| label_bool(value))
        != Some(true)
    {
        return Ok(None);
    }
    if let Some(port) = labels.get("rustproxy.port") {
        let port: u16 = port
            .trim()
            .parse()
            .with_context(|| format!("invalid label rustproxy.port={port}"))?;
        if port != service.private_port {
            return Ok(None);
        }
    }
    let domains = agent.domain_list();
    ensure!(!domains.is_empty(), "the agent has no domains");
    let domain = match labels.get("rustproxy.domain") {
        Some(value) => {
            let domain = clean_domain(value);
            ensure!(
                domains.contains(&domain),
                "label rustproxy.domain={domain} is not one of the agent domains"
            );
            domain
        }
        None => domains[0].clone(),
    };
    let scheme = match labels
        .get("rustproxy.scheme")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        None | Some("http") => BackendScheme::Http,
        Some("https") => BackendScheme::Https,
        Some(other) => anyhow::bail!("invalid label rustproxy.scheme={other}"),
    };
    let flag = |name: &str| -> Result<Option<bool>> {
        labels
            .get(name)
            .map(|value| label_bool(value).with_context(|| format!("invalid label {name}={value}")))
            .transpose()
    };
    let assignment = Assignment {
        service_key: service.key.clone(),
        hostname: labels
            .get("rustproxy.host")
            .map(|value| value.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| service.technical_name.clone()),
        domain: Some(domain),
        aliases: labels
            .get("rustproxy.aliases")
            .map(|value| label_list(value))
            .unwrap_or_default(),
        scheme,
        force_ssl: flag("rustproxy.force_ssl")?,
        websockets: flag("rustproxy.websockets")?.unwrap_or(true),
        cache_enabled: flag("rustproxy.cache")?.unwrap_or(false),
        compression_enabled: flag("rustproxy.compression")?,
        preserve_host: flag("rustproxy.preserve_host")?.unwrap_or(true),
        ..Default::default()
    };
    for host in assignment_hosts(&assignment, agent)? {
        ensure!(
            domains.iter().any(|domain| host == *domain
                || host
                    .strip_suffix(domain.as_str())
                    .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)),
            "{host} is outside the agent domains"
        );
    }
    Ok(Some(assignment))
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelPublication {
    pub agent_id: String,
    pub assignment: Assignment,
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelIssue {
    pub agent_id: String,
    pub service_key: String,
    pub error: String,
}

fn taken_hostnames(config: &crate::config::Config) -> HashSet<String> {
    let mut taken = HashSet::new();
    for hosts in config
        .vhosts
        .iter()
        .map(|item| &item.frontend.hosts)
        .chain(config.redirects.iter().map(|item| &item.frontend.hosts))
        .chain(
            config
                .not_found_hosts
                .iter()
                .map(|item| &item.frontend.hosts),
        )
    {
        taken.extend(hosts.iter().map(|host| host.to_ascii_lowercase()));
    }
    for agent in &config.docker_agents.agents {
        for assignment in agent.assignments.iter().filter(|item| item.enabled) {
            if let Ok(hosts) = assignment_hosts(assignment, agent) {
                taken.extend(hosts);
            }
        }
    }
    taken
}

pub fn label_publications(
    config: &crate::config::Config,
    observed: &BTreeMap<String, Observation>,
) -> (Vec<LabelPublication>, Vec<LabelIssue>) {
    let mut taken = taken_hostnames(config);
    let mut publications = Vec::new();
    let mut issues = Vec::new();
    for agent in config
        .docker_agents
        .agents
        .iter()
        .filter(|agent| agent.enabled && agent.label_publish)
    {
        let Some(inventory) = observed
            .get(&agent.id)
            .and_then(|item| item.inventory.as_ref())
        else {
            continue;
        };
        for service in &inventory.services {
            if agent
                .assignments
                .iter()
                .any(|assignment| assignment.service_key == service.key)
            {
                continue;
            }
            let issue = |error: String| LabelIssue {
                agent_id: agent.id.clone(),
                service_key: service.key.clone(),
                error,
            };
            match label_assignment(agent, service) {
                Ok(None) => {}
                Err(error) => issues.push(issue(format!("{error:#}"))),
                Ok(Some(assignment)) => match assignment_hosts(&assignment, agent) {
                    Err(error) => issues.push(issue(format!("{error:#}"))),
                    Ok(hosts) => {
                        if let Some(host) = hosts.iter().find(|host| taken.contains(*host)) {
                            issues.push(issue(format!("{host} is already used")));
                            continue;
                        }
                        taken.extend(hosts.iter().cloned());
                        publications.push(LabelPublication {
                            agent_id: agent.id.clone(),
                            assignment,
                            hosts,
                        });
                    }
                },
            }
        }
    }
    (publications, issues)
}

pub fn assignment_certificate(
    agent: &Agent,
    assignment: &Assignment,
    certificates: &[crate::tls::Certificate],
    hosts: &[String],
) -> (Option<String>, bool) {
    let certificate_list = agent.certificate_list();
    if certificate_list.is_empty() {
        (None, false)
    } else if let Some(id) = select_certificate(&certificate_list, certificates, hosts) {
        (Some(id), false)
    } else if assignment.allow_certificate_mismatch {
        (certificate_list.first().cloned(), true)
    } else {
        (None, false)
    }
}

fn build_vhost(
    agent: &Agent,
    assignment: &Assignment,
    inventory: Option<&Inventory>,
    certificates: &[crate::tls::Certificate],
) -> Result<crate::vhost::Vhost> {
    let hosts = assignment_hosts(assignment, agent)?;
    let (certificate_id, allow_certificate_mismatch) =
        assignment_certificate(agent, assignment, certificates, &hosts);
    let target = inventory
        .and_then(|inventory| {
            inventory
                .services
                .iter()
                .find(|service| service.key == assignment.service_key)
                .and_then(|service| route_target(agent, assignment, inventory, service))
        })
        .map(|(ip, port)| -> Result<_> {
            usable_target_ip(ip)?;
            let url = match ip {
                IpAddr::V4(ip) => format!("{}://{}:{}", assignment.scheme.as_str(), ip, port),
                IpAddr::V6(ip) => format!("{}://[{}]:{}", assignment.scheme.as_str(), ip, port),
            };
            Ok((ip, url))
        })
        .transpose()?;
    let backends = target
        .as_ref()
        .map(|(ip, url)| {
            vec![serde_json::json!({
                "id": "docker",
                "url": url,
                "allow_private": true,
                "preserve_host": assignment.preserve_host,
                "address_allowlist": [address_cidr(*ip)]
            })]
        })
        .unwrap_or_default();
    let override_profiles =
        assignment.acl_profile_id.is_some() || !assignment.acl_profile_ids.is_empty();
    let no_profiles = Vec::new();
    let (acl_profile_id, acl_profile_ids) = if override_profiles {
        (&assignment.acl_profile_id, &assignment.acl_profile_ids)
    } else if assignment.inherit_acl_profiles {
        (&agent.acl_profile_id, &agent.acl_profile_ids)
    } else {
        (&None, &no_profiles)
    };
    let value = serde_json::json!({
        "id": generated_id(&agent.id, &assignment.service_key),
        "frontend": {"hosts": hosts, "listener_ids": agent.listener_ids},
        "certificate_id": certificate_id,
        "force_ssl": assignment.force_ssl.unwrap_or(false),
        "websockets": assignment.websockets,
        "http2_enabled": assignment.http2_enabled,
        "http3_enabled": assignment.http3_enabled,
        "backends": backends,
        "compression": {"enabled": assignment.compression_enabled},
        "cache": {
            "enabled": assignment.cache_enabled,
            "default_ttl_seconds": assignment.cache_default_ttl_seconds,
            "rules": &assignment.cache_rules,
            "ignore_global_rules": assignment.cache_ignore_global_rules
        },
        "policy": &assignment.policy,
        "transform": {"enabled": assignment.transform_enabled},
        "acl_profile_id": acl_profile_id,
        "acl_profile_ids": acl_profile_ids,
        "allow_certificate_mismatch": allow_certificate_mismatch,
        "acl": assignment.acl.clone(),
        "proxy_timeouts": assignment.proxy_timeouts.clone(),
        "load_balancing": {
            "health_check": assignment.health_check.clone(),
            "passive_health": assignment.passive_health.clone()
        },
        "timing_headers": assignment.timing_headers,
        "backend_header": assignment.backend_header,
        "backend_timing_header": assignment.backend_timing_header,
        "cloudflare_client_ip": assignment.cloudflare_client_ip,
        "method_policy": &assignment.method_policy
    });
    let mut host: crate::vhost::Vhost =
        serde_json::from_value(value).context("build Docker vhost")?;
    if let Some(rate_limit) = &assignment.rate_limit {
        host.rate_limit = rate_limit.clone();
    }
    if let Some(security) = &assignment.security_headers {
        host.security_headers = security.clone();
    }
    if let Some(basic) = assignment.basic_auth.as_ref().filter(|basic| basic.enabled) {
        host.basic_auth = basic.clone();
        host.authentication = Some(crate::auth_provider::Choice {
            provider: crate::auth_provider::IdentityProvider::Basic,
            method: crate::auth_provider::IntegrationMethod::Basic,
        });
    }
    host.transient_unavailable = target.is_none();
    Ok(host)
}

pub fn effective_config(
    mut desired: crate::config::Config,
    observed: &BTreeMap<String, Observation>,
) -> Result<crate::config::Config> {
    let certificates = desired.tls.certificates.clone();
    let (publications, _) = label_publications(&desired, observed);
    let mut generated = Vec::new();
    for agent in &desired.docker_agents.agents {
        let inventory = agent
            .enabled
            .then(|| {
                observed
                    .get(&agent.id)
                    .and_then(|item| item.inventory.as_ref())
            })
            .flatten();
        for assignment in agent
            .assignments
            .iter()
            .filter(|assignment| assignment.enabled)
        {
            generated.push(build_vhost(
                agent,
                assignment,
                inventory,
                &certificates,
            )?);
        }
        for publication in publications.iter().filter(|item| item.agent_id == agent.id) {
            match build_vhost(
                agent,
                &publication.assignment,
                inventory,
                &certificates,
            ) {
                Ok(host) => generated.push(host),
                Err(error) => tracing::warn!(
                    agent = %agent.id,
                    service = %publication.assignment.service_key,
                    error = %format!("{error:#}"),
                    "Docker label publication skipped"
                ),
            }
        }
    }
    desired.vhosts.extend(generated);
    Ok(desired)
}

#[derive(Debug, Clone, Serialize)]
pub struct Alert {
    pub key: String,
    pub severity: &'static str,
    pub kind: &'static str,
    pub agent_id: String,
    pub agent_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_unix_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

pub fn alerts(
    config: &crate::config::Config,
    observed: &BTreeMap<String, Observation>,
) -> Vec<Alert> {
    let settings = &config.docker_agents.alerts;
    if !settings.enabled {
        return Vec::new();
    }
    let (publications, issues) = label_publications(config, observed);
    let mut out = Vec::new();
    for agent in config
        .docker_agents
        .agents
        .iter()
        .filter(|agent| agent.enabled)
    {
        let Some(observation) = observed.get(&agent.id) else {
            continue;
        };
        let alert = |kind: &'static str, severity: &'static str, service: Option<String>| Alert {
            key: format!(
                "{}|{kind}|{}",
                agent.id,
                service.as_deref().unwrap_or_default()
            ),
            severity,
            kind,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            service,
            value: None,
            threshold: None,
            since_unix_ms: None,
            message: None,
        };
        if !observation.ok {
            let mut item = alert("agent_offline", "error", None);
            item.since_unix_ms = observation.last_ok_unix_ms;
            item.message = observation.error.clone();
            out.push(item);
            continue;
        }
        let Some(inventory) = observation.inventory.as_ref() else {
            continue;
        };
        if let Some(system) = inventory.system.as_ref() {
            if let (Some(total), Some(free)) = (system.disk_total_bytes, system.disk_free_bytes) {
                let used = total.saturating_sub(free) as f64 / total.max(1) as f64 * 100.0;
                if total > 0 && used >= f64::from(settings.disk_percent) {
                    let mut item = alert("disk_high", "warning", None);
                    item.value = Some(round1(used));
                    item.threshold = Some(f64::from(settings.disk_percent));
                    out.push(item);
                }
            }
            if let (Some(total), Some(available)) =
                (system.memory_total_bytes, system.memory_available_bytes)
            {
                let used = total.saturating_sub(available) as f64 / total.max(1) as f64 * 100.0;
                if total > 0 && used >= f64::from(settings.memory_percent) {
                    let mut item = alert("memory_high", "warning", None);
                    item.value = Some(round1(used));
                    item.threshold = Some(f64::from(settings.memory_percent));
                    out.push(item);
                }
            }
            if let (Some(load), Some(cpus)) = (system.load5.or(system.load1), system.cpu_count) {
                let per_cpu = load / f64::from(cpus.max(1));
                if per_cpu >= settings.load_per_cpu {
                    let mut item = alert("load_high", "warning", None);
                    item.value = Some((per_cpu * 100.0).round() / 100.0);
                    item.threshold = Some(settings.load_per_cpu);
                    out.push(item);
                }
            }
        }
        let published = agent
            .assignments
            .iter()
            .filter(|assignment| assignment.enabled)
            .map(|assignment| assignment.service_key.clone())
            .chain(
                publications
                    .iter()
                    .filter(|item| item.agent_id == agent.id)
                    .map(|item| item.assignment.service_key.clone()),
            );
        for key in published {
            match inventory.services.iter().find(|service| service.key == key) {
                None if settings.service_missing => {
                    out.push(alert("service_missing", "warning", Some(key)));
                }
                Some(service) if settings.container_unhealthy => {
                    if let Some(container) = service.container.as_ref() {
                        if container.health == "unhealthy"
                            || matches!(container.state.as_str(), "restarting" | "exited" | "dead")
                        {
                            let mut item = alert("container_unhealthy", "warning", Some(key));
                            item.message = Some(
                                [container.state.as_str(), container.health.as_str()]
                                    .into_iter()
                                    .filter(|value| !value.is_empty() && *value != "none")
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            );
                            out.push(item);
                        }
                    }
                }
                _ => {}
            }
        }
        for issue in issues.iter().filter(|issue| issue.agent_id == agent.id) {
            let mut item = alert("label_invalid", "warning", Some(issue.service_key.clone()));
            item.message = Some(issue.error.clone());
            out.push(item);
        }
    }
    out
}

pub fn dashboard_summary(
    config: &crate::config::Config,
    observations: &BTreeMap<String, Observation>,
) -> Option<serde_json::Value> {
    if config.docker_agents.agents.is_empty() {
        return None;
    }
    let (publications, _) = label_publications(config, observations);
    let agents: Vec<_> = config
        .docker_agents
        .agents
        .iter()
        .map(|agent| {
            let observation = observations.get(&agent.id);
            let inventory = observation.and_then(|item| item.inventory.as_ref());
            let published: Vec<_> = agent
                .assignments
                .iter()
                .filter(|assignment| agent.enabled && assignment.enabled)
                .map(|assignment| generated_id(&agent.id, &assignment.service_key))
                .chain(
                    publications
                        .iter()
                        .filter(|item| item.agent_id == agent.id)
                        .map(|item| generated_id(&agent.id, &item.assignment.service_key)),
                )
                .collect();
            let missing = agent
                .assignments
                .iter()
                .filter(|assignment| agent.enabled && assignment.enabled)
                .filter(|assignment| {
                    inventory.is_some_and(|inventory| {
                        !inventory
                            .services
                            .iter()
                            .any(|service| service.key == assignment.service_key)
                    })
                })
                .count();
            serde_json::json!({
                "id": agent.id,
                "name": agent.name,
                "enabled": agent.enabled,
                "observed": observation.is_some(),
                "ok": observation.is_some_and(|item| item.ok),
                "checked_at_unix_ms": observation.map(|item| item.checked_at_unix_ms),
                "services": inventory.map(|inventory| inventory.services.len()),
                "published_pool_ids": published,
                "missing_services": missing,
                "system": inventory.and_then(|inventory| inventory.system.clone()),
            })
        })
        .collect();
    let alerts = alerts(config, observations);
    Some(serde_json::json!({ "agents": agents, "alerts": alerts }))
}

pub async fn poll_loop(
    app: std::sync::Weak<crate::runtime::App>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    loop {
        let Some(app) = app.upgrade() else {
            break;
        };
        let settings = app.config.load().envelope.config.docker_agents.clone();
        let had_observations = !app.docker.latest().is_empty();
        if !settings.agents.is_empty() || had_observations {
            let (_, changed) = app.docker.refresh(&settings, false).await;
            let snapshot = app.config.load_full();
            app.docker
                .track_alerts(&alerts(&snapshot.envelope.config, &app.docker.latest()));
            drop(snapshot);
            if changed {
                if let Err(error) = app.reconcile_docker().await {
                    tracing::warn!(error = ?error, "Docker discovery reconcile failed");
                }
            }
        }
        drop(app);
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}
