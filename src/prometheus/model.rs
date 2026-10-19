use crate::{runtime::App, server::PeerAddr};
use anyhow::{ensure, Context, Result};
use axum::{
    extract::{Request, State},
    response::{IntoResponse, Response},
    Router,
};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write,
    net::SocketAddr,
    sync::{atomic::Ordering, Arc},
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub listen: SocketAddr,
    pub path: String,
    pub allowed_cidrs: Vec<String>,
    /// Only a variable NAME is persisted; its value is never in config/API.
    pub bearer_token_env: Option<String>,
    /// Allow clients already matched by `allowed_cidrs` to scrape without a bearer token.
    /// Intended only for private/trusted monitoring networks.
    pub allow_trusted_network_without_token: bool,
    pub include_system: bool,
    pub include_vhosts: bool,
    pub include_traffic: bool,
    pub include_backends: bool,
    pub include_docker_vhosts: bool,
    pub include_cache_domains: bool,
    pub include_streams: bool,
    pub include_logging: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: "127.0.0.1:9191".parse().expect("static socket"),
            path: "/metrics".into(),
            allowed_cidrs: vec!["127.0.0.0/8".into(), "::1/128".into()],
            bearer_token_env: None,
            allow_trusted_network_without_token: false,
            include_system: true,
            include_vhosts: true,
            include_traffic: true,
            include_backends: true,
            include_docker_vhosts: true,
            include_cache_domains: true,
            include_streams: true,
            include_logging: true,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.listen.port() > 0 && !self.listen.ip().is_multicast(),
            "metrics: listen needs a unicast/loopback IP and nonzero port"
        );
        ensure!(
            self.path.starts_with('/')
                && self.path.len() <= 128
                && !self.path.contains("//")
                && !self.path.contains("..")
                && self
                    .path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b)),
            "metrics: path must be a plain absolute HTTP path without a query"
        );
        ensure!(
            !self.allowed_cidrs.is_empty() && self.allowed_cidrs.len() <= 32,
            "metrics: specify 1..32 allowed client CIDRs"
        );
        for cidr in &self.allowed_cidrs {
            let network = cidr
                .parse::<ipnet::IpNet>()
                .context("metrics: invalid client CIDR")?;
            if self.allow_trusted_network_without_token {
                ensure!(
                    network.prefix_len() > 0,
                    "metrics: token-free trusted networks cannot use a /0 CIDR"
                );
            }
        }
        if let Some(name) = &self.bearer_token_env {
            ensure!(
                !name.is_empty()
                    && name.len() <= 128
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                    && !name.as_bytes()[0].is_ascii_digit(),
                "metrics: token environment variable must use A-Z, 0-9, underscore"
            );
        }
        // Runtime checks a generated credential (stored in SQLite) or the
        // legacy environment variable. Without either, scrapes fail closed.
        // Non-loopback HTTP still needs a private network/TLS tunnel.
        Ok(())
    }
    pub fn restart_differs(&self, other: &Self) -> bool {
        self.enabled != other.enabled
            || self.listen != other.listen
            || self.bearer_token_env != other.bearer_token_env
    }
    pub fn token(&self) -> Result<Option<Zeroizing<String>>> {
        let Some(name) = &self.bearer_token_env else {
            return Ok(None);
        };
        let value = Zeroizing::new(
            std::env::var(name).context("metrics: configured token variable is missing")?,
        );
        ensure!(
            value.len() >= 32 && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic()),
            "metrics: token must contain 32..4096 non-whitespace ASCII characters"
        );
        Ok(Some(value))
    }
}
struct Exporter {
    app: Arc<App>,
    token: Option<Zeroizing<String>>,
    slots: tokio::sync::Semaphore,
}
pub fn router(app: Arc<App>, token: Option<Zeroizing<String>>) -> Router {
    Router::new()
        .fallback(scrape)
        .with_state(Arc::new(Exporter {
            app,
            token,
            slots: tokio::sync::Semaphore::new(4),
        }))
}
async fn scrape(State(exporter): State<Arc<Exporter>>, request: Request) -> Response {
    let config = exporter.app.config.load_full();
    let settings = &config.envelope.config.prometheus;
    // JSON is a sibling of the configured path, with identical transport auth.
    let json_path = format!("{}.json", settings.path);
    let wants_json = request.uri().path() == json_path.as_str();
    let summary_path = format!("{}.summary.json", settings.path);
    let wants_summary = request.uri().path() == summary_path.as_str();
    // Revocation is immediate even when changing bind/credentials needs restart.
    if !settings.enabled
        || settings.restart_differs(&exporter.app.active_prometheus)
        || (request.uri().path() != settings.path && !wants_json && !wants_summary)
        || request.uri().query().is_some()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if request.method() != http::Method::GET {
        return (StatusCode::METHOD_NOT_ALLOWED, [("allow", "GET")]).into_response();
    }
    let allowed = request.extensions().get::<PeerAddr>().is_some_and(|peer| {
        let peer = crate::vhost::canonical_ip(peer.0.ip());
        settings
            .allowed_cidrs
            .iter()
            .filter_map(|v| v.parse::<ipnet::IpNet>().ok())
            .any(|cidr| cidr.contains(&peer))
    });
    if !allowed {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !settings.allow_trusted_network_without_token {
        let values: Vec<_> = request
            .headers()
            .get_all(http::header::AUTHORIZATION)
            .iter()
            .collect();
        let provided = if values.len() == 1 {
            values[0]
                .to_str()
                .ok()
                .and_then(|s| s.strip_prefix("Bearer "))
        } else {
            None
        };
        let generated = exporter.app.prometheus_token_hash.load_full();
        let valid = provided.is_some_and(|value| {
            if let Some(hash) = generated.as_deref() {
                crate::auth::equal_secret(&crate::auth::secret_hash(value), hash)
            } else {
                exporter
                    .token
                    .as_ref()
                    .is_some_and(|token| crate::auth::equal_secret(value, token))
            }
        });
        if !valid {
            return (
                StatusCode::UNAUTHORIZED,
                [
                    ("www-authenticate", "Bearer"),
                    ("cache-control", "no-store"),
                ],
            )
                .into_response();
        }
    }
    let Ok(_permit) = exporter.slots.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    if wants_json {
        json_response(&exporter.app)
    } else if wants_summary {
        summary_response(&exporter.app)
    } else {
        response(&exporter.app)
    }
}
pub fn response(app: &App) -> Response {
    (
        [
            ("content-type", "text/plain; version=0.0.4; charset=utf-8"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        render(app),
    )
        .into_response()
}
fn escaped(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('"', "\\\"")
}
fn labels(items: &[(&str, &str)]) -> String {
    items
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"", escaped(v)))
        .collect::<Vec<_>>()
        .join(",")
}
#[derive(Default)]
struct Families(BTreeMap<String, (&'static str, &'static str, Vec<String>)>);
impl Families {
    fn add(
        &mut self,
        name: &str,
        kind: &'static str,
        help: &'static str,
        labels: &str,
        value: impl std::fmt::Display,
    ) {
        let family = self
            .0
            .entry(name.into())
            .or_insert((kind, help, Vec::new()));
        family.2.push(if labels.is_empty() {
            format!("{name} {value}\n")
        } else {
            format!("{name}{{{labels}}} {value}\n")
        });
    }
    fn finish(self, out: &mut String) {
        for (name, (kind, help, samples)) in self.0 {
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
            for sample in samples {
                out.push_str(&sample);
            }
        }
    }
}

type DockerTargets<'a> =
    BTreeMap<String, (&'a crate::docker::Agent, &'a crate::docker::Assignment)>;

fn docker_targets(config: &crate::config::Config) -> DockerTargets<'_> {
    let mut targets = BTreeMap::new();
    for agent in &config.docker_agents.agents {
        for assignment in &agent.assignments {
            targets.insert(
                crate::docker::generated_id(&agent.id, &assignment.service_key),
                (agent, assignment),
            );
        }
    }
    targets
}
