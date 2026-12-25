use crate::{
    auth_provider::{self, CookieSink, GatewayFailure, Identity},
    config::{Backend, CompiledBackend, UpstreamProtocol, ValidationPolicy},
    forwarding,
};
use anyhow::{ensure, Context as _, Result};
use axum::{body::Body, response::Response};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode, Uri};
use http_body_util::{BodyExt, Limited};
use ring::{
    aead, digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::{
    fmt,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use url::{form_urlencoded, Url};

mod token;

pub const CALLBACK: &str = "/_rustproxy/oidc/callback";
pub const LOGOUT: &str = "/_rustproxy/oidc/logout";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub issuer_url: String,
    pub backend_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
    pub session_secret: String,
    pub redirect_url: String,
    pub allow_private: bool,
    pub address_allowlist: Vec<String>,
    pub tls_ca_pem: Option<String>,
    pub connect_timeout_seconds: u64,
    pub timeout_seconds: u64,
    pub session_ttl_seconds: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            issuer_url: String::new(),
            backend_url: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            scopes: "openid profile email".into(),
            session_secret: String::new(),
            redirect_url: String::new(),
            allow_private: false,
            address_allowlist: Vec::new(),
            tls_ca_pem: None,
            connect_timeout_seconds: 5,
            timeout_seconds: 10,
            session_ttl_seconds: 3600,
        }
    }
}

fn https_url(raw: &str) -> Result<Url> {
    ensure!(
        !raw.is_empty() && raw.len() <= 2048,
        "OIDC URL must be 1..2048 bytes"
    );
    let url = Url::parse(raw)?;
    ensure!(
        url.scheme() == "https" && url.host_str().is_some(),
        "OIDC requires HTTPS URLs"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "OIDC URL cannot contain credentials, queries or fragments"
    );
    Ok(url)
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=30).contains(&self.connect_timeout_seconds)
                && (1..=60).contains(&self.timeout_seconds)
                && self.connect_timeout_seconds <= self.timeout_seconds,
            "OIDC timeouts must be 1..30s connect <= 1..60s total"
        );
        ensure!(
            (60..=86400).contains(&self.session_ttl_seconds),
            "OIDC session lifetime must be 60..86400 seconds"
        );
        if self.enabled {
            let issuer = https_url(&self.issuer_url)?;
            ensure!(!issuer.path().contains(".."), "OIDC issuer path is invalid");
            if !self.backend_url.is_empty() {
                let internal =
                    crate::forward_auth::http_url(&self.backend_url, "OIDC internal backend")?;
                ensure!(
                    internal.path() == "/" && internal.query().is_none(),
                    "OIDC internal backend URL must be an origin without a path or query"
                );
            }
            ensure!(
                !self.client_id.is_empty()
                    && self.client_id.len() <= 256
                    && self
                        .client_id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c)),
                "OIDC client ID must contain 1..256 URL-safe characters"
            );
            ensure!(
                !self.client_secret.is_empty() && self.client_secret.len() <= 2048,
                "OIDC client secret required"
            );
            ensure!(
                self.session_secret.len() >= 32 && self.session_secret.len() <= 4096,
                "OIDC session secret must be at least 32 bytes"
            );
            ensure!(
                self.scopes.len() <= 1024
                    && self
                        .scopes
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b" -_:.".contains(&c)),
                "OIDC scopes cannot contain control characters"
            );
            let scopes: Vec<_> = self.scopes.split_whitespace().collect();
            ensure!(
                scopes.len() <= 16
                    && scopes.contains(&"openid")
                    && scopes.iter().all(|item| item.len() <= 64
                        && item
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"-_:.".contains(&c))),
                "OIDC scopes must contain openid and valid space-separated names"
            );
            let redirect = https_url(&self.redirect_url)?;
            ensure!(
                redirect.path() == CALLBACK,
                "OIDC redirect URL must end with {CALLBACK}"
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
        if !self.enabled {
            return Ok(None);
        }
        let issuer = https_url(&self.issuer_url)?;
        let redirect = https_url(&self.redirect_url)?;
        let upstream_origin = if self.backend_url.is_empty() {
            issuer.origin().ascii_serialization()
        } else {
            crate::forward_auth::http_url(&self.backend_url, "OIDC internal backend")?
                .origin()
                .ascii_serialization()
        };
        let public_host: Uri = issuer.as_str().parse()?;
        let host_header = crate::headers::header_value(
            public_host
                .authority()
                .context("OIDC issuer authority missing")?
                .as_str(),
        )?;
        let definition = Backend {
            id: "oidc".into(),
            url: upstream_origin.clone(),
            allow_private: self.allow_private,
            accept_local_listener_risk: false,
            proxy_protocol: None,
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
        let fingerprint = digest::digest(
            &digest::SHA256,
            format!("{}:{}", self.client_id, self.redirect_url).as_bytes(),
        );
        let suffix = fingerprint.as_ref()[..8]
            .iter()
            .map(|c| format!("{c:02x}"))
            .collect::<Vec<_>>()
            .join("");
        Ok(Some(Compiled {
            provider_id: "oidc",
            provider_label: "OIDC",
            issuer: self.issuer_url.clone(),
            client_id: self.client_id.clone(),
            scopes: self.scopes.clone(),
            client_secret: self.client_secret.clone(),
            session_secret: scoped_secret(
                &self.session_secret,
                &self.issuer_url,
                &self.client_id,
                &self.redirect_url,
            ),
            redirect,
            backend: Arc::new(backend),
            cache: Mutex::new(None),
            upstream_origin: Url::parse(&upstream_origin)?,
            host_header,
            internal_override: !self.backend_url.is_empty(),
            timeout: Duration::from_secs(self.timeout_seconds),
            session_ttl: self.session_ttl_seconds,
            session_cookie: format!("__Host-rpoidc-{suffix}"),
            state_cookie: format!("__Host-rpoidc-state-{suffix}"),
        }))
    }
}

#[derive(Clone, Debug)]
struct Discovery {
    authorization: Url,
    token: Url,
    userinfo: Option<Url>,
    jwks: Value,
}
#[derive(Debug)]
struct Cached {
    until: Instant,
    discovery: Discovery,
}
pub struct Compiled {
    provider_id: &'static str,
    provider_label: &'static str,
    issuer: String,
    client_id: String,
    client_secret: String,
    scopes: String,
    session_secret: String,
    redirect: Url,
    backend: Arc<CompiledBackend>,
    upstream_origin: Url,
    host_header: HeaderValue,
    internal_override: bool,
    cache: Mutex<Option<Cached>>,
    timeout: Duration,
    session_ttl: u64,
    session_cookie: String,
    state_cookie: String,
}
impl Compiled {
    pub fn with_provider(mut self, provider: &'static str, label: &'static str) -> Self {
        self.provider_id = provider;
        self.provider_label = label;
        self
    }
}
impl fmt::Debug for Compiled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcProvider")
            .field("issuer", &self.issuer)
            .field("redirect", &self.redirect)
            .finish_non_exhaustive()
    }
}
#[derive(Serialize, Deserialize)]
struct Pending {
    state: String,
    nonce: String,
    verifier: String,
    return_to: String,
    issued: u64,
}
#[derive(Serialize, Deserialize)]
struct Session {
    subject: String,
    username: String,
    email: Option<String>,
    name: Option<String>,
    groups: Vec<String>,
    expires: u64,
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn random_b64(bytes: usize) -> Result<String> {
    ensure!(bytes <= 128, "random input too long");
    let mut random = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| anyhow::anyhow!("random source unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(random))
}
fn scoped_secret(secret: &str, issuer: &str, client_id: &str, redirect: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let context = format!("rustproxy-oidc-v1\0{issuer}\0{client_id}\0{redirect}");
    URL_SAFE_NO_PAD.encode(hmac::sign(&key, context.as_bytes()).as_ref())
}
fn crypt_key(secret: &str) -> Result<aead::LessSafeKey> {
    let hash = digest::digest(&digest::SHA256, secret.as_bytes());
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, hash.as_ref())
            .map_err(|_| anyhow::anyhow!("OIDC cipher initialization failed"))?,
    ))
}
fn seal<T: Serialize>(secret: &str, value: &T) -> Result<String> {
    let mut nonce_bytes = [0u8; 12];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| anyhow::anyhow!("random source unavailable"))?;
    let mut bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= 3072, "OIDC cookie contents too large");
    crypt_key(secret)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce_bytes),
            aead::Aad::from("rustproxy-oidc-v1"),
            &mut bytes,
        )
        .map_err(|_| anyhow::anyhow!("OIDC cookie encryption failure"))?;
    let mut data = nonce_bytes.to_vec();
    data.extend_from_slice(&bytes);
    let encoded = URL_SAFE_NO_PAD.encode(data);
    ensure!(encoded.len() <= 4096, "OIDC cookie too large");
    Ok(encoded)
}
fn open<T: DeserializeOwned>(secret: &str, encoded: &str) -> Result<T> {
    ensure!(encoded.len() <= 4096, "OIDC cookie too large");
    let mut bytes = URL_SAFE_NO_PAD.decode(encoded)?;
    ensure!(bytes.len() > 28, "invalid OIDC cookie");
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&bytes[..12]);
    let plaintext = crypt_key(secret)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from("rustproxy-oidc-v1"),
            &mut bytes[12..],
        )
        .map_err(|_| anyhow::anyhow!("invalid OIDC cookie authentication"))?;
    Ok(serde_json::from_slice(plaintext)?)
}
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut selected = None;
    for line in headers.get_all(header::COOKIE) {
        for entry in line.to_str().ok()?.split(';') {
            if let Some((key, value)) = entry.trim().split_once('=') {
                if key == name {
                    if selected.is_some() {
                        return None;
                    }
                    selected = Some(value);
                }
            }
        }
    }
    selected
}
fn cookie(name: &str, value: &str, age: u64) -> Result<HeaderValue> {
    Ok(format!("{name}={value}; Path=/; Max-Age={age}; HttpOnly; Secure; SameSite=Lax").parse()?)
}
fn clear_cookie(name: &str) -> HeaderValue {
    format!("{name}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax")
        .parse()
        .expect("static valid cookie name")
}
fn redirect(location: &str, status: StatusCode) -> Response {
    let mut response = auth_provider::deny(status);
    match location.parse() {
        Ok(value) => {
            response.headers_mut().insert(header::LOCATION, value);
        }
        Err(_) => {
            return auth_provider::deny(StatusCode::BAD_GATEWAY);
        }
    }
    response
}
fn sanitize_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if value.len() <= 2048 {
        if let Ok(value) = value.parse() {
            headers.insert(name, value);
        }
    }
}
fn identity(session: &Session, issuer: &str) -> Identity {
    let mut headers = HeaderMap::new();
    sanitize_header(&mut headers, "remote-sub", &session.subject);
    sanitize_header(&mut headers, "remote-issuer", issuer);
    sanitize_header(&mut headers, "remote-user", &session.username);
    if let Some(email) = &session.email {
        sanitize_header(&mut headers, "remote-email", email);
    }
    if let Some(name) = &session.name {
        sanitize_header(&mut headers, "remote-name", name);
    }
    if !session.groups.is_empty() {
        sanitize_header(&mut headers, "remote-groups", &session.groups.join(","));
    }
    Identity { headers }
}
impl Compiled {
    fn url_for_endpoint(&self, raw: &str) -> Result<Url> {
        let url = https_url(raw)?;
        ensure!(
            url.origin() == https_url(&self.issuer)?.origin(),
            "OIDC endpoints must use the configured issuer origin"
        );
        Ok(url)
    }
    fn wire_uri(&self, public: &Url) -> Result<Uri> {
        ensure!(
            public.origin() == https_url(&self.issuer)?.origin(),
            "OIDC request not on issuer origin"
        );
        let mut wire = self.upstream_origin.clone();
        wire.set_path(public.path());
        wire.set_query(public.query());
        Ok(wire.as_str().parse()?)
    }
    fn wire_headers(&self, headers: &mut HeaderMap) {
        headers.insert(header::HOST, self.host_header.clone());
        if self.internal_override {
            headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        }
    }
    async fn get_json(&self, url: &Url) -> Result<Value> {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(self.wire_uri(url)?)
            .body(Body::empty())?;
        self.wire_headers(request.headers_mut());
        request
            .headers_mut()
            .insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        let response = self.backend.client.request(request).await?;
        ensure!(
            response.status() == StatusCode::OK,
            "OIDC endpoint returned an error"
        );
        let body = Limited::new(response.into_body(), 65536)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("invalid OIDC endpoint response: {error}"))?
            .to_bytes();
        Ok(serde_json::from_slice(&body)?)
    }
    async fn discovery(&self) -> Result<Discovery> {
        let mut guard = self.cache.lock().await;
        if let Some(saved) = guard.as_ref() {
            if saved.until > Instant::now() {
                return Ok(saved.discovery.clone());
            }
        }
        let discovery_url = self.url_for_endpoint(&format!(
            "{}/.well-known/openid-configuration",
            self.issuer.trim_end_matches('/')
        ))?;
        let metadata = self.get_json(&discovery_url).await?;
        ensure!(
            metadata.get("issuer").and_then(Value::as_str) == Some(self.issuer.as_str()),
            "OIDC discovery issuer mismatch"
        );
        let authorization = self.url_for_endpoint(
            metadata
                .get("authorization_endpoint")
                .and_then(Value::as_str)
                .context("missing OIDC authorization endpoint")?,
        )?;
        let token = self.url_for_endpoint(
            metadata
                .get("token_endpoint")
                .and_then(Value::as_str)
                .context("missing OIDC token endpoint")?,
        )?;
        let userinfo = metadata
            .get("userinfo_endpoint")
            .and_then(Value::as_str)
            .map(|url| self.url_for_endpoint(url))
            .transpose()?;
        let jwks_url = self.url_for_endpoint(
            metadata
                .get("jwks_uri")
                .and_then(Value::as_str)
                .context("missing OIDC JWKS URI")?,
        )?;
        let jwks = self.get_json(&jwks_url).await?;
        ensure!(
            jwks.get("keys").and_then(Value::as_array).is_some(),
            "invalid OIDC signing keys"
        );
        let discovery = Discovery {
            authorization,
            token,
            userinfo,
            jwks,
        };
        *guard = Some(Cached {
            until: Instant::now() + Duration::from_secs(300),
            discovery: discovery.clone(),
        });
        Ok(discovery)
    }
    fn is_redirect_host(&self, context: &forwarding::Context) -> bool {
        context.scheme == "https"
            && Url::parse(&context.original_url)
                .is_ok_and(|url| url.origin() == self.redirect.origin())
    }
    async fn initiate(
        &self,
        context: &forwarding::Context,
        cookies: &CookieSink,
    ) -> Result<Response> {
        ensure!(
            self.is_redirect_host(context),
            "OIDC request origin does not match callback"
        );
        let destination = Url::parse(&context.original_url)?;
        let mut return_to = destination.path().to_owned();
        if let Some(query) = destination.query() {
            return_to.push('?');
            return_to.push_str(query);
        }
        ensure!(
            return_to.len() <= 1800 && return_to.starts_with('/') && !return_to.starts_with("//"),
            "invalid OIDC return URL"
        );
        let transaction = Pending {
            state: random_b64(32)?,
            nonce: random_b64(32)?,
            verifier: random_b64(32)?,
            return_to,
            issued: now()?,
        };
        let mut authorization = self.discovery().await?.authorization;
        let challenge = digest::digest(&digest::SHA256, transaction.verifier.as_bytes());
        authorization
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", self.redirect.as_str())
            .append_pair("scope", &self.scopes)
            .append_pair("state", &transaction.state)
            .append_pair("nonce", &transaction.nonce)
            .append_pair("code_challenge_method", "S256")
            .append_pair(
                "code_challenge",
                &URL_SAFE_NO_PAD.encode(challenge.as_ref()),
            );
        let mut response = redirect(authorization.as_str(), StatusCode::FOUND);
        let mut set_cookie = HeaderMap::new();
        set_cookie.append(
            header::SET_COOKIE,
            cookie(
                &self.state_cookie,
                &seal(&self.session_secret, &transaction)?,
                300,
            )?,
        );
        ensure!(
            cookies.collect(&set_cookie),
            "OIDC transaction cookie too large"
        );
        response
            .headers_mut()
            .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
        Ok(response)
    }
    async fn exchange(&self, code: &str, pending: &Pending) -> Result<token::Claims> {
        let discovery = self.discovery().await?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", self.redirect.as_str())
            .append_pair("code_verifier", &pending.verifier)
            .finish();
        let id_encoded: String =
            form_urlencoded::byte_serialize(self.client_id.as_bytes()).collect();
        let secret_encoded: String =
            form_urlencoded::byte_serialize(self.client_secret.as_bytes()).collect();
        let authorization = STANDARD.encode(format!("{id_encoded}:{secret_encoded}"));
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(self.wire_uri(&discovery.token)?)
            .body(Body::from(body))?;
        self.wire_headers(request.headers_mut());
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Basic {authorization}").parse()?,
        );
        request
            .headers_mut()
            .insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        request.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        let response = self.backend.client.request(request).await?;
        ensure!(
            response.status() == StatusCode::OK,
            "OIDC token endpoint returned an error"
        );
        let body = Limited::new(response.into_body(), 65536)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("invalid OIDC token response: {error}"))?
            .to_bytes();
        let value: Value = serde_json::from_slice(&body)?;
        let id_token = value
            .get("id_token")
            .and_then(Value::as_str)
            .context("missing OIDC ID token")?;
        let mut claims = token::verify_id_token(
            id_token,
            &discovery.jwks,
            &self.issuer,
            &self.client_id,
            &pending.nonce,
        )?;
        if let (Some(userinfo_url), Some(access_token)) = (
            discovery.userinfo.as_ref(),
            value.get("access_token").and_then(Value::as_str),
        ) {
            ensure!(
                access_token.len() <= 8192 && !access_token.is_empty(),
                "invalid OIDC access token"
            );
            let mut request = Request::builder()
                .method(Method::GET)
                .uri(self.wire_uri(userinfo_url)?)
                .body(Body::empty())?;
            self.wire_headers(request.headers_mut());
            request.headers_mut().insert(
                header::AUTHORIZATION,
                format!("Bearer {access_token}").parse()?,
            );
            request
                .headers_mut()
                .insert(header::ACCEPT, HeaderValue::from_static("application/json"));
            let response = self.backend.client.request(request).await?;
            ensure!(
                response.status() == StatusCode::OK,
                "OIDC UserInfo endpoint returned an error"
            );
            let data = Limited::new(response.into_body(), 65536)
                .collect()
                .await
                .map_err(|error| anyhow::anyhow!("invalid OIDC UserInfo response: {error}"))?
                .to_bytes();
            token::merge_userinfo(&mut claims, &serde_json::from_slice::<Value>(&data)?)?;
        }
        Ok(claims)
    }
    async fn callback(
        &self,
        request: Request<Body>,
        context: &forwarding::Context,
        shutdown: &CancellationToken,
    ) -> Response {
        if request.method() != Method::GET || !self.is_redirect_host(context) {
            return auth_provider::deny(StatusCode::BAD_REQUEST);
        }
        let mut valid_code = None;
        let mut valid_state = None;
        let mut error = false;
        if let Some(query) = request.uri().query() {
            if query.len() > 8192 {
                return auth_provider::deny(StatusCode::BAD_REQUEST);
            }
            for (key, value) in form_urlencoded::parse(query.as_bytes()) {
                match key.as_ref() {
                    "code" if valid_code.is_none() && value.len() <= 4096 => {
                        valid_code = Some(value.into_owned())
                    }
                    "state" if valid_state.is_none() && value.len() <= 256 => {
                        valid_state = Some(value.into_owned())
                    }
                    "error" => error = true,
                    "code" | "state" => error = true,
                    _ => {}
                }
            }
        }
        let Some(encoded) = cookie_value(request.headers(), &self.state_cookie) else {
            return auth_provider::deny(StatusCode::UNAUTHORIZED);
        };
        let pending: Pending = match open(&self.session_secret, encoded) {
            Ok(value) => value,
            Err(_) => return auth_provider::deny(StatusCode::UNAUTHORIZED),
        };
        let current = match now() {
            Ok(now) => now,
            Err(_) => return auth_provider::deny(StatusCode::BAD_GATEWAY),
        };
        if error
            || current < pending.issued
            || current.saturating_sub(pending.issued) > 300
            || valid_state.as_deref() != Some(pending.state.as_str())
            || valid_code.as_deref().is_none_or(str::is_empty)
        {
            return auth_provider::deny(StatusCode::UNAUTHORIZED);
        }
        let code = valid_code.expect("validated authorization code");
        let result = tokio::select! {
            _ = shutdown.cancelled() => return auth_provider::deny(StatusCode::SERVICE_UNAVAILABLE),
            result = tokio::time::timeout(self.timeout, self.exchange(&code, &pending)) => result,
        };
        let claims = match result {
            Ok(Ok(claims)) => claims,
            Ok(Err(error)) => {
                tracing::warn!(provider = self.provider_id, %error, "OIDC callback verification failed");
                return auth_provider::gateway_failure(
                    self.provider_label,
                    GatewayFailure::Verification,
                );
            }
            Err(_) => {
                return auth_provider::gateway_failure(self.provider_label, GatewayFailure::Timeout)
            }
        };
        let session = Session {
            subject: claims.subject,
            username: claims.username,
            email: claims.email,
            name: claims.name,
            groups: claims.groups,
            expires: current.saturating_add(self.session_ttl),
        };
        let value = match seal(&self.session_secret, &session) {
            Ok(value) => value,
            Err(_) => {
                return auth_provider::gateway_failure(
                    self.provider_label,
                    GatewayFailure::Verification,
                )
            }
        };
        let mut response = redirect(&pending.return_to, StatusCode::SEE_OTHER);
        response
            .headers_mut()
            .append(header::SET_COOKIE, clear_cookie(&self.state_cookie));
        response
            .headers_mut()
            .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
        if let Ok(cookie) = cookie(&self.session_cookie, &value, self.session_ttl) {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        } else {
            return auth_provider::deny(StatusCode::BAD_GATEWAY);
        }
        response
    }
}
impl auth_provider::Provider for Compiled {
    fn id(&self) -> &'static str {
        self.provider_id
    }
    fn method(&self) -> auth_provider::IntegrationMethod {
        auth_provider::IntegrationMethod::Oidc
    }
    fn strip_identity(&self, headers: &mut HeaderMap) {
        let names: Vec<_> = headers
            .keys()
            .filter(|name| {
                let name = name.as_str();
                name.starts_with("remote-")
                    || name.starts_with("x-authentik-")
                    || name.starts_with("x-auth-request-")
                    || matches!(
                        name,
                        "x-forwarded-user"
                            | "x-forwarded-email"
                            | "x-remote-user"
                            | "x-remote-email"
                            | "x-user"
                            | "x-email"
                    )
            })
            .cloned()
            .collect();
        for name in names {
            headers.remove(name);
        }
    }
    fn authorize<'a>(
        &'a self,
        incoming: &'a HeaderMap,
        method: &'a Method,
        context: &'a forwarding::Context,
        shutdown: &'a CancellationToken,
        cookies: &'a CookieSink,
    ) -> auth_provider::Authorization<'a> {
        Box::pin(async move {
            if !self.is_redirect_host(context) {
                return Err(auth_provider::deny(StatusCode::FORBIDDEN));
            }
            if let Some(encoded) = cookie_value(incoming, &self.session_cookie) {
                if let Ok(session) = open::<Session>(&self.session_secret, encoded) {
                    if now().is_ok_and(|current| session.expires > current) {
                        return Ok(identity(&session, &self.issuer));
                    }
                }
            }
            if method != Method::GET && method != Method::HEAD {
                return Err(auth_provider::deny(StatusCode::UNAUTHORIZED));
            }
            let result = tokio::select! {
                _ = shutdown.cancelled() => return Err(auth_provider::deny(StatusCode::SERVICE_UNAVAILABLE)),
                result = tokio::time::timeout(self.timeout, self.initiate(context, cookies)) => result,
            };
            Err(match result {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => {
                    tracing::warn!(provider = self.provider_id, %error, "OIDC login initiation failed");
                    auth_provider::gateway_failure(
                        self.provider_label,
                        GatewayFailure::Verification,
                    )
                }
                Err(_) => {
                    auth_provider::gateway_failure(self.provider_label, GatewayFailure::Timeout)
                }
            })
        })
    }
    fn reserved_path(&self, path: &str) -> bool {
        matches!(path, CALLBACK | LOGOUT)
    }
    fn serve_reserved<'a>(
        &'a self,
        request: Request<Body>,
        context: &'a forwarding::Context,
        shutdown: &'a CancellationToken,
    ) -> Option<auth_provider::Route<'a>> {
        match request.uri().path() {
            CALLBACK => Some(Box::pin(async move {
                self.callback(request, context, shutdown).await
            })),
            LOGOUT => Some(Box::pin(async move {
                if request.method() != Method::GET || !self.is_redirect_host(context) {
                    return auth_provider::deny(StatusCode::BAD_REQUEST);
                }
                let mut response = redirect("/", StatusCode::SEE_OTHER);
                response
                    .headers_mut()
                    .append(header::SET_COOKIE, clear_cookie(&self.session_cookie));
                response
                    .headers_mut()
                    .append(header::SET_COOKIE, clear_cookie(&self.state_cookie));
                response
                    .headers_mut()
                    .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
                response
            })),
            _ => None,
        }
    }
}

#[cfg(test)]
include!("tests.rs");
