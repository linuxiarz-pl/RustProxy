#[derive(Clone)]
struct HttpPolicy(Arc<Mutex<HttpPolicyTransaction>>);

struct HttpPolicyTransaction {
    context: crate::policy::Context,
    scopes: Vec<Arc<crate::policy::CompiledPolicy>>,
    cache: crate::policy::CacheEffects,
    backend: Option<String>,
    disable_compression: bool,
    disabled: bool,
}

fn policy_scope_list(
    snapshot: &crate::config::Snapshot,
    frontend: Option<&crate::config::CompiledFrontend>,
    route: Option<&crate::config::CompiledRoute>,
) -> Vec<Arc<crate::policy::CompiledPolicy>> {
    std::iter::once(snapshot.policy.clone())
        .chain(frontend.map(|item| item.policy.clone()))
        .chain(route.map(|item| item.policy.clone()))
        .filter(|policy| !policy.is_empty())
        .collect()
}

fn policy_control_plane(route: Option<&crate::config::CompiledRoute>) -> bool {
    route.is_some_and(|route| {
        route
            .backend
            .as_ref()
            .is_some_and(|backend| backend.targets_admin_listener)
            || route.pool.as_ref().is_some_and(|pool| {
                pool.members
                    .iter()
                    .any(|member| member.backend.targets_admin_listener)
            })
    })
}

fn new_http_policy(
    request: &Request,
    snapshot: &crate::config::Snapshot,
    frontend: Option<&crate::config::CompiledFrontend>,
    route: Option<&crate::config::CompiledRoute>,
    tls: bool,
) -> Option<HttpPolicy> {
    if snapshot.policy.is_empty() && frontend.is_none_or(|item| !item.has_policies) {
        return None;
    }
    let context = crate::policy::Context {
        request_headers: request.headers().clone(),
        method: request.method().as_str().to_owned(),
        path: request.uri().path().to_owned(),
        query: request.uri().query().map(str::to_owned),
        host: request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| request_host(value).ok())
            .unwrap_or_default(),
        tls,
        vhost: frontend.map(|item| item.id.clone()),
        location: route.map(|item| item.name.clone()),
        req_id: request
            .headers()
            .get("x-request-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        ..Default::default()
    };
    Some(HttpPolicy(Arc::new(Mutex::new(HttpPolicyTransaction {
        context,
        scopes: policy_scope_list(snapshot, frontend, route),
        cache: Default::default(),
        backend: None,
        disable_compression: false,
        disabled: policy_control_plane(route),
    }))))
}

impl HttpPolicyTransaction {
    fn apply(&mut self, stage: crate::policy::Stage) -> Option<crate::policy::TerminalResponse> {
        if self.disabled {
            return None;
        }
        for scope in &self.scopes {
            if !scope.has_stage(stage) {
                continue;
            }
            let outcome = scope.apply(stage, &mut self.context, false);
            self.cache.pass |= outcome.cache.pass;
            self.cache.lookup |= outcome.cache.lookup;
            self.cache.no_store |= outcome.cache.no_store;
            if outcome.cache.ttl.is_some() {
                self.cache.ttl = outcome.cache.ttl;
            }
            if outcome.cache.grace.is_some() {
                self.cache.grace = outcome.cache.grace;
            }
            for header in outcome.cache.hash_headers {
                if !self.cache.hash_headers.contains(&header) {
                    self.cache.hash_headers.push(header);
                }
            }
            if outcome.backend.is_some() {
                self.backend = outcome.backend;
            }
            self.disable_compression |= outcome.disable_compression;
            if outcome.terminal.is_some() {
                return outcome.terminal;
            }
        }
        None
    }
}

fn policy_terminal(terminal: crate::policy::TerminalResponse) -> Response {
    let status = StatusCode::from_u16(terminal.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = (status, terminal.body).into_response();
    if let Some(location) = terminal
        .location
        .and_then(|value| crate::headers::header_value(&value).ok())
    {
        response
            .headers_mut()
            .insert(::http::header::LOCATION, location);
    }
    response.headers_mut().insert(
        ::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response.extensions_mut().insert(LocalGeneratedResponse);
    response
}

fn policy_request_stage(
    request: &mut Request,
    stage: crate::policy::Stage,
    snapshot: &crate::config::Snapshot,
    frontend: Option<&crate::config::CompiledFrontend>,
    route: Option<&crate::config::CompiledRoute>,
    host: &str,
    client_ip: std::net::IpAddr,
    country: Option<&str>,
    tls: bool,
) -> Option<Response> {
    let policy = request.extensions().get::<HttpPolicy>()?.clone();
    let mut policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
    policy.disabled |= policy_control_plane(route);
    if policy.disabled {
        return None;
    }
    policy.scopes = policy_scope_list(snapshot, frontend, route);
    policy.context.request_headers = request.headers().clone();
    policy.context.method = request.method().as_str().to_owned();
    policy.context.path = request.uri().path().to_owned();
    policy.context.query = request.uri().query().map(str::to_owned);
    policy.context.host = host.to_owned();
    policy.context.client_ip = Some(client_ip);
    policy.context.country = country.map(str::to_owned);
    policy.context.tls = tls;
    policy.context.location = route.map(|item| item.name.clone());
    policy.context.vhost = frontend.map(|item| item.id.clone());
    policy.context.lb_algorithm = route
        .and_then(|item| item.pool.as_ref())
        .map(|pool| pool.algorithm_name().to_owned());
    policy.context.hash_key = route
        .and_then(|item| item.pool.as_ref())
        .and_then(|pool| pool.balance_key(client_ip, request.headers(), Some(request.uri())));
    let terminal = policy.apply(stage);
    if stage == crate::policy::Stage::PreRoute {
        let target = match &policy.context.query {
            Some(query) if !query.is_empty() => format!("{}?{}", policy.context.path, query),
            _ => policy.context.path.clone(),
        };
        if target.len() > 8192 || crate::acl::routing_path_view(&policy.context.path).is_err() {
            return Some(error(
                StatusCode::BAD_REQUEST,
                "RustProxy: invalid policy request target\n",
            ));
        }
        let Ok(target) = target.parse::<http::uri::PathAndQuery>() else {
            return Some(error(
                StatusCode::BAD_REQUEST,
                "RustProxy: invalid policy request target\n",
            ));
        };
        let mut parts = request.uri().clone().into_parts();
        parts.path_and_query = Some(target);
        let Ok(uri) = Uri::from_parts(parts) else {
            return Some(error(
                StatusCode::BAD_REQUEST,
                "RustProxy: invalid policy request target\n",
            ));
        };
        *request.uri_mut() = uri;
    }
    *request.headers_mut() = policy.context.request_headers.clone();
    terminal.map(policy_terminal)
}

fn policy_backend_info(policy: Option<&HttpPolicy>, id: &str, url: &str) {
    if let Some(policy) = policy {
        let mut policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
        policy.context.srv_id = Some(id.rsplit('/').next().unwrap_or(id).to_owned());
        policy.context.srv_url = Some(url.to_owned());
    }
}

fn policy_backend(policy: Option<&HttpPolicy>) -> Option<String> {
    policy.and_then(|policy| {
        let policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
        (!policy.disabled).then(|| policy.backend.clone()).flatten()
    })
}

fn policy_cache_effects(policy: Option<&HttpPolicy>) -> crate::policy::CacheEffects {
    policy
        .map(|policy| {
            let policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
            if policy.disabled {
                Default::default()
            } else {
                policy.cache.clone()
            }
        })
        .unwrap_or_default()
}

fn policy_cache_bypass(policy: Option<&HttpPolicy>) -> Option<&'static str> {
    let policy = policy?;
    let policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
    if policy.disabled {
        return None;
    }
    if policy.cache.pass {
        return Some("http_policy_pass");
    }
    if policy.cache.no_store {
        return Some("http_policy_no_store");
    }
    if policy.backend.is_some() {
        return Some("http_policy_backend");
    }

    if policy
        .scopes
        .iter()
        .any(|scope| scope.has_stage(crate::policy::Stage::BackendRequest))
    {
        return Some("http_policy_backend_request");
    }
    if policy
        .scopes
        .iter()
        .any(|scope| scope.requires_private_response())
    {
        return Some("http_policy_private_response");
    }
    None
}

fn policy_requires_foreground_refresh(policy: Option<&HttpPolicy>) -> bool {
    policy.is_some_and(|policy| {
        let policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
        !policy.disabled
            && (!policy.cache.hash_headers.is_empty()
                || policy
                    .scopes
                    .iter()
                    .any(|scope| scope.has_stage(crate::policy::Stage::BackendResponse)))
    })
}

fn policy_hash_variant(policy: Option<&HttpPolicy>, headers: &HeaderMap, legacy: &mut String) {
    use sha2::{Digest, Sha256};
    let effects = policy_cache_effects(policy);
    if effects.hash_headers.is_empty() {
        return;
    }
    let mut hash = Sha256::new();
    for name in effects.hash_headers {
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        let values = headers.get_all(name.as_str());
        hash.update((values.iter().count() as u64).to_be_bytes());
        for value in values.iter() {
            hash.update((value.as_bytes().len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
    }
    legacy.push_str("\nhttp-policy:");
    legacy.push_str(&crate::hex::encode_lower(&hash.finalize()));
}

fn policy_refresh_request(policy: Option<&HttpPolicy>, headers: &HeaderMap, uri: &Uri) {
    if let Some(policy) = policy {
        let mut policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
        policy.context.request_headers = headers.clone();
        policy.context.path = uri.path().to_owned();
        policy.context.query = uri.query().map(str::to_owned);
    }
}

fn policy_response_stage<B>(
    policy: Option<&HttpPolicy>,
    stage: crate::policy::Stage,
    response: &mut http::Response<B>,
    exchange: Option<&Arc<Exchange>>,
) {
    let Some(policy) = policy else {
        return;
    };

    if response
        .extensions()
        .get::<crate::auth_provider::AuthenticationResponse>()
        .is_some()
        || response
            .extensions()
            .get::<crate::pages::MinimalWelcome>()
            .is_some()
    {
        return;
    }
    let mut policy = policy.0.lock().unwrap_or_else(|error| error.into_inner());
    if policy.disabled {
        return;
    }
    policy.context.status = Some(response.status().as_u16());
    policy.context.response_headers = response.headers().clone();
    if let Some(exchange) = exchange {
        policy.context.cache_status = Some(
            match exchange.cache_status.load(Ordering::Relaxed) {
                1 => "HIT",
                2 => "MISS",
                _ => "BYPASS",
            }
            .to_owned(),
        );
        if policy.context.cache_status.as_deref() == Some("HIT") {
            policy.context.srv_id = None;
            policy.context.srv_url = None;
            policy.context.backend_time = None;
        }
    }
    if let Some(origin) = response
        .extensions()
        .get::<OriginBackend>()
        .filter(|_| policy.context.cache_status.as_deref() != Some("HIT"))
    {
        policy.context.srv_id = Some(origin.0.rsplit('/').next().unwrap_or(&origin.0).to_owned());
    }
    if let Some(timing) = response
        .extensions()
        .get::<OriginTiming>()
        .filter(|_| policy.context.cache_status.as_deref() != Some("HIT"))
    {
        policy.context.backend_time = Some(format!("{:.2}ms", timing.0.as_secs_f64() * 1000.0));
    }

    let _ = policy.apply(stage);
    *response.headers_mut() = policy.context.response_headers.clone();
    if policy.disable_compression {
        response.extensions_mut().insert(crate::compression::Skip);
    }
}

fn policy_response_overrides(
    policy: Option<&HttpPolicy>,
    overrides: &mut crate::cache::ResponseOverrides,
) {
    let effects = policy_cache_effects(policy);
    if overrides.ttl.is_none() {
        overrides.ttl = effects.ttl;
    }
    if overrides.grace.is_none() {
        overrides.grace = effects.grace;
    }
    overrides.no_store |= effects.no_store;
}
