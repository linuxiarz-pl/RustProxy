use anyhow::{ensure, Context, Result};
use axum::body::Body;
use futures_util::future::join_all;
use http::{header::AUTHORIZATION, Request, Uri};
use http_body_util::{BodyExt, Limited};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{
    client::legacy::{connect::HttpConnector, Client},
    rt::TokioExecutor,
};
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::RwLock;
use url::Url;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_INVENTORY_BYTES: usize = 4 * 1024 * 1024;
const MAX_AGENTS: usize = 16;
const MAX_ASSIGNMENTS: usize = 128;
const MAX_SERVICES: usize = 512;
const MAX_ADDRESSES: usize = 64;
const MAX_BINDINGS: usize = 32;

fn yes() -> bool { true }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub agents: Vec<Agent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub endpoint: String,
    pub token: String,
    pub tls_fingerprint_sha256: Option<String>,
    pub base_domain: String,
    pub poll_interval_seconds: u64,
    pub certificate_id: Option<String>,
    pub acl_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acl_profile_ids: Vec<String>,
    #[serde(alias = "target_ip_override")]
    pub default_target_ip: Option<IpAddr>,
    pub listener_ids: Vec<String>,
    pub assignments: Vec<Assignment>,
}
impl Default for Agent {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            endpoint: String::new(),
            token: String::new(),
            tls_fingerprint_sha256: None,
            base_domain: String::new(),
            poll_interval_seconds: 30,
            certificate_id: None,
            acl_profile_id: None,
            acl_profile_ids: Vec::new(),
            default_target_ip: None,
            listener_ids: Vec::new(),
            assignments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendScheme {
    #[default]
    Http,
    Https,
}
impl BackendScheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Assignment {
    pub service_key: String,
    #[serde(alias = "subdomain")]
    pub hostname: String,
    pub aliases: Vec<String>,
    pub target_ip: Option<IpAddr>,
    pub enabled: bool,
    pub scheme: BackendScheme,
    pub preserve_host: bool,
    /// None preserves the pre-0.18.8 behavior for assignments saved before
    /// the per-app redirect switch existed. New UI assignments persist true.
    pub force_ssl: Option<bool>,
    pub websockets: bool,
    /// Frontend HTTP/2 opt-out. Old assignments inherit the enabled default.
    #[serde(default = "yes")]
    pub http2_enabled: bool,
    /// Frontend HTTP/3 opt-out. Requires a configured QUIC listener to be offered.
    #[serde(default = "yes")]
    pub http3_enabled: bool,
    /// Single Docker-vhost dynamic-compression switch. None inherits the global policy.
    pub compression_enabled: Option<bool>,
    /// Legacy pre-release 0.27.0 fields kept for saved-config compatibility. Docker
    /// reconciliation ignores per-codec overrides; codecs are selected globally.
    pub compression_gzip: Option<bool>,
    pub compression_br: Option<bool>,
    pub compression_zstd: Option<bool>,
    pub compression_deflate: Option<bool>,
    pub cache_enabled: bool,
    pub transform_enabled: bool,
    pub acl_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acl_profile_ids: Vec<String>,
    /// Opt in to a deliberately mismatched public certificate for this hostname.
    pub allow_certificate_mismatch: bool,
    pub acl: Option<crate::acl::Acl>,
    pub proxy_timeouts: crate::vhost::ProxyTimeouts,
    pub health_check: crate::balance::HealthCheck,
    pub passive_health: crate::balance::PassiveHealth,
}
impl Default for Assignment {
    fn default() -> Self {
        Self {
            service_key: String::new(),
            hostname: String::new(),
            aliases: Vec::new(),
            target_ip: None,
            enabled: true,
            scheme: BackendScheme::Http,
            preserve_host: true,
            force_ssl: None,
            websockets: true,
            http2_enabled: true,
            http3_enabled: true,
            compression_enabled: None,
            compression_gzip: None,
            compression_br: None,
            compression_zstd: None,
            compression_deflate: None,
            cache_enabled: false,
            transform_enabled: false,
            acl_profile_id: None,
            acl_profile_ids: Vec::new(),
            allow_certificate_mismatch: false,
            acl: None,
            proxy_timeouts: crate::vhost::ProxyTimeouts::default(),
            health_check: crate::balance::HealthCheck::default(),
            passive_health: crate::balance::PassiveHealth::default(),
        }
    }
}

fn usable_target_ip(ip: IpAddr) -> Result<()> {
    crate::config::ip_policy(ip, true).context("Docker target IP is not usable as a backend")
}

fn expand_hostname(value: &str, base_domain: &str) -> Result<String> {
    let value = value.trim().trim_end_matches('.').to_ascii_lowercase();
    ensure!(!value.is_empty(), "Docker hostname cannot be empty");
    if value.contains('.') {
        crate::config::normalize_host(&value).context("invalid Docker hostname")
    } else {
        crate::config::normalize_host(&format!("{value}.{base_domain}"))
            .context("invalid Docker hostname")
    }
}

pub(crate) fn assignment_hosts(assignment: &Assignment, base_domain: &str) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(1 + assignment.aliases.len());
    let mut seen = HashSet::new();
    for raw in std::iter::once(&assignment.hostname).chain(assignment.aliases.iter()) {
        let host = expand_hostname(raw, base_domain)?;
        ensure!(
            seen.insert(host.clone()),
            "duplicate Docker hostname/alias {host}"
        );
        out.push(host);
    }
    Ok(out)
}

fn normalize_fingerprint(value: &str) -> Result<String> {
    let compact: String = value
        .chars()
        .filter(|c| *c != ':' && !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    ensure!(
        compact.len() == 64 && compact.bytes().all(|b| b.is_ascii_hexdigit()),
        "Docker agent TLS fingerprint must be a SHA-256 hex value"
    );
    Ok(compact)
}

fn fingerprint_bytes(value: &str) -> Result<[u8; 32]> {
    let value = normalize_fingerprint(value)?;
    let mut out = [0u8; 32];
    for (index, chunk) in value.as_bytes().chunks_exact(2).enumerate() {
        let hi = (chunk[0] as char)
            .to_digit(16)
            .context("invalid TLS fingerprint")? as u8;
        let lo = (chunk[1] as char)
            .to_digit(16)
            .context("invalid TLS fingerprint")? as u8;
        out[index] = (hi << 4) | lo;
    }
    Ok(out)
}

impl Settings {
    pub fn validate(&mut self, listeners: &crate::settings::Listeners) -> Result<()> {
        ensure!(
            self.agents.len() <= MAX_AGENTS,
            "at most {MAX_AGENTS} Docker agents"
        );
        let listener_ids: HashSet<_> = listeners
            .endpoints
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        let mut ids = HashSet::new();
        let mut all_hostnames = HashSet::new();
        let mut total_assignments = 0usize;
        for agent in &mut self.agents {
            ensure!(
                crate::config::valid_id(&agent.id) && ids.insert(agent.id.clone()),
                "invalid/duplicate Docker agent id"
            );
            ensure!(
                !agent.name.trim().is_empty()
                    && agent.name.len() <= 96
                    && !agent.name.chars().any(char::is_control),
                "Docker agent name must contain 1..96 bytes without controls"
            );
            agent.base_domain = crate::config::normalize_host(&agent.base_domain)
                .context("invalid Docker agent base domain")?;
            ensure!(
                agent.base_domain.contains('.'),
                "Docker agent base domain must be a DNS suffix such as docker1.lab.local"
            );
            ensure!(
                (5..=3600).contains(&agent.poll_interval_seconds),
                "Docker agent poll interval must be 5..=3600 seconds"
            );
            ensure!(
                agent.token.len() >= 24
                    && agent.token.len() <= 512
                    && !agent.token.chars().any(char::is_control),
                "Docker agent token must contain 24..512 non-control characters"
            );
            let endpoint = Url::parse(&agent.endpoint).context("invalid Docker agent endpoint")?;
            ensure!(
                matches!(endpoint.scheme(), "http" | "https"),
                "Docker agent endpoint must use http or https"
            );
            ensure!(
                endpoint.username().is_empty() && endpoint.password().is_none(),
                "Docker agent endpoint credentials are forbidden; use the token field"
            );
            ensure!(
                endpoint.query().is_none() && endpoint.fragment().is_none(),
                "Docker agent endpoint must not contain query/fragment"
            );
            ensure!(
                endpoint.path().is_empty() || endpoint.path() == "/",
                "Docker agent endpoint must not contain a path"
            );
            ensure!(
                endpoint.host().is_some(),
                "Docker agent endpoint host is missing"
            );
            if let Some(fingerprint) = agent.tls_fingerprint_sha256.clone() {
                ensure!(
                    endpoint.scheme() == "https",
                    "Docker agent TLS fingerprint requires an https endpoint"
                );
                agent.tls_fingerprint_sha256 = Some(normalize_fingerprint(&fingerprint)?);
            }
            if let Some(ip) = agent.default_target_ip {
                usable_target_ip(ip).context("invalid Docker agent default target IP")?;
            }
            crate::acl::validate_profile_ids(agent.acl_profile_id.as_deref(), &agent.acl_profile_ids)
                .context("invalid Docker agent ACL profiles")?;
            ensure!(
                agent.listener_ids.len() <= 16,
                "Docker agent allows at most 16 listener references"
            );
            ensure!(
                !agent.listener_ids.is_empty(),
                "Docker agent requires at least one listener"
            );
            let mut agent_listeners = HashSet::new();
            for id in &agent.listener_ids {
                ensure!(
                    agent_listeners.insert(id),
                    "duplicate Docker agent listener reference"
                );
                ensure!(
                    listener_ids.contains(id.as_str()),
                    "Docker agent references unknown listener {id}"
                );
            }
            total_assignments = total_assignments.saturating_add(agent.assignments.len());
            let mut service_keys = HashSet::new();
            for assignment in &mut agent.assignments {
                ensure!(
                    !assignment.service_key.is_empty()
                        && assignment.service_key.len() <= 256
                        && !assignment.service_key.chars().any(char::is_control),
                    "invalid Docker service key"
                );
                ensure!(
                    service_keys.insert(assignment.service_key.clone()),
                    "duplicate Docker service assignment"
                );
                if let Some(ip) = assignment.target_ip {
                    usable_target_ip(ip).context("invalid Docker assignment target IP")?;
                }
                crate::acl::validate_profile_ids(
                    assignment.acl_profile_id.as_deref(), &assignment.acl_profile_ids,
                ).context("invalid Docker assignment ACL profiles")?;
                ensure!(
                    !assignment.allow_certificate_mismatch || agent.certificate_id.is_some(),
                    "Docker certificate mismatch override requires a selected agent certificate"
                );
                if assignment.force_ssl == Some(true) {
                    let mut has_http = false;
                    let mut tls_ports = HashSet::new();
                    for endpoint in listeners.endpoints.iter().filter(|endpoint| {
                        endpoint.enabled && agent.listener_ids.iter().any(|id| id == &endpoint.id)
                    }) {
                        for binding in endpoint.bindings() {
                            if binding.tls {
                                tls_ports.insert(binding.address.port());
                            } else {
                                has_http = true;
                            }
                        }
                    }
                    ensure!(has_http, "Docker assignment {} Force SSL requires at least one selected plain HTTP listener", assignment.service_key);
                    ensure!(!tls_ports.is_empty(), "Docker assignment {} Force SSL requires at least one selected TLS listener", assignment.service_key);
                    ensure!(tls_ports.contains(&443) || tls_ports.len() == 1, "Docker assignment {} Force SSL cannot choose an HTTPS target: select one TLS port or include port 443", assignment.service_key);
                }
                if let Some(acl) = &assignment.acl {
                    acl.compile().context("invalid Docker assignment ACL")?;
                }
                assignment
                    .proxy_timeouts
                    .validate()
                    .context("invalid Docker assignment proxy timeouts")?;
                crate::balance::Settings {
                    health_check: assignment.health_check.clone(),
                    passive_health: assignment.passive_health.clone(),
                    ..Default::default()
                }
                .validate()
                .context("invalid Docker assignment health check")?;
                let hosts = assignment_hosts(assignment, &agent.base_domain)?;
                assignment.hostname = if assignment.hostname.contains('.') {
                    hosts[0].clone()
                } else {
                    assignment.hostname.trim().to_ascii_lowercase()
                };
                assignment.aliases = assignment
                    .aliases
                    .iter()
                    .map(|alias| alias.trim().trim_end_matches('.').to_ascii_lowercase())
                    .collect();
                for host in hosts {
                    ensure!(
                        all_hostnames.insert(host.clone()),
                        "Docker hostname/alias is assigned more than once: {host}"
                    );
                }
            }
        }
        ensure!(
            total_assignments <= MAX_ASSIGNMENTS,
            "at most {MAX_ASSIGNMENTS} Docker assignments"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub bind_ip: String,
    pub public_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub key: String,
    pub technical_name: String,
    pub container_id: String,
    pub container_name: String,
    pub image: String,
    pub private_port: u16,
    pub protocol: String,
    #[serde(default)]
    pub bindings: Vec<Binding>,
    // Compatibility with the first 0.18 Docker agent during rolling upgrades.
    #[serde(default, skip_serializing)]
    pub public_port: u16,
    #[serde(default, skip_serializing)]
    pub bind_ip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostAddress {
    pub ip: String,
    pub source: String,
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub scope: String,
}
