const REDACTED: &str = "[redacted]";

/// Hides secrets in a configuration document that is given to a read-only API token.
fn redact_config(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(redact_config),
        Value::Object(object) => {
            let secret_header = object
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(secret_header_name);
            for (key, item) in object.iter_mut() {
                let secret = matches!(
                    key.as_str(),
                    "client_secret" | "session_secret" | "password_hash" | "token"
                ) || (secret_header && key == "value");
                match item {
                    Value::String(text) if secret && !text.is_empty() => {
                        *text = REDACTED.to_owned();
                    }
                    item => redact_config(item),
                }
            }
        }
        _ => {}
    }
}

fn secret_header_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "authorization" | "proxy-authorization" | "cookie")
        || ["token", "secret", "api-key", "apikey", "password"]
            .iter()
            .any(|part| name.contains(part))
}

async fn redact_config_response(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    let document = axum::body::to_bytes(body, 8 * 1024 * 1024)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let Some(mut document) = document else {
        return reject(StatusCode::INTERNAL_SERVER_ERROR, "config.unavailable");
    };
    redact_config(&mut document);
    parts.headers.remove(http::header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(document.to_string()))
}

#[cfg(test)]
#[test]
fn read_only_tokens_get_no_secrets() {
    let mut value = json!({"config": {
        "vhosts": [{"id": "a", "oidc": {"client_id": "c", "client_secret": "s", "session_secret": "t"},
            "basic_auth": {"users": [{"username": "u", "password_hash": "h"}]},
            "headers": {"request": [{"name": "Authorization", "value": "Bearer x"}, {"name": "X-App", "value": "1"}]}}],
        "docker_agents": {"agents": [{"token": "k"}, {"token": ""}]}
    }});
    redact_config(&mut value);
    let host = &value["config"]["vhosts"][0];
    assert_eq!(host["oidc"], json!({"client_id": "c", "client_secret": REDACTED, "session_secret": REDACTED}));
    assert_eq!(host["basic_auth"]["users"][0]["password_hash"], REDACTED);
    assert_eq!(host["headers"]["request"][0]["value"], REDACTED);
    assert_eq!(host["headers"]["request"][1]["value"], "1");
    assert_eq!(value["config"]["docker_agents"]["agents"][0]["token"], REDACTED);
    assert_eq!(value["config"]["docker_agents"]["agents"][1]["token"], "");
}
#[cfg(test)]
#[test]
fn only_log_files_are_viewable() {
    for name in ["error.log", "error.log.1", "error.log.2.gz", "a.jsonl", "a.jsonl.1"] {
        assert!(viewable_log(&std::path::Path::new("/var/log").join(name)), "{name}");
    }
    for name in ["default.key", "config.sqlite3", "config.json", "environment", ".log", "x.log.key"] {
        assert!(!viewable_log(&std::path::Path::new("/var/log").join(name)), "{name}");
    }
}
#[cfg(test)]
#[test]
fn other_files_are_not_opened_as_logs() {
    let dir = tempfile::tempdir().unwrap();
    for (name, readable) in [("default.key", false), ("error.log", true)] {
        let path = dir.path().join(name);
        std::fs::write(&path, "x").unwrap();
        assert_eq!(open_file_log(&path).is_ok(), readable);
    }
}
