{
if let Some(ticket) = &cache_ticket {
    if revalidation_reason.is_none() {
        if let Some(mut hit) = state.cache.get_tiered(ticket, cache_settings).await {
            let conditional = crate::cache::conditional_not_modified(
                &client_conditionals,
                hit.response.headers(),
            );
            if !conditional {
                if let crate::cache::RangeSelection::Single(range) = range_selection {
                    hit = hit.apply_range(range, if_range.as_ref());
                }
            }
            let range_hit = matches!(
                hit.response.status(),
                StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
            );
            let reason = if conditional {
                "cache_conditional_hit"
            } else if range_hit {
                "cache_range_hit"
            } else if hit.stale && hit.background_revalidate {
                "cache_stale_while_revalidate"
            } else if hit.stale {
                "cache_max_stale"
            } else {
                "cache_hit"
            };

            if hit.background_revalidate && !only_cached {
                if let (Some(cached), Some(guard)) = (
                    cached_revalidation.clone(),
                    cached_revalidation
                        .as_ref()
                        .and_then(|cached| state.cache.begin_background_revalidation(cached)),
                ) {
                    let refresh_context = CacheRefreshContext {
                        state: state.clone(),
                        snapshot: snapshot.clone(),
                        backend: backend.clone(),
                        cache_settings: cache_settings.clone(),
                        transform: transform_settings.cloned(),
                        uri: uri.clone(),
                        public_suffix: public_suffix.to_string(),
                        host: host.clone(),
                        path: path.as_ref().to_owned(),
                        scope: scope.to_owned(),
                        timeout: frontend
                            .and_then(|frontend| frontend.proxy_timeouts.response_header_timeout())
                            .unwrap_or(state.header_timeout),
                        local: local.0,
                        tls,
                        base_headers: request.headers().clone(),
                        rule_context: cache_rule_context.clone(),
                    };
                    let refresh_ticket = ticket.clone();
                    tokio::spawn(async move {
                        let _guard = guard;
                        if refresh_cache_once(&refresh_context, refresh_ticket, cached).await {
                            refresh_context.state.cache.record(
                                &refresh_context.scope,
                                &refresh_context.host,
                                "HIT",
                                "cache_stale_while_revalidate_refreshed",
                            );
                        }
                    });
                }
            }
            if cache_settings.proactive_refresh_enabled
                && !only_cached
                && !hit.stale
                && hit.remaining_ttl > 0
            {
                schedule_proactive_refresh(
                    CacheRefreshContext {
                        state: state.clone(),
                        snapshot: snapshot.clone(),
                        backend: backend.clone(),
                        cache_settings: cache_settings.clone(),
                        transform: transform_settings.cloned(),
                        uri: uri.clone(),
                        public_suffix: public_suffix.to_string(),
                        host: host.clone(),
                        path: path.as_ref().to_owned(),
                        scope: scope.to_owned(),
                        timeout: frontend
                            .and_then(|frontend| frontend.proxy_timeouts.response_header_timeout())
                            .unwrap_or(state.header_timeout),
                        local: local.0,
                        tls,
                        base_headers: request.headers().clone(),
                        rule_context: cache_rule_context.clone(),
                    },
                    ticket.clone(),
                    hit.remaining_ttl,
                );
            }
            if conditional {
                hit.response = crate::cache::make_not_modified(hit.response);
            }
            if let Some(exchange) = &exchange {
                exchange.cache_status.store(1, Ordering::Relaxed);
            }
            state.cache.record(scope, &host, "HIT", reason);
            if let Some(exchange) = &exchange {
                *exchange
                    .cache_reason
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = reason;
            }
            cache_settings.annotate_reason_transformed_freshness(
                hit.response.headers_mut(),
                "HIT",
                hit.hits,
                hit.cache_status_ttl,
                reason,
                hit.transformed,
            );
            if hit.transformed {
                state.transform_metrics.record_cache_hit(scope);
            }
            cache_settings.annotate_resident_age(
                hit.response.headers_mut(),
                hit.resident_age_seconds,
            );
            hit.response.extensions_mut().insert(ResponseRulesApplied);
            return intercept_route_origin_error(hit.response, route, &snapshot);
        }
        state.cache.record(scope, &host, "MISS", "cache_miss");
        miss_recorded = true;
        if let Some(exchange) = &exchange {
            exchange.cache_status.store(2, Ordering::Relaxed);
            *exchange
                .cache_reason
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = "cache_miss";
        }
    } else if cached_revalidation.is_none() {
        let _ = state.cache.get_tiered(ticket, cache_settings).await;
        state.cache.record(scope, &host, "MISS", "cache_miss");
        miss_recorded = true;
        if let Some(exchange) = &exchange {
            exchange.cache_status.store(2, Ordering::Relaxed);
            *exchange
                .cache_reason
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = "cache_miss";
        }
    }
} else {
    state.cache.bypass();
    let reason = effective_reason.unwrap_or("configuration_changed");
    state.cache.record(scope, &host, "BYPASS", reason);
    if let Some(exchange) = &exchange {
        exchange.cache_status.store(3, Ordering::Relaxed);
        *exchange
            .cache_reason
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = reason;
    }
}
let serve_stale = |reason: &'static str, elapsed: Duration, origin_backend: &str,
                   upstream_status: Option<StatusCode>| -> Option<Response> {
    let cached = cached_revalidation.as_ref()?;
    let mut hit = state.cache.stale_if_error_hit(cached)?;
    if let crate::cache::RangeSelection::Single(range) = range_selection {
        hit = hit.apply_range(range, if_range.as_ref());
    }
    if reason == "cache_stale_if_error" {
        cache_settings.annotate_reason_transformed_forwarded(
            hit.response.headers_mut(),
            "HIT",
            hit.hits,
            0,
            reason,
            hit.transformed,
            "stale",
            upstream_status,
        );
    } else {
        cache_settings.annotate_reason_transformed_freshness(
            hit.response.headers_mut(), "HIT", hit.hits, hit.cache_status_ttl,
            reason, hit.transformed,
        );
    }
    if hit.transformed {
        state.transform_metrics.record_cache_hit(scope);
    }
    cache_settings.annotate_resident_age(
        hit.response.headers_mut(),
        hit.resident_age_seconds,
    );
    hit.response.extensions_mut().insert(ResponseRulesApplied);
    hit.response.extensions_mut().insert(OriginTiming(elapsed));
    hit.response
        .extensions_mut()
        .insert(OriginBackend(origin_backend.to_owned()));
    state.cache.record(scope, &host, "HIT", reason);
    if let Some(exchange) = &exchange {
        exchange.cache_status.store(1, Ordering::Relaxed);
        *exchange.cache_reason.lock().unwrap_or_else(|e| e.into_inner()) = reason;
    }
    Some(intercept_route_origin_error(hit.response, route, &snapshot))
};
if only_cached {
    let mut response = error(
        StatusCode::GATEWAY_TIMEOUT,
        "RustProxy: no reusable cached response\n",
    );
    cache_settings.annotate(response.headers_mut(), "MISS", 0, 0);
    response.headers_mut().remove(::http::header::CACHE_STATUS); 
    return response;
}

let mut fill_leader = None;
if handshake.is_none()
    && matches!(range_selection, crate::cache::RangeSelection::None)
{
    if let Some(ticket) = cache_ticket.as_ref() {
        let mut collapse_rounds = 0u8;
        loop {
            match state.cache.claim_fill(ticket, cache_settings).await {
                crate::cache::FillClaim::Leader(guard) => {
                    fill_leader = Some(guard);
                    break;
                }
                crate::cache::FillClaim::Waited => {
                    if let Some(mut hit) = state.cache.get_tiered(ticket, cache_settings).await {
                        let conditional = crate::cache::conditional_not_modified(
                            &client_conditionals,
                            hit.response.headers(),
                        );
                        let reason = if conditional {
                            "cache_collapsed_conditional_hit"
                        } else {
                            "cache_collapsed_hit"
                        };
                        if cache_settings.proactive_refresh_enabled
                            && !hit.stale
                            && hit.remaining_ttl > 0
                        {
                            schedule_proactive_refresh(
                                CacheRefreshContext {
                                    state: state.clone(),
                                    snapshot: snapshot.clone(),
                                    backend: backend.clone(),
                                    cache_settings: cache_settings.clone(),
                                    transform: transform_settings.cloned(),
                                    uri: uri.clone(),
                                    public_suffix: public_suffix.to_string(),
                                    host: host.clone(),
                                    path: path.as_ref().to_owned(),
                                    scope: scope.to_owned(),
                                    timeout: frontend
                                        .and_then(|frontend| frontend.proxy_timeouts.response_header_timeout())
                                        .unwrap_or(state.header_timeout),
                                    local: local.0,
                                    tls,
                                    base_headers: request.headers().clone(),
                                    rule_context: cache_rule_context.clone(),
                                },
                                ticket.clone(),
                                hit.remaining_ttl,
                            );
                        }
                        if conditional {
                            hit.response = crate::cache::make_not_modified(hit.response);
                        }
                        cache_settings.annotate_reason_transformed_freshness(
                            hit.response.headers_mut(),
                            "HIT",
                            hit.hits,
                            hit.cache_status_ttl,
                            reason,
                            hit.transformed,
                        );
                        if hit.transformed {
                            state.transform_metrics.record_cache_hit(scope);
                        }
                        cache_settings.annotate_resident_age(
                            hit.response.headers_mut(),
                            hit.resident_age_seconds,
                        );
                        hit.response.extensions_mut().insert(ResponseRulesApplied);
                        state.cache.record(scope, &host, "HIT", reason);
                        if let Some(exchange) = &exchange {
                            exchange.cache_status.store(1, Ordering::Relaxed);
                            *exchange
                                .cache_reason
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = reason;
                        }
                        return intercept_route_origin_error(hit.response, route, &snapshot);
                    }
                    collapse_rounds = collapse_rounds.saturating_add(1);
                    if collapse_rounds >= 8 {
                        state.cache.record_reason(
                            scope,
                            &host,
                            "cache_collapse_variant_limit",
                        );
                        break;
                    }
                }
                crate::cache::FillClaim::Timeout => {
                    if matches!(
                        cache_settings.collapse_timeout_fallback,
                        crate::cache::CollapseTimeoutFallback::StaleIfAvailable
                    ) {
                        if let Some(stale) =
                            serve_stale("cache_collapse_timeout_stale", Duration::ZERO, &backend.id, None)
                        {
                            return stale;
                        }
                    }
                    state.cache.record_reason(scope, &host, "cache_collapse_timeout_origin");
                    break;
                }
                crate::cache::FillClaim::Disabled => break,
            }
        }
    }
}
if !admin_control_plane {
    headers::strip_admin_cookie(request.headers_mut());
}
if let Some(pool) = &route.pool {
    pool.strip_affinity(request.headers_mut());
}
if let Some(lease) = &backend_lease {
    lease.started();
    if let Some(exchange) = &exchange {
        *exchange.backend.lock().unwrap_or_else(|e| e.into_inner()) = Some(lease.clone());
    }
}
    (serve_stale, fill_leader)
}
