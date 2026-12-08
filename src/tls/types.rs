use crate::config::{normalize_host, normalize_host_pattern};
use anyhow::{ensure, Context, Result};
use rustls::{
    server::{ClientHello, ResolvesServerCert, ResolvesServerCertUsingSni},
    sign::CertifiedKey,
    ServerConfig,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

const MAX_PEM: u64 = 131_072;
const MAX_CERTIFICATE_PATH: usize = 4096;
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_certificate: Option<String>,
    #[serde(default)]
    pub certificates: Vec<Certificate>,
    pub policy: ProtocolPolicy,
    #[serde(skip)]
    pub forced_mismatches: HashSet<(String, String)>,
}
impl Settings {
    pub fn is_empty(&self) -> bool {
        self.default_certificate.is_none()
            && self.certificates.is_empty()
            && self.policy == ProtocolPolicy::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProtocolPolicy {
    pub tls12: bool,
    pub tls13: bool,
    pub cipher_suites: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub post_quantum: bool,
    /// None enables P-384 for global/legacy policies and inherits the global
    /// setting in per-vhost overrides. Some(false) removes the ECDHE group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secp384r1: Option<bool>,
    /// Allowlist of classical ECDHE groups. Empty means provider defaults;
    /// PQC X25519MLKEM768 is controlled separately by post_quantum.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_exchange_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub early_data: bool,
}

fn is_false(enabled: &bool) -> bool {
    !*enabled
}
impl Default for ProtocolPolicy {
    fn default() -> Self {
        Self {
            tls12: true,
            tls13: true,
            cipher_suites: Vec::new(),
            post_quantum: false,
            secp384r1: None,
            key_exchange_groups: Vec::new(),
            early_data: false,
        }
    }
}
impl ProtocolPolicy {
    pub fn p384_enabled(&self) -> bool {
        self.secp384r1.unwrap_or(true)
    }

    /// Resolve a missing vhost P-384 setting against the global policy.
    pub fn with_inherited_p384(&self, global: &Self) -> Self {
        let mut policy = self.clone();
        policy.secp384r1 = Some(self.secp384r1.unwrap_or(global.p384_enabled()));
        if policy.key_exchange_groups.is_empty() && !global.key_exchange_groups.is_empty() {
            policy.key_exchange_groups = global.key_exchange_groups.clone();
        }
        policy
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.tls12 || self.tls13,
            "at least one TLS protocol version must be enabled"
        );
        ensure!(
            !self.post_quantum || self.tls13,
            "post-quantum key exchange requires TLS 1.3"
        );
        ensure!(
            !self.early_data || self.tls13,
            "TLS 1.3 early data (0-RTT) requires TLS 1.3"
        );
        ensure!(
            self.key_exchange_groups.len() <= 3,
            "at most 3 classical TLS key exchange groups may be selected"
        );
        let mut seen_groups = HashSet::new();
        for group in &self.key_exchange_groups {
            ensure!(
                matches!(group.as_str(), "secp384r1" | "X25519" | "secp256r1"),
                "unsupported classical TLS key exchange group: {group}"
            );
            ensure!(seen_groups.insert(group), "duplicate TLS key exchange group: {group}");
        }
        ensure!(
            self.secp384r1 != Some(false) || !self.key_exchange_groups.iter().any(|g| g == "secp384r1"),
            "secp384r1 is explicitly disabled but is present in key_exchange_groups"
        );
        ensure!(
            self.key_exchange_groups.is_empty()
                || self.key_exchange_groups.iter().any(|g| g != "secp384r1")
                || self.p384_enabled(),
            "no classical TLS key exchange groups remain enabled"
        );
        ensure!(
            self.cipher_suites.len() <= 16,
            "at most 16 TLS cipher suites may be selected"
        );
        let available = cipher_suite_names_for(self.post_quantum);
        let mut seen = HashSet::new();
        for suite in &self.cipher_suites {
            ensure!(
                suite.len() <= 96 && available.iter().any(|name| name == suite),
                "unknown TLS cipher suite: {suite}"
            );
            ensure!(seen.insert(suite), "duplicate TLS cipher suite: {suite}");
        }
        let effective = if self.cipher_suites.is_empty() {
            available
        } else {
            self.cipher_suites.clone()
        };
        ensure!(
            !self.tls13 || effective.iter().any(|suite| suite.starts_with("TLS13_")),
            "TLS 1.3 is enabled but no TLS 1.3 cipher suite is selected"
        );
        ensure!(
            !self.tls12 || effective.iter().any(|suite| !suite.starts_with("TLS13_")),
            "TLS 1.2 is enabled but no TLS 1.2 cipher suite is selected"
        );
        Ok(())
    }
    pub fn effective_cipher_suites(&self) -> Vec<String> {
        let selected = if self.cipher_suites.is_empty() {
            cipher_suite_names_for(self.post_quantum)
        } else {
            self.cipher_suites.clone()
        };
        selected
            .into_iter()
            .filter(|suite| {
                (self.tls13 && suite.starts_with("TLS13_"))
                    || (self.tls12 && !suite.starts_with("TLS13_"))
            })
            .collect()
    }
    pub fn allows_http3(&self) -> bool {
        self.tls13
            && (self.cipher_suites.is_empty()
                || self
                    .cipher_suites
                    .iter()
                    .any(|suite| suite.starts_with("TLS13_")))
    }
    pub fn validate_narrower_than(&self, global: &Self) -> Result<()> {
        self.validate()?;
        global.validate()?;
        ensure!(
            self.secp384r1 != Some(true) || global.p384_enabled(),
            "per-vhost secp384r1 cannot be enabled when disabled globally"
        );
        for name in &self.key_exchange_groups {
            ensure!(
                (name != "secp384r1" || global.p384_enabled())
                    && (global.key_exchange_groups.is_empty() || global.key_exchange_groups.contains(name)),
                "per-vhost TLS key exchange group is not allowed globally: {name}"
            );
        }
        if !global.key_exchange_groups.is_empty() {
            let derived = self.with_inherited_p384(global);
            ensure!(
                derived.key_exchange_groups.iter().any(|name| name != "secp384r1" || derived.p384_enabled()),
                "vhost TLS key exchange selection removes all globally allowed classical groups"
            );
        }
        ensure!(
            !self.post_quantum || global.post_quantum,
            "per-vhost post-quantum key exchange must be enabled globally"
        );
        ensure!(
            !self.early_data || global.early_data,
            "per-vhost TLS early data (0-RTT) must be enabled globally"
        );
        ensure!(
            !self.tls12 || global.tls12,
            "per-vhost TLS policy cannot enable TLS 1.2 when it is disabled globally"
        );
        ensure!(
            !self.tls13 || global.tls13,
            "per-vhost TLS policy cannot enable TLS 1.3 when it is disabled globally"
        );
        if !global.cipher_suites.is_empty() {
            ensure!(
                !self.cipher_suites.is_empty(),
                "per-vhost TLS policy must select from the globally allowed cipher suites"
            );
            for suite in &self.cipher_suites {
                ensure!(
                    global.cipher_suites.iter().any(|allowed| allowed == suite),
                    "per-vhost TLS cipher suite is not allowed globally: {suite}"
                );
            }
        }
        Ok(())
    }
}

#[allow(deprecated)]
pub fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn base_provider(post_quantum: bool) -> rustls::crypto::CryptoProvider {
    if !post_quantum {
        return ring_provider();
    }
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    let hybrid = rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768;
    provider
        .kx_groups
        .retain(|group| group.name() != hybrid.name());
    provider.kx_groups.insert(0, hybrid);
    provider
}

/// Keep P-384 first among classical groups when permitted. When a classical
/// allowlist is configured, remove other groups from the actual rustls provider.
/// The separate PQC switch retains the hybrid X25519MLKEM768 in first place.
fn configure_groups(provider: &mut rustls::crypto::CryptoProvider, policy: &ProtocolPolicy) {
    let p384 = rustls::NamedGroup::secp384r1;
    provider.kx_groups.retain(|group| {
        let name = group.name();
        if name == p384 && !policy.p384_enabled() {
            return false;
        }
        policy.key_exchange_groups.is_empty()
            || (name == rustls::NamedGroup::X25519MLKEM768 && policy.post_quantum)
            || policy
                .key_exchange_groups
                .iter()
                .any(|allowed| allowed == &format!("{name:?}"))
    });
    if let Some(position) = provider.kx_groups.iter().position(|group| group.name() == p384) {
        let group = provider.kx_groups.remove(position);
        provider.kx_groups.insert(if policy.post_quantum { 1 } else { 0 }, group);
    }
}

pub(crate) fn quic_initial_suite(post_quantum: bool) -> Option<rustls::SupportedCipherSuite> {
    base_provider(post_quantum)
        .cipher_suites
        .into_iter()
        .find(|suite| suite.suite() == rustls::CipherSuite::TLS13_AES_128_GCM_SHA256)
}

pub fn cipher_suite_names() -> Vec<String> {
    base_provider(false)
        .cipher_suites
        .iter()
        .map(|suite| format!("{:?}", suite.suite()))
        .collect()
}

pub fn cipher_suite_names_for(post_quantum: bool) -> Vec<String> {
    if !post_quantum {
        return cipher_suite_names();
    }
    base_provider(post_quantum)
        .cipher_suites
        .iter()
        .map(|suite| format!("{:?}", suite.suite()))
        .collect()
}

impl ProtocolPolicy {
    pub fn key_exchange_groups(&self) -> Vec<String> {
        let mut provider = base_provider(self.post_quantum);
        configure_groups(&mut provider, self);
        provider.kx_groups.iter()
            .map(|group| format!("{:?}", group.name()))
            .collect()
    }
}

pub(crate) fn provider_for(policy: &ProtocolPolicy) -> Result<rustls::crypto::CryptoProvider> {
    policy.validate()?;
    let mut provider = base_provider(policy.post_quantum);
    configure_groups(&mut provider, policy);
    if !policy.cipher_suites.is_empty() {
        provider.cipher_suites.retain(|suite| {
            let name = format!("{:?}", suite.suite());
            policy
                .cipher_suites
                .iter()
                .any(|selected| selected == &name)
        });
    }
    ensure!(
        !provider.cipher_suites.is_empty(),
        "TLS cipher selection is empty"
    );
    Ok(provider)
}

fn protocol_versions(policy: &ProtocolPolicy) -> Vec<&'static rustls::SupportedProtocolVersion> {
    let mut versions = Vec::new();
    if policy.tls13 {
        versions.push(&rustls::version::TLS13);
    }
    if policy.tls12 {
        versions.push(&rustls::version::TLS12);
    }
    versions
}

fn server_config(
    resolver: Arc<dyn ResolvesServerCert>,
    policy: &ProtocolPolicy,
    http2: bool,
) -> Result<Arc<ServerConfig>> {
    let provider = provider_for(policy)?;
    let versions = protocol_versions(policy);
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&versions)?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    config.alpn_protocols = if http2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    if policy.early_data && policy.tls13 {
        config.max_early_data_size = early::MAX_EARLY_DATA;
        config.send_half_rtt_data = true;
    } else {
        config.max_early_data_size = 0;
    }
    Ok(Arc::new(config))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcmeCertificateKeyType {
    EcdsaP256,
    EcdsaP384,
    #[serde(rename = "rsa_2048")]
    Rsa2048,
}
impl AcmeCertificateKeyType {
    pub fn public_key_algorithm(self) -> &'static str {
        match self {
            Self::EcdsaP256 => "ECDSA P-256",
            Self::EcdsaP384 => "ECDSA P-384",
            Self::Rsa2048 => "RSA 2048",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issuer {
    pub provider: String,
    pub environment: String,
    #[serde(default = "renew_by_default")]
    pub auto_renew: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_key_type: Option<AcmeCertificateKeyType>,
}
fn renew_by_default() -> bool {
    true
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Certificate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<Issuer>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covered_hosts: Vec<String>,
    pub hosts: Vec<String>,
    pub cert_file: String,
    pub key_file: String,
}
#[derive(Debug)]
struct Resolver {
    names: HashMap<String, Arc<CertifiedKey>>,
    covered: HashMap<String, Arc<CertifiedKey>>,
    fallback: Arc<CertifiedKey>,
}
fn single_label_wildcard(host: &str) -> Option<String> {
    let (first, rest) = host.split_once('.')?;
    (!first.is_empty() && rest.contains('.')).then(|| format!("*.{rest}"))
}
fn lookup(map: &HashMap<String, Arc<CertifiedKey>>, host: &str) -> Option<Arc<CertifiedKey>> {
    map.get(host)
        .or_else(|| single_label_wildcard(host).and_then(|wildcard| map.get(&wildcard)))
        .cloned()
}
pub fn sni_certificate_id(certificates: &[Certificate], server_name: &str) -> Option<String> {
    let host = normalize_host(server_name).ok()?;
    let candidates = |exact: bool| {
        let mut best: Option<(usize, &str)> = None;
        for certificate in certificates {
            let mut names: Vec<String> = certificate
                .hosts
                .iter()
                .chain(if exact {
                    [].iter()
                } else {
                    certificate.covered_hosts.iter()
                })
                .filter_map(|name| normalize_host_pattern(name).ok())
                .collect();
            names.sort();
            names.dedup();
            let wildcard = single_label_wildcard(&host);
            if !names
                .iter()
                .any(|name| *name == host || Some(name) == wildcard.as_ref())
            {
                continue;
            }
            let size = if exact { 0 } else { names.len() };
            if best.is_none_or(|(current, _)| size < current) {
                best = Some((size, certificate.id.as_str()));
            }
        }
        best.map(|(_, id)| id.to_owned())
    };
    candidates(true).or_else(|| candidates(false))
}
impl Resolver {
    fn named(&self, server_name: &str) -> Option<Arc<CertifiedKey>> {
        let host = normalize_host(server_name).ok()?;
        lookup(&self.names, &host).or_else(|| lookup(&self.covered, &host))
    }
}
impl ResolvesServerCert for Resolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        hello
            .server_name()
            .and_then(|name| self.named(name))
            .or_else(|| Some(self.fallback.clone()))
    }
}
pub fn validate_certificate_removals(
    previous: &crate::config::Config,
    next: &crate::config::Config,
) -> Result<()> {
    let next_ids: HashSet<&str> = next
        .tls
        .certificates
        .iter()
        .map(|certificate| certificate.id.as_str())
        .collect();
    for certificate in &previous.tls.certificates {
        if next_ids.contains(certificate.id.as_str()) {
            continue;
        }
        let id = certificate.id.as_str();
        let mut owners = Vec::new();
        if previous.tls.default_certificate.as_deref() == Some(id) {
            owners.push("default TLS certificate".to_owned());
        }
        if previous.administration.certificate_id.as_deref() == Some(id) {
            owners.push("administration panel".to_owned());
        }
        owners.extend(
            previous
                .vhosts
                .iter()
                .filter(|host| host.certificate_id.as_deref() == Some(id))
                .map(|host| format!("vhost {}", host.id)),
        );
        owners.extend(
            previous
                .redirects
                .iter()
                .filter(|host| host.certificate_id.as_deref() == Some(id))
                .map(|host| format!("redirect {}", host.id)),
        );
        owners.extend(
            previous
                .not_found_hosts
                .iter()
                .filter(|host| host.certificate_id.as_deref() == Some(id))
                .map(|host| format!("404 host {}", host.id)),
        );
        owners.extend(
            previous
                .docker_agents
                .agents
                .iter()
                .filter(|agent| agent.uses_certificate(id))
                .map(|agent| format!("Docker agent {}", agent.id)),
        );
        ensure!(owners.is_empty(), "certificate {id} is still assigned to {}; unassign it and save before removing the certificate", owners.join(", "));
    }
    Ok(())
}

pub fn safe_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 96
            && !name.contains("..")
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')),
        "certificate filenames must be simple relative filenames, not paths"
    );
    Ok(())
}

fn der_tlv<'a>(input: &'a [u8], offset: &mut usize) -> Result<(u8, &'a [u8])> {
    ensure!(*offset < input.len(), "truncated DER object");
    let tag = input[*offset];
    *offset += 1;
    ensure!(*offset < input.len(), "truncated DER length");
    let first = input[*offset];
    *offset += 1;
    let length = if first & 0x80 == 0 {
        first as usize
    } else {
        let count = (first & 0x7f) as usize;
        ensure!(count > 0 && count <= 4, "unsupported DER length");
        ensure!(*offset + count <= input.len(), "truncated DER length");
        let mut length = 0usize;
        for byte in &input[*offset..*offset + count] {
            length = length
                .checked_mul(256)
                .and_then(|value| value.checked_add(*byte as usize))
                .context("DER length overflow")?;
        }
        *offset += count;
        length
    };
    let end = (*offset)
        .checked_add(length)
        .context("DER length overflow")?;
    ensure!(end <= input.len(), "truncated DER value");
    let value = &input[*offset..end];
    *offset = end;
    Ok((tag, value))
}
