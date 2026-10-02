//! Optional Docker host discovery through the standalone RustProxy Docker Agent.
//! Desired assignments are persisted in the normal configuration; observations
//! stay in memory and are reconciled into ephemeral vhosts without SQLite writes.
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
    pub cache_enabled: bool,
    pub transform_enabled: bool,
    pub acl_profile_id: Option<String>,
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
            cache_enabled: false,
            transform_enabled: false,
            acl_profile_id: None,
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
            if let Some(profile_id) = agent.acl_profile_id.as_deref() {
                ensure!(
                    crate::config::valid_id(profile_id),
                    "invalid Docker agent ACL profile id"
                );
            }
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
                if let Some(profile_id) = assignment.acl_profile_id.as_deref() {
                    ensure!(
                        crate::config::valid_id(profile_id),
                        "invalid Docker assignment ACL profile id"
                    );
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub agent_version: String,
    pub hostname: String,
    #[serde(default)]
    pub public_ip: String,
    #[serde(default)]
    pub public_ip_source: String,
    #[serde(default)]
    pub certificate_sha256: String,
    #[serde(default)]
    pub addresses: Vec<HostAddress>,
    pub observed_at: String,
    pub services: Vec<Service>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Observation {
    pub agent_id: String,
    pub ok: bool,
    pub checked_at_unix_ms: u64,
    pub error: Option<String>,
    pub inventory: Option<Inventory>,
}

#[derive(Default)]
pub struct Manager {
    observations: RwLock<BTreeMap<String, Observation>>,
}

impl Manager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn view(&self) -> Vec<Observation> {
        self.observations.read().await.values().cloned().collect()
    }

    pub async fn snapshot(&self) -> BTreeMap<String, Observation> {
        self.observations.read().await.clone()
    }

    pub async fn refresh(&self, settings: &Settings, force: bool) -> (Vec<Observation>, bool) {
        let now = now_ms();
        let snapshot = self.observations.read().await.clone();
        let due: Vec<_> = settings
            .agents
            .iter()
            .filter(|agent| agent.enabled)
            .filter(|agent| {
                force
                    || snapshot.get(&agent.id).map_or(true, |observation| {
                        now.saturating_sub(observation.checked_at_unix_ms)
                            >= agent.poll_interval_seconds.saturating_mul(1000)
                    })
            })
            .cloned()
            .collect();
        let futures = due.into_iter().map(|agent| async move {
            let checked_at_unix_ms = now_ms();
            match fetch(&agent).await {
                Ok(inventory) => Observation {
                    agent_id: agent.id,
                    ok: true,
                    checked_at_unix_ms,
                    error: None,
                    inventory: Some(inventory),
                },
                Err(error) => Observation {
                    agent_id: agent.id,
                    ok: false,
                    checked_at_unix_ms,
                    error: Some(format!("{error:#}")),
                    inventory: None,
                },
            }
        });
        let refreshed = join_all(futures).await;
        let enabled: HashSet<_> = settings
            .agents
            .iter()
            .filter(|agent| agent.enabled)
            .map(|agent| agent.id.clone())
            .collect();
        let mut state = self.observations.write().await;
        let before_len = state.len();
        state.retain(|id, _| enabled.contains(id));
        let mut changed = state.len() != before_len || !refreshed.is_empty();
        for observation in refreshed {
            state.insert(observation.agent_id.clone(), observation);
            changed = true;
        }
        (state.values().cloned().collect(), changed)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn public_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

#[derive(Debug)]
struct PinnedCertificateVerifier {
    expected: [u8; 32],
    signature_verifier: Arc<WebPkiServerVerifier>,
}
impl ServerCertVerifier for PinnedCertificateVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let actual = Sha256::digest(end_entity.as_ref());
        if actual[..] != self.expected[..] {
            return Err(rustls::Error::General(
                "Docker agent TLS certificate fingerprint mismatch".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature_verifier
            .verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature_verifier
            .verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.signature_verifier.supported_verify_schemes()
    }
}

fn client(agent: &Agent) -> Result<Client<hyper_rustls::HttpsConnector<HttpConnector>, Body>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = public_roots();
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    if let Some(fingerprint) = agent.tls_fingerprint_sha256.as_deref() {
        let signature_verifier =
            WebPkiServerVerifier::builder_with_provider(Arc::new(public_roots()), provider)
                .build()?;
        config
            .dangerous()
            .set_certificate_verifier(Arc::new(PinnedCertificateVerifier {
                expected: fingerprint_bytes(fingerprint)?,
                signature_verifier,
            }));
    }
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_connect_timeout(Some(REQUEST_TIMEOUT));
    http.set_nodelay(true);
    let connector = HttpsConnectorBuilder::new()
        .with_tls_config(config)
        .https_or_http()
        .enable_http1()
        .wrap_connector(http);
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

async fn fetch(agent: &Agent) -> Result<Inventory> {
    let base = agent.endpoint.trim_end_matches('/');
    let uri: Uri = format!("{base}/v1/inventory")
        .parse()
        .context("invalid Docker inventory URI")?;
    let request = Request::builder()
        .method(http::Method::GET)
        .uri(uri)
        .header(AUTHORIZATION, format!("Bearer {}", agent.token))
        .header("accept", "application/json")
        .body(Body::empty())?;
    let response = tokio::time::timeout(REQUEST_TIMEOUT, client(agent)?.request(request))
        .await
        .context("Docker agent request timed out")??;
    ensure!(
        response.status().is_success(),
        "Docker agent returned {}",
        response.status()
    );
    let bytes = Limited::new(response.into_body(), MAX_INVENTORY_BYTES)
        .collect()
        .await
        .map_err(|error| anyhow::anyhow!("Docker agent body error: {error}"))?
        .to_bytes();
    let mut inventory: Inventory =
        serde_json::from_slice(&bytes).context("invalid Docker agent inventory")?;
    normalize_inventory(&mut inventory);
    validate_inventory(&inventory)?;
    if let Some(expected) = agent.tls_fingerprint_sha256.as_deref() {
        ensure!(inventory.certificate_sha256 == expected, "Docker agent inventory certificate fingerprint does not match the pinned TLS certificate");
    }
    Ok(inventory)
}

fn normalize_inventory(inventory: &mut Inventory) {
    for service in &mut inventory.services {
        if service.bindings.is_empty() && service.public_port > 0 {
            service.bindings.push(Binding {
                bind_ip: service.bind_ip.clone(),
                public_port: service.public_port,
            });
        }
        service.public_port = 0;
        service.bind_ip.clear();
    }
}

fn service_bindings(service: &Service) -> Vec<Binding> {
    if !service.bindings.is_empty() {
        return service.bindings.clone();
    }
    if service.public_port > 0 {
        return vec![Binding {
            bind_ip: service.bind_ip.clone(),
            public_port: service.public_port,
        }];
    }
    Vec::new()
}

fn validate_inventory(inventory: &Inventory) -> Result<()> {
    ensure!(
        inventory.agent_version.len() <= 64,
        "Docker agent version is too long"
    );
    ensure!(
        inventory.hostname.len() <= 255 && !inventory.hostname.chars().any(char::is_control),
        "invalid Docker agent hostname"
    );
    ensure!(
        inventory.public_ip_source.len() <= 64
            && !inventory.public_ip_source.chars().any(char::is_control),
        "invalid Docker public IP source"
    );
    if !inventory.certificate_sha256.is_empty() {
        normalize_fingerprint(&inventory.certificate_sha256)
            .context("invalid Docker agent certificate fingerprint")?;
    }
    ensure!(
        inventory.observed_at.len() <= 64 && !inventory.observed_at.chars().any(char::is_control),
        "invalid Docker observation timestamp"
    );
    if !inventory.public_ip.is_empty() {
        let ip = inventory
            .public_ip
            .parse::<IpAddr>()
            .context("Docker agent returned invalid primary IP")?;
        ensure!(
            !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast(),
            "Docker agent returned unusable primary IP"
        );
    }
    ensure!(
        inventory.addresses.len() <= MAX_ADDRESSES,
        "Docker agent returned too many host addresses"
    );
    let mut addresses = HashSet::new();
    for address in &inventory.addresses {
        let ip = address
            .ip
            .parse::<IpAddr>()
            .context("Docker agent returned invalid host address")?;
        ensure!(
            !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast(),
            "Docker agent returned unusable host address"
        );
        ensure!(
            addresses.insert(ip),
            "Docker agent returned duplicate host address"
        );
        ensure!(
            address.source.len() <= 96
                && address.interface.len() <= 64
                && address.scope.len() <= 32,
            "Docker host address metadata is too long"
        );
        ensure!(
            !address.source.chars().any(char::is_control)
                && !address.interface.chars().any(char::is_control)
                && !address.scope.chars().any(char::is_control),
            "invalid Docker host address metadata"
        );
    }
    ensure!(
        inventory.services.len() <= MAX_SERVICES,
        "Docker agent returned too many services"
    );
    let mut keys = HashSet::new();
    for service in &inventory.services {
        ensure!(
            !service.key.is_empty()
                && service.key.len() <= 256
                && !service.key.chars().any(char::is_control)
                && keys.insert(service.key.clone()),
            "invalid/duplicate Docker service key"
        );
        ensure!(
            !service.technical_name.is_empty()
                && service.technical_name.len() <= 63
                && !service.technical_name.contains('.'),
            "invalid Docker technical name"
        );
        crate::config::normalize_host(&service.technical_name)
            .context("invalid Docker technical name")?;
        ensure!(
            service.private_port > 0 && service.protocol == "tcp",
            "invalid Docker published port"
        );
        ensure!(
            service.container_id.len() <= 128
                && service.container_name.len() <= 255
                && service.image.len() <= 512,
            "Docker service metadata is too long"
        );
        let bindings = service_bindings(service);
        ensure!(
            !bindings.is_empty() && bindings.len() <= MAX_BINDINGS,
            "Docker service returned invalid binding count"
        );
        let mut seen = HashSet::new();
        for binding in bindings {
            ensure!(
                binding.public_port > 0,
                "Docker service returned invalid public port"
            );
            if !binding.bind_ip.is_empty() {
                let ip = binding
                    .bind_ip
                    .parse::<IpAddr>()
                    .context("Docker agent returned invalid bind IP")?;
                ensure!(
                    !ip.is_loopback() && !ip.is_multicast(),
                    "Docker agent returned unusable bind IP"
                );
            }
            ensure!(
                seen.insert((binding.bind_ip, binding.public_port)),
                "Docker service returned duplicate binding"
            );
        }
    }
    Ok(())
}

fn binding_supports_ip(binding: &Binding, target: IpAddr) -> bool {
    let raw = binding.bind_ip.trim();
    if raw.is_empty() {
        return true;
    }
    let Ok(bind) = raw.parse::<IpAddr>() else {
        return false;
    };
    if bind.is_unspecified() {
        return matches!(
            (bind, target),
            (IpAddr::V4(_), IpAddr::V4(_)) | (IpAddr::V6(_), IpAddr::V6(_))
        );
    }
    bind == target
}

fn port_for_ip(service: &Service, target: IpAddr) -> Option<u16> {
    let bindings = service_bindings(service);
    bindings
        .iter()
        .find_map(|binding| {
            let bind = binding.bind_ip.parse::<IpAddr>().ok()?;
            (!bind.is_unspecified() && bind == target).then_some(binding.public_port)
        })
        .or_else(|| {
            bindings
                .iter()
                .find(|binding| binding_supports_ip(binding, target))
                .map(|binding| binding.public_port)
        })
}

fn concrete_binding_target(service: &Service) -> Option<(IpAddr, u16)> {
    service_bindings(service).into_iter().find_map(|binding| {
        let ip = binding.bind_ip.parse::<IpAddr>().ok()?;
        (!ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast())
            .then_some((ip, binding.public_port))
    })
}

fn route_target(
    agent: &Agent,
    assignment: &Assignment,
    inventory: &Inventory,
    service: &Service,
) -> Option<(IpAddr, u16)> {
    if let Some(ip) = assignment.target_ip {
        return port_for_ip(service, ip).map(|port| (ip, port));
    }
    if let Some(ip) = agent.default_target_ip {
        return port_for_ip(service, ip).map(|port| (ip, port));
    }
    if let Some(target) = concrete_binding_target(service) {
        return Some(target);
    }
    if let Ok(ip) = inventory.public_ip.parse::<IpAddr>() {
        if let Some(port) = port_for_ip(service, ip) {
            return Some((ip, port));
        }
    }
    inventory.addresses.iter().find_map(|address| {
        let ip = address.ip.parse::<IpAddr>().ok()?;
        port_for_ip(service, ip).map(|port| (ip, port))
    })
}

fn address_cidr(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(_) => format!("{ip}/32"),
        IpAddr::V6(_) => format!("{ip}/128"),
    }
}

pub(crate) fn generated_id(agent_id: &str, service_key: &str) -> String {
    let readable: String = agent_id
        .bytes()
        .filter(|byte| byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_')
        .take(24)
        .map(char::from)
        .collect();
    let readable = if readable.is_empty() {
        "agent"
    } else {
        readable.as_str()
    };
    let mut hasher = Sha256::new();
    hasher.update(agent_id.as_bytes());
    hasher.update([0]);
    hasher.update(service_key.as_bytes());
    let digest = hasher.finalize();
    let suffix: String = digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("docker-{readable}-{suffix}")
}

pub fn effective_config(
    mut desired: crate::config::Config,
    observed: &BTreeMap<String, Observation>,
) -> Result<crate::config::Config> {
    for agent in desired
        .docker_agents
        .agents
        .iter()
        .filter(|agent| agent.enabled)
    {
        let Some(inventory) = observed
            .get(&agent.id)
            .and_then(|item| item.ok.then_some(item.inventory.as_ref()).flatten())
        else {
            continue;
        };
        for assignment in agent
            .assignments
            .iter()
            .filter(|assignment| assignment.enabled)
        {
            let Some(service) = inventory
                .services
                .iter()
                .find(|service| service.key == assignment.service_key)
            else {
                continue;
            };
            let Some((ip, port)) = route_target(agent, assignment, inventory, service) else {
                continue;
            };
            usable_target_ip(ip)?;
            let hosts = assignment_hosts(assignment, &agent.base_domain)?;
            let url = match ip {
                IpAddr::V4(ip) => format!("{}://{}:{}", assignment.scheme.as_str(), ip, port),
                IpAddr::V6(ip) => format!("{}://[{}]:{}", assignment.scheme.as_str(), ip, port),
            };
            let value = serde_json::json!({
                "id": generated_id(&agent.id, &assignment.service_key),
                "frontend": {"hosts": hosts, "listener_ids": agent.listener_ids},
                "certificate_id": agent.certificate_id.clone(),
                "force_ssl": assignment.force_ssl.unwrap_or(false),
                "websockets": assignment.websockets,
                "backends": [{
                    "id": "docker",
                    "url": url,
                    "allow_private": true,
                    "preserve_host": assignment.preserve_host,
                    "address_allowlist": [address_cidr(ip)]
                }],
                "cache": {"enabled": assignment.cache_enabled},
                "transform": {"enabled": assignment.transform_enabled},
                "acl_profile_id": assignment.acl_profile_id.clone().or_else(|| agent.acl_profile_id.clone()),
                "acl": assignment.acl.clone(),
                "proxy_timeouts": assignment.proxy_timeouts.clone(),
                "load_balancing": {
                    "health_check": assignment.health_check.clone(),
                    "passive_health": assignment.passive_health.clone()
                }
            });
            let host: crate::vhost::Vhost =
                serde_json::from_value(value).context("build Docker vhost")?;
            desired.vhosts.push(host);
        }
    }
    Ok(desired)
}

pub async fn poll_loop(
    app: std::sync::Weak<crate::runtime::App>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    loop {
        let Some(app) = app.upgrade() else {
            break;
        };
        let settings = app.config.load().envelope.config.docker_agents.clone();
        let had_observations = !app.docker.view().await.is_empty();
        if !settings.agents.is_empty() || had_observations {
            let (_, changed) = app.docker.refresh(&settings, false).await;
            if changed {
                if let Err(error) = app.reconcile_docker().await {
                    tracing::warn!(error = ?error, "Docker discovery reconcile failed");
                }
            }
        }
        drop(app);
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(service: Service, addresses: Vec<HostAddress>) -> BTreeMap<String, Observation> {
        let inventory = Inventory {
            agent_version: "0.22.3".into(),
            hostname: "node1".into(),
            public_ip: "10.2.3.4".into(),
            public_ip_source: "route".into(),
            certificate_sha256: String::new(),
            addresses,
            observed_at: "now".into(),
            services: vec![service],
        };
        let mut observed = BTreeMap::new();
        observed.insert(
            "node1".into(),
            Observation {
                agent_id: "node1".into(),
                ok: true,
                checked_at_unix_ms: 1,
                error: None,
                inventory: Some(inventory),
            },
        );
        observed
    }

    fn service() -> Service {
        Service {
            key: "container:app:8080/tcp".into(),
            technical_name: "app-8080".into(),
            container_id: "abc".into(),
            container_name: "app".into(),
            image: "demo".into(),
            private_port: 8080,
            protocol: "tcp".into(),
            bindings: vec![Binding {
                bind_ip: "0.0.0.0".into(),
                public_port: 18080,
            }],
            public_port: 0,
            bind_ip: String::new(),
        }
    }

    #[test]
    fn generated_vhost_supports_base_domain_custom_domain_aliases_and_selected_ip() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            tls_fingerprint_sha256: None,
            base_domain: "docker1.lab.local".into(),
            poll_interval_seconds: 30,
            certificate_id: Some("docker-cert".into()),
            acl_profile_id: None,
            default_target_ip: None,
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app1".into(),
                aliases: vec!["app-alt".into(), "myapp.example.com".into()],
                target_ip: Some("10.2.3.5".parse().unwrap()),
                force_ssl: Some(true),
                websockets: false,
                cache_enabled: true,
                ..Default::default()
            }],
            enabled: true,
        });
        desired.docker_agents.agents[0].acl_profile_id = Some("office".into());
        let observed = observation(
            service(),
            vec![
                HostAddress {
                    ip: "10.2.3.4".into(),
                    source: "interface".into(),
                    interface: "eno1".into(),
                    scope: "private".into(),
                },
                HostAddress {
                    ip: "10.2.3.5".into(),
                    source: "interface".into(),
                    interface: "eno2".into(),
                    scope: "private".into(),
                },
            ],
        );
        let effective = effective_config(desired, &observed).unwrap();
        assert_eq!(effective.vhosts.len(), 1);
        assert_eq!(
            effective.vhosts[0].frontend.hosts,
            vec![
                "app1.docker1.lab.local",
                "app-alt.docker1.lab.local",
                "myapp.example.com"
            ]
        );
        assert_eq!(effective.vhosts[0].backends[0].url, "http://10.2.3.5:18080");
        assert_eq!(
            effective.vhosts[0].certificate_id.as_deref(),
            Some("docker-cert")
        );
        assert!(effective.vhosts[0].force_ssl);
        assert!(!effective.vhosts[0].websockets);
        assert!(effective.vhosts[0].cache.enabled.unwrap_or(false));
        assert_eq!(
            effective.vhosts[0].acl_profile_id.as_deref(),
            Some("office")
        );
        assert_eq!(
            effective.vhosts[0].load_balancing.health_check.mode,
            crate::balance::HealthMode::Tcp
        );
        assert!(!effective.vhosts[0].load_balancing.passive_health.enabled);
    }

    #[test]
    fn docker_alias_count_is_not_artificially_capped() {
        let assignment = Assignment {
            hostname: "app".into(),
            aliases: (0..40).map(|index| format!("alias-{index}")).collect(),
            ..Default::default()
        };
        let hosts = assignment_hosts(&assignment, "docker.example.test").unwrap();
        assert_eq!(hosts.len(), 41);
        assert_eq!(hosts[0], "app.docker.example.test");
        assert_eq!(hosts[40], "alias-39.docker.example.test");
    }

    #[test]
    fn generated_vhost_inherits_global_server_header_policy() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.server_header = crate::settings::ServerHeader {
            mode: crate::settings::ServerMode::Custom,
            value: "RustProxy".into(),
        };
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let observed = observation(
            service(),
            vec![HostAddress {
                ip: "10.2.3.4".into(),
                source: "interface".into(),
                interface: "eno1".into(),
                scope: "private".into(),
            }],
        );
        let effective = effective_config(desired, &observed).unwrap();
        assert!(effective.vhosts[0].server_header.is_none());

        let policy = crate::config::ValidationPolicy {
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
        };
        let snapshot = crate::config::compile(effective, 0, &policy).unwrap();
        let frontend = snapshot
            .frontend(
                "app.docker1.lab.local",
                "127.0.0.1:8080".parse().unwrap(),
                false,
            )
            .unwrap();
        assert!(matches!(
            frontend.server_header.mode,
            crate::settings::ServerMode::Custom
        ));
        assert_eq!(frontend.server_header.value, "RustProxy");
    }

    #[test]
    fn legacy_assignment_defaults_keep_redirect_off_websockets_on_and_cache_off() {
        let assignment: Assignment = serde_json::from_value(serde_json::json!({
            "service_key": "container:app:8080/tcp",
            "hostname": "app"
        }))
        .unwrap();
        assert_eq!(assignment.force_ssl, None);
        assert!(assignment.websockets);
        assert!(!assignment.cache_enabled);
        assert!(!assignment.passive_health.enabled);
    }

    #[test]
    fn docker_assignment_propagates_explicit_passive_health_policy() {
        let mut desired = crate::config::demo_config("127.0.0.1:9000".parse().unwrap());
        desired.vhosts.clear();
        desired.docker_agents.agents.push(Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                passive_health: crate::balance::PassiveHealth {
                    enabled: true,
                    count_http_5xx: false,
                    count_slow_responses: true,
                    fall: Some(4),
                    rise: Some(3),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        });
        let observed = observation(
            service(),
            vec![HostAddress {
                ip: "10.2.3.4".into(),
                source: "interface".into(),
                interface: "eno1".into(),
                scope: "private".into(),
            }],
        );
        let effective = effective_config(desired, &observed).unwrap();
        let passive = &effective.vhosts[0].load_balancing.passive_health;
        assert!(passive.enabled);
        assert!(!passive.count_http_5xx);
        assert!(passive.count_slow_responses);
        assert_eq!(passive.fall, Some(4));
        assert_eq!(passive.rise, Some(3));
    }

    #[test]
    fn docker_assignment_passive_health_survives_serialization_round_trip() {
        let original = Assignment {
            service_key: "container:app:8080/tcp".into(),
            hostname: "app".into(),
            passive_health: crate::balance::PassiveHealth {
                enabled: true,
                count_connect_errors: false,
                count_timeouts: true,
                count_io_errors: false,
                count_http_5xx: true,
                count_slow_responses: true,
                fall: Some(5),
                rise: Some(4),
            },
            ..Default::default()
        };
        let encoded = serde_json::to_value(&original).unwrap();
        let restored: Assignment = serde_json::from_value(encoded).unwrap();
        let passive = restored.passive_health;
        assert!(passive.enabled);
        assert!(!passive.count_connect_errors);
        assert!(passive.count_timeouts);
        assert!(!passive.count_io_errors);
        assert!(passive.count_http_5xx);
        assert!(passive.count_slow_responses);
        assert_eq!(passive.fall, Some(5));
        assert_eq!(passive.rise, Some(4));
    }

    #[test]
    fn force_ssl_assignment_requires_plain_and_tls_listener_pair() {
        let listeners = crate::settings::Listeners::from_startup(
            "127.0.0.1:8080".parse().unwrap(),
            Some("127.0.0.1:8443".parse().unwrap()),
        );
        let agent = Agent {
            id: "node1".into(),
            name: "Node 1".into(),
            endpoint: "http://10.0.0.2:9876".into(),
            token: "012345678901234567890123".into(),
            base_domain: "docker1.lab.local".into(),
            listener_ids: vec!["http".into(), "https".into()],
            assignments: vec![Assignment {
                service_key: "container:app:8080/tcp".into(),
                hostname: "app".into(),
                force_ssl: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut valid = Settings {
            agents: vec![agent.clone()],
        };
        valid.validate(&listeners).unwrap();
        let mut invalid = Settings {
            agents: vec![Agent {
                listener_ids: vec!["http".into()],
                ..agent
            }],
        };
        assert!(invalid.validate(&listeners).is_err());
    }

    #[test]
    fn concrete_docker_binding_keeps_its_own_port() {
        let service = Service {
            bindings: vec![
                Binding {
                    bind_ip: "10.2.3.4".into(),
                    public_port: 18080,
                },
                Binding {
                    bind_ip: "10.2.3.5".into(),
                    public_port: 28080,
                },
            ],
            ..service()
        };
        assert_eq!(
            port_for_ip(&service, "10.2.3.4".parse().unwrap()),
            Some(18080)
        );
        assert_eq!(
            port_for_ip(&service, "10.2.3.5".parse().unwrap()),
            Some(28080)
        );
        assert_eq!(port_for_ip(&service, "10.2.3.6".parse().unwrap()), None);
    }

    #[test]
    fn tls_fingerprint_normalizes_common_copy_paste_format() {
        let raw = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";
        let normalized = normalize_fingerprint(raw).unwrap();
        assert_eq!(normalized.len(), 64);
        assert_eq!(normalized, normalized.to_ascii_lowercase());
        assert_eq!(fingerprint_bytes(&normalized).unwrap()[0], 0xaa);
    }

    #[test]
    fn generated_vhost_id_stays_within_config_limit() {
        let id = generated_id(
            "agent-name-that-is-deliberately-far-longer-than-the-config-id-limit",
            "compose:very-long-project:very-long-service:12345/tcp",
        );
        assert!(
            id.len() <= 64,
            "generated Docker vhost id is too long: {id}"
        );
        assert!(
            crate::config::valid_id(&id),
            "generated Docker vhost id is invalid: {id}"
        );
    }
}
