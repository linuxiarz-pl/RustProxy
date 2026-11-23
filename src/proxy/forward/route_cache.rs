{
if let Some(exchange) = request.extensions().get::<Arc<Exchange>>() {
    *exchange.route.lock().unwrap_or_else(|e| e.into_inner()) = Some(route.id.clone());
    exchange.set_source(if route.response.is_some() {
        ExchangeSource::LocalResponse
    } else if route.redirect.is_some() {
        ExchangeSource::LocalRedirect
    } else {
        match &route.source {
            crate::config::CompiledSource::WebServer(_) => ExchangeSource::WebServer,
            crate::config::CompiledSource::ReverseProxy => ExchangeSource::ReverseProxy,
        }
    });
}
if let Some(spec) = &route.response {
    return local_location_response(spec, request.method());
}
if let Some(spec) = &route.redirect {
    let location = match route.redirect_location(&path, request.uri()) {
        Ok(Some(location)) => location,
        _ => return error(StatusCode::INTERNAL_SERVER_ERROR, "RustProxy: invalid location redirect\n"),
    };
    let status = StatusCode::from_u16(spec.status).unwrap_or(StatusCode::FOUND);
    let mut response = status.into_response();
    response.headers_mut().insert(::http::header::LOCATION, location);
    response.headers_mut().insert(::http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    return response;
}
if route.unavailable {
    let mut response = error(
        StatusCode::SERVICE_UNAVAILABLE,
        "RustProxy: published Docker service is currently unavailable\n",
    );
    response
        .headers_mut()
        .insert(::http::header::RETRY_AFTER, HeaderValue::from_static("1"));
    if let Some(fallback) = execute_error_fallback(
        state.clone(), peer, local, &snapshot, &host, tls, route,
        response.status(), &fallback_request, &fallback_body,
    ).await {
        return fallback;
    }
    return response;
}
if let crate::config::CompiledSource::WebServer(service) = &route.source {
    return include!("web_source.rs");
}
// Header rules with %[variables] need request facts; computed only when used.
let header_templates = snapshot.headers.has_templates()
    || route.frontend.as_ref().is_some_and(|f| f.headers.has_templates())
    || route.headers.has_templates();
let template_hash_key = (header_templates
    && [&snapshot.headers, &route.headers]
        .into_iter()
        .chain(route.frontend.as_ref().map(|f| &f.headers))
        .any(|h| h.uses(crate::headers::Var::HashKey)))
.then(|| {
    route.pool.as_ref().and_then(|pool| {
        pool.balance_key(context.client_ip, request.headers(), Some(request.uri()))
    })
})
.flatten();
let (backend, backend_lease, affinity_cookie) = if let Some(pool) = &route.pool {
    let selection = match &route.backend_id {
        Some(id) => pool.select_member_wait(id).await,
        None => pool
            .select_wait_uri(context.client_ip, request.headers(), balance_uri.as_ref(), tls)
            .await,
    };
    let selection = match selection {
        Ok(selection) => selection,
        Err(crate::balance::SelectionFailure::Unavailable) => {
            let mut response = error(
                StatusCode::SERVICE_UNAVAILABLE,
                "RustProxy: no healthy backend in this vhost pool\n",
            );
            response
                .headers_mut()
                .insert(::http::header::RETRY_AFTER, HeaderValue::from_static("1"));
            if let Some(fallback) = execute_error_fallback(
                state.clone(), peer, local, &snapshot, &host, tls, route,
                response.status(), &fallback_request, &fallback_body,
            ).await {
                return fallback;
            }
            return response;
        }
        Err(crate::balance::SelectionFailure::Capacity) => {
            let mut response = error(
                StatusCode::SERVICE_UNAVAILABLE,
                "RustProxy: backend concurrency limit reached\n",
            );
            response
                .headers_mut()
                .insert(::http::header::RETRY_AFTER, HeaderValue::from_static("1"));
            if let Some(fallback) = execute_error_fallback(
                state.clone(), peer, local, &snapshot, &host, tls, route,
                response.status(), &fallback_request, &fallback_body,
            ).await {
                return fallback;
            }
            return response;
        }
    };
    (
        selection.lease.member.backend.clone(),
        Some(selection.lease),
        selection.cookie,
    )
} else {
    let Some(backend) = route.backend.clone() else {
        let response = error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RustProxy: Reverse Proxy route has no backend\n",
        );
        if let Some(fallback) = execute_error_fallback(
            state.clone(), peer, local, &snapshot, &host, tls, route,
            response.status(), &fallback_request, &fallback_body,
        ).await {
            return fallback;
        }
        return response;
    };
    (backend, None, None)
};
let admin_control_plane = admin_session_passthrough(&snapshot, &host, tls, &backend);
if admin_control_plane {
    headers::restore_admin_cookie(request.headers_mut(), &admin_cookie);
}
let cache_settings = route
    .frontend
    .as_ref()
    .map(|f| &f.cache)
    .unwrap_or(&snapshot.envelope.config.cache);
let transform_settings = route.frontend.as_ref().map(|f| &f.transform);
let scope = route.frontend.as_ref().map(|f| f.id.as_str()).unwrap_or("");
if let Some(exchange) = request.extensions().get::<Arc<Exchange>>() {
    exchange.set_cache_enabled(cache_settings.active_for(route.cache));
    exchange.set_transform_enabled(transform_settings.is_some_and(|settings| settings.enabled));
}
let mut cache_rule_context: Option<Arc<crate::cache::RuleContext>> = None;
let mut cache_rule_query: Option<Option<String>> = None;
let mut cache_rule_variant = String::new();
let mut cache_rule_gate = crate::cache::RuleGate::None;
// Security and configuration gates are known before any rule runs; they always
// win, so a Cookie guard is only ever relaxed when none of them applies.
let gate_input = crate::cache::GateInput {
    admin_control_plane,
    basic_auth: frontend.is_some_and(|f| f.basic_auth.is_some()),
    auth_provider: frontend.and_then(|f| f.auth_provider.as_ref()).map(|p| p.id()),
    sticky_cookie: route.pool.as_ref().is_some_and(|pool| pool.cookie_affinity()),
    cache_enabled: cache_settings.enabled,
    route_disabled: route.cache == Some(false),
    upgrade: handshake.is_some(),
};
let mut cache_rule_lookup = false;
// VCL request mutations (cookie/query edits) still affect the origin when
// cache storage is disabled for this route. Storage eligibility is evaluated
// separately below; administrative/control-plane traffic remains excluded.
if !admin_control_plane {
    if let Some(rules) = cache_settings.compiled_rules.clone() {
        let mut rule_request = crate::cache::RuleRequest {
            host: host.clone(),
            path: path.to_string(),
            query: request.uri().query().map(str::to_owned),
            method: request.method().clone(),
            headers: request.headers().clone(),
            client_ip: Some(context.client_ip),
        };
        let mut outcome = rules.evaluate_request(&rule_request, true);
        cache_rule_gate = crate::cache::RuleGate::from_outcome(&outcome);
        // Central static-cookie decision: a `cookie_pass` guard (never an
        // explicit `pass`) may yield to the static-file cookie policy. The
        // unguarded outcome then drives the forwarded request and cache key.
        if cache_rule_gate == crate::cache::RuleGate::CookieGuard
            && crate::cache::request_gate(gate_input, crate::cache::RuleGate::None).is_none()
        {
            if let Some(relaxed) = crate::cache::static_cookie_guard_relaxation(
                &rules, &rule_request, &outcome, cache_settings,
            ) {
                outcome = relaxed.outcome;
                cache_rule_gate = crate::cache::RuleGate::CookieGuardRelaxed;
            }
        }
        if !outcome.matched.is_empty() {
            outcome.apply_headers(request.headers_mut());
            outcome.rewrite_cookies(request.headers_mut());
            cache_rule_query = outcome.rewrite_query(request.uri().query());
            if let Some(query) = &cache_rule_query {
                let target = match query {
                    Some(query) => format!("{}?{}", request.uri().path(), query),
                    None => request.uri().path().to_owned(),
                };
                let mut parts = request.uri().clone().into_parts();
                if let Ok(value) = http::uri::PathAndQuery::try_from(target) {
                    parts.path_and_query = Some(value);
                    if let Ok(uri) = Uri::from_parts(parts) {
                        *request.uri_mut() = uri;
                    }
                }
            }
            cache_rule_variant = outcome.hash_variant();
            cache_rule_lookup = outcome.lookup.is_some();
            rule_request.headers = request.headers().clone();
            rule_request.query = request.uri().query().map(str::to_owned);
        }
        if rules.has_late_rules() {
            let rule_context = Arc::new(crate::cache::RuleContext { rules, request: rule_request });
            if let Some(sink) = request.extensions().get::<crate::cache::RuleSink>() {
                sink.set(rule_context.clone());
            }
            cache_rule_context = Some(rule_context);
        }
    }
}
let policy_reason = crate::cache::request_gate(gate_input, cache_rule_gate);
let static_cookie_relaxed = policy_reason.is_none()
    && cache_rule_gate == crate::cache::RuleGate::CookieGuardRelaxed;
let cache_enabled = policy_reason.is_none();
let body_empty = if cache_enabled
    && handshake.is_none()
    && (request.method() == Method::GET || request.method() == Method::HEAD)
{
    match empty_for_cache(&mut request).await {
        Ok(empty) => empty,
        Err(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "RustProxy: invalid or incomplete request body\n",
            )
        }
    }
} else {
    cache_enabled && request.body().is_end_stream()
};
let public_suffix: std::borrow::Cow<'_, str> = match &cache_rule_query {
    Some(query) => std::borrow::Cow::Owned(match query {
        Some(query) => format!("{}?{}", routing_uri.path(), query),
        None => routing_uri.path().to_owned(),
    }),
    None => std::borrow::Cow::Borrowed(routing_uri.path_and_query().map(|v| v.as_str()).unwrap_or("/")),
};
let cache_plan = cache_plan::CachePlan::new(policy_reason, cache_settings, &path, || {
    cache_settings.active_for(route.cache) && route
        .frontend
        .as_ref()
        .is_some_and(|frontend| frontend.force_cache.matches(&path, &public_suffix))
}).with_vcl_cookie_lookup(cache_rule_lookup && cache_settings.varnish_compatible);
let force_cache = cache_plan.force_cache();
// Explicit VCL hash takes precedence over the static cookie shortcut.
let ignore_static_cookie = cache_plan.ignore_cookie() && !cache_plan.vcl_cookie_lookup();
let original_policy = cache_plan.request_policy(
    request.method(), request.headers(), body_empty, &path,
    request.uri().query().is_some(), cache_settings,
);

let only_cached = cache_settings.active_for(route.cache)
    && crate::cache::only_if_cached(request.headers());
let origin_suffix = match route.rewritten_path(&path) {
    Ok(None) => public_suffix.clone(),
    Ok(Some(rewritten)) => {
        let Some(mut encoded) = encoded_origin_path(&rewritten) else {
            return error(StatusCode::BAD_REQUEST, "RustProxy: invalid rewritten request target\n");
        };
        if let Some(query) = request.uri().query() {
            encoded.push('?');
            encoded.push_str(query);
        }
        std::borrow::Cow::Owned(encoded)
    }
    Err(_) => return error(StatusCode::BAD_REQUEST, "RustProxy: invalid rewritten request target\n"),
};
let Some(uri) = upstream_uri(&backend, &origin_suffix) else {
    return error(
        StatusCode::BAD_REQUEST,
        "RustProxy: invalid request target\n",
    );
};
let exchange = request.extensions().get::<Arc<Exchange>>().cloned();
let lease = request.extensions().get::<Arc<ConnectionLease>>().cloned();
let stop = request.extensions().get::<ServerShutdown>().cloned();
if handshake.is_some() {
    if let Some(exchange) = &exchange {
        exchange.websocket_phase("upstream_handshake");
    }
}
let downstream = if handshake.as_ref().is_some_and(|handshake| handshake.h1()) {
    Some(hyper::upgrade::on(&mut request))
} else {
    None
};
let h2_downstream = if handshake.as_ref().is_some_and(|handshake| handshake.h2())
    && (!matches!(backend.protocol,
        crate::config::UpstreamProtocol::Http2 | crate::config::UpstreamProtocol::H2)
        || websocket_legacy_support)
{
    Some(std::mem::replace(request.body_mut(), Body::empty()))
} else {
    None
};
headers::strip_hop_by_hop(request.headers_mut());
request.headers_mut().insert(
    HOST,
    if websocket_legacy_support {
        backend.host_header.clone()
    } else if backend.preserve_host {
        original_host.clone()
    } else {
        backend.host_header.clone()
    },
);
crate::headers::apply(request.headers_mut(), &snapshot.headers.request);
if let Some(frontend) = &route.frontend {
    crate::headers::apply(request.headers_mut(), &frontend.headers.request);
}
crate::headers::apply(request.headers_mut(), &route.headers.request);
if header_templates {
    let request_vars = crate::headers::RequestVars {
        location: Some(route.name.clone()),
        vhost: route.frontend.as_ref().map(|f| f.id.clone()),
        lb_algorithm: route.pool.as_ref().map(|p| p.algorithm_name().to_owned()),
        hash_key: template_hash_key.clone(),
        client_ip: Some(context.client_ip.to_string()),
        country: country.clone(),
        method: Some(request.method().as_str().to_owned()),
        host: Some(host.clone()),
        path: Some(path.to_string()),
    };
    let srv_id = backend_lease
        .as_ref()
        .map(|lease| lease.member.definition.id.clone())
        .unwrap_or_else(|| backend.id.rsplit('/').next().unwrap_or("").to_owned());
    let srv_url = backend_lease
        .as_ref()
        .map(|lease| lease.member.definition.url.clone())
        .unwrap_or_else(|| backend.origin.clone());
    let request_id = exchange.as_ref().map(|e| e.request_id.clone());
    let vars = crate::headers::Vars {
        srv_id: Some(&srv_id),
        srv_url: Some(&srv_url),
        location: request_vars.location.as_deref(),
        vhost: request_vars.vhost.as_deref(),
        lb_algorithm: request_vars.lb_algorithm.as_deref(),
        hash_key: request_vars.hash_key.as_deref(),
        client_ip: request_vars.client_ip.as_deref(),
        country: request_vars.country.as_deref(),
        req_id: request_id.as_deref(),
        method: request_vars.method.as_deref(),
        host: request_vars.host.as_deref(),
        path: request_vars.path.as_deref(),
        cache_status: None,
        backend_time: None,
    };
    crate::headers::apply_with_vars(request.headers_mut(), &snapshot.headers.request, &vars);
    if let Some(frontend) = &route.frontend {
        crate::headers::apply_with_vars(request.headers_mut(), &frontend.headers.request, &vars);
    }
    crate::headers::apply_with_vars(request.headers_mut(), &route.headers.request, &vars);
    if let Some(exchange) = &exchange {
        *exchange.header_vars.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(request_vars));
    }
}
context.apply_upstream(
    request.headers_mut(),
    route
        .frontend
        .as_ref()
        .is_none_or(|frontend| frontend.forward_client_ip),
);
if let Some(auth) = frontend.and_then(|f| f.auth_provider.as_ref()) {
    auth.strip_identity(request.headers_mut());
}
if let Some(identity) = identity {
    identity.apply(request.headers_mut());
}
if websocket_legacy_support {
    if let Some(upstream_host) = request.headers().get(HOST).cloned() {
        if let Some(origin) = legacy_websocket_origin(&backend.request_origin, &upstream_host) {
            request.headers_mut().insert(::http::header::ORIGIN, origin);
        }
    }
}
let effective_policy = cache_plan::combine_policy(original_policy, || {
    cache_plan.request_policy(
        request.method(), request.headers(), body_empty, &path,
        request.uri().query().is_some(), cache_settings,
    )
});
// Cookies admitted through explicit VCL lookup must not be shared between
// different Cookie values unless the rule removed Cookie before this point.
let force_vary_cookie = (force_cache || cache_plan.vcl_cookie_lookup())
    && request.headers().contains_key(::http::header::COOKIE);
let force_vary_authorization = force_cache && request.headers().contains_key(::http::header::AUTHORIZATION);
let effective_reason = effective_policy.bypass_reason();
let revalidation_reason = effective_policy.revalidation_reason();
let effective_cacheable = effective_reason.is_none();
let range_selection = cache_plan::range_selection(
    effective_cacheable, request.method(), request.headers(),
);
let if_range = if effective_cacheable {
    request.headers().get(::http::header::IF_RANGE).cloned()
} else { None };
let range_requested = !matches!(range_selection, crate::cache::RangeSelection::None);

let cache_route = route.id.as_str();
let mut cache_key_headers = None;
// The forwarded request still carries a Cookie that the cache key ignores:
// the backend response must prove that it is shareable before storage.
let shared_static_cookie_fill = effective_cacheable
    && ignore_static_cookie
    && request.headers().contains_key(::http::header::COOKIE);
if shared_static_cookie_fill {
    let mut headers = request.headers().clone();
    headers.remove(::http::header::COOKIE);
    cache_key_headers = Some(headers);
}
let key_headers = cache_key_headers
    .as_ref()
    .unwrap_or_else(|| request.headers());
let cache_ticket = if effective_cacheable {
    state.cache.ticket_scoped_for_config_variant(
        snapshot.envelope.revision,
        state.cache.revision(),
        route.frontend.as_ref().map(|f| f.id.as_str()).unwrap_or(""),
        context.scheme,
        original_host.to_str().unwrap_or(""),
        cache_route,
        &public_suffix,
        key_headers,
        &cache_rule_variant,
    ).map(|ticket| ticket.with_varnish_compatible(cache_settings.varnish_compatible))
} else {
    None
};
let client_conditionals = if cache_ticket.is_some() {
    request.headers().clone()
} else { HeaderMap::new() };
let cached_revalidation = if let Some(ticket) = cache_ticket.as_ref() {
    state.cache.revalidation_tiered(ticket).await
} else {
    None
};
let freshness_headers = crate::cache::request_freshness_headers(
    &client_conditionals, cache_settings,
);
let freshness_revalidation_reason = cached_revalidation
    .as_ref()
    .and_then(|cached| cached.request_freshness_revalidation_reason(&freshness_headers));
let pending_revalidation = revalidation_reason.is_some()
    || freshness_revalidation_reason.is_some()
    || cached_revalidation
        .as_ref()
        .is_some_and(|cached| !cached.reusable_for_request(&freshness_headers));
let miss_recorded = false;
    (
        backend, backend_lease, affinity_cookie, admin_control_plane, cache_settings,
        transform_settings, scope, ignore_static_cookie, force_cache, force_vary_cookie,
        force_vary_authorization, only_cached, public_suffix,
        origin_suffix, uri, exchange, lease, stop, downstream, h2_downstream,
        range_selection, if_range, range_requested, effective_reason, revalidation_reason,
        cache_ticket, client_conditionals, cached_revalidation, freshness_revalidation_reason,
        pending_revalidation, miss_recorded, cache_rule_context,
        static_cookie_relaxed, shared_static_cookie_fill,
    )
}
