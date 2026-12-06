#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyImportInput {
    source: String,
}

async fn policy_import_haproxy(
    Json(input): Json<PolicyImportInput>,
) -> Result<Json<crate::policy::ImportResult>, ApiError> {
    crate::policy::import_haproxy(&input.source)
        .map(Json)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyTestHeader {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyTestRequest {
    #[serde(default = "cache_rule_test_method")]
    method: String,
    #[serde(default)]
    host: String,
    path: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    headers: Vec<PolicyTestHeader>,
    #[serde(default)]
    client_ip: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    tls: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyTestResponse {
    status: u16,
    #[serde(default)]
    headers: Vec<PolicyTestHeader>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyTestInput {
    policy: crate::policy::Settings,
    stage: crate::policy::Stage,
    request: PolicyTestRequest,
    #[serde(default)]
    response: Option<PolicyTestResponse>,
    #[serde(default)]
    variables: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    cache_status: Option<String>,
    #[serde(default)]
    srv_id: Option<String>,
    #[serde(default)]
    srv_url: Option<String>,
    #[serde(default)]
    backend_time: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    vhost: Option<String>,
    #[serde(default)]
    req_id: Option<String>,
    #[serde(default)]
    lb_algorithm: Option<String>,
    #[serde(default)]
    hash_key: Option<String>,
}

fn policy_test_error(message: impl Into<String>) -> ApiError {
    ApiError(StatusCode::UNPROCESSABLE_ENTITY, message.into())
}

fn policy_test_headers(input: Vec<PolicyTestHeader>) -> Result<http::HeaderMap, ApiError> {
    if input.len() > 128
        || input
            .iter()
            .map(|header| header.name.len() + header.value.len())
            .sum::<usize>()
            > 64 * 1024
    {
        return Err(policy_test_error("test headers exceed 128 fields / 64 KiB"));
    }
    let mut headers = http::HeaderMap::new();
    for item in input {
        let name = http::HeaderName::from_bytes(item.name.as_bytes())
            .map_err(|_| policy_test_error("invalid test header name"))?;
        let value = crate::headers::header_value(&item.value)
            .map_err(|_| policy_test_error("invalid test header value"))?;
        headers.append(name, value);
    }
    Ok(headers)
}

fn policy_headers_json(headers: &http::HeaderMap) -> Vec<Value> {
    headers
        .iter()
        .map(|(name, value)| {
            json!({
                "name": name.as_str(), "value": value.to_str().unwrap_or("[non-text header]"),
            })
        })
        .collect()
}

fn evaluate_policy_test(input: PolicyTestInput) -> Result<Value, ApiError> {
    let policy = input
        .policy
        .compile()
        .map_err(|error| policy_test_error(format!("{error:#}")))?;
    let request = input.request;
    if request.path.len() > 8192
        || request
            .query
            .as_ref()
            .is_some_and(|query| query.len() > 8192)
        || !request.path.starts_with('/')
        || request.path.starts_with("//")
        || request.path.contains(['?', '#'])
        || crate::acl::routing_path_view(&request.path).is_err()
    {
        return Err(policy_test_error("invalid test request path"));
    }
    let method = http::Method::from_bytes(request.method.as_bytes())
        .map_err(|_| policy_test_error("invalid test method"))?;
    let host = if request.host.is_empty() {
        "example.test".to_owned()
    } else {
        crate::config::request_host(&request.host)
            .map_err(|_| policy_test_error("invalid test hostname"))?
    };
    let client_ip = request
        .client_ip
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| policy_test_error("invalid test client IP"))?;
    if request.country.as_ref().is_some_and(|value| {
        value.len() != 2 || !value.bytes().all(|byte| byte.is_ascii_alphabetic())
    }) {
        return Err(policy_test_error("test country must be a two-letter code"));
    }
    if input.variables.len() > 64
        || input.variables.iter().any(|(name, value)| {
            name.len() > 128
                || !name.starts_with("txn.")
                || value.len() > 8192
                || value.chars().any(char::is_control)
        })
        || input
            .variables
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum::<usize>()
            > 64 * 1024
    {
        return Err(policy_test_error(
            "invalid or oversized transaction variables",
        ));
    }
    for value in [
        &input.cache_status,
        &input.srv_id,
        &input.srv_url,
        &input.backend_time,
        &input.location,
        &input.vhost,
        &input.req_id,
        &input.lb_algorithm,
        &input.hash_key,
    ]
    .into_iter()
    .flatten()
    {
        if value.len() > 8192 || value.chars().any(char::is_control) {
            return Err(policy_test_error("invalid or oversized test metadata"));
        }
    }
    let mut context = crate::policy::Context {
        request_headers: policy_test_headers(request.headers)?,
        method: method.as_str().to_owned(),
        path: request.path,
        query: request.query,
        host,
        client_ip,
        country: request.country.map(|value| value.to_ascii_uppercase()),
        tls: request.tls,
        variables: input.variables,
        cache_status: input.cache_status,
        srv_id: input.srv_id,
        srv_url: input.srv_url,
        backend_time: input.backend_time,
        location: input.location,
        vhost: input.vhost,
        req_id: input.req_id,
        lb_algorithm: input.lb_algorithm,
        hash_key: input.hash_key,
        ..Default::default()
    };
    if let Some(response) = input.response {
        if !(100..=599).contains(&response.status) {
            return Err(policy_test_error("invalid test response status"));
        }
        context.status = Some(response.status);
        context.response_headers = policy_test_headers(response.headers)?;
    } else if input.stage.response() {
        return Err(policy_test_error(
            "a response is required to test a response stage",
        ));
    }
    let outcome = policy.apply(input.stage, &mut context, true);
    Ok(json!({
        "request": {"method": context.method, "host": context.host, "path": context.path,
            "query": context.query, "headers": policy_headers_json(&context.request_headers)},
        "response": context.status.map(|status| json!({"status":status,"headers":policy_headers_json(&context.response_headers)})),
        "variables": context.variables,
        "trace": outcome.trace, "terminal": outcome.terminal, "backend": outcome.backend,
        "cache": outcome.cache, "disable_compression": outcome.disable_compression, "stopped": outcome.stopped,
        "requires_private_response": policy.requires_private_response(),
        "scope": "single_policy_stage",
    }))
}

async fn policy_test(Json(input): Json<PolicyTestInput>) -> Result<Json<Value>, ApiError> {
    evaluate_policy_test(input).map(Json)
}

async fn policy_stats(State(state): State<Arc<App>>) -> Json<Value> {
    Json(state.config.load_full().http_policy_statistics())
}

#[cfg(test)]
mod policy_api_tests {
    use super::*;

    #[test]
    fn tester_keeps_duplicate_header_fields_and_uses_runtime_engine() {
        let input = serde_json::from_value(json!({
            "policy": {"rules":[{"id":"vary","stage":"after_response", "when":{
                "fetch":"res.fhdr_cnt(Vary)","operator":"eq","values":["2"]},
                "actions":[{"type":"normalize_header","name":"Vary"}]}]},
            "stage":"after_response", "request":{"path":"/"},
            "response":{"status":200,"headers":[{"name":"Vary","value":"Accept-Encoding"},
                {"name":"Vary","value":"Accept, Accept-Encoding"}]}
        }))
        .unwrap();
        let result = evaluate_policy_test(input).unwrap();
        assert_eq!(result["trace"][0]["matched"], true);
        let headers = result["response"]["headers"].as_array().unwrap();
        assert_eq!(headers.len(), 1);
        assert!(headers[0]["value"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("accept"));
    }

    #[test]
    fn tester_rejects_missing_response_and_unknown_configuration() {
        let input = serde_json::from_value(
            json!({"policy":{},"stage":"after_response","request":{"path":"/"}}),
        )
        .unwrap();
        assert!(evaluate_policy_test(input).is_err());
        assert!(serde_json::from_value::<PolicyTestInput>(
            json!({"policy":{"unknown":1},"stage":"request","request":{"path":"/"}})
        )
        .is_err());
    }
}
