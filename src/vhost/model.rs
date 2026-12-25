use crate::{
    acl::Acl,
    config::{Backend, Config, UpstreamProtocol, ValidationPolicy},
    headers::HeaderRules,
    security::SecurityHeaders,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
fn yes() -> bool {
    true
}
fn root() -> String {
    "/".into()
}
fn weight() -> u16 {
    1
}
pub const DEFAULT_PROXY_CONNECT_TIMEOUT_SECONDS: u64 = 10;
pub const DEFAULT_PROXY_RESPONSE_HEADER_TIMEOUT_SECONDS: u64 = 120;
pub const DEFAULT_PROXY_READ_TIMEOUT_SECONDS: u64 = 60;
pub const DEFAULT_PROXY_SEND_TIMEOUT_SECONDS: u64 = 60;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyTimeouts {
    pub connect_timeout_seconds: Option<u64>,
    pub response_header_timeout_seconds: Option<u64>,
    pub read_timeout_seconds: Option<u64>,
    pub send_timeout_seconds: Option<u64>,
}
impl Default for ProxyTimeouts {
    fn default() -> Self {
        Self {
            connect_timeout_seconds: Some(DEFAULT_PROXY_CONNECT_TIMEOUT_SECONDS),
            response_header_timeout_seconds: Some(DEFAULT_PROXY_RESPONSE_HEADER_TIMEOUT_SECONDS),
            read_timeout_seconds: Some(DEFAULT_PROXY_READ_TIMEOUT_SECONDS),
            send_timeout_seconds: Some(DEFAULT_PROXY_SEND_TIMEOUT_SECONDS),
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TimingHeaderNames {
    #[default]
    Standard,
    Cdn,
    Legacy,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MethodPolicyMode {
    #[default]
    Off,
    Allow,
    Block,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct MethodPolicy {
    pub mode: MethodPolicyMode,
    pub methods: Vec<String>,
}
impl MethodPolicy {
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            self.methods.len() <= 32,
            "method policy allows at most 32 methods"
        );
        let mut seen = std::collections::HashSet::new();
        for method in &mut self.methods {
            *method = method.trim().to_ascii_uppercase();
            ensure!(
                !method.is_empty() && method.len() <= 32 && method.parse::<http::Method>().is_ok(),
                "invalid HTTP method in method policy"
            );
            ensure!(
                seen.insert(method.clone()),
                "duplicate HTTP method in method policy"
            );
        }
        ensure!(
            self.mode == MethodPolicyMode::Off || !self.methods.is_empty(),
            "method allow/block policy requires at least one method"
        );
        Ok(())
    }
    pub fn allows(&self, method: &http::Method) -> bool {
        let listed = self
            .methods
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(method.as_str()));
        match self.mode {
            MethodPolicyMode::Off => true,
            MethodPolicyMode::Allow => listed,
            MethodPolicyMode::Block => !listed,
        }
    }
    pub fn allow_header(&self) -> Option<http::HeaderValue> {
        (self.mode == MethodPolicyMode::Allow)
            .then(|| crate::headers::header_value(&self.methods.join(", ")).ok())
            .flatten()
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ContentTypePolicy {
    pub enabled: bool,
    pub blocked: Vec<String>,
}

fn mime_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 127
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'+-.^_`|~".contains(&byte))
}

impl ContentTypePolicy {
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            self.blocked.len() <= 64,
            "Content-Type policy allows at most 64 blocked media types"
        );
        let mut seen = std::collections::HashSet::new();
        for value in &mut self.blocked {
            *value = value.trim().to_ascii_lowercase();
            let Some((kind, subtype)) = value.split_once('/') else {
                anyhow::bail!("invalid blocked Content-Type: expected type/subtype");
            };
            ensure!(
                mime_token(kind) && (subtype == "*" || mime_token(subtype)) && value.len() <= 255,
                "invalid blocked Content-Type: use type/subtype or type/* without parameters"
            );
            ensure!(
                seen.insert(value.clone()),
                "duplicate blocked Content-Type in policy"
            );
        }
        ensure!(
            !self.enabled || !self.blocked.is_empty(),
            "enabled Content-Type policy requires at least one blocked media type"
        );
        Ok(())
    }

    pub fn blocks(&self, headers: &http::HeaderMap) -> bool {
        if !self.enabled {
            return false;
        }
        let mut values = headers.get_all(http::header::CONTENT_TYPE).iter();
        let Some(raw) = values.next() else {
            return false;
        };
        if values.next().is_some() {
            return true;
        }
        let Ok(raw) = raw.to_str() else {
            return true;
        };
        let mut quoted = false;
        let mut escaped = false;
        for byte in raw.bytes() {
            if escaped {
                escaped = false;
            } else if quoted && byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = !quoted;
            } else if byte == b',' && !quoted {
                return true;
            }
        }
        if quoted || escaped {
            return true;
        }
        let media_type = raw.split(';').next().unwrap_or("").trim();
        let Some((kind, subtype)) = media_type.split_once('/') else {
            return true;
        };
        if !mime_token(kind) || !mime_token(subtype) {
            return true;
        }
        self.blocked.iter().any(|blocked| {
            if let Some(prefix) = blocked.strip_suffix("/*") {
                kind.eq_ignore_ascii_case(prefix)
            } else {
                media_type.eq_ignore_ascii_case(blocked)
            }
        })
    }
}

impl ProxyTimeouts {
    pub fn validate(&self) -> Result<()> {
        for (name, value, max) in [
            ("proxy connect timeout", self.connect_timeout_seconds, 300),
            (
                "proxy response-header timeout",
                self.response_header_timeout_seconds,
                86_400,
            ),
            ("proxy read timeout", self.read_timeout_seconds, 86_400),
            ("proxy send timeout", self.send_timeout_seconds, 86_400),
        ] {
            if let Some(value) = value {
                ensure!(
                    (1..=max).contains(&value),
                    "{name} must be 1..={max} seconds"
                );
            }
        }
        Ok(())
    }
    pub fn connect_timeout(&self) -> Option<std::time::Duration> {
        self.connect_timeout_seconds
            .map(std::time::Duration::from_secs)
    }
    pub fn response_header_timeout(&self) -> Option<std::time::Duration> {
        self.response_header_timeout_seconds
            .map(std::time::Duration::from_secs)
    }
    pub fn read_timeout(&self) -> Option<std::time::Duration> {
        self.read_timeout_seconds
            .map(std::time::Duration::from_secs)
    }
    pub fn send_timeout(&self) -> Option<std::time::Duration> {
        self.send_timeout_seconds
            .map(std::time::Duration::from_secs)
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum PathMatch {
    #[default]
    Prefix,
    PrefixPriority,
    Exact,
    Regex,
    RegexInsensitive,
    Any,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RewriteMode {
    #[default]
    Preserve,
    StripPrefix,
    ReplacePrefix,
    Regex,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct PathRewrite {
    pub mode: RewriteMode,
    pub value: String,
}
fn response_status() -> u16 {
    200
}
fn response_content_type() -> String {
    "text/plain; charset=utf-8".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocationResponse {
    #[serde(default = "response_status")]
    pub status: u16,
    #[serde(default = "response_content_type")]
    pub content_type: String,
    #[serde(default)]
    pub body: String,
}
impl Default for LocationResponse {
    fn default() -> Self {
        Self {
            status: response_status(),
            content_type: response_content_type(),
            body: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    #[default]
    ReverseProxy,
    WebServer {
        web_service_id: String,
    },
}
impl Source {
    pub fn is_reverse_proxy(&self) -> bool {
        matches!(self, Self::ReverseProxy)
    }

    pub fn validate(&self) -> Result<()> {
        if let Self::WebServer { web_service_id } = self {
            ensure!(
                crate::config::valid_id(web_service_id),
                "invalid Web Service reference"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vhost {
    #[serde(default = "yes")]
    pub websockets: bool,
    #[serde(default)]
    pub websocket_legacy_support: bool,
    #[serde(default)]
    pub websocket_rfc8441: bool,
    #[serde(default)]
    pub websocket_rfc9220: bool,
    #[serde(default = "yes")]
    pub http2_enabled: bool,
    #[serde(default = "yes")]
    pub http3_enabled: bool,
    #[serde(default)]
    pub cloudflare_client_ip: bool,
    #[serde(default)]
    pub timing_headers: bool,
    #[serde(default)]
    pub timing_header_names: TimingHeaderNames,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timing_allow_origin: Vec<String>,
    #[serde(default)]
    pub backend_header: bool,
    #[serde(default)]
    pub backend_timing_header: bool,
    #[serde(default)]
    pub rate_limit: crate::rate_limit::Settings,
    #[serde(default)]
    pub method_policy: MethodPolicy,
    #[serde(default)]
    pub content_type_policy: ContentTypePolicy,
    #[serde(default)]
    pub basic_auth: crate::basic_auth::Settings,
    pub id: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub force_ssl: bool,
    #[serde(default)]
    pub www_redirect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub www_redirect_target: Option<String>,
    #[serde(default = "yes")]
    pub forward_client_ip: bool,
    pub frontend: Frontend,
    #[serde(default)]
    pub server_header: Option<crate::settings::ServerHeader>,
    #[serde(default)]
    pub diagnostic_headers: Option<crate::settings::DiagnosticHeaders>,
    #[serde(default)]
    pub tinyauth: crate::tinyauth::Settings,
    #[serde(default)]
    pub authelia: crate::authelia::Settings,
    #[serde(default)]
    pub authentik: crate::authentik::Settings,
    #[serde(default)]
    pub oidc: crate::oidc::Settings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authentication: Option<crate::auth_provider::Choice>,
    #[serde(default)]
    pub certificate_id: Option<String>,
    #[serde(default)]
    pub allow_certificate_mismatch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_policy: Option<crate::tls::ProtocolPolicy>,
    #[serde(default)]
    pub compression: crate::compression::Overrides,
    #[serde(default)]
    pub cache: crate::cache::Overrides,
    #[serde(default)]
    pub transform: crate::transform::Overrides,
    #[serde(default)]
    pub pages: crate::pages::VhostPages,
    #[serde(default)]
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_fallback: Option<ErrorFallback>,
    #[serde(default)]
    pub backends: Vec<PoolMember>,
    #[serde(default)]
    pub load_balancing: crate::balance::Settings,
    #[serde(default)]
    pub routes: Vec<PathRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acl_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acl_profile_ids: Vec<String>,
    #[serde(default)]
    pub acl: Option<Acl>,
    #[serde(default)]
    pub headers: HeaderRules,
    #[serde(default, skip_serializing_if = "crate::policy::Settings::is_empty")]
    pub policy: crate::policy::Settings,
    #[serde(default)]
    pub security_headers: SecurityHeaders,
    #[serde(default)]
    pub user_agent_blocking: crate::user_agent::Policy,
    #[serde(default)]
    pub proxy_timeouts: ProxyTimeouts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub security_bypass_cidrs: Vec<String>,
    #[serde(skip)]
    pub(crate) transient_unavailable: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frontend {
    pub hosts: Vec<String>,
    pub listener_ids: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Listener {
    pub address: SocketAddr,
    pub tls: bool,
    pub http2: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http2_settings: Option<crate::settings::Http2Connections>,
    #[serde(default)]
    pub h2c: bool,
    /// Every connection starts with a PROXY protocol header from a trusted sender.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proxy_protocol: bool,
    pub http3: Option<crate::http3::Settings>,
}
impl<'de> Deserialize<'de> for Listener {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(Default)]
        enum H3 {
            #[default]
            Auto,
            Explicit(Option<crate::http3::Settings>),
        }
        impl<'de> Deserialize<'de> for H3 {
            fn deserialize<D: serde::Deserializer<'de>>(
                d: D,
            ) -> std::result::Result<Self, D::Error> {
                Option::<crate::http3::Settings>::deserialize(d).map(H3::Explicit)
            }
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            address: SocketAddr,
            #[serde(default)]
            tls: bool,
            #[serde(default = "yes")]
            http2: bool,
            #[serde(default)]
            http2_settings: Option<crate::settings::Http2Connections>,
            #[serde(default)]
            h2c: bool,
            #[serde(default)]
            proxy_protocol: bool,
            #[serde(default)]
            http3: H3,
        }
        let w = Wire::deserialize(deserializer)?;
        let http3 = match w.http3 {
            H3::Auto => (w.tls && !w.proxy_protocol).then(crate::http3::Settings::default),
            H3::Explicit(v) => v,
        };
        Ok(Self {
            address: w.address,
            tls: w.tls,
            http2: w.http2,
            http2_settings: w.http2_settings,
            h2c: w.h2c,
            proxy_protocol: w.proxy_protocol,
            http3,
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolMember {
    pub id: String,
    pub url: String,
    #[serde(default = "weight")]
    pub weight: u16,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "yes")]
    pub pool_eligible: bool,
    #[serde(default)]
    pub backup: bool,
    #[serde(default)]
    pub drain: bool,
    #[serde(default = "yes")]
    pub health_check_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_check: Option<crate::balance::HealthCheck>,
    #[serde(default)]
    pub allow_private: bool,
    #[serde(default)]
    pub accept_local_listener_risk: bool,
    #[serde(default = "yes")]
    pub preserve_host: bool,
    #[serde(default)]
    pub protocol: UpstreamProtocol,
    #[serde(default)]
    pub address_allowlist: Vec<String>,
    #[serde(default)]
    pub tls_ca_pem: Option<String>,
    #[serde(default)]
    pub tls_server_name: Option<String>,
    #[serde(default)]
    pub tls_verify: bool,
    /// Send the client address in a PROXY protocol header on every backend connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_protocol: Option<crate::proxy_protocol::Version>,
    #[serde(default)]
    pub max_concurrent_requests: u32,
    #[serde(default)]
    pub queue_timeout_ms: u64,
}
impl PoolMember {
    pub fn backend(&self) -> Backend {
        Backend {
            id: self.id.clone(),
            url: self.url.clone(),
            protocol: self.protocol,
            allow_private: self.allow_private,
            accept_local_listener_risk: self.accept_local_listener_risk,
            preserve_host: self.preserve_host,
            address_allowlist: self.address_allowlist.clone(),
            tls_ca_pem: self.tls_ca_pem.clone(),
            tls_server_name: self.tls_server_name.clone(),
            tls_verify: self.tls_verify,
            proxy_protocol: self.proxy_protocol,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRoute {
    #[serde(default)]
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backend_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_balancing: Option<crate::balance::RouteBalancing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<RouteCondition>,
    pub id: String,
    #[serde(default)]
    pub internal: bool,
    #[serde(default = "root")]
    pub path_prefix: String,
    #[serde(default)]
    pub match_type: PathMatch,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub cache: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acl_profile_id: Option<String>,
    #[serde(default)]
    pub acl: Option<Acl>,
    #[serde(default)]
    pub country_access: crate::rate_limit::CountryAccess,
    #[serde(default)]
    pub method_policy: MethodPolicy,
    /// Request rate limit applied to this location in addition to the Vhost and global limits.
    #[serde(default, skip_serializing_if = "crate::rate_limit::Settings::is_default")]
    pub rate_limit: crate::rate_limit::Settings,
    #[serde(default)]
    pub headers: HeaderRules,
    #[serde(default, skip_serializing_if = "crate::policy::Settings::is_empty")]
    pub policy: crate::policy::Settings,
    #[serde(default)]
    pub rewrite: PathRewrite,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<LocationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<LocationRedirect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_fallback: Option<ErrorFallback>,
}
