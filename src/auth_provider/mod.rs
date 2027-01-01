use crate::{authelia, authentik, config::ValidationPolicy, forwarding, oidc, tinyauth};
use anyhow::{ensure, Result};
use axum::{body::Body, response::Response};
use http::{header, HeaderMap, HeaderValue, Method, Request};
use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

pub type Authorization<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<Identity, Response>> + Send + 'a>>;
pub type Route<'a> = Pin<Box<dyn Future<Output = Response> + Send + 'a>>;

mod choice;
mod errors;
pub use choice::{Choice, IdentityProvider, IntegrationMethod};
pub use errors::{deny, gateway_failure, GatewayFailure};

#[derive(Debug, Default)]
pub struct Identity {
    pub(crate) headers: HeaderMap,
}
impl Identity {
    pub fn apply(&self, headers: &mut HeaderMap) {
        for name in self.headers.keys() {
            headers.remove(name);
        }
        for (name, value) in &self.headers {
            headers.append(name.clone(), value.clone());
        }
    }
}

pub trait Provider: Send + Sync + std::fmt::Debug {
    fn id(&self) -> &'static str;
    fn method(&self) -> IntegrationMethod {
        IntegrationMethod::ForwardAuth
    }
    fn strip_identity(&self, headers: &mut HeaderMap);
    fn authorize<'a>(
        &'a self,
        incoming: &'a HeaderMap,
        method: &'a Method,
        context: &'a forwarding::Context,
        shutdown: &'a CancellationToken,
        cookies: &'a CookieSink,
    ) -> Authorization<'a>;

    fn reserved_path(&self, _path: &str) -> bool {
        false
    }
    fn serve_reserved<'a>(
        &'a self,
        _request: Request<Body>,
        _context: &'a forwarding::Context,
        _shutdown: &'a CancellationToken,
    ) -> Option<Route<'a>> {
        None
    }
}

#[derive(Debug)]
pub struct Compiled(Box<dyn Provider>);
impl Compiled {
    fn new<T: Provider + 'static>(provider: T) -> Self {
        Self(Box::new(provider))
    }
    pub fn id(&self) -> &'static str {
        self.0.id()
    }
    pub fn method(&self) -> IntegrationMethod {
        self.0.method()
    }
    pub fn strip_identity(&self, headers: &mut HeaderMap) {
        self.0.strip_identity(headers);
        crate::proxy::headers::strip_identity_twins(headers, |probe| self.0.strip_identity(probe));
    }
    pub fn reserved_path(&self, path: &str) -> bool {
        self.0.reserved_path(path)
    }
    pub fn serve_reserved<'a>(
        &'a self,
        request: Request<Body>,
        context: &'a forwarding::Context,
        shutdown: &'a CancellationToken,
    ) -> Option<Route<'a>> {
        self.0.serve_reserved(request, context, shutdown)
    }
    #[allow(clippy::result_large_err)]
    pub async fn authorize(
        &self,
        incoming: &HeaderMap,
        method: &Method,
        context: &forwarding::Context,
        shutdown: &CancellationToken,
        cookies: &CookieSink,
    ) -> std::result::Result<Identity, Response> {
        self.0
            .authorize(incoming, method, context, shutdown, cookies)
            .await
    }
}

pub struct Selection<'a> {
    pub choice: Option<Choice>,
    pub basic_enabled: bool,
    pub tinyauth: &'a tinyauth::Settings,
    pub authelia: &'a authelia::Settings,
    pub authentik: &'a authentik::Settings,
    pub oidc: &'a oidc::Settings,
}
impl Selection<'_> {
    pub fn validate(&self) -> Result<()> {
        self.tinyauth.validate()?;
        self.authelia.validate()?;
        self.authentik.validate()?;
        self.oidc.validate()?;
        let active = [
            self.basic_enabled,
            self.tinyauth.enabled,
            self.authelia.enabled,
            self.authentik.enabled,
            self.oidc.enabled,
        ];
        ensure!(
            active.iter().filter(|enabled| **enabled).count() <= 1,
            "choose only one authentication method per Vhost"
        );
        if let Some(choice) = self.choice {
            choice.validate()?;
            let matches_configuration = match choice.method {
                IntegrationMethod::Basic => {
                    self.basic_enabled && choice.provider == IdentityProvider::Basic
                }
                IntegrationMethod::ForwardAuth => match choice.provider {
                    IdentityProvider::Tinyauth => self.tinyauth.enabled,
                    IdentityProvider::Authelia => self.authelia.enabled,
                    IdentityProvider::Authentik => self.authentik.enabled,
                    _ => false,
                },
                IntegrationMethod::Oidc => self.oidc.enabled,
            };
            ensure!(
                matches_configuration,
                "authentication selection does not match the enabled settings"
            );
        }
        Ok(())
    }
    pub fn compile(
        &self,
        policy: &ValidationPolicy,
        bindings: &[SocketAddr],
    ) -> Result<Option<Compiled>> {
        self.validate()?;
        if self.tinyauth.enabled {
            return Ok(self.tinyauth.compile(policy, bindings)?.map(Compiled::new));
        }
        if self.authelia.enabled {
            return Ok(self.authelia.compile(policy, bindings)?.map(Compiled::new));
        }
        if self.authentik.enabled {
            return Ok(self.authentik.compile(policy, bindings)?.map(Compiled::new));
        }
        if self.oidc.enabled {
            let (id, label) = self.choice.map_or(("oidc", "OIDC"), |choice| {
                (choice.provider.id(), choice.provider.display_name())
            });
            return Ok(self
                .oidc
                .compile(policy, bindings)?
                .map(|provider| Compiled::new(provider.with_provider(id, label))));
        }
        Ok(None)
    }
}

#[derive(Clone)]
pub struct AuthenticationResponse;

#[derive(Clone, Default)]
pub struct CookieSink(Arc<Mutex<Vec<HeaderValue>>>);
impl CookieSink {
    pub(crate) fn collect(&self, headers: &HeaderMap) -> bool {
        let cookies: Vec<_> = headers
            .get_all(header::SET_COOKIE)
            .iter()
            .cloned()
            .collect();
        let bytes: usize = cookies.iter().map(|value| value.as_bytes().len()).sum();
        if cookies.len() > 8 || bytes > 16384 {
            return false;
        }
        if !cookies.is_empty() {
            let mut store = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
            if store.len() + cookies.len() > 8
                || store.iter().map(|c| c.as_bytes().len()).sum::<usize>() + bytes > 16384
            {
                return false;
            }
            store.extend(cookies);
        }
        true
    }
    pub fn apply(&self, response: &mut Response) {
        let mut cookies = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        for cookie in cookies.drain(..) {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
    }
}

#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_vhost_keys_are_still_accepted_and_no_provider_is_enabled_by_default() {
        let host: crate::vhost::Vhost = serde_json::from_value(serde_json::json!({
            "id": "test", "frontend": {"hosts": ["app.example.com"], "listener_ids": ["https"]}
        }))
        .unwrap();
        let selection = Selection {
            choice: host.authentication,
            basic_enabled: host.basic_auth.enabled,
            tinyauth: &host.tinyauth,
            authelia: &host.authelia,
            authentik: &host.authentik,
            oidc: &host.oidc,
        };
        assert!(selection.validate().is_ok());
    }
    #[test]
    fn rejects_multiple_active_providers_before_compilation() {
        let mut tinyauth = tinyauth::Settings::default();
        let mut authelia = authelia::Settings::default();
        let authentik = authentik::Settings::default();
        let oidc = oidc::Settings::default();
        tinyauth.enabled = true;
        authelia.enabled = true;
        let selection = Selection {
            choice: None,
            basic_enabled: false,
            tinyauth: &tinyauth,
            authelia: &authelia,
            authentik: &authentik,
            oidc: &oidc,
        };
        assert!(selection.validate().is_err());
    }
    #[test]
    fn oidc_is_exclusive_and_missing_legacy_values_remain_disabled() {
        let tinyauth = tinyauth::Settings {
            enabled: true,
            url: "http://127.0.0.1:3000".into(),
            login_url: "https://auth.example.net".into(),
            ..Default::default()
        };
        let oidc = oidc::Settings {
            enabled: true,
            issuer_url: "https://auth.example.com".into(),
            backend_url: "http://127.0.0.1:9091".into(),
            client_id: "test-client".into(),
            client_secret: "test-secret".into(),
            redirect_url: "https://app.example.com/_rustproxy/oidc/callback".into(),
            session_secret: "long-session-secret-at-least-32-characters".into(),
            ..oidc::Settings::default()
        };
        assert!(Selection {
            choice: None,
            basic_enabled: false,
            tinyauth: &tinyauth,
            authelia: &authelia::Settings::default(),
            authentik: &authentik::Settings::default(),
            oidc: &oidc,
        }
        .validate()
        .is_err());
    }
    #[test]
    fn oidc_identity_provider_is_independent_of_integration_method() {
        let oidc = oidc::Settings {
            enabled: true,
            issuer_url: "https://auth.example.com".into(),
            client_id: "rustproxy-test".into(),
            client_secret: "test-client-secret".into(),
            session_secret: "a-long-random-value-for-testing-oidc-sessions".into(),
            redirect_url: "https://app.example.com/_rustproxy/oidc/callback".into(),
            ..Default::default()
        };
        for provider in [
            IdentityProvider::Tinyauth,
            IdentityProvider::Authelia,
            IdentityProvider::Authentik,
            IdentityProvider::PocketId,
            IdentityProvider::Custom,
        ] {
            assert!(Selection {
                choice: Some(Choice {
                    provider,
                    method: IntegrationMethod::Oidc
                }),
                basic_enabled: false,
                tinyauth: &tinyauth::Settings::default(),
                authelia: &authelia::Settings::default(),
                authentik: &authentik::Settings::default(),
                oidc: &oidc,
            }
            .validate()
            .is_ok());
        }
        assert!(Selection {
            choice: Some(Choice {
                provider: IdentityProvider::Authelia,
                method: IntegrationMethod::ForwardAuth
            }),
            basic_enabled: false,
            tinyauth: &tinyauth::Settings::default(),
            authelia: &authelia::Settings::default(),
            authentik: &authentik::Settings::default(),
            oidc: &oidc,
        }
        .validate()
        .is_err());
    }

    #[test]
    fn the_new_selection_cannot_silently_disable_or_switch_authentication() {
        let tinyauth = tinyauth::Settings {
            enabled: true,
            url: "http://10.0.0.2:3000".into(),
            login_url: "https://auth.example.com".into(),
            ..Default::default()
        };
        let authelia = authelia::Settings::default();
        let authentik = authentik::Settings::default();
        let oidc = oidc::Settings::default();
        let selection = |choice| Selection {
            choice,
            basic_enabled: false,
            tinyauth: &tinyauth,
            authelia: &authelia,
            authentik: &authentik,
            oidc: &oidc,
        };
        assert!(selection(None).validate().is_ok());
        assert!(selection(Some(Choice {
            provider: IdentityProvider::Tinyauth,
            method: IntegrationMethod::ForwardAuth
        }))
        .validate()
        .is_ok());
        assert!(selection(Some(Choice {
            provider: IdentityProvider::Authelia,
            method: IntegrationMethod::ForwardAuth
        }))
        .validate()
        .is_err());
        assert!(selection(Some(Choice {
            provider: IdentityProvider::Tinyauth,
            method: IntegrationMethod::Oidc
        }))
        .validate()
        .is_err());
    }

    #[derive(Debug)]
    struct FutureProvider;
    impl Provider for FutureProvider {
        fn id(&self) -> &'static str {
            "future"
        }
        fn strip_identity(&self, _headers: &mut HeaderMap) {}
        fn authorize<'a>(
            &'a self,
            _incoming: &'a HeaderMap,
            _method: &'a Method,
            _context: &'a forwarding::Context,
            _shutdown: &'a CancellationToken,
            _cookies: &'a CookieSink,
        ) -> Authorization<'a> {
            Box::pin(async { Err(deny(http::StatusCode::UNAUTHORIZED)) })
        }
    }
    #[tokio::test]
    async fn future_providers_can_use_runtime_interface_without_proxy_branches() {
        let provider = Compiled::new(FutureProvider);
        assert_eq!(provider.id(), "future");
        assert_eq!(provider.method(), IntegrationMethod::ForwardAuth);
        assert!(!provider.reserved_path("/"));
        let headers = HeaderMap::new();
        let response = provider
            .authorize(
                &headers,
                &Method::GET,
                &testing::context(&headers, "app.example.com"),
                &CancellationToken::new(),
                &CookieSink::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(response.status(), http::StatusCode::UNAUTHORIZED);
        assert!(response
            .extensions()
            .get::<AuthenticationResponse>()
            .is_some());
    }
    #[test]
    fn cookie_sink_is_request_scoped_and_bounded() {
        let first = CookieSink::default();
        let second = CookieSink::default();
        let mut headers = HeaderMap::new();
        headers.append(header::SET_COOKIE, "session=ok; Path=/".parse().unwrap());
        assert!(first.collect(&headers));
        let mut resp = Response::new(Body::empty());
        second.apply(&mut resp);
        assert!(resp.headers().get(header::SET_COOKIE).is_none());
        first.apply(&mut resp);
        assert_eq!(resp.headers()[header::SET_COOKIE], "session=ok; Path=/");
        assert_eq!(first.0.lock().unwrap().len(), 0);
    }
}
