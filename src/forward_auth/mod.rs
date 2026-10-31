use crate::{
    auth_provider::{self, CookieSink, GatewayFailure, Identity},
    config::{Backend, CompiledBackend, UpstreamProtocol, ValidationPolicy},
    forwarding,
};
use anyhow::{ensure, Context as _, Result};
use axum::{body::Body, response::Response};
use http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri};
use http_body_util::{BodyExt, Limited};
use serde::{Deserialize, Serialize};
use std::{marker::PhantomData, net::SocketAddr, sync::Arc, time::Duration};
use url::Url;

pub trait Adapter: Send + Sync + std::fmt::Debug + 'static {
    fn label() -> &'static str;
    fn verification_path() -> &'static str;
    fn portal(_settings: &Settings) -> Result<Option<Url>> {
        Ok(None)
    }
    #[allow(clippy::result_large_err)]
    fn denied(
        status: StatusCode,
        response_headers: &HeaderMap,
        original_url: &str,
        portal: Option<&Url>,
        redirect_forbidden: bool,
    ) -> std::result::Result<Response, Response>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub url: String,
    pub login_url: String,
    pub allow_private: bool,
    pub address_allowlist: Vec<String>,
    pub tls_ca_pem: Option<String>,
    pub connect_timeout_seconds: u64,
    pub timeout_seconds: u64,
    pub request_headers: Vec<String>,
    pub response_headers: Vec<String>,
    pub redirect_forbidden: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            login_url: String::new(),
            allow_private: false,
            address_allowlist: vec![],
            tls_ca_pem: None,
            connect_timeout_seconds: 5,
            timeout_seconds: 10,
            request_headers: vec![
                "cookie".into(),
                "authorization".into(),
                "user-agent".into(),
                "accept".into(),
                "accept-language".into(),
            ],
            response_headers: vec![
                "remote-user".into(),
                "remote-groups".into(),
                "remote-name".into(),
                "remote-email".into(),
                "x-authentik-username".into(),
                "x-authentik-email".into(),
                "x-authentik-name".into(),
                "x-authentik-groups".into(),
                "x-authentik-uid".into(),
                "x-authentik-entitlements".into(),
            ],
            redirect_forbidden: false,
        }
    }
}
#[derive(Debug)]
pub struct Compiled<A: Adapter> {
    pub(crate) backend: Arc<CompiledBackend>,
    check_uri: Uri,
    portal: Option<Url>,
    pub(crate) timeout: Duration,
    request_headers: Vec<HeaderName>,
    response_headers: Vec<HeaderName>,
    _adapter: PhantomData<A>,
    redirect_forbidden: bool,
}

pub(crate) fn fail(status: StatusCode) -> Response {
    auth_provider::deny(status)
}
pub(crate) fn invalid(provider_name: &'static str, message: &str) -> Response {
    tracing::warn!(provider = provider_name, "{message}");
    auth_provider::gateway_failure(provider_name, GatewayFailure::Verification)
}

#[derive(Debug)]
enum CheckError {
    Connection(anyhow::Error),
    InvalidResponse(anyhow::Error),
}
pub(crate) fn http_url(value: &str, label: &str) -> Result<Url> {
    ensure!(
        (1..=2048).contains(&value.len()),
        "{label} URL must be 1..2048 bytes"
    );
    let url = Url::parse(value)?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        "{label} URL must use HTTP(S)"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        "{label} URL cannot contain credentials or fragments"
    );
    Ok(url)
}
fn identity_name(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "remote-user"
            | "remote-email"
            | "remote-name"
            | "remote-groups"
            | "remote-sub"
            | "x-auth-request-user"
            | "x-auth-request-email"
            | "x-auth-request-groups"
            | "x-auth-request-name"
    ) || name.as_str().starts_with("x-authentik-")
}
pub(crate) fn is_portal_https(url: &Url) -> bool {
    url.scheme() == "https"
        || url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}
impl Settings {
    pub fn validate<A: Adapter>(&self) -> Result<()> {
        ensure!(
            (1..=30).contains(&self.connect_timeout_seconds)
                && (1..=60).contains(&self.timeout_seconds)
                && self.connect_timeout_seconds <= self.timeout_seconds,
            "{} requires connect timeout <= total timeout (1..30s / 1..60s)",
            A::label()
        );
        ensure!(
            self.request_headers.len() <= 32 && self.response_headers.len() <= 32,
            "{} allows at most 32 headers per direction",
            A::label()
        );
        let mut names = std::collections::HashSet::new();
        for raw in &self.request_headers {
            ensure!(raw.len() <= 128, "{} request header too long", A::label());
            let name: HeaderName = raw.parse()?;
            ensure!(
                matches!(
                    name.as_str(),
                    "cookie"
                        | "authorization"
                        | "user-agent"
                        | "accept"
                        | "accept-language"
                        | "x-api-key"
                ),
                "unsafe {} request header: {name}",
                A::label()
            );
        }
        for raw in &self.response_headers {
            ensure!(raw.len() <= 128, "{} response header too long", A::label());
            let name: HeaderName = raw.parse()?;
            ensure!(
                identity_name(&name) && names.insert(name),
                "unsafe or duplicate {} identity header",
                A::label()
            );
        }
        if self.enabled {
            let url = http_url(&self.url, A::label())?;
            ensure!(
                url.query().is_none()
                    && (url.path() == "/" || url.path() == A::verification_path()),
                "{} verifier must be an origin or the documented auth endpoint",
                A::label()
            );
            A::portal(self)?;
        }
        Ok(())
    }
    pub fn compile<A: Adapter>(
        &self,
        policy: &ValidationPolicy,
        bindings: &[SocketAddr],
    ) -> Result<Option<Compiled<A>>> {
        self.validate::<A>()?;
        if !self.enabled {
            return Ok(None);
        }
        let mut endpoint = http_url(&self.url, A::label())?;
        endpoint.set_path(A::verification_path());
        let origin = endpoint.origin().ascii_serialization();
        let definition = Backend {
            id: A::label().to_lowercase(),
            url: origin,
            allow_private: self.allow_private,
            accept_local_listener_risk: false,
            preserve_host: false,
            protocol: UpstreamProtocol::Http1,
            address_allowlist: self.address_allowlist.clone(),
            tls_ca_pem: self.tls_ca_pem.clone(),
            tls_server_name: None,
            tls_verify: true,
        };
        let keepalive = crate::balance::Keepalive::default();
        let mut backend =
            crate::config::compile_backend(&definition, policy, bindings, &keepalive)?;
        backend.client = crate::upstream::client_with_timeout(
            &definition,
            backend.address_policy.clone(),
            false,
            &keepalive,
            Duration::from_secs(self.connect_timeout_seconds),
        )?;
        Ok(Some(Compiled {
            backend: Arc::new(backend),
            check_uri: endpoint.as_str().parse()?,
            portal: A::portal(self)?,
            timeout: Duration::from_secs(self.timeout_seconds),
            request_headers: self
                .request_headers
                .iter()
                .map(|value| value.parse())
                .collect::<std::result::Result<_, _>>()?,
            response_headers: self
                .response_headers
                .iter()
                .map(|value| value.parse())
                .collect::<std::result::Result<_, _>>()?,
            redirect_forbidden: self.redirect_forbidden,
            _adapter: PhantomData,
        }))
    }
}
pub(crate) fn auth_context(
    headers: &mut HeaderMap,
    method: &Method,
    context: &forwarding::Context,
) -> Result<()> {
    // Never trust inbound original metadata, including markers from another auth module.
    for name in headers
        .keys()
        .filter(|name| name.as_str().starts_with("x-original-"))
        .cloned()
        .collect::<Vec<_>>()
    {
        headers.remove(name);
    }
    context.apply(headers);
    headers.insert("x-original-url", context.original_url.parse()?);
    headers.insert("x-original-method", method.as_str().parse()?);
    Ok(())
}
pub(crate) fn login_redirect(raw: Option<&HeaderValue>, portal: &Url) -> Option<HeaderValue> {
    let raw = raw?.to_str().ok()?;
    if raw.len() > 8192 {
        return None;
    }
    let url = if raw.starts_with('/') && !raw.starts_with("//") {
        portal.join(raw).ok()?
    } else {
        Url::parse(raw).ok()?
    };
    if url.origin() != portal.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.as_str().parse().ok()
}
impl<A: Adapter> Compiled<A> {
    pub fn strip_identity(&self, headers: &mut HeaderMap) {
        for name in headers
            .keys()
            .filter(|name| identity_name(name))
            .cloned()
            .collect::<Vec<_>>()
        {
            headers.remove(name);
        }
        for name in &self.response_headers {
            headers.remove(name);
        }
    }
    #[allow(clippy::result_large_err)]
    pub async fn authorize(
        &self,
        incoming: &HeaderMap,
        method: &Method,
        context: &forwarding::Context,
        shutdown: &tokio_util::sync::CancellationToken,
        cookies: &CookieSink,
    ) -> std::result::Result<Identity, Response> {
        let check = tokio::select! {
            _ = shutdown.cancelled() => return Err(fail(StatusCode::SERVICE_UNAVAILABLE)),
            result = tokio::time::timeout(self.timeout, self.check(incoming, method, context)) => result,
        };
        let (status, response_headers) = match check {
            Ok(Ok(check)) => check,
            Ok(Err(CheckError::Connection(error))) => {
                tracing::warn!(provider = A::label(), %error, "forward-auth connection failed");
                return Err(auth_provider::gateway_failure(
                    A::label(),
                    GatewayFailure::Connection,
                ));
            }
            Ok(Err(CheckError::InvalidResponse(error))) => {
                tracing::warn!(provider = A::label(), %error, "forward-auth response invalid");
                return Err(auth_provider::gateway_failure(
                    A::label(),
                    GatewayFailure::Verification,
                ));
            }
            Err(_) => {
                tracing::warn!(provider = A::label(), "forward-auth verifier timed out");
                return Err(auth_provider::gateway_failure(
                    A::label(),
                    GatewayFailure::Timeout,
                ));
            }
        };
        if status == StatusCode::OK {
            let mut identity = HeaderMap::new();
            let mut size = 0usize;
            for name in &self.response_headers {
                for value in response_headers.get_all(name) {
                    size += value.as_bytes().len();
                    if size > 8192 {
                        return Err(invalid(
                            A::label(),
                            "forward-auth identity headers too large",
                        ));
                    }
                    identity.append(name.clone(), value.clone());
                }
            }
            if !cookies.collect(&response_headers) {
                return Err(invalid(
                    A::label(),
                    "forward-auth session headers too large",
                ));
            }
            return Ok(Identity { headers: identity });
        }
        let mut response = A::denied(
            status,
            &response_headers,
            &context.original_url,
            self.portal.as_ref(),
            self.redirect_forbidden,
        )?;
        let session = CookieSink::default();
        if !session.collect(&response_headers) {
            return Err(invalid(
                A::label(),
                "forward-auth response cookies too large",
            ));
        }
        session.apply(&mut response);
        Err(response)
    }
    async fn check(
        &self,
        incoming: &HeaderMap,
        method: &Method,
        context: &forwarding::Context,
    ) -> std::result::Result<(StatusCode, HeaderMap), CheckError> {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(self.check_uri.clone())
            .body(Body::empty())
            .map_err(|error| CheckError::InvalidResponse(error.into()))?;
        for name in &self.request_headers {
            for value in incoming.get_all(name) {
                request.headers_mut().append(name.clone(), value.clone());
            }
        }
        crate::proxy::headers::strip_hop_by_hop(request.headers_mut());
        crate::proxy::headers::strip_admin_cookie(request.headers_mut());
        self.strip_identity(request.headers_mut());
        auth_context(request.headers_mut(), method, context)
            .map_err(CheckError::InvalidResponse)?;
        request
            .headers_mut()
            .insert(header::HOST, self.backend.host_header.clone());
        let response = self
            .backend
            .client
            .request(request)
            .await
            .context("forward-auth connection")
            .map_err(CheckError::Connection)?;
        let (parts, body) = response.into_parts();
        Limited::new(body, 16 * 1024)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("forward-auth verification body: {error}"))
            .map_err(CheckError::InvalidResponse)?;
        Ok((parts.status, parts.headers))
    }
}

#[cfg(test)]
include!("tests.rs");
