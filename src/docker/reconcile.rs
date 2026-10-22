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

fn legacy_docker_name(service: &Service) -> Option<String> {
    let (base, port) = if let Some(rest) = service.key.strip_prefix("compose:") {
        let (path, port) = rest.rsplit_once(':')?;
        let mut parts = path.split('/');
        let project = parts.next()?;
        let app = parts.next()?;
        let replica = parts.next()?;
        if parts.next().is_some() { return None; }
        let mut base = format!("{project}-{app}");
        if replica != "1" { base.push('-'); base.push_str(replica); }
        (base, port)
    } else {
        let rest = service.key.strip_prefix("container:")?;
        let (name, port) = rest.rsplit_once(':')?;
        (name.to_owned(), port)
    };
    let (port, protocol) = port.split_once('/')?;
    if protocol != "tcp" { return None; }
    let source = format!("{base}-{port}").to_ascii_lowercase();
    let mut name = String::new();
    let mut dash = false;
    for ch in source.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            name.push(ch);
            dash = false;
        } else if !name.is_empty() && !dash {
            name.push('-');
            dash = true;
        }
    }
    let name = name.trim_matches('-');
    Some(name.chars().take(48).collect::<String>().trim_matches('-').to_owned())
}

fn effective_assignment(assignment: &Assignment, inventory: Option<&Inventory>) -> Assignment {
    let mut result = assignment.clone();
    if let Some(service) = inventory.and_then(|inventory| inventory.services.iter().find(|service| service.key == assignment.service_key)) {
        if legacy_docker_name(service).as_deref() == Some(assignment.hostname.as_str()) {
            result.hostname = service.technical_name.clone();
        }
    }
    result
}

pub fn effective_config(
    mut desired: crate::config::Config,
    observed: &BTreeMap<String, Observation>,
) -> Result<crate::config::Config> {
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
            let assignment = effective_assignment(assignment, inventory);
            let hosts = assignment_hosts(&assignment, &agent.base_domain)?;
            let target = inventory
                .and_then(|inventory| {
                    inventory
                        .services
                        .iter()
                        .find(|service| service.key == assignment.service_key)
                        .and_then(|service| route_target(agent, &assignment, inventory, service))
                })
                .map(|(ip, port)| -> Result<_> {
                    usable_target_ip(ip)?;
                    let url = match ip {
                        IpAddr::V4(ip) => {
                            format!("{}://{}:{}", assignment.scheme.as_str(), ip, port)
                        }
                        IpAddr::V6(ip) => {
                            format!("{}://[{}]:{}", assignment.scheme.as_str(), ip, port)
                        }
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
            let (acl_profile_id, acl_profile_ids) = if override_profiles {
                (&assignment.acl_profile_id, &assignment.acl_profile_ids)
            } else {
                (&agent.acl_profile_id, &agent.acl_profile_ids)
            };
            let value = serde_json::json!({
                "id": generated_id(&agent.id, &assignment.service_key),
                "frontend": {"hosts": hosts, "listener_ids": agent.listener_ids},
                "certificate_id": agent.certificate_id.clone(),
                "force_ssl": assignment.force_ssl.unwrap_or(false),
                "websockets": assignment.websockets,
                "http2_enabled": assignment.http2_enabled,
                "http3_enabled": assignment.http3_enabled,
                "backends": backends,
                "compression": {"enabled": assignment.compression_enabled},
                "cache": {"enabled": assignment.cache_enabled},
                "transform": {"enabled": assignment.transform_enabled},
                "acl_profile_id": acl_profile_id,
                "acl_profile_ids": acl_profile_ids,
                "allow_certificate_mismatch": assignment.allow_certificate_mismatch,
                "acl": assignment.acl.clone(),
                "proxy_timeouts": assignment.proxy_timeouts.clone(),
                "load_balancing": {
                    "health_check": assignment.health_check.clone(),
                    "passive_health": assignment.passive_health.clone()
                }
            });
            let mut host: crate::vhost::Vhost =
                serde_json::from_value(value).context("build Docker vhost")?;
            host.transient_unavailable = target.is_none();
            desired.vhosts.push(host);
        }
    }
    Ok(desired)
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
        let had_observations = !app.docker.view().await.is_empty();
        if !settings.agents.is_empty() || had_observations {
            let (_, changed) = app.docker.refresh(&settings, false).await;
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
