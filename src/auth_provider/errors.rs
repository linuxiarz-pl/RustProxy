use axum::response::{IntoResponse, Response};
use http::{header, HeaderValue, StatusCode};

use super::AuthenticationResponse;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GatewayFailure {
    Connection,
    Timeout,
    Verification,
}

pub fn deny(status: StatusCode) -> Response {
    let body = format!(
        "{} {}\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or("Error")
    );
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.extensions_mut().insert(AuthenticationResponse);
    response
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace('{', "&#123;")
        .replace('}', "&#125;")
}

pub fn gateway_failure(provider_name: &str, kind: GatewayFailure) -> Response {
    let (status, label, message) = match kind {
        GatewayFailure::Connection => (
            StatusCode::BAD_GATEWAY,
            "connection error",
            "Unable to connect to the",
        ),
        GatewayFailure::Timeout => (StatusCode::GATEWAY_TIMEOUT, "timeout", "The"),
        GatewayFailure::Verification => (StatusCode::BAD_GATEWAY, "verification error", "The"),
    };

    let name = escape_html(provider_name);
    let explanation = match kind {
        GatewayFailure::Connection => format!("{message} {name} authentication service."),
        GatewayFailure::Timeout => {
            format!("{message} {name} authentication service did not respond in time.")
        }
        GatewayFailure::Verification => {
            format!("{message} {name} authentication service returned an invalid response.")
        }
    };
    let html = include_str!("../admin/web/error_auth_provider.html")
        .replace("{{STATUS}}", &status.as_u16().to_string())
        .replace("{{PROVIDER}}", &name)
        .replace("{{ERROR}}", label)
        .replace("{{MESSAGE}}", &explanation);
    let mut response = (status, html).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response.extensions_mut().insert(AuthenticationResponse);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn one_template_covers_every_provider_and_gateway_failure() {
        for name in ["Tinyauth", "Authelia", "authentik", "Future Provider"] {
            for (kind, status, description) in [
                (
                    GatewayFailure::Connection,
                    StatusCode::BAD_GATEWAY,
                    "connection error",
                ),
                (
                    GatewayFailure::Verification,
                    StatusCode::BAD_GATEWAY,
                    "verification error",
                ),
                (
                    GatewayFailure::Timeout,
                    StatusCode::GATEWAY_TIMEOUT,
                    "timeout",
                ),
            ] {
                let response = gateway_failure(name, kind);
                assert_eq!(response.status(), status);
                assert_eq!(
                    response.headers()[header::CONTENT_TYPE],
                    "text/html; charset=utf-8"
                );
                assert_eq!(
                    response.headers()[header::CACHE_CONTROL],
                    "private, no-store"
                );
                assert_eq!(response.headers()["x-content-type-options"], "nosniff");
                assert!(response
                    .extensions()
                    .get::<AuthenticationResponse>()
                    .is_some());
                let body = response.into_body().collect().await.unwrap().to_bytes();
                let html = std::str::from_utf8(&body).unwrap();
                assert!(html.contains(&format!("{} - {name} {description}", status.as_u16())));
                assert!(
                    !html.contains("{{")
                        && !html.contains("<script")
                        && !html.contains("127.0.0.1")
                );
            }
        }
    }
    #[tokio::test]
    async fn provider_name_cannot_inject_html() {
        let response = gateway_failure("<script>alert(1)</script>", GatewayFailure::Connection);
        let html = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
    }
    #[test]
    fn denied_responses_are_marked_and_not_cached() {
        let response = deny(StatusCode::UNAUTHORIZED);
        assert!(response
            .extensions()
            .get::<AuthenticationResponse>()
            .is_some());
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
    }
}
