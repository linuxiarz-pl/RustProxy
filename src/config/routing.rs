#[allow(clippy::too_many_arguments)]
fn compile_routing(
    config: &mut Config,
    desired_policy: &ValidationPolicy,
    guarded_bindings: &[SocketAddr],
    acl_profiles: &HashMap<String, (Option<CompiledAcl>, crate::rate_limit::CountryAccess)>,
    web_services: &HashMap<String, Arc<crate::web_server::CompiledService>>,
    previous: Option<&Snapshot>,
    effective_tls: &crate::tls::Settings,
    (tls, tls_http1): (
        &Option<Arc<rustls::ServerConfig>>,
        &Option<Arc<rustls::ServerConfig>>,
    ),
) -> Result<RoutingBuild> {
    let mut tls_variants: Vec<(crate::tls::ProtocolPolicy, bool, Arc<rustls::ServerConfig>)> =
        Vec::new();
    for (config, http2) in [(tls, true), (tls_http1, false)] {
        if let Some(config) = config {
            tls_variants.push((effective_tls.policy.clone(), http2, config.clone()));
        }
    }
    let mut routes: HashMap<String, Vec<Arc<CompiledRoute>>> = HashMap::new();
    let mut fallbacks: HashMap<String, Vec<Arc<CompiledRoute>>> = HashMap::new();
    let mut frontends: HashMap<String, Vec<Arc<CompiledFrontend>>> = HashMap::new();
    let (redirects, not_found_hosts, mut claimed_hosts) = compile_local_hosts(config)?;
    let mut pools = Vec::new();
    let mut vhost_metrics = std::collections::BTreeMap::new();
    for host in &mut config.vhosts {
        let routing_hosts = host.routing_hosts()?;
        let www_redirect = host.www_redirect_pair()?;
        let host_bindings = host.frontend.resolved(&config.listeners)?;
        let tls_ports: HashSet<u16> = host_bindings
            .iter()
            .filter(|binding| binding.tls)
            .map(|binding| binding.address.port())
            .collect();
        if host.websocket_rfc8441 {
            ensure!(
                host_bindings.iter().any(|binding| {
                    (binding.tls && binding.http2) || (!binding.tls && binding.h2c)
                }),
                "vhost {} RFC 8441 requires at least one selected HTTP/2-capable listener",
                host.id
            );
        }
        if host.websocket_rfc9220 {
            ensure!(
                host_bindings
                    .iter()
                    .any(|binding| binding.tls && binding.http3.is_some()),
                "vhost {} RFC 9220 requires at least one selected HTTP/3 listener",
                host.id
            );
        }
        let https_redirect_port = if host.force_ssl {
            ensure!(
                host_bindings.iter().any(|binding| !binding.tls),
                "vhost {} Force SSL requires at least one selected plain HTTP listener",
                host.id
            );
            ensure!(
                !tls_ports.is_empty(),
                "vhost {} Force SSL requires at least one selected TLS listener",
                host.id
            );
            if tls_ports.contains(&443) {
                Some(443)
            } else {
                ensure!(
                tls_ports.len() == 1,
                "vhost {} Force SSL cannot choose an HTTPS target: select one TLS port or include port 443",
                host.id
            );
                tls_ports.iter().copied().next()
            }
        } else {
            None
        };
        let cookie = host
            .load_balancing
            .sticky
            .cookie_name
            .as_deref()
            .unwrap_or("");
        ensure!(
            !(cookie.starts_with("__Host-") || cookie.starts_with("__Secure-"))
                || host_bindings.iter().all(|l| l.tls),
            "prefixed affinity cookies require TLS on every resolved frontend"
        );
        for name in &routing_hosts {
            let claimed = claimed_hosts.entry(name.clone()).or_default();
            for (owner, a) in claimed.iter() {
                for b in &host_bindings {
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
                host_bindings
                    .iter()
                    .map(|binding| (format!("vhost {}", host.id), *binding)),
            );
        }
        let needs_proxy_pool = host.source.is_reverse_proxy()
            || host.routes.iter().any(|route| {
                route.enabled
                    && route.response.is_none()
                    && route.redirect.is_none()
                    && route.source.is_reverse_proxy()
            });
        let mut compiled_members = Vec::new();
        let previous_pool = previous.and_then(|s| s.pools.iter().find(|p| p.id == host.id));
        for definition in host.backends.iter().filter(|_| needs_proxy_pool) {
            let connect_timeout = host
                .proxy_timeouts
                .connect_timeout()
                .unwrap_or(std::time::Duration::from_secs(10));
            let member_id = format!("{}/{}", host.id, definition.id);
            let previous_backend = previous_pool.and_then(|pool| {
                pool.members
                    .iter()
                    .find(|member| member.backend.id == member_id)
                    .map(|member| member.backend.clone())
            });
            let mut backend = compile_backend_reusing(
                &definition.backend(),
                desired_policy,
                guarded_bindings,
                &host.load_balancing.keepalive,
                connect_timeout,
                previous_backend.as_deref(),
            )
            .with_context(|| format!("vhost {} backend {}", host.id, definition.id))?;
            backend.id = member_id;
            let health = host.load_balancing.health_for(definition);
            if health.mode != crate::balance::HealthMode::Off {
                if let Some(probe) = health_probe_backend(&definition.backend(), health.port)? {
                    let mut probe = compile_backend_reusing(
                        &probe,
                        desired_policy,
                        guarded_bindings,
                        &host.load_balancing.keepalive,
                        connect_timeout,
                        previous_backend
                            .as_ref()
                            .and_then(|item| item.health_probe.as_deref()),
                    )
                    .with_context(|| {
                        format!(
                            "vhost {} backend {} health check port",
                            host.id, definition.id
                        )
                    })?;
                    probe.id = format!("{}/{}#health", host.id, definition.id);
                    backend.health_probe = Some(Arc::new(probe));
                }
            }
            compiled_members.push(Arc::new(backend));
        }
        let pool = if compiled_members.is_empty() {
            None
        } else {
            let mut pool_settings = host.load_balancing.clone();
            if pool_settings.health_check.host.is_none()
                && (pool_settings.health_check.mode == crate::balance::HealthMode::Http
                    || host.backends.iter().any(|member| {
                        member.health_check.as_ref().is_some_and(|health| {
                            health.mode == crate::balance::HealthMode::Http && health.host.is_none()
                        })
                    }))
            {
                pool_settings.health_check.host = host
                    .frontend
                    .hosts
                    .iter()
                    .find(|name| {
                        !name.starts_with('*') && name.parse::<std::net::IpAddr>().is_err()
                    })
                    .cloned();
            }
            let mut pool = crate::balance::Pool::new(
                host.id.clone(),
                pool_settings,
                &host.backends,
                compiled_members,
            )?;
            if let Some(old) = previous.and_then(|s| s.pools.iter().find(|p| p.id == host.id)) {
                pool.reuse_observations(old);
            }
            Some(Arc::new(pool))
        };
        let metrics = previous
            .and_then(|s| s.vhost_metrics.get(&host.id))
            .cloned()
            .unwrap_or_else(|| Arc::new(crate::metrics::VhostMetrics::default()));
        vhost_metrics.insert(host.id.clone(), metrics.clone());
        let tls_policy = if let Some(policy) = &host.tls_policy {
            policy.validate_narrower_than(&effective_tls.policy)?;
            policy.with_inherited_p384(&effective_tls.policy)
        } else {
            effective_tls.policy.clone()
        };
        if host.http3_enabled
            && host_bindings.iter().any(|binding| binding.http3.is_some())
            && tls_policy.with_inherited_p384(&effective_tls.policy)
                != effective_tls.policy.with_inherited_p384(&effective_tls.policy)
        {
            anyhow::bail!(
            "vhost {} uses HTTP/3, so its TLS policy must match the global TLS policy; disable HTTP/3 to use a per-vhost TLS override",
            host.id
        );
        }
        let frontend_tls = tls
            .as_ref()
            .map(|base| shared_tls_variant(&mut tls_variants, base, &tls_policy, true))
            .transpose()?;
        let frontend_tls_http1 = tls
            .as_ref()
            .map(|base| shared_tls_variant(&mut tls_variants, base, &tls_policy, false))
            .transpose()?;
        let profile_policies: Vec<crate::acl::ProfileAccess> =
            crate::acl::profile_ids(host.acl_profile_id.as_deref(), &host.acl_profile_ids)
                .map(|id| {
                    let (acl, countries) = acl_profiles.get(id).cloned().ok_or_else(|| {
                        anyhow::anyhow!("vhost {} references unknown ACL profile {}", host.id, id)
                    })?;
                    Ok(crate::acl::ProfileAccess { acl, countries })
                })
                .collect::<Result<_>>()?;
        let (profile_acl, profile_country_access) = profile_policies
            .first()
            .map(|entry| (entry.acl.clone(), entry.countries.clone()))
            .unwrap_or_else(|| (None, crate::rate_limit::CountryAccess::default()));
        let host_policy = Arc::new(host.policy.compile()?);
        for id in host_policy.backend_ids() {
            ensure!(
                host.backends.iter().any(|backend| backend.id == id),
                "vhost {} policy references unknown backend {}",
                host.id,
                id
            );
        }
        let frontend = Arc::new(CompiledFrontend {
            has_policies: !host.policy.is_empty()
                || host
                    .routes
                    .iter()
                    .any(|route| route.enabled && !route.policy.is_empty()),
            conditional_routes: host
                .routes
                .iter()
                .any(|route| route.enabled && !route.conditions.is_empty()),
            route_conditions_country: host.routes.iter().any(|route| {
                route.enabled
                    && route
                        .conditions
                        .iter()
                        .any(|c| c.source == crate::vhost::ConditionSource::Country)
            }),
            metrics,
            websockets: host.websockets,
            websocket_legacy_support: host.websocket_legacy_support,
            websocket_rfc8441: host.websocket_rfc8441,
            websocket_rfc9220: host.websocket_rfc9220,
            force_ssl: host.force_ssl,
            www_redirect,
            forward_client_ip: host.forward_client_ip,
            https_redirect_port,
            http2_enabled: host.http2_enabled,
            http3_enabled: host.http3_enabled,
            tls_policy,
            tls: frontend_tls,
            tls_http1: frontend_tls_http1,
            cloudflare_client_ip: host.cloudflare_client_ip,
            timing_headers: host.timing_headers,
            timing_header_names: host.timing_header_names,
            timing_allow_origin: crate::vhost::timing_allow_origin_value(
                &host.timing_allow_origin,
            )?,
            backend_header: host.backend_header,
            backend_timing_header: host.backend_timing_header,
            rate_limit: host.rate_limit.clone(),
            method_policy: host.method_policy.clone(),
            content_type_policy: host.content_type_policy.clone(),
            basic_auth: host.basic_auth.compile()?,
            server_header: host
                .server_header
                .clone()
                .unwrap_or_else(|| config.server_header.clone()),
            diagnostic_headers: host
                .diagnostic_headers
                .clone()
                .unwrap_or_else(|| config.diagnostic_headers.clone()),
            auth_provider: crate::auth_provider::Selection {
                choice: host.authentication,
                basic_enabled: host.basic_auth.enabled,
                tinyauth: &host.tinyauth,
                authelia: &host.authelia,
                authentik: &host.authentik,
                oidc: &host.oidc,
            }
            .compile(desired_policy, guarded_bindings)?,
            id: host.id.clone(),
            bindings: host_bindings,
            acl_profile_id: host.acl_profile_id.clone(),
            profile_acl,
            profile_country_access,
            profile_policies,
            acl: host.acl.as_ref().map(Acl::compile).transpose()?,
            headers: host.headers.compile()?,
            policy: host_policy,
            security: host.security_headers.compile()?,
            compression: host.compression.clone(),
            cache: host.cache.resolve_for(&config.cache, &host.id)?,
            force_cache: host.cache.unsafe_force.clone(),
            transform: host.transform.resolve(&config.transform)?,
            pages: host.pages.clone(),
            proxy_timeouts: host.proxy_timeouts.clone(),
            user_agent_blocking: host.user_agent_blocking.compile()?,
            security_bypass: crate::acl::compile_trusted_networks(
                &host.security_bypass_cidrs,
                "security_bypass_cidrs",
            )?,
        });
        if host.enabled {
            let (fallback_source, fallback_pool, fallback_backend) = match &host.source {
                crate::vhost::Source::ReverseProxy => {
                    if let Some(pool) = pool.as_ref() {
                        (
                            CompiledSource::ReverseProxy,
                            Some(pool.clone()),
                            Some(pool.members[0].backend.clone()),
                        )
                    } else if host.transient_unavailable {
                        (CompiledSource::ReverseProxy, None, None)
                    } else {
                        anyhow::bail!("vhost {} Reverse Proxy source has no backend pool", host.id);
                    }
                }
                crate::vhost::Source::WebServer { web_service_id } => (
                    CompiledSource::WebServer(web_services[web_service_id].clone()),
                    None,
                    None,
                ),
            };
            let fallback = Arc::new(CompiledRoute {
                conditions: None,
                backend_id: None,
                bindings: frontend.bindings.clone(),
                frontend: Some(frontend.clone()),
                pool: fallback_pool,
                cache: None,
                name: "main".into(),
                id: format!("{}/main", host.id),
                internal: false,
                path_prefix: "/".into(),
                match_type: crate::vhost::PathMatch::Prefix,
                path_regex: None,
                rewrite: crate::vhost::PathRewrite::default(),
                response: None,
                redirect: None,
                error_fallback: host.error_fallback.clone(),
                source: fallback_source,
                backend: fallback_backend,
                acl_profile_id: None,
                profile_acl: None,
                profile_country_access: crate::rate_limit::CountryAccess::default(),
                acl: None,
                country_access: crate::rate_limit::CountryAccess::default(),
                method_policy: crate::vhost::MethodPolicy::default(),
                rate_limit: crate::rate_limit::Settings::default(),
                headers: crate::headers::CompiledHeaders::default(),
                policy: Arc::new(crate::policy::CompiledPolicy::default()),
                unavailable: host.transient_unavailable && host.source.is_reverse_proxy(),
            });
            for name in &routing_hosts {
                fallbacks
                    .entry(name.clone())
                    .or_default()
                    .push(fallback.clone());
            }
        }
        let mut path_ids = HashSet::new();
        let mut path_bindings = HashSet::new();
        for route in &mut host.routes {
            ensure!(
                valid_id(&route.id) && path_ids.insert(route.id.clone()),
                "location ID {:?} is invalid or used twice in this vhost (use 1-64 letters, digits, '-' or '_', unique per vhost)",
                route.id
            );
            let path_regex = match route.match_type {
                crate::vhost::PathMatch::Regex | crate::vhost::PathMatch::RegexInsensitive => {
                    ensure!(
                        !route.path_prefix.is_empty()
                            && route.path_prefix.len() <= 1024
                            && !route.path_prefix.chars().any(char::is_control),
                        "location {}: the regular expression must be 1-1024 characters without control characters",
                        route.id
                    );
                    let mut builder = regex::RegexBuilder::new(&route.path_prefix);
                    builder
                        .case_insensitive(
                            route.match_type == crate::vhost::PathMatch::RegexInsensitive,
                        )
                        .size_limit(2 * 1024 * 1024)
                        .dfa_size_limit(2 * 1024 * 1024);
                    Some(builder.build().with_context(|| {
                        format!(
                            "location {}: invalid or too complex regular expression",
                            route.id
                        )
                    })?)
                }
                crate::vhost::PathMatch::Exact => {
                    ensure!(
                        !route.path_prefix.contains('?')
                            && !route.path_prefix.contains('#')
                            && !route.path_prefix.bytes().any(|b| b <= 32 || b == 127),
                        "location {}: an exact path must not contain '?', '#', spaces or control characters",
                        route.id
                    );
                    route.path_prefix = crate::acl::routing_path(&route.path_prefix)
                        .with_context(|| format!("location {}: invalid exact path", route.id))?;
                    None
                }
                crate::vhost::PathMatch::Prefix | crate::vhost::PathMatch::PrefixPriority => {
                    normalize_prefix(&mut route.path_prefix)?;
                    None
                }
                crate::vhost::PathMatch::Any => {
                    route.path_prefix = "/".into();
                    None
                }
            };
            let route_conditions = crate::vhost::CompiledConditions::compile(&route.conditions)
                .with_context(|| format!("vhost {} location {}", host.id, route.id))?
                .map(Arc::new);
            if !route.internal && route.conditions.is_empty() {
                ensure!(
                    path_bindings.insert((route.match_type, route.path_prefix.clone())),
                    "location {}: another location already uses the same path and match type",
                    route.id
                );
            } else if !route.internal
                && matches!(
                    route.match_type,
                    crate::vhost::PathMatch::Regex | crate::vhost::PathMatch::RegexInsensitive
                )
            {
                ensure!(
                    !path_bindings.contains(&(route.match_type, route.path_prefix.clone())),
                    "location {}: an earlier location without conditions already uses this regular expression, so this one would never match; move it above that location",
                    route.id
                );
            }
            validate_route_rewrite(route, path_regex.as_ref())?;
            validate_location_response(route.response.as_ref())?;
            let compiled_redirect = validate_location_redirect(route.redirect.as_ref())?;
            let (route_profile_acl, route_profile_country_access) =
                match route.acl_profile_id.as_deref() {
                    Some(id) => acl_profiles.get(id).cloned().ok_or_else(|| {
                        anyhow::anyhow!(
                            "vhost {} location {} references unknown ACL profile {}",
                            host.id,
                            route.id,
                            id
                        )
                    })?,
                    None => (None, crate::rate_limit::CountryAccess::default()),
                };
            let acl = route.acl.as_ref().map(Acl::compile).transpose()?;
            let headers = route.headers.compile()?;
            let policy = Arc::new(route.policy.compile()?);
            ensure!(
                !policy.has_stage(crate::policy::Stage::PreRoute),
                "pre_route policy belongs to global or vhost scope, not a location"
            );
            for id in policy.backend_ids() {
                ensure!(
                    route.source.is_reverse_proxy()
                        && route.response.is_none()
                        && route.redirect.is_none()
                        && host.backends.iter().any(|backend| backend.id == id)
                        && (route.backend_ids.is_empty()
                            || route.backend_ids.iter().any(|backend| backend == id)),
                    "vhost {} location {} policy references an unavailable backend {}",
                    host.id,
                    route.id,
                    id
                );
            }
            if route.source.is_reverse_proxy() {
                if let Some(id) = &route.backend_id {
                    ensure!(
                        host.backends.iter().any(|b| &b.id == id),
                        "vhost path references unknown backend {}",
                        id
                    );
                }
            }
            if host.enabled && route.enabled {
                let (source, route_pool, backend) = if route.response.is_some()
                    || route.redirect.is_some()
                {
                    (CompiledSource::ReverseProxy, None, None)
                } else {
                    match &route.source {
                        crate::vhost::Source::ReverseProxy => {
                            let pool = pool.as_ref().ok_or_else(|| {
                                anyhow::anyhow!(
                                    "vhost {} location {} Reverse Proxy source has no backend pool",
                                    host.id,
                                    route.id
                                )
                            })?;
                            let pool =
                                if route.backend_ids.is_empty() && route.load_balancing.is_none() {
                                    pool.clone()
                                } else {
                                    Arc::new(
                                        pool.derive(
                                            &route.id,
                                            &route.backend_ids,
                                            route.load_balancing.as_ref(),
                                        )
                                        .with_context(
                                            || format!("vhost {} location {}", host.id, route.id),
                                        )?,
                                    )
                                };
                            let backend = if let Some(id) = route.backend_id.as_deref() {
                                pool.members
                                    .iter()
                                    .find(|member| member.definition.id == id)
                                    .map(|member| member.backend.clone())
                                    .ok_or_else(|| anyhow::anyhow!("unknown backend {id}"))?
                            } else {
                                pool.members[0].backend.clone()
                            };
                            (CompiledSource::ReverseProxy, Some(pool), Some(backend))
                        }
                        crate::vhost::Source::WebServer { web_service_id } => (
                            CompiledSource::WebServer(web_services[web_service_id].clone()),
                            None,
                            None,
                        ),
                    }
                };
                let compiled = Arc::new(CompiledRoute {
                    conditions: route_conditions,
                    backend_id: route.backend_id.clone(),
                    bindings: frontend.bindings.clone(),
                    frontend: Some(frontend.clone()),
                    pool: route_pool,
                    cache: if route.conditions.is_empty() {
                        route.cache
                    } else {
                        Some(false)
                    },
                    name: route.id.clone(),
                    id: format!("{}/{}", host.id, route.id),
                    internal: route.internal,
                    path_prefix: route.path_prefix.clone(),
                    match_type: route.match_type,
                    path_regex,
                    rewrite: route.rewrite.clone(),
                    response: route.response.clone(),
                    redirect: compiled_redirect,
                    error_fallback: route.error_fallback.clone(),
                    source,
                    backend,
                    acl_profile_id: route.acl_profile_id.clone(),
                    profile_acl: route_profile_acl,
                    profile_country_access: route_profile_country_access,
                    acl,
                    country_access: route.country_access.clone(),
                    method_policy: route.method_policy.clone(),
                    rate_limit: route.rate_limit.clone(),
                    headers,
                    policy,
                    unavailable: false,
                });
                for name in &routing_hosts {
                    routes
                        .entry(name.clone())
                        .or_default()
                        .push(compiled.clone());
                }
            }
        }
        if host.enabled {
            for name in &routing_hosts {
                frontends
                    .entry(name.clone())
                    .or_default()
                    .push(frontend.clone());
            }
            if let Some(pool) = pool {
                pools.push(pool);
            }
        }
    }
    Ok(RoutingBuild {
        routes,
        fallbacks,
        frontends,
        redirects,
        not_found_hosts,
        pools,
        vhost_metrics,
    })
}

fn shared_tls_variant(
    variants: &mut Vec<(crate::tls::ProtocolPolicy, bool, Arc<rustls::ServerConfig>)>,
    base: &Arc<rustls::ServerConfig>,
    policy: &crate::tls::ProtocolPolicy,
    http2: bool,
) -> Result<Arc<rustls::ServerConfig>> {
    if let Some((_, _, config)) = variants
        .iter()
        .find(|(known, known_http2, _)| *known_http2 == http2 && known == policy)
    {
        return Ok(config.clone());
    }
    let config = crate::tls::variant(base, policy, http2)?;
    variants.push((policy.clone(), http2, config.clone()));
    Ok(config)
}
