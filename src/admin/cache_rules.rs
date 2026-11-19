#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheRuleTestRequest {
    #[serde(default = "cache_rule_test_method")]
    method: String,
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    client_ip: Option<String>,
}

fn cache_rule_test_method() -> String {
    "GET".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheRuleTestResponse {
    status: u16,
    #[serde(default)]
    headers: Vec<(String, String)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheRuleTestInput {
    #[serde(default)]
    vhost_id: Option<String>,
    #[serde(default)]
    global_rules: Option<Vec<crate::cache::Rule>>,
    #[serde(default)]
    vhost_rules: Option<Vec<crate::cache::Rule>>,
    #[serde(default)]
    ignore_global_rules: Option<bool>,
    request: CacheRuleTestRequest,
    #[serde(default)]
    response: Option<CacheRuleTestResponse>,
}

fn cache_rule_headers(pairs: &[(String, String)]) -> Result<http::HeaderMap, ApiError> {
    if pairs.len() > 64 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "at most 64 test headers".into(),
        ));
    }
    let mut headers = http::HeaderMap::new();
    for (name, value) in pairs {
        let name = http::HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| {
            ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("invalid header name {name:?}"),
            )
        })?;
        let value = http::HeaderValue::from_str(value.trim()).map_err(|_| {
            ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("invalid value for header {name}"),
            )
        })?;
        headers.append(name, value);
    }
    Ok(headers)
}

async fn cache_rules_test(
    State(state): State<Arc<App>>,
    Json(input): Json<CacheRuleTestInput>,
) -> Result<Json<Value>, ApiError> {
    let invalid =
        |error: anyhow::Error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string());
    let snapshot = state.config.load_full();
    let config = &snapshot.envelope.config;
    let vhosts = cache_rule_vhosts(&state);
    let vhost = match input.vhost_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => Some(
            vhosts
                .iter()
                .find(|vhost| vhost.id == id)
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "unknown vhost".into()))?,
        ),
        None => None,
    };
    let mut global = config.cache.clone();
    if let Some(rules) = input.global_rules {
        global.rules = rules;
    }
    crate::cache::validate_rules(&global.rules, true).map_err(invalid)?;
    let mut overrides = vhost.map(|vhost| vhost.cache.clone()).unwrap_or_default();
    if let Some(rules) = input.vhost_rules {
        overrides.rules = rules;
    }
    if let Some(ignore) = input.ignore_global_rules {
        overrides.ignore_global_rules = ignore;
    }
    let vhost_id = vhost.map(|vhost| vhost.id.as_str()).unwrap_or("");
    let settings = overrides.resolve_for(&global, vhost_id).map_err(invalid)?;
    let rules = settings.compiled_rules.clone().unwrap_or_default();
    let raw = input.request.url.trim();
    if raw.is_empty() || raw.len() > 8192 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "enter a URL or path to test".into(),
        ));
    }
    let uri: http::Uri = raw
        .parse()
        .map_err(|_| ApiError(StatusCode::UNPROCESSABLE_ENTITY, "invalid test URL".into()))?;
    let mut headers = cache_rule_headers(&input.request.headers)?;
    let host = uri
        .host()
        .map(str::to_owned)
        .or_else(|| {
            headers
                .get(http::header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(':').next().unwrap_or(v).to_owned())
        })
        .or_else(|| vhost.and_then(|vhost| vhost.frontend.hosts.first().cloned()))
        .unwrap_or_default();
    let method =
        http::Method::from_bytes(input.request.method.trim().to_ascii_uppercase().as_bytes())
            .map_err(|_| ApiError(StatusCode::UNPROCESSABLE_ENTITY, "invalid method".into()))?;
    let client_ip =
        match input
            .request
            .client_ip
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(value) => Some(value.parse().map_err(|_| {
                ApiError(StatusCode::UNPROCESSABLE_ENTITY, "invalid client IP".into())
            })?),
            None => None,
        };
    let path = uri.path().to_owned();
    let mut request = crate::cache::RuleRequest {
        host: host.clone(),
        path: path.clone(),
        query: uri.query().map(str::to_owned),
        method: method.clone(),
        headers: headers.clone(),
        client_ip,
    };
    let request_outcome = rules.evaluate_request(&request, false);
    request_outcome.apply_headers(&mut headers);
    request_outcome.rewrite_cookies(&mut headers);
    let query = match request_outcome.rewrite_query(uri.query()) {
        Some(rewritten) => rewritten,
        None => uri.query().map(str::to_owned),
    };
    request.headers = headers.clone();
    request.query = query.clone();
    let target = match &query {
        Some(query) => format!("{path}?{query}"),
        None => path.clone(),
    };
    let request_policy = if request_outcome.pass.is_some() {
        Some("cache_rule")
    } else if !settings.enabled {
        Some("cache_disabled")
    } else {
        crate::cache::request_policy_with_vcl_cookie(
            &method, &headers, true, &path, query.is_some(), &settings,
            request_outcome.lookup.is_some(),
        )
            .bypass_reason()
    };
    let mut response_value = Value::Null;
    let mut deliver_value = Value::Null;
    if let Some(response) = input.response {
        let status = StatusCode::from_u16(response.status).map_err(|_| {
            ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid response status".into(),
            )
        })?;
        let mut response_headers = cache_rule_headers(&response.headers)?;
        let outcome = rules.evaluate_response(&request, status, &response_headers, false);
        outcome.overrides.apply_headers(&mut response_headers);
        let plan = if request_policy.is_none() {
            crate::cache::plan_with(
                status,
                &response_headers,
                &settings,
                std::time::Duration::ZERO,
                &outcome.overrides,
            )
        } else {
            None
        };
        let store_reason = if request_policy.is_some() {
            None
        } else if outcome.overrides.no_store {
            Some("cache_rule_no_store")
        } else if plan.is_none() {
            Some(crate::cache::response_reason(
                status,
                &response_headers,
                &settings,
            ))
        } else {
            None
        };
        response_value = json!({
            "matched": outcome.matched,
            "overridden": outcome.overridden,
            "overrides": outcome.overrides,
            "stored": plan.is_some(),
            "ttl": plan.as_ref().map(|plan| plan.ttl()),
            "grace": plan.as_ref().map(|plan| plan.grace()),
            "reason": store_reason,
        });
        let deliver = rules.evaluate_deliver(&request, status, &response_headers, false);
        deliver_value = json!({"matched": deliver.matched, "set": deliver.set, "remove": deliver.remove, "defaults": deliver.defaults});
    }
    Ok(Json(json!({
        "host": host,
        "request": {
            "matched": request_outcome.matched,
            "overridden": request_outcome.overridden,
            "pass": request_outcome.pass,
            "lookup": request_outcome.lookup,
            "header_edits": request_outcome.header_edits,
            "target": target,
            "cookie": headers.get(http::header::COOKIE).and_then(|v| v.to_str().ok()),
            "variant": request_outcome.hash,
            "cacheable": request_policy.is_none(),
            "reason": request_policy,
        },
        "response": response_value,
        "deliver": deliver_value,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheVclImportInput {
    vcl: String,
}

async fn cache_rules_import_vcl(
    Json(input): Json<CacheVclImportInput>,
) -> Result<Json<Value>, ApiError> {
    let result = crate::cache::import_vcl(&input.vcl)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    Ok(Json(json!(result)))
}

fn cache_rule_vhosts(state: &Arc<App>) -> Vec<crate::vhost::Vhost> {
    let snapshot = state.config.load_full();
    let config = &snapshot.envelope.config;
    if config.docker_agents.agents.is_empty() {
        return config.vhosts.clone();
    }
    crate::docker::effective_config(config.clone(), &state.docker.latest())
        .map(|effective| effective.vhosts)
        .unwrap_or_else(|_| config.vhosts.clone())
}

async fn cache_rules_targets(State(state): State<Arc<App>>) -> Json<Value> {
    let targets: Vec<Value> = cache_rule_vhosts(&state)
        .iter()
        .map(|vhost| {
            json!({
                "id": &vhost.id,
                "hosts": vhost.frontend.hosts.iter().take(4).collect::<Vec<_>>(),
                "docker": vhost.id.starts_with("docker-"),
            })
        })
        .collect();
    Json(json!({ "targets": targets }))
}

async fn cache_rules_stats() -> Json<Value> {
    Json(json!({"hits": crate::cache::rule_hit_counts()}))
}
