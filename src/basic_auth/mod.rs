use anyhow::{ensure, Result};
use argon2::{
    password_hash::{phc::PasswordHash, PasswordVerifier},
    Argon2,
};
use axum::response::{IntoResponse, Response};
use base64::{engine::general_purpose::STANDARD, Engine};
use http::{HeaderMap, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

const MAX_WAITING_VERIFICATIONS: usize = 256;
/// How long a verified password is accepted without hashing it again. Saving the configuration
/// forgets all of them.
const VERIFIED_TTL: Duration = Duration::from_secs(300);
const MAX_VERIFIED: usize = 1024;
const WORKER_WAIT_TIMEOUT: Duration = Duration::from_secs(15);

fn realm() -> String {
    "Restricted".into()
}
fn yes() -> bool {
    true
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub realm: String,
    pub require_tls: bool,
    pub forward_credentials: bool,
    pub users: Vec<User>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            realm: realm(),
            require_tls: yes(),
            forward_credentials: false,
            users: vec![],
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub username: String,
    pub password_hash: String,
}
impl std::fmt::Debug for User {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("User")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone)]
pub struct Compiled {
    settings: Settings,
    challenge: HeaderValue,
    waiting: Arc<Semaphore>,
    verified: Arc<Verified>,
}
/// Passwords verified lately, as HMAC values with a random key that never leaves the process.
struct Verified {
    key: ring::hmac::Key,
    entries: Mutex<HashMap<[u8; 32], Instant>>,
}
impl std::fmt::Debug for Verified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Verified")
    }
}
impl Verified {
    fn new() -> Result<Self> {
        Ok(Self {
            key: ring::hmac::Key::generate(
                ring::hmac::HMAC_SHA256,
                &ring::rand::SystemRandom::new(),
            )
            .map_err(|_| anyhow::anyhow!("random source unavailable"))?,
            entries: Mutex::default(),
        })
    }
    /// User names cannot contain `:`.
    fn tag(&self, name: &str, password: &str) -> [u8; 32] {
        let text = Zeroizing::new(format!("{name}:{password}"));
        let mut tag = [0; 32];
        tag.copy_from_slice(ring::hmac::sign(&self.key, text.as_bytes()).as_ref());
        tag
    }
    fn contains(&self, tag: &[u8; 32]) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(tag)
            .is_some_and(|time| time.elapsed() < VERIFIED_TTL)
    }
    fn remember(&self, tag: [u8; 32]) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, time| time.elapsed() < VERIFIED_TTL);
        if entries.len() < MAX_VERIFIED {
            entries.insert(tag, Instant::now());
        }
    }
}
impl Settings {
    pub fn compile(&self) -> Result<Option<Compiled>> {
        ensure!(
            !self.realm.is_empty()
                && self.realm.len() <= 128
                && self
                    .realm
                    .bytes()
                    .all(|c| (32..127).contains(&c) && c != b'"' && c != b'\\'),
            "basic.invalid_realm"
        );
        ensure!(self.users.len() <= 64, "basic.too_many_users");
        let mut names = std::collections::HashSet::new();
        for user in &self.users {
            validate_username(&user.username)?;
            ensure!(names.insert(&user.username), "basic.duplicate_username");
            ensure!(
                user.password_hash.len() <= 256
                    && user
                        .password_hash
                        .starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
                "basic.unsupported_hash"
            );
            let hash = PasswordHash::new(&user.password_hash)
                .map_err(|_| anyhow::anyhow!("basic.invalid_hash"))?;
            ensure!(
                hash.salt.is_some_and(|s| s.to_salt_string().len() >= 16)
                    && hash.hash.is_some_and(|h| h.len() == 32),
                "basic.invalid_hash"
            );
        }
        if !self.enabled {
            return Ok(None);
        }
        ensure!(!self.users.is_empty(), "basic.users_required");
        Ok(Some(Compiled {
            settings: self.clone(),
            challenge: format!("Basic realm=\"{}\", charset=\"UTF-8\"", self.realm).parse()?,
            waiting: Arc::new(Semaphore::new(MAX_WAITING_VERIFICATIONS)),
            verified: Arc::new(Verified::new()?),
        }))
    }
}
pub fn validate_username(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 128
            && !name.contains(':')
            && !name.chars().any(char::is_control),
        "basic.invalid_username"
    );
    Ok(())
}
#[derive(Default)]
pub struct Limits {
    failures: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}
impl Limits {
    fn blocked(&self, ip: IpAddr) -> bool {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(60));
        map.get(&ip).is_some_and(|(_, count)| *count >= 10)
            || (map.len() >= 4096 && !map.contains_key(&ip))
    }
    fn failed(&self, ip: IpAddr) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(60));
        if map.len() < 4096 || map.contains_key(&ip) {
            let entry = map.entry(ip).or_insert((Instant::now(), 0));
            entry.1 = entry.1.saturating_add(1);
        }
    }
}
fn denied(status: StatusCode, challenge: Option<&HeaderValue>) -> Response {
    let body = format!(
        "{} {}\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or("Error")
    );
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static("private, no-store"),
    );
    if let Some(challenge) = challenge {
        response
            .headers_mut()
            .insert("www-authenticate", challenge.clone());
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE {
        response.headers_mut().insert(
            "retry-after",
            HeaderValue::from_static(if status == StatusCode::TOO_MANY_REQUESTS {
                "60"
            } else {
                "1"
            }),
        );
    }
    response
}

pub(crate) fn verified_username(value: &HeaderValue) -> Option<String> {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", value.clone());
    credentials(&headers).map(|(username, _, _)| username)
}
fn credentials(headers: &HeaderMap) -> Option<(String, Zeroizing<String>, HeaderValue)> {
    if headers.get_all("authorization").iter().count() != 1 {
        return None;
    }
    let value = headers.get("authorization")?;
    let raw = value.to_str().ok()?;
    if raw.len() > 1024 {
        return None;
    }
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic")
        || token.is_empty()
        || token.contains(char::is_whitespace)
    {
        return None;
    }
    let bytes = Zeroizing::new(STANDARD.decode(token).ok()?);
    let decoded = std::str::from_utf8(&bytes).ok()?;
    let (name, password) = decoded.split_once(':')?;
    if validate_username(name).is_err()
        || password.len() > 128
        || password.chars().any(char::is_control)
    {
        return None;
    }
    Some((
        name.to_owned(),
        Zeroizing::new(password.to_owned()),
        value.clone(),
    ))
}
impl Compiled {
    #[allow(clippy::result_large_err)]
    pub async fn authorize(
        &self,
        headers: &mut HeaderMap,
        tls: bool,
        ip: IpAddr,
        workers: Arc<Semaphore>,
        limits: &Limits,
    ) -> Result<Option<HeaderValue>, Response> {
        let input = credentials(headers);
        headers.remove("authorization");
        headers.remove("remote-user");
        headers.remove("remote-email");
        if self.settings.require_tls && !tls {
            return Err(denied(StatusCode::FORBIDDEN, None));
        }
        if limits.blocked(ip) {
            return Err(denied(StatusCode::TOO_MANY_REQUESTS, None));
        }
        let Some((name, password, original)) = input else {
            return Err(denied(StatusCode::UNAUTHORIZED, Some(&self.challenge)));
        };
        let found = self.settings.users.iter().find(|u| u.username == name);
        let known = found.is_some();
        let tag = self.verified.tag(&name, &password);
        if known && self.verified.contains(&tag) {
            return Ok(self.settings.forward_credentials.then_some(original));
        }
        let encoded = found
            .unwrap_or(&self.settings.users[0])
            .password_hash
            .clone();

        let waiting = self.waiting.clone().try_acquire_owned().map_err(|_| {
            tracing::warn!(client_ip = %ip, "Basic Auth verification queue is full");
            denied(StatusCode::SERVICE_UNAVAILABLE, None)
        })?;
        let permit = match tokio::time::timeout(WORKER_WAIT_TIMEOUT, workers.acquire_owned()).await
        {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => {
                tracing::warn!("Basic Auth password verification workers are unavailable");
                return Err(denied(StatusCode::SERVICE_UNAVAILABLE, None));
            }
            Err(_) => {
                tracing::warn!(client_ip = %ip, wait_ms = WORKER_WAIT_TIMEOUT.as_millis(),
                    "Basic Auth password verification timed out waiting for a worker");
                return Err(denied(StatusCode::SERVICE_UNAVAILABLE, None));
            }
        };
        drop(waiting);
        // Another request may have verified the same password while this one waited.
        if known && self.verified.contains(&tag) {
            return Ok(self.settings.forward_credentials.then_some(original));
        }
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            PasswordHash::new(&encoded).is_ok()
                && Argon2::default()
                    .verify_password(password.as_bytes(), encoded.as_str())
                    .is_ok()
        })
        .await
        .unwrap_or(false);
        if !known || !verified {
            limits.failed(ip);
            return Err(denied(StatusCode::UNAUTHORIZED, Some(&self.challenge)));
        }
        self.verified.remember(tag);
        Ok(self.settings.forward_credentials.then_some(original))
    }
    pub fn apply_upstream(&self, headers: &mut HeaderMap, verified: Option<HeaderValue>) {
        headers.remove("authorization");
        headers.remove("remote-user");
        headers.remove("remote-email");
        if self.settings.forward_credentials {
            if let Some(value) = verified {
                headers.insert("authorization", value);
            }
        }
    }
}

#[cfg(test)]
include!("tests.rs");
