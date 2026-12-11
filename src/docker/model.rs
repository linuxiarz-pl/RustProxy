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
const MAX_DOMAINS: usize = 16;
const MAX_CERTIFICATES: usize = 32;

fn is_true(value: &bool) -> bool {
    *value
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub agents: Vec<Agent>,
    pub alerts: AlertSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AlertSettings {
    pub enabled: bool,
    pub disk_percent: u8,
    pub memory_percent: u8,
    pub load_per_cpu: f64,
    pub service_missing: bool,
    pub container_unhealthy: bool,
}
impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            disk_percent: 90,
            memory_percent: 95,
            load_per_cpu: 2.0,
            service_missing: true,
            container_unhealthy: true,
        }
    }
}
impl AlertSettings {
    fn validate(&self) -> Result<()> {
        ensure!(
            (50..=100).contains(&self.disk_percent) && (50..=100).contains(&self.memory_percent),
            "Docker alert disk/memory thresholds must be 50..=100 percent"
        );
        ensure!(
            self.load_per_cpu.is_finite() && (0.1..=64.0).contains(&self.load_per_cpu),
            "Docker alert load per CPU must be 0.1..=64"
        );
        Ok(())
    }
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
    pub domains: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub base_domain: String,
    pub poll_interval_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certificate_id: Option<String>,
    pub certificate_ids: Vec<String>,
    pub acl_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acl_profile_ids: Vec<String>,
    #[serde(alias = "target_ip_override")]
    pub default_target_ip: Option<IpAddr>,
    pub listener_ids: Vec<String>,
    pub assignments: Vec<Assignment>,
    pub label_publish: bool,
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
            domains: Vec::new(),
            base_domain: String::new(),
            poll_interval_seconds: 30,
            certificate_id: None,
            certificate_ids: Vec::new(),
            acl_profile_id: None,
            acl_profile_ids: Vec::new(),
            default_target_ip: None,
            listener_ids: Vec::new(),
            assignments: Vec::new(),
            label_publish: false,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    pub aliases: Vec<String>,
    pub target_ip: Option<IpAddr>,
    pub enabled: bool,
    pub scheme: BackendScheme,
    pub preserve_host: bool,
    pub force_ssl: Option<bool>,
    pub websockets: bool,
    #[serde(default = "yes")]
    pub http2_enabled: bool,
    #[serde(default = "yes")]
    pub http3_enabled: bool,
    pub compression_enabled: Option<bool>,
    pub compression_gzip: Option<bool>,
    pub compression_br: Option<bool>,
    pub compression_zstd: Option<bool>,
    pub compression_deflate: Option<bool>,
    pub cache_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_default_ttl_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cache_rules: Vec<crate::cache::Rule>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cache_ignore_global_rules: bool,
    #[serde(default, skip_serializing_if = "crate::policy::Settings::is_empty")]
    pub policy: crate::policy::Settings,
    pub transform_enabled: bool,
    pub acl_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acl_profile_ids: Vec<String>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub inherit_acl_profiles: bool,
    pub allow_certificate_mismatch: bool,
    pub acl: Option<crate::acl::Acl>,
    pub proxy_timeouts: crate::vhost::ProxyTimeouts,
    pub health_check: crate::balance::HealthCheck,
    pub passive_health: crate::balance::PassiveHealth,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timing_headers: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backend_header: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backend_timing_header: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cloudflare_client_ip: bool,
    #[serde(default, skip_serializing_if = "is_default_method_policy")]
    pub method_policy: crate::vhost::MethodPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<crate::rate_limit::Settings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_headers: Option<crate::security::SecurityHeaders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basic_auth: Option<crate::basic_auth::Settings>,
    #[serde(default, rename = "login_vhost_id", skip_serializing)]
    pub legacy_login_vhost_id: Option<serde::de::IgnoredAny>,
}
fn is_default_method_policy(value: &crate::vhost::MethodPolicy) -> bool {
    *value == crate::vhost::MethodPolicy::default()
}
impl Default for Assignment {
    fn default() -> Self {
        Self {
            service_key: String::new(),
            hostname: String::new(),
            domain: None,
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
            cache_default_ttl_seconds: None,
            cache_rules: Vec::new(),
            cache_ignore_global_rules: false,
            policy: crate::policy::Settings::default(),
            transform_enabled: false,
            acl_profile_id: None,
            acl_profile_ids: Vec::new(),
            inherit_acl_profiles: true,
            allow_certificate_mismatch: false,
            acl: None,
            proxy_timeouts: crate::vhost::ProxyTimeouts::default(),
            health_check: crate::balance::HealthCheck::default(),
            passive_health: crate::balance::PassiveHealth::default(),
            timing_headers: false,
            backend_header: false,
            backend_timing_header: false,
            cloudflare_client_ip: false,
            method_policy: crate::vhost::MethodPolicy::default(),
            rate_limit: None,
            security_headers: None,
            basic_auth: None,
            legacy_login_vhost_id: None,
        }
    }
}

fn usable_target_ip(ip: IpAddr) -> Result<()> {
    crate::config::ip_policy(ip, true).context("Docker target IP is not usable as a backend")
}

fn clean_domain(value: &str) -> String {
    value.trim().trim_end_matches('.').to_ascii_lowercase()
}

impl Agent {
    pub fn domain_list(&self) -> Vec<String> {
        let source: Vec<String> = if self.domains.is_empty() {
            vec![clean_domain(&self.base_domain)]
        } else {
            self.domains
                .iter()
                .map(|value| clean_domain(value))
                .collect()
        };
        let mut out: Vec<String> = Vec::new();
        for domain in source.into_iter().filter(|value| !value.is_empty()) {
            if !out.contains(&domain) {
                out.push(domain);
            }
        }
        out
    }

    pub fn master_domain(&self, assignment: &Assignment) -> String {
        let domains = self.domain_list();
        assignment
            .domain
            .as_deref()
            .map(clean_domain)
            .filter(|domain| domains.contains(domain))
            .or_else(|| domains.first().cloned())
            .unwrap_or_default()
    }

    pub fn certificate_list(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for id in self
            .certificate_id
            .iter()
            .chain(self.certificate_ids.iter())
        {
            if !out.contains(id) {
                out.push(id.clone());
            }
        }
        out
    }

    pub fn uses_certificate(&self, id: &str) -> bool {
        self.certificate_list().iter().any(|value| value == id)
    }
}

fn expand_hostname(value: &str, base_domain: &str) -> Result<String> {
    let value = value.trim().trim_end_matches('.').to_ascii_lowercase();
    ensure!(!value.is_empty(), "Docker hostname cannot be empty");
    if value.contains('.') {
        crate::config::normalize_host(&value).context("invalid Docker hostname")
    } else {
        ensure!(
            !base_domain.is_empty(),
            "Docker host name {value} needs a domain: assign at least one domain to the agent"
        );
        crate::config::normalize_host(&format!("{value}.{base_domain}"))
            .context("invalid Docker hostname")
    }
}

pub(crate) fn assignment_hosts(assignment: &Assignment, agent: &Agent) -> Result<Vec<String>> {
    let base_domain = agent.master_domain(assignment);
    let mut out = Vec::with_capacity(1 + assignment.aliases.len());
    let mut seen = HashSet::new();
    for raw in std::iter::once(&assignment.hostname).chain(assignment.aliases.iter()) {
        let host = expand_hostname(raw, &base_domain)?;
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
    for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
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

fn validate_endpoint(agent: &mut Agent) -> Result<()> {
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
    Ok(())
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
            .filter(|item| item.mode.is_http())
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
            let mut domains = Vec::new();
            for raw in agent.domain_list() {
                let domain = crate::config::normalize_host(&raw)
                    .with_context(|| format!("invalid Docker agent domain {raw}"))?;
                ensure!(
                    domain.contains('.') && !domain.starts_with("*."),
                    "Docker agent domain {domain} must be a DNS suffix such as docker1.lab.local"
                );
                if !domains.contains(&domain) {
                    domains.push(domain);
                }
            }
            ensure!(
                !domains.is_empty(),
                "Docker agent {} needs at least one domain such as docker1.lab.local",
                agent.id
            );
            ensure!(
                domains.len() <= MAX_DOMAINS,
                "Docker agent allows at most {MAX_DOMAINS} domains"
            );
            agent.domains = domains;
            agent.base_domain.clear();
            let certificates = agent.certificate_list();
            ensure!(
                certificates.len() <= MAX_CERTIFICATES,
                "Docker agent allows at most {MAX_CERTIFICATES} certificates"
            );
            for id in &certificates {
                ensure!(
                    crate::config::valid_id(id),
                    "Docker agent certificate id {id} is invalid"
                );
            }
            agent.certificate_ids = certificates;
            agent.certificate_id = None;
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
            validate_endpoint(agent)?;
            if let Some(ip) = agent.default_target_ip {
                usable_target_ip(ip).context("invalid Docker agent default target IP")?;
            }
            crate::acl::validate_profile_ids(
                agent.acl_profile_id.as_deref(),
                &agent.acl_profile_ids,
            )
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
            let domain_view = Agent {
                domains: agent.domains.clone(),
                ..Default::default()
            };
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
                    assignment.acl_profile_id.as_deref(),
                    &assignment.acl_profile_ids,
                )
                .context("invalid Docker assignment ACL profiles")?;
                ensure!(
                    !assignment.allow_certificate_mismatch || !agent.certificate_ids.is_empty(),
                    "Docker certificate mismatch override requires a selected agent certificate"
                );
                if let Some(domain) = assignment.domain.as_deref().map(clean_domain) {
                    ensure!(
                        agent.domains.contains(&domain),
                        "Docker assignment {} uses domain {domain}, which is not assigned to agent {}",
                        assignment.service_key,
                        agent.id
                    );
                    assignment.domain = Some(domain);
                } else {
                    assignment.domain = agent.domains.first().cloned();
                }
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
                assignment.policy.compile().context("invalid Docker assignment HTTP policy")?;
                assignment
                    .proxy_timeouts
                    .validate()
                    .context("invalid Docker assignment proxy timeouts")?;
                assignment
                    .method_policy
                    .validate()
                    .context("invalid Docker assignment HTTP methods")?;
                if let Some(rate_limit) = &mut assignment.rate_limit {
                    rate_limit
                        .validate()
                        .context("invalid Docker assignment rate limit")?;
                }
                if let Some(security) = &assignment.security_headers {
                    security
                        .compile()
                        .context("invalid Docker assignment security headers")?;
                }
                if let Some(basic) = &assignment.basic_auth {
                    basic
                        .compile()
                        .context("invalid Docker assignment Basic Auth")?;
                }
                crate::balance::Settings {
                    health_check: assignment.health_check.clone(),
                    passive_health: assignment.passive_health.clone(),
                    ..Default::default()
                }
                .validate()
                .context("invalid Docker assignment health check")?;
                let hosts = assignment_hosts(assignment, &domain_view)?;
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
        self.alerts.validate()?;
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
    #[serde(default, skip_serializing)]
    pub public_port: u16,
    #[serde(default, skip_serializing)]
    pub bind_ip: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerState>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ContainerState {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub health: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_limit_bytes: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub started_at: String,
}

impl ContainerState {
    fn sanitize(&mut self) {
        for value in [&mut self.state, &mut self.health, &mut self.started_at] {
            let clean: String = value.chars().filter(|c| !c.is_control()).take(64).collect();
            *value = clean.trim().to_ascii_lowercase();
        }
        if self
            .cpu_percent
            .is_some_and(|value| !value.is_finite() || value < 0.0)
        {
            self.cpu_percent = None;
        }
    }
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
