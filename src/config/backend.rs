pub(crate) fn compile_backend_with_timeout(
    backend: &Backend,
    policy: &ValidationPolicy,
    bindings: &[SocketAddr],
    keepalive: &crate::balance::Keepalive,
    connect_timeout: std::time::Duration,
) -> Result<CompiledBackend> {
    compile_backend_reusing(backend, policy, bindings, keepalive, connect_timeout, None)
}

pub(crate) fn compile_backend_reusing(
    backend: &Backend,
    policy: &ValidationPolicy,
    bindings: &[SocketAddr],
    keepalive: &crate::balance::Keepalive,
    connect_timeout: std::time::Duration,
    reuse: Option<&CompiledBackend>,
) -> Result<CompiledBackend> {
    ensure!(valid_id(&backend.id), "invalid backend id");
    ensure!(backend.url.len() <= 512, "backend URL too long");
    let url = Url::parse(&backend.url).context("invalid backend URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "backend scheme must be http or https"
    );
    ensure!(
        backend.tls_ca_pem.is_none() || url.scheme() == "https",
        "backend additional CA can only be used with an https:// URL; remove the CA or change the backend URL to HTTPS"
    );
    ensure!(
        backend.tls_server_name.is_none() || url.scheme() == "https",
        "backend TLS server name can only be used with an https:// URL; remove the TLS server name or change the backend URL to HTTPS"
    );
    ensure!(
        backend.proxy_protocol.is_none()
            || !matches!(backend.protocol, UpstreamProtocol::Http2 | UpstreamProtocol::H2),
        "backend proxy_protocol needs HTTP/1.1: an HTTP/2 connection carries requests of many clients"
    );
    let tls_server_name = backend
        .tls_server_name
        .as_deref()
        .map(normalize_host)
        .transpose()?;
    if let Some(name) = &tls_server_name {
        ensure!(
            name.parse::<IpAddr>().is_err(),
            "backend TLS server name must be the DNS name present in the certificate (for example origin.example.internal), not an IP address"
        );
    }
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "URL credentials are forbidden"
    );
    ensure!(
        url.path() == "/" && url.query().is_none() && url.fragment().is_none(),
        "backend URL must be an origin, without a path, query or fragment"
    );
    let address_policy = crate::upstream::AddressPolicy::new(backend)?
        .with_listeners(policy)
        .with_bindings(bindings);
    match url.host().context("backend host missing")? {
        Host::Ipv4(ip) => address_policy.check(IpAddr::V4(ip))?,
        Host::Ipv6(ip) => address_policy.check(IpAddr::V6(ip))?,
        Host::Domain(domain) => {
            normalize_host(domain)?;
        }
    }
    let port = url
        .port_or_known_default()
        .context("backend port missing")?;
    ensure!(port > 0, "backend port must be nonzero");
    let targets_admin_listener = match url.host().context("backend host missing")? {
        Host::Ipv4(ip) => {
            crate::vhost::socket_overlap(SocketAddr::new(IpAddr::V4(ip), port), policy.admin_addr)
        }
        Host::Ipv6(ip) => {
            crate::vhost::socket_overlap(SocketAddr::new(IpAddr::V6(ip), port), policy.admin_addr)
        }
        Host::Domain(_) => false,
    };
    let authority = match url.host().context("backend host missing")? {
        Host::Ipv6(ip) => format!("[{ip}]:{port}"),
        host => format!("{host}:{port}"),
    };
    let request_authority = tls_server_name
        .as_deref()
        .map(|name| format!("{name}:{port}"))
        .unwrap_or_else(|| authority.clone());
    let build_client = |previous: Option<&crate::upstream::ProxyClient>, websocket: bool| {
        let reusable = previous.filter(|client| {
            client.built_with(
                backend,
                &address_policy,
                websocket,
                keepalive,
                connect_timeout,
            )
        });
        match reusable {
            Some(client) => Ok(client.clone()),
            None => crate::upstream::client_with_timeout(
                backend,
                address_policy.clone(),
                websocket,
                keepalive,
                connect_timeout,
            ),
        }
    };
    let client = build_client(reuse.map(|item| &item.client), false)?;
    let websocket_client = if backend.protocol == UpstreamProtocol::Http1 {
        client.clone()
    } else {
        build_client(reuse.map(|item| &item.websocket_client), true)?
    };
    let request_origin = format!("{}://{request_authority}", url.scheme());
    let request_origin_uri: http::Uri = request_origin.parse()?;
    Ok(CompiledBackend {
        address_policy,
        id: backend.id.clone(),
        origin: format!("{}://{authority}", url.scheme()),
        request_origin,
        request_origin_uri,
        host_header: authority.parse()?,
        preserve_host: backend.preserve_host,
        protocol: backend.protocol,
        tls_verify: backend.tls_verify,
        sends_proxy_protocol: backend.proxy_protocol.is_some(),
        accept_local_listener_risk: backend.accept_local_listener_risk,
        targets_admin_listener,
        client,
        websocket_client,
        health_probe: None,
    })
}

pub(crate) fn health_probe_backend(backend: &Backend, port: Option<u16>) -> Result<Option<Backend>> {
    let Some(port) = port else { return Ok(None) };
    let mut url = Url::parse(&backend.url).context("invalid backend URL")?;
    if url.port_or_known_default() == Some(port) {
        return Ok(None);
    }
    url.set_port(Some(port))
        .map_err(|_| anyhow::anyhow!("backend URL does not accept a health check port"))?;
    let mut probe = backend.clone();
    probe.url = url.as_str().trim_end_matches('/').to_owned() + "/";
    Ok(Some(probe))
}
pub fn compile(config: Config, revision: u64, policy: &ValidationPolicy) -> Result<Snapshot> {
    compile_with_defaults(
        config,
        revision,
        policy,
        (policy.proxy_addr, policy.tls_addr),
    )
}
pub fn compile_with_defaults(
    config: Config,
    revision: u64,
    policy: &ValidationPolicy,
    defaults: (SocketAddr, Option<SocketAddr>),
) -> Result<Snapshot> {
    compile_reusing(config, revision, policy, defaults, None)
}
pub fn compile_reusing(
    config: Config,
    revision: u64,
    policy: &ValidationPolicy,
    defaults: (SocketAddr, Option<SocketAddr>),
    previous: Option<&Snapshot>,
) -> Result<Snapshot> {
    compile_with_active(config, revision, policy, defaults, previous, &[])
}

type LocalHostBuild = (
    HashMap<String, Vec<Arc<crate::redirect::CompiledHost>>>,
    HashMap<String, Vec<Arc<crate::not_found::CompiledHost>>>,
    HashMap<String, Vec<(String, crate::vhost::Listener)>>,
);

fn compile_local_hosts(config: &Config) -> Result<LocalHostBuild> {
    let mut redirects: HashMap<String, Vec<Arc<crate::redirect::CompiledHost>>> = HashMap::new();
    let mut not_found_hosts: HashMap<String, Vec<Arc<crate::not_found::CompiledHost>>> =
        HashMap::new();
    let mut claimed_hosts: HashMap<String, Vec<(String, crate::vhost::Listener)>> =
        HashMap::new();
    for redirect in &config.redirects {
        let bindings = redirect.frontend.resolved(&config.listeners)?;
        for name in &redirect.frontend.hosts {
            let claimed = claimed_hosts.entry(name.clone()).or_default();
            for (owner, a) in claimed.iter() {
                for b in &bindings {
                    ensure!(
                        !crate::vhost::socket_overlap(a.address, b.address),
                        "overlapping frontend bindings for hostname {} (already used by {} on {})",
                        name,
                        owner,
                        a.address
                    );
                }
            }
            claimed.extend(
                bindings
                    .iter()
                    .map(|binding| (format!("redirect {}", redirect.id), *binding)),
            );
        }
        if redirect.enabled {
            let compiled = Arc::new(crate::redirect::compile(redirect, &config.listeners)?);
            for name in &redirect.frontend.hosts {
                redirects
                    .entry(name.clone())
                    .or_default()
                    .push(compiled.clone());
            }
        }
    }
    for host in &config.not_found_hosts {
        let bindings = host.frontend.resolved(&config.listeners)?;
        for name in &host.frontend.hosts {
            let claimed = claimed_hosts.entry(name.clone()).or_default();
            for (owner, a) in claimed.iter() {
                for b in &bindings {
                    ensure!(
                        !crate::vhost::socket_overlap(a.address, b.address),
                        "overlapping frontend bindings for hostname {} (already used by {} on {})",
                        name,
                        owner,
                        a.address
                    );
                }
            }
            claimed.extend(
                bindings
                    .iter()
                    .map(|binding| (format!("404 host {}", host.id), *binding)),
            );
        }
        if host.enabled {
            let compiled = Arc::new(crate::not_found::compile(host, &config.listeners)?);
            for name in &host.frontend.hosts {
                not_found_hosts
                    .entry(name.clone())
                    .or_default()
                    .push(compiled.clone());
            }
        }
    }
    Ok((redirects, not_found_hosts, claimed_hosts))
}

struct RoutingBuild {
    routes: HashMap<String, Vec<Arc<CompiledRoute>>>,
    fallbacks: HashMap<String, Vec<Arc<CompiledRoute>>>,
    frontends: HashMap<String, Vec<Arc<CompiledFrontend>>>,
    redirects: HashMap<String, Vec<Arc<crate::redirect::CompiledHost>>>,
    not_found_hosts: HashMap<String, Vec<Arc<crate::not_found::CompiledHost>>>,
    pools: Vec<Arc<crate::balance::Pool>>,
    vhost_metrics: std::collections::BTreeMap<String, Arc<crate::metrics::VhostMetrics>>,
}
