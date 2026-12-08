#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessAcmeSettings {
    pub domains: Vec<HeadlessNames>,
    pub auto: bool,
    pub email: Option<String>,
    pub agree_tos: bool,
    pub staging: bool,
    pub provider: Option<String>,
    pub certificate_key_type: Option<crate::tls::AcmeCertificateKeyType>,
    pub dns_credentials: Option<std::path::PathBuf>,
    pub propagation_seconds: Option<u64>,
    pub renew_days: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(untagged)]
pub enum HeadlessNames {
    List(Vec<String>),
    Text(String),
}

impl HeadlessNames {
    fn parse(&self) -> anyhow::Result<Vec<String>> {
        match self {
            Self::Text(text) => parse_headless_acme_names(text),
            Self::List(names) => parse_headless_acme_names(&names.join(",")),
        }
    }
}

impl HeadlessAcmeSettings {
    pub fn requested(&self) -> bool {
        !self.domains.is_empty() || self.auto
    }

    fn merge(primary: &Self, secondary: &Self) -> Self {
        let mut domains = primary.domains.clone();
        domains.extend(secondary.domains.iter().cloned());
        Self {
            domains,
            auto: primary.auto || secondary.auto,
            email: primary.email.clone().or_else(|| secondary.email.clone()),
            agree_tos: primary.agree_tos || secondary.agree_tos,
            staging: primary.staging || secondary.staging,
            provider: primary
                .provider
                .clone()
                .or_else(|| secondary.provider.clone()),
            certificate_key_type: primary
                .certificate_key_type
                .or(secondary.certificate_key_type),
            dns_credentials: primary
                .dns_credentials
                .clone()
                .or_else(|| secondary.dns_credentials.clone()),
            propagation_seconds: primary
                .propagation_seconds
                .or(secondary.propagation_seconds),
            renew_days: primary.renew_days.or(secondary.renew_days),
        }
    }

    fn resolve(&self, base: &std::path::Path) -> anyhow::Result<Option<HeadlessAcme>> {
        if !self.requested() {
            return Ok(None);
        }
        anyhow::ensure!(
            self.agree_tos,
            "ACME requires accepting the Let's Encrypt Subscriber Agreement (--acme-agree-tos or \"agree_tos\": true)"
        );
        let email = self.email.clone().ok_or_else(|| {
            anyhow::anyhow!("ACME requires a contact e-mail (--acme-email or \"email\")")
        })?;
        let mut certificates = Vec::new();
        for names in &self.domains {
            let names = names.parse()?;
            if !certificates.contains(&names) {
                certificates.push(names);
            }
        }
        let acme = HeadlessAcme {
            certificates,
            email,
            environment: if self.staging {
                "staging"
            } else {
                "production"
            }
            .into(),
            provider: self.provider.clone().unwrap_or_else(|| "http01".into()),
            certificate_key_type: self
                .certificate_key_type
                .unwrap_or(crate::tls::AcmeCertificateKeyType::EcdsaP256),
            dns_credentials: self
                .dns_credentials
                .as_ref()
                .map(|path| absolute_in(base, path)),
            propagation_seconds: self.propagation_seconds.unwrap_or(60),
            renew_before_days: self.renew_days.unwrap_or(30) as i64,
            auto: self.auto,
        };
        acme.validate()?;
        Ok(Some(acme))
    }
}

fn absolute_in(base: &std::path::Path, path: &std::path::Path) -> std::path::PathBuf {
    if path.is_absolute() {
        path.to_owned()
    } else {
        base.join(path)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessFilePair {
    pub cert_file: std::path::PathBuf,
    pub key_file: std::path::PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessFileTls {
    pub certificates: Vec<HeadlessFilePair>,
    pub directories: Vec<std::path::PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessFileSettings {
    pub tls: HeadlessFileTls,
    pub acme: HeadlessAcmeSettings,
    pub watch: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessRoute {
    pub hosts: Vec<String>,
    pub backends: Vec<String>,
}

impl HeadlessRoute {
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        let (hosts, backends) = value.split_once('=').ok_or_else(|| {
            anyhow::anyhow!(
                "--route expects HOSTS=URLS, for example app.example.com=http://127.0.0.1:3000"
            )
        })?;
        let mut parsed_hosts = Vec::new();
        for host in hosts.split(',').map(str::trim).filter(|h| !h.is_empty()) {
            let host = if host == "*" {
                host.to_owned()
            } else {
                crate::config::normalize_host_pattern(host)
                    .map_err(|_| anyhow::anyhow!("--route: invalid host {host}"))?
            };
            if !parsed_hosts.contains(&host) {
                parsed_hosts.push(host);
            }
        }
        let mut parsed_backends = Vec::new();
        for url in backends.split(',').map(str::trim).filter(|u| !u.is_empty()) {
            let parsed = url::Url::parse(url)
                .map_err(|_| anyhow::anyhow!("--route: invalid backend URL {url}"))?;
            anyhow::ensure!(
                matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some(),
                "--route: backend {url} must be an http:// or https:// URL"
            );
            parsed_backends.push(url.to_owned());
        }
        anyhow::ensure!(
            (1..=16).contains(&parsed_hosts.len()),
            "--route needs 1..16 host names before '='"
        );
        anyhow::ensure!(
            (1..=32).contains(&parsed_backends.len()),
            "--route needs 1..32 backend URLs after '='"
        );
        Ok(Self {
            hosts: parsed_hosts,
            backends: parsed_backends,
        })
    }

    pub fn id(&self) -> String {
        format!(
            "route-{}-{}",
            id_label(self.hosts[0].trim_start_matches("*."), 40),
            short_digest(self.hosts.join(",").as_bytes())
        )
    }

    pub fn vhost_json(&self, force_https: bool) -> serde_json::Value {
        serde_json::json!({
            "id": self.id(),
            "websockets": true,
            "forward_client_ip": true,
            "force_ssl": force_https,
            "frontend": { "hosts": self.hosts },
            "backends": self.backends.iter().enumerate().map(|(index, url)| serde_json::json!({
                "id": format!("b{}", index + 1),
                "url": url,
                "allow_private": true,
            })).collect::<Vec<_>>(),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadlessOptions {
    pub cert_files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    pub cert_dirs: Vec<std::path::PathBuf>,
    pub acme: HeadlessAcmeSettings,
    pub routes: Vec<HeadlessRoute>,
    pub force_https: bool,
    pub watch: bool,
}

impl HeadlessOptions {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn resolve(
        &self,
        file: &HeadlessFileSettings,
        file_dir: &std::path::Path,
    ) -> anyhow::Result<HeadlessTls> {
        let mut cert_files = self.cert_files.clone();
        cert_files.extend(file.tls.certificates.iter().map(|pair| {
            (
                absolute_in(file_dir, &pair.cert_file),
                absolute_in(file_dir, &pair.key_file),
            )
        }));
        let mut cert_dirs = self.cert_dirs.clone();
        cert_dirs.extend(
            file.tls
                .directories
                .iter()
                .map(|dir| absolute_in(file_dir, dir)),
        );
        let acme = HeadlessAcmeSettings::merge(&self.acme, &file.acme).resolve(file_dir)?;
        Ok(HeadlessTls {
            cert_files,
            cert_dirs,
            acme,
        })
    }
}

static HEADLESS_OPTIONS: std::sync::OnceLock<(HeadlessOptions, std::path::PathBuf)> =
    std::sync::OnceLock::new();
static HEADLESS_EFFECTIVE: std::sync::Mutex<Option<(HeadlessTls, bool)>> =
    std::sync::Mutex::new(None);
static HEADLESS_CHANGED: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

pub fn configure_headless_options(options: HeadlessOptions, cert_dir: std::path::PathBuf) -> bool {
    HEADLESS_OPTIONS.set((options, cert_dir)).is_ok()
}

pub fn headless_options() -> Option<&'static HeadlessOptions> {
    HEADLESS_OPTIONS.get().map(|(options, _)| options)
}

pub fn headless_cert_dir() -> Option<&'static std::path::Path> {
    HEADLESS_OPTIONS.get().map(|(_, dir)| dir.as_path())
}

pub fn publish_headless_tls(tls: HeadlessTls, watch: bool) {
    if let Ok(mut slot) = HEADLESS_EFFECTIVE.lock() {
        *slot = Some((tls, watch));
    }
    HEADLESS_CHANGED.notify_one();
}

pub fn headless_tls() -> Option<HeadlessTls> {
    HEADLESS_EFFECTIVE
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|(tls, _)| tls.clone()))
}

pub fn headless_watch_requested() -> bool {
    HEADLESS_EFFECTIVE
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|(_, watch)| *watch))
        .unwrap_or(false)
}

pub async fn headless_changed() {
    HEADLESS_CHANGED.notified().await;
}
