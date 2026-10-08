//! Deliberately small anonymous surface. Operational templates/assets are private.
use crate::{auth::Session, runtime::ApiError};
use axum::{extract::rejection::JsonRejection, response::Html, Extension};
use http::StatusCode;
use std::sync::OnceLock;

static ADMIN_INDEX: OnceLock<String> = OnceLock::new();

pub(super) async fn index(session: Option<Extension<Session>>) -> Html<&'static str> {
    if session.is_some() {
        Html(ADMIN_INDEX.get_or_init(|| {
            include_str!("web/index.html")
                .replace("__RUSTPROXY_VERSION__", env!("CARGO_PKG_VERSION"))
        }).as_str())
    } else {
        Html(include_str!("web/login.html"))
    }
}
pub(super) fn invalid_json(error: JsonRejection) -> ApiError {
    // Keep useful protocol statuses without returning serde's input excerpts.
    let status = match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => StatusCode::PAYLOAD_TOO_LARGE,
        StatusCode::UNSUPPORTED_MEDIA_TYPE => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        _ => StatusCode::BAD_REQUEST,
    };
    ApiError(status, "auth.invalid_request".into())
}
