use anyhow::{ensure, Context, Result};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub(crate) mod dynamic;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Allow,
    Deny,
}
fn deny() -> Action {
    Action::Deny
}
fn parse_network(value: &str) -> Result<IpNet> {
    if let Ok(network) = value.parse::<IpNet>() {
        return Ok(network);
    }
    let ip: IpAddr = value
        .parse()
        .context("ACL requires an IPv4/IPv6 address or CIDR")?;
    let prefix = if ip.is_ipv4() { 32 } else { 128 };
    format!("{ip}/{prefix}")
        .parse::<IpNet>()
        .context("ACL requires an IPv4/IPv6 address or CIDR")
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub network: String,
    pub action: Action,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acl {
    #[serde(default = "deny")]
    pub default: Action,
    #[serde(default)]
    pub rules: Vec<Rule>,
}
#[derive(Debug, Clone)]
pub struct CompiledAcl {
    default: Action,
    rules: Vec<(RuleMatch, Action)>,
}
#[derive(Debug, Clone)]
enum RuleMatch {
    Ip(IpNet),
    Dns(String),
}
impl Acl {
    pub fn compile(&self) -> Result<CompiledAcl> {
        ensure!(self.rules.len() <= 128, "ACL supports at most 128 rules");
        let mut rules = Vec::with_capacity(self.rules.len());
        for rule in &self.rules {
            ensure!(rule.network.len() <= 254, "ACL network is too long");
            let target = if let Ok(network) = parse_network(&rule.network) {
                if let IpNet::V6(net) = network {
                    ensure!(
                        net.addr().to_ipv4_mapped().is_none(),
                        "use IPv4 CIDR instead of IPv4-mapped IPv6 in ACL rules"
                    );
                }
                RuleMatch::Ip(network)
            } else {
                ensure!(
                    rule.action == Action::Allow,
                    "dynamic DNS ACL rules only support allow; use a static IP/CIDR for deny"
                );
                RuleMatch::Dns(dynamic::hostname(&rule.network)?)
            };
            rules.push((target, rule.action));
        }
        Ok(CompiledAcl {
            default: self.default,
            rules,
        })
    }
}
#[derive(Debug, Clone)]
pub struct ProfileAccess {
    pub acl: Option<CompiledAcl>,
    pub countries: crate::rate_limit::CountryAccess,
}

pub fn allows_profiles_with_country(
    profiles: &[ProfileAccess],
    peer: IpAddr,
    country: Option<&str>,
) -> bool {
    if profiles.len() <= 1 {
        return profiles.first().is_none_or(|profile| {
            allows_with_country(profile.acl.as_ref(), &profile.countries, peer, country)
        });
    }
    let mut explicit_allow = false;
    let mut defaults_allow = true;
    for profile in profiles {
        let ip_action = profile
            .acl
            .as_ref()
            .and_then(|acl| acl.explicit_action(peer));
        let country_listed = country.is_some_and(|code| {
            profile
                .countries
                .countries
                .iter()
                .any(|value| value.eq_ignore_ascii_case(code))
        });
        if ip_action == Some(Action::Deny)
            || (profile.countries.mode == crate::rate_limit::CountryMode::Block && country_listed)
        {
            return false;
        }
        explicit_allow |= ip_action == Some(Action::Allow)
            || (profile.countries.mode == crate::rate_limit::CountryMode::Allow && country_listed);
        defaults_allow &= profile.countries.mode != crate::rate_limit::CountryMode::Allow
            && profile
                .acl
                .as_ref()
                .is_none_or(|acl| acl.default == Action::Allow);
    }
    explicit_allow || defaults_allow
}

pub fn profile_ids<'a>(
    legacy: Option<&'a str>,
    ids: &'a [String],
) -> impl Iterator<Item = &'a str> {
    legacy.into_iter().chain(ids.iter().map(String::as_str))
}

pub fn validate_profile_ids(legacy: Option<&str>, ids: &[String]) -> Result<()> {
    ensure!(
        ids.len() + (if legacy.is_some() { 1 } else { 0 }) <= 8,
        "at most 8 ACL profiles may be assigned"
    );
    let mut seen = std::collections::HashSet::new();
    for id in profile_ids(legacy, ids) {
        ensure!(
            crate::config::valid_id(id) && seen.insert(id),
            "invalid or duplicate ACL profile id"
        );
    }
    Ok(())
}

impl CompiledAcl {
    fn explicit_action(&self, peer: IpAddr) -> Option<Action> {
        let peer = match peer {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(peer),
            _ => peer,
        };
        let mut allowed = false;
        for (network, action) in &self.rules {
            let matched = match network {
                RuleMatch::Ip(net) => net.contains(&peer),
                RuleMatch::Dns(host) => dynamic::matches(host, peer),
            };
            if matched {
                if *action == Action::Deny {
                    return Some(Action::Deny);
                }
                allowed = true;
            }
        }
        allowed.then_some(Action::Allow)
    }

    pub fn allows(&self, peer: IpAddr) -> bool {
        match self.explicit_action(peer) {
            Some(Action::Deny) => false,
            Some(Action::Allow) => true,
            None => self.default == Action::Allow,
        }
    }
}

/// Compile a bounded list of trusted client IP/CIDR entries used by
/// per-Vhost allowlists. Rejects `/0`, duplicates and oversized lists.
pub fn compile_trusted_networks(values: &[String], field: &str) -> Result<Vec<IpNet>> {
    ensure!(values.len() <= 32, "{field} allows at most 32 entries");
    let mut networks: Vec<IpNet> = Vec::with_capacity(values.len());
    for value in values {
        let value = value.trim();
        ensure!(
            !value.is_empty() && value.len() <= 64,
            "{field} entries must be 1..64 characters"
        );
        let network = parse_network(value)
            .with_context(|| format!("{field}: invalid IP/CIDR {value:?}"))?
            .trunc();
        ensure!(
            network.prefix_len() > 0,
            "{field} cannot trust the entire Internet"
        );
        ensure!(
            !networks.contains(&network),
            "{field}: duplicate IP/CIDR {value:?}"
        );
        networks.push(network);
    }
    Ok(networks)
}

/// True when the canonical client address is inside one of `networks`.
pub fn trusted_network_matches(networks: &[IpNet], client: IpAddr) -> bool {
    if networks.is_empty() {
        return false;
    }
    let client = crate::vhost::canonical_ip(client);
    networks.iter().any(|network| network.contains(&client))
}

pub fn allows_with_country(
    acl: Option<&CompiledAcl>,
    countries: &crate::rate_limit::CountryAccess,
    peer: IpAddr,
    country: Option<&str>,
) -> bool {
    let ip_action = acl.and_then(|value| value.explicit_action(peer));
    if ip_action == Some(Action::Deny) {
        return false;
    }
    let country_listed = country.is_some_and(|code| {
        countries
            .countries
            .iter()
            .any(|item| item.eq_ignore_ascii_case(code))
    });
    match countries.mode {
        crate::rate_limit::CountryMode::Off => {
            ip_action == Some(Action::Allow)
                || acl.is_none_or(|value| value.default == Action::Allow)
        }
        crate::rate_limit::CountryMode::Block => {
            !country_listed
                && (ip_action == Some(Action::Allow)
                    || acl.is_none_or(|value| value.default == Action::Allow))
        }
        crate::rate_limit::CountryMode::Allow => ip_action == Some(Action::Allow) || country_listed,
    }
}
pub fn validate_decoded_routing_path(path: &str) -> Result<()> {
    ensure!(
        path.starts_with('/') && path.len() <= 8192,
        "invalid path length or form"
    );
    ensure!(
        !path
            .bytes()
            .any(|b| b < 32 || b == 127 || matches!(b, b'\\' | b'%' | b'?' | b'#' | b';')),
        "invalid decoded path character"
    );
    ensure!(
        !path.split('/').any(|part| part == "." || part == ".."),
        "ambiguous path segments"
    );
    Ok(())
}

pub fn routing_path_view(raw: &str) -> Result<std::borrow::Cow<'_, str>> {
    ensure!(
        raw.starts_with('/') && raw.len() <= 8192,
        "invalid path length or form"
    );
    let bytes = raw.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'%' || (byte == b'/' && index > 0 && bytes[index - 1] == b'/') {
            return routing_path(raw).map(std::borrow::Cow::Owned);
        }
        ensure!(
            byte > 32 && byte != 127 && !matches!(byte, b'\\' | b'?' | b'#' | b';'),
            "invalid path character"
        );
    }
    ensure!(
        !raw.split('/')
            .any(|segment| segment == "." || segment == ".."),
        "ambiguous path segments"
    );
    Ok(std::borrow::Cow::Borrowed(raw))
}

pub fn routing_path(raw: &str) -> Result<String> {
    ensure!(
        raw.starts_with('/') && raw.len() <= 8192,
        "invalid path length or form"
    );
    let mut out = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let b = bytes[index];
        if b == b'%' {
            ensure!(index + 2 < bytes.len(), "truncated path escape");
            let digit = |value: u8| (value as char).to_digit(16).map(|v| v as u8);
            let high = digit(bytes[index + 1]).context("invalid path escape")?;
            let low = digit(bytes[index + 2]).context("invalid path escape")?;
            let decoded = (high << 4) | low;
            if decoded == b'/' {
                if out.last().copied() != Some(b'/') {
                    out.push(b'/');
                }
            } else {
                ensure!(
                    decoded >= 32
                        && decoded != 127
                        && !matches!(decoded, b'\\' | b'%' | b'?' | b'#' | b';'),
                    "ambiguous encoded path character"
                );
                out.push(decoded);
            }
            index += 3;
        } else {
            ensure!(
                b > 32 && b != 127 && !matches!(b, b'\\' | b'?' | b'#' | b';'),
                "invalid path character"
            );
            if b != b'/' || out.last().copied() != Some(b'/') {
                out.push(b);
            }
            index += 1;
        }
    }
    let path = String::from_utf8(out).context("invalid path UTF-8")?;
    ensure!(
        !path.split('/').any(|part| part == "." || part == ".."),
        "ambiguous path segments"
    );
    Ok(path)
}
#[cfg(test)]
include!("acl/tests.rs");
