impl Default for PathRoute {
    fn default() -> Self {
        Self {
            source: Source::default(),
            backend_id: None,
            backend_ids: Vec::new(),
            load_balancing: None,
            conditions: Vec::new(),
            id: "root".into(),
            internal: false,
            path_prefix: root(),
            match_type: PathMatch::Prefix,
            enabled: true,
            cache: None,
            acl_profile_id: None,
            acl: None,
            country_access: crate::rate_limit::CountryAccess::default(),
            method_policy: MethodPolicy::default(),
            rate_limit: crate::rate_limit::Settings::default(),
            headers: HeaderRules::default(),
            policy: crate::policy::Settings::default(),
            rewrite: PathRewrite::default(),
            response: None,
            redirect: None,
            error_fallback: None,
        }
    }
}
impl PathRoute {
    pub fn is_legacy_main_fallback(&self) -> bool {
        self.id == "root"
            && self.path_prefix == "/"
            && self.match_type == PathMatch::Prefix
            && self.enabled
            && self.source == Source::ReverseProxy
            && self.backend_id.is_none()
            && self.backend_ids.is_empty()
            && self.load_balancing.is_none()
            && self.conditions.is_empty()
            && !self.internal
            && self.cache.is_none()
            && self.acl_profile_id.is_none()
            && self.acl.is_none()
            && self.country_access.mode == crate::rate_limit::CountryMode::Off
            && self.country_access.countries.is_empty()
            && self.method_policy == MethodPolicy::default()
            && self.rate_limit.is_default()
            && self.headers.is_empty()
            && self.policy.is_empty()
            && self.rewrite.mode == RewriteMode::Preserve
            && self.rewrite.value.is_empty()
            && self.response.is_none()
            && self.redirect.is_none()
            && self.error_fallback.is_none()
    }
}
impl Vhost {
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            crate::config::valid_id(&self.id),
            "invalid vhost id {:?}: use 1-64 letters, digits, '-' or '_'",
            self.id
        );
        ensure!(
            !self.websocket_legacy_support || self.websockets,
            "legacy WebSocket compatibility requires WebSocket support to be enabled"
        );
        ensure!(
            !self.websocket_rfc8441 || self.websockets,
            "RFC 8441 requires WebSocket support to be enabled"
        );
        ensure!(
            !self.websocket_rfc9220 || self.websockets,
            "RFC 9220 requires WebSocket support to be enabled"
        );
        ensure!(
            !self.websocket_rfc8441 || self.http2_enabled,
            "RFC 8441 requires HTTP/2 to be enabled for the vhost"
        );
        ensure!(
            !self.websocket_rfc9220 || self.http3_enabled,
            "RFC 9220 requires HTTP/3 to be enabled for the vhost"
        );
        ensure!(
            !self.frontend.hosts.is_empty(),
            "vhost requires at least one hostname (for example app.example.com) in the Frontend section"
        );
        let mut hosts = std::collections::HashSet::new();
        for host in &mut self.frontend.hosts {
            *host = crate::config::normalize_frontend_host(host)?;
            ensure!(
                hosts.insert(host.clone()),
                "hostname {} is listed twice in this vhost",
                host
            );
        }
        if let Some(target) = &mut self.www_redirect_target {
            *target = crate::config::normalize_host_pattern(target)?;
            ensure!(
                !target.starts_with("*.") && target.parse::<std::net::IpAddr>().is_err(),
                "www redirect target must be an exact DNS hostname"
            );
            let partner = www_partner(target)?;
            ensure!(
                self.frontend.hosts.contains(target) || self.frontend.hosts.contains(&partner),
                "www redirect target or its www/non-www partner must belong to this vhost"
            );
        }
        if self.www_redirect {
            let _ = self.www_redirect_pair()?;
            let _ = self.routing_hosts()?;
        }
        crate::acl::validate_profile_ids(self.acl_profile_id.as_deref(), &self.acl_profile_ids)?;
        ensure!(
            !self.allow_certificate_mismatch || self.certificate_id.is_some(),
            "certificate mismatch override requires an explicitly selected certificate"
        );
        self.method_policy.validate()?;
        self.content_type_policy.validate()?;
        for value in &mut self.security_bypass_cidrs {
            *value = value.trim().to_owned();
        }
        crate::acl::compile_trusted_networks(&self.security_bypass_cidrs, "security_bypass_cidrs")?;
        ensure!(
            !self.frontend.listener_ids.is_empty(),
            "select at least one listener for this vhost in the Frontend section"
        );
        ensure!(
            self.frontend.listener_ids.len() <= 16,
            "vhost allows at most 16 named listeners"
        );
        self.source.validate()?;
        let needs_proxy = self.source.is_reverse_proxy()
            || self.routes.iter().any(|route| {
                route.enabled
                    && route.response.is_none()
                    && route.redirect.is_none()
                    && route.source.is_reverse_proxy()
            });
        ensure!(
            self.backends.len() <= 32,
            "vhost allows at most 32 backend members"
        );
        ensure!(
            !needs_proxy || !self.backends.is_empty() || self.transient_unavailable,
            "vhost requires at least one backend member for Reverse Proxy sources"
        );
        let mut members = std::collections::HashSet::new();
        for member in &self.backends {
            ensure!(
                crate::config::valid_id(&member.id) && members.insert(&member.id),
                "invalid/duplicate pool member id"
            );
            ensure!(
                (1..=256).contains(&member.weight),
                "backend weight must be 1..256"
            );
            ensure!(
                member.max_concurrent_requests <= 1_000_000,
                "backend max_concurrent_requests must be 0..1000000"
            );
            ensure!(
                member.queue_timeout_ms <= 60_000,
                "backend queue_timeout_ms must be 0..60000"
            );
        }
        self.routes.retain(|route| !route.is_legacy_main_fallback());
        if let Some(fallback) = &mut self.error_fallback {
            fallback.validate()?;
        }
        let mut route_ids = std::collections::HashSet::new();
        for route in &mut self.routes {
            ensure!(
                crate::config::valid_id(&route.id) && route_ids.insert(route.id.clone()),
                "location ID {:?} is invalid or used twice in this vhost (use 1-64 letters, digits, '-' or '_', unique per vhost)",
                route.id
            );
            route.source.validate()?;
            ensure!(
                route.response.is_none() || route.redirect.is_none(),
                "location cannot define both a local response and a redirect"
            );
            if let Some(id) = &route.acl_profile_id {
                ensure!(
                    crate::config::valid_id(id),
                    "invalid location ACL profile id"
                );
            }
            route.country_access.validate()?;
            route.method_policy.validate()?;
            route.rate_limit.validate()?;
            ensure!(
                route.rate_limit.country_access.mode == crate::rate_limit::CountryMode::Off,
                "location {}: rate_limit.country_access is not used by locations; use the location country access",
                route.id
            );
            ensure!(
                route.source.is_reverse_proxy()
                    || (route.backend_id.is_none()
                        && route.backend_ids.is_empty()
                        && route.load_balancing.is_none()),
                "Web Server location cannot pin a reverse-proxy backend or balancing"
            );
            ensure!(
                route.backend_id.is_none()
                    || (route.backend_ids.is_empty() && route.load_balancing.is_none()),
                "location {}: a pinned backend cannot be combined with a backend group or location balancing",
                route.id
            );
            ensure!(
                route.backend_ids.len() <= 64,
                "location {}: at most 64 backends in a location backend group",
                route.id
            );
            {
                let mut seen = std::collections::HashSet::new();
                for id in &route.backend_ids {
                    ensure!(
                        crate::config::valid_id(id) && seen.insert(id.as_str()),
                        "location {}: backend group id {:?} is invalid or listed twice",
                        route.id,
                        id
                    );
                    ensure!(
                        self.backends.iter().any(|b| &b.id == id),
                        "location {}: backend group references unknown backend {}",
                        route.id,
                        id
                    );
                }
            }
            ensure!(
                route.conditions.len() <= MAX_ROUTE_CONDITIONS,
                "location {}: at most {MAX_ROUTE_CONDITIONS} conditions",
                route.id
            );
            for (index, condition) in route.conditions.iter().enumerate() {
                condition.validate().map_err(|e| {
                    anyhow::anyhow!("location {} condition {}: {e}", route.id, index + 1)
                })?;
            }
            ensure!(
                route.match_type != PathMatch::Any || !route.conditions.is_empty(),
                "location {}: an any-path (vhost-wide) rule needs at least one condition",
                route.id
            );
            ensure!(
                !route.internal || route.conditions.is_empty(),
                "location {}: internal locations cannot have conditions",
                route.id
            );
            ensure!(
                route.conditions.is_empty() || route.cache != Some(true),
                "location {}: locations with conditions are never cached (their responses depend on request attributes outside the cache key); leave cache on inherit or off",
                route.id
            );
            if let Some(balancing) = &route.load_balancing {
                balancing.validate().map_err(|e| {
                    anyhow::anyhow!("location {}: {e}", route.id)
                })?;
            }
            if let Some(fallback) = &mut route.error_fallback {
                fallback.validate()?;
            }
        }
        ensure!(
            self.routes.len() <= 64,
            "at most 64 custom locations per vhost"
        );
        let resolve_target = |target: &str| {
            self.routes
                .iter()
                .find(|route| route.id == target && route.enabled && route.internal)
        };
        if let Some(fallback) = &self.error_fallback {
            ensure!(
                resolve_target(&fallback.target).is_some(),
                "vhost error fallback target must reference an enabled internal location"
            );
        }
        for route in &self.routes {
            if let Some(fallback) = &route.error_fallback {
                ensure!(
                    resolve_target(&fallback.target).is_some(),
                    "location error fallback target must reference an enabled internal location"
                );
            }
        }
        let mut starts = vec![None];
        starts.extend(
            self.routes
                .iter()
                .filter(|route| route.enabled)
                .map(|route| Some(route.id.as_str())),
        );
        for start in starts {
            let mut seen = std::collections::HashSet::new();
            let mut current = start;
            loop {
                let key = current.unwrap_or("<main>");
                ensure!(
                    seen.insert(key.to_owned()),
                    "recursive error fallback loop detected"
                );
                let fallback = match current {
                    None => self.error_fallback.as_ref(),
                    Some(id) => self
                        .routes
                        .iter()
                        .find(|route| route.id == id)
                        .and_then(|route| route.error_fallback.as_ref()),
                };
                let Some(fallback) = fallback else { break };
                current = Some(fallback.target.as_str());
            }
        }
        self.load_balancing.validate()?;
        for member in &self.backends {
            if let Some(custom) = &member.health_check {
                let mut settings = self.load_balancing.clone();
                settings.health_check = custom.clone();
                settings
                    .validate()
                    .with_context(|| format!("backend {} health check", member.id))?;
            }
        }
        self.proxy_timeouts.validate()?;
        self.rate_limit.validate()?;
        if let Some(policy) = &self.tls_policy {
            policy.validate()?;
        }
        if let Some(server) = &self.server_header {
            server.validate()?;
        }
        timing_allow_origin_value(&self.timing_allow_origin)?;
        self.basic_auth.compile()?;
        crate::auth_provider::Selection {
            choice: self.authentication,
            basic_enabled: self.basic_auth.enabled,
            tinyauth: &self.tinyauth,
            authelia: &self.authelia,
            authentik: &self.authentik,
            oidc: &self.oidc,
        }
        .validate()?;
        if self.oidc.enabled {
            let redirect = url::Url::parse(&self.oidc.redirect_url)?;
            ensure!(redirect.host_str().is_some_and(|host| self.frontend.hosts.iter().any(|name| name == host)),
                "OIDC callback host must be an exact Vhost hostname");
        }
        self.pages.validate()?;
        self.transform
            .resolve(&crate::transform::Settings::default())?;
        self.security_headers.compile()?;
        self.user_agent_blocking.compile()?;
        self.headers.compile()?;
        self.policy.compile()?;
        if let Some(acl) = &self.acl {
            acl.compile()?;
        }
        Ok(())
    }
}
/// What counts as one client: an IPv4 address or an IPv6 /64, which one customer usually owns.
pub fn client_network(ip: IpAddr) -> IpAddr {
    match canonical_ip(ip) {
        IpAddr::V6(v6) => {
            let bits = u128::from(v6) & !u128::from(u64::MAX);
            IpAddr::V6(bits.into())
        }
        ip => ip,
    }
}
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        _ => ip,
    }
}
impl Listener {
    pub fn matches(&self, local: SocketAddr, tls: bool) -> bool {
        if self.tls != tls || self.address.port() != local.port() {
            return false;
        }
        if let (SocketAddr::V6(bound), SocketAddr::V6(actual)) = (self.address, local) {
            if bound.scope_id() != 0 && bound.scope_id() != actual.scope_id() {
                return false;
            }
        }
        let bind = canonical_ip(self.address.ip());
        let local = canonical_ip(local.ip());
        bind == local
            || (bind.is_unspecified() && (bind.is_ipv6() || bind.is_ipv4() == local.is_ipv4()))
    }
}
pub fn socket_overlap(a: SocketAddr, b: SocketAddr) -> bool {
    if a.port() != b.port() {
        return false;
    }
    let a = canonical_ip(a.ip());
    let b = canonical_ip(b.ip());
    a == b
        || ((a.is_unspecified() || b.is_unspecified())
            && (a.is_ipv4() == b.is_ipv4()
                || (a.is_ipv6() && a.is_unspecified())
                || (b.is_ipv6() && b.is_unspecified())))
}
pub fn validate_listener(listener: Listener) -> Result<()> {
    ensure!(
        !listener.tls || !listener.h2c,
        "h2c is available only on cleartext listeners"
    );
    if let Some(h2) = listener.http2_settings {
        h2.validate()?;
    }
    if let Some(h3) = listener.http3 {
        ensure!(listener.tls, "HTTP/3 requires TLS on the frontend");
        h3.validate()?;
    }
    let ip = listener.address.ip();
    ensure!(
        listener.address.port() > 0 && !ip.is_multicast(),
        "listener needs a unicast/wildcard IP and port 1..65535"
    );
    ensure!(
        !matches!(ip, IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some()),
        "use native IPv4 rather than a mapped IPv6 bind address"
    );
    ensure!(
        !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast()),
        "broadcast address cannot be a frontend"
    );
    Ok(())
}
fn www_partner(host: &str) -> Result<String> {
    if let Some(bare) = host.strip_prefix("www.") {
        ensure!(
            !bare.is_empty() && bare.parse::<std::net::IpAddr>().is_err(),
            "www redirect requires a DNS hostname"
        );
        crate::config::normalize_host(bare)
    } else {
        crate::config::normalize_host(&format!("www.{host}"))
    }
}
impl Vhost {
    fn www_canonical_host(&self) -> Result<&str> {
        let canonical = self
            .www_redirect_target
            .as_deref()
            .or_else(|| self.frontend.hosts.first().map(String::as_str))
            .ok_or_else(|| anyhow::anyhow!("vhost requires at least one hostname"))?;
        ensure!(
            !canonical.starts_with("*.") && canonical.parse::<std::net::IpAddr>().is_err(),
            "www redirect requires an exact DNS hostname"
        );
        let partner = www_partner(canonical)?;
        ensure!(
            self.frontend
                .hosts
                .iter()
                .any(|host| host == canonical || host == &partner),
            "www redirect target or its www/non-www partner must belong to this vhost"
        );
        Ok(canonical)
    }

    pub fn routing_hosts(&self) -> Result<Vec<String>> {
        let mut hosts = self.frontend.hosts.clone();
        if !self.www_redirect {
            return Ok(hosts);
        }
        let canonical = self.www_canonical_host()?.to_owned();
        let companion = www_partner(&canonical)?;
        for name in [canonical, companion] {
            if !hosts.contains(&name) {
                hosts.push(name);
            }
        }
        Ok(hosts)
    }

    pub fn www_redirect_pair(&self) -> Result<Option<(String, String)>> {
        if !self.www_redirect {
            return Ok(None);
        }
        let canonical = self.www_canonical_host()?.to_owned();
        let companion = www_partner(&canonical)?;
        Ok(Some((companion, canonical)))
    }
}
impl Frontend {
    pub fn resolved(&self, settings: &crate::settings::Listeners) -> Result<Vec<Listener>> {
        let mut result = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in &self.listener_ids {
            ensure!(seen.insert(id), "duplicate named listener reference");
            let endpoint = settings
                .endpoints
                .iter()
                .find(|item| &item.id == id)
                .ok_or_else(|| anyhow::anyhow!("unknown named listener: {id}"))?;
            ensure!(
                !endpoint.is_stream(),
                "named listener {id} is a TCP/UDP stream listener and cannot serve HTTP hosts"
            );
            if endpoint.enabled {
                result.extend(endpoint.bindings());
            }
        }
        let mut addresses = std::collections::HashSet::new();
        ensure!(
            result.iter().all(|l| addresses.insert(l.address)),
            "duplicate resolved frontend binding"
        );
        Ok(result)
    }
}
pub fn listener_plan(config: &Config, policy: &ValidationPolicy) -> Result<Vec<Listener>> {
    let mut candidates: Vec<Listener> = config
        .listeners
        .endpoints
        .iter()
        .filter(|e| e.enabled)
        .flat_map(|e| e.bindings())
        .collect();
    for host in &config.vhosts {
        if host.enabled {
            candidates.extend(host.frontend.resolved(&config.listeners)?);
        }
    }
    for redirect in &config.redirects {
        if redirect.enabled {
            candidates.extend(redirect.frontend.resolved(&config.listeners)?);
        }
    }
    for host in &config.not_found_hosts {
        if host.enabled {
            candidates.extend(host.frontend.resolved(&config.listeners)?);
        }
    }
    let effective = |mut value: Listener| {
        if !value.tls {
            value.http2 = false;
        } else {
            value.h2c = false;
        }
        if value.http2 || value.h2c {
            if value.http2_settings.is_none() {
                value.http2_settings = Some(config.http2);
            }
        } else {
            value.http2_settings = None;
        }
        value
    };
    let describe = |binding: &Listener| -> String {
        let mut owners = Vec::new();
        let same = |value: Listener| effective(value) == *binding;
        for item in config
            .listeners
            .endpoints
            .iter()
            .filter(|e| e.enabled && e.bindings().into_iter().any(&same))
        {
            owners.push(format!("listener '{}' ({})", item.id, item.name));
        }
        if owners.is_empty() {
            binding.address.to_string()
        } else {
            owners.join(", ")
        }
    };
    let mut result: Vec<Listener> = Vec::new();
    for listener in candidates {
        validate_listener(listener)?;
        let listener = effective(listener);
        ensure!(
            listener.address.port() != policy.admin_addr.port(),
            "frontend cannot share the administration port"
        );
        let mut covered = false;
        for previous in &result {
            if !socket_overlap(previous.address, listener.address) {
                continue;
            }
            ensure!(previous.address.is_ipv4() == listener.address.is_ipv4(), "Listener conflict: {} [{}] overlaps {} [{}]. IPv4/IPv6 wildcard sockets cannot be merged; use explicit IP addresses or a different port.", previous.address, describe(previous), listener.address, describe(&listener));
            ensure!(previous.tls == listener.tls && previous.http2 == listener.http2 && previous.http2_settings == listener.http2_settings && previous.h2c == listener.h2c && previous.http3 == listener.http3,
                "Listener conflict: {} [{}] overlaps {} [{}]. Existing: TLS={}, HTTP/2={}, H2 settings={:?}, h2c={}, HTTP/3={:?}; requested: TLS={}, HTTP/2={}, H2 settings={:?}, h2c={}, HTTP/3={:?}. A shared IP/port (including wildcard bindings) must use the same protocols and H2/H3 limits. Select the same named listener, align these settings, or use another IP/port.",
                previous.address, describe(previous), listener.address, describe(&listener),
                previous.tls, previous.http2, previous.http2_settings, previous.h2c, previous.http3, listener.tls, listener.http2, listener.http2_settings, listener.h2c, listener.http3);
            if previous.address.ip().is_unspecified() || previous.address == listener.address {
                covered = true;
            }
        }
        if covered {
            continue;
        }
        if listener.address.ip().is_unspecified() {
            result.retain(|p| !socket_overlap(p.address, listener.address));
        }
        result.push(listener);
    }
    ensure!(
        result.len() <= 130,
        "too many distinct frontend sockets (maximum 130)"
    );
    result.sort_by_key(|l| (l.address, l.tls, l.http2, l.h2c));
    Ok(result)
}

pub fn timing_allow_origin_value(origins: &[String]) -> Result<Option<http::HeaderValue>> {
    if origins.is_empty() {
        return Ok(None);
    }
    ensure!(
        origins.len() <= 16,
        "Timing-Allow-Origin accepts at most 16 origins"
    );
    if origins.iter().any(|origin| origin == "*") {
        ensure!(
            origins.len() == 1,
            "Timing-Allow-Origin \"*\" cannot be combined with other origins"
        );
        return Ok(Some(http::HeaderValue::from_static("*")));
    }
    for origin in origins {
        let parsed = url::Url::parse(origin)
            .with_context(|| format!("invalid Timing-Allow-Origin origin {origin:?}"))?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.path() == "/"
                && parsed.query().is_none()
                && parsed.fragment().is_none()
                && !origin.ends_with('/'),
            "Timing-Allow-Origin {origin:?} must be an origin such as https://app.example.com"
        );
    }
    Ok(Some(crate::headers::header_value(&origins.join(", "))?))
}
