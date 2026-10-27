use crate::{
    auth_provider::{self, CookieSink},
    config::ValidationPolicy,
    forward_auth, forwarding,
};
use anyhow::{ensure, Result};
use axum::response::Response;
use http::{header, HeaderMap, Method, StatusCode};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    ops::{Deref, DerefMut},
};
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Settings(forward_auth::Settings);
impl Deref for Settings {
    type Target = forward_auth::Settings;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl DerefMut for Settings {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        self.0.validate::<Adapter>()
    }
    pub fn compile(
        &self,
        policy: &ValidationPolicy,
        bindings: &[SocketAddr],
    ) -> Result<Option<Compiled>> {
        Ok(self.0.compile::<Adapter>(policy, bindings)?.map(Compiled))
    }
}

#[derive(Debug)]
pub struct Compiled(forward_auth::Compiled<Adapter>);
#[derive(Debug)]
pub struct Adapter;
impl forward_auth::Adapter for Adapter {
    fn label() -> &'static str {
        "Authelia"
    }
    fn verification_path() -> &'static str {
        "/api/authz/forward-auth"
    }
    fn portal(settings: &forward_auth::Settings) -> Result<Option<Url>> {
        let portal = forward_auth::http_url(&settings.login_url, "Authelia login")?;
        ensure!(
            forward_auth::is_portal_https(&portal),
            "public Authelia login must use HTTPS"
        );
        Ok(Some(portal))
    }
    fn denied(
        status: StatusCode,
        response_headers: &HeaderMap,
        _original_url: &str,
        portal: Option<&Url>,
        redirect_forbidden: bool,
    ) -> std::result::Result<Response, Response> {
        if matches!(
            status,
            StatusCode::FOUND | StatusCode::SEE_OTHER | StatusCode::UNAUTHORIZED
        ) || (status == StatusCode::FORBIDDEN && redirect_forbidden)
        {
            let location = portal.and_then(|url| {
                forward_auth::login_redirect(response_headers.get(header::LOCATION), url)
            });
            if let Some(location) = location {
                let mut response = forward_auth::fail(if status == StatusCode::SEE_OTHER {
                    StatusCode::SEE_OTHER
                } else {
                    StatusCode::FOUND
                });
                response.headers_mut().insert(header::LOCATION, location);
                Ok(response)
            } else if matches!(status, StatusCode::FOUND | StatusCode::SEE_OTHER) {
                Err(forward_auth::invalid(
                    "Authelia",
                    "Authelia returned an untrusted login redirect",
                ))
            } else {
                Ok(forward_auth::fail(status))
            }
        } else if status == StatusCode::FORBIDDEN {
            Ok(forward_auth::fail(status))
        } else {
            Err(forward_auth::invalid(
                "Authelia",
                "Authelia returned an unexpected verifier status",
            ))
        }
    }
}
impl auth_provider::Provider for Compiled {
    fn id(&self) -> &'static str {
        "authelia"
    }
    fn strip_identity(&self, headers: &mut HeaderMap) {
        self.0.strip_identity(headers);
    }
    fn authorize<'a>(
        &'a self,
        incoming: &'a HeaderMap,
        method: &'a Method,
        context: &'a forwarding::Context,
        shutdown: &'a CancellationToken,
        cookies: &'a CookieSink,
    ) -> auth_provider::Authorization<'a> {
        Box::pin(
            self.0
                .authorize(incoming, method, context, shutdown, cookies),
        )
    }
}

#[cfg(test)]
include!("tests.rs");
