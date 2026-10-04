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

pub fn effective_config(
    mut desired: crate::config::Config,
    observed: &BTreeMap<String, Observation>,
) -> Result<crate::config::Config> {
    for agent in desired
        .docker_agents
        .agents
        .iter()
        .filter(|agent| agent.enabled)
    {
        let Some(inventory) = observed
            .get(&agent.id)
            .and_then(|item| item.ok.then_some(item.inventory.as_ref()).flatten())
        else {
            continue;
        };
        for assignment in agent
            .assignments
            .iter()
            .filter(|assignment| assignment.enabled)
        {
            let Some(service) = inventory
                .services
                .iter()
                .find(|service| service.key == assignment.service_key)
            else {
                continue;
            };
            let Some((ip, port)) = route_target(agent, assignment, inventory, service) else {
                continue;
            };
            usable_target_ip(ip)?;
            let hosts = assignment_hosts(assignment, &agent.base_domain)?;
            let url = match ip {
                IpAddr::V4(ip) => format!("{}://{}:{}", assignment.scheme.as_str(), ip, port),
                IpAddr::V6(ip) => format!("{}://[{}]:{}", assignment.scheme.as_str(), ip, port),
            };
            let value = serde_json::json!({
                "id": generated_id(&agent.id, &assignment.service_key),
                "frontend": {"hosts": hosts, "listener_ids": agent.listener_ids},
                "certificate_id": agent.certificate_id.clone(),
                "force_ssl": assignment.force_ssl.unwrap_or(false),
                "websockets": assignment.websockets,
                "backends": [{
                    "id": "docker",
                    "url": url,
                    "allow_private": true,
                    "preserve_host": assignment.preserve_host,
                    "address_allowlist": [address_cidr(ip)]
                }],
                "cache": {"enabled": assignment.cache_enabled},
                "transform": {"enabled": assignment.transform_enabled},
                "acl_profile_id": assignment.acl_profile_id.clone().or_else(|| agent.acl_profile_id.clone()),
                "acl": assignment.acl.clone(),
                "proxy_timeouts": assignment.proxy_timeouts.clone(),
                "load_balancing": {
                    "health_check": assignment.health_check.clone(),
                    "passive_health": assignment.passive_health.clone()
                }
            });
            let host: crate::vhost::Vhost =
                serde_json::from_value(value).context("build Docker vhost")?;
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
