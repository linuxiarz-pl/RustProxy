pub const HEADLESS_ACME_STATE: &str = "headless-acme.json";

const HEADLESS_ACME_STATE_LIMIT: u64 = 262_144;

pub const MAX_HEADLESS_ACME_CERTIFICATES: usize = 32;

const MAX_HEADLESS_ACME_NAMES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessAcme {
    pub certificates: Vec<Vec<String>>,
    pub email: String,
    pub environment: String,
    pub provider: String,
    pub certificate_key_type: crate::tls::AcmeCertificateKeyType,
    pub dns_credentials: Option<std::path::PathBuf>,
    pub propagation_seconds: u64,
    pub renew_before_days: i64,
    pub auto: bool,
}

impl HeadlessAcme {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (self.auto || !self.certificates.is_empty())
                && self.certificates.len() <= MAX_HEADLESS_ACME_CERTIFICATES,
            "ACME needs --acme-domains (up to {MAX_HEADLESS_ACME_CERTIFICATES} certificates) or --acme-auto"
        );
        anyhow::ensure!(
            matches!(
                self.provider.as_str(),
                "http01" | "cloudflare" | "ovh" | "rfc2136"
            ),
            "--acme-provider must be http01, cloudflare, ovh or rfc2136"
        );
        anyhow::ensure!(
            matches!(self.environment.as_str(), "production" | "staging"),
            "invalid ACME environment"
        );
        anyhow::ensure!(
            valid_acme_email(&self.email),
            "--acme-email must be a valid e-mail address (the CA sends expiry notices to it)"
        );
        anyhow::ensure!(
            (10..=900).contains(&self.propagation_seconds),
            "--acme-propagation-seconds must be 10..900"
        );
        anyhow::ensure!(
            (1..=60).contains(&self.renew_before_days),
            "--acme-renew-days must be 1..60"
        );
        if self.provider == "http01" {
            anyhow::ensure!(
                self.dns_credentials.is_none(),
                "--acme-dns-credentials needs a DNS provider (--acme-provider cloudflare|ovh|rfc2136)"
            );
        } else {
            let path = self.dns_credentials.as_deref().ok_or_else(|| {
                anyhow::anyhow!(
                    "--acme-provider {} needs --acme-dns-credentials /path/to/credentials.ini",
                    self.provider
                )
            })?;
            anyhow::ensure!(
                path.is_absolute(),
                "--acme-dns-credentials requires an absolute path"
            );
        }
        let mut ids = std::collections::HashSet::new();
        for names in &self.certificates {
            anyhow::ensure!(
                !names.is_empty() && names.len() <= MAX_HEADLESS_ACME_NAMES,
                "--acme-domains: each certificate takes 1..{MAX_HEADLESS_ACME_NAMES} names"
            );
            if self.provider == "http01" {
                if let Some(name) = names.iter().find(|name| name.starts_with("*.")) {
                    anyhow::bail!(
                        "wildcard {name} needs DNS-01 validation; use --acme-provider cloudflare|ovh|rfc2136 with --acme-dns-credentials"
                    );
                }
            }
            anyhow::ensure!(
                ids.insert(headless_acme_certificate_id(names)),
                "--acme-domains lists the same certificate twice"
            );
        }
        Ok(())
    }
}

fn valid_acme_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    value.len() <= 254
        && value.is_ascii()
        && !local.is_empty()
        && !value.bytes().any(|byte| byte.is_ascii_whitespace())
        && !domain.contains('@')
        && domain
            .split_once('.')
            .is_some_and(|(left, right)| !left.is_empty() && !right.is_empty())
}

pub fn parse_headless_acme_names(value: &str) -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for raw in value
        .split(',')
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
    {
        let lowered = raw.to_ascii_lowercase();
        let lowered = lowered.trim_end_matches('.');
        let (wildcard, base) = match lowered.strip_prefix("*.") {
            Some(base) => (true, base),
            None => (false, lowered),
        };
        let normalized = crate::config::normalize_host(base)
            .map_err(|_| anyhow::anyhow!("invalid ACME domain name: {raw}"))?;
        anyhow::ensure!(
            normalized.contains('.')
                && normalized.parse::<std::net::IpAddr>().is_err()
                && !normalized.contains('*'),
            "ACME issues certificates for DNS names only: {raw}"
        );
        let name = if wildcard {
            format!("*.{normalized}")
        } else {
            normalized
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    anyhow::ensure!(
        !names.is_empty(),
        "--acme-domains needs at least one domain name"
    );
    anyhow::ensure!(
        names.len() <= MAX_HEADLESS_ACME_NAMES,
        "--acme-domains: at most {MAX_HEADLESS_ACME_NAMES} names per certificate"
    );
    Ok(names)
}

fn id_label(value: &str, limit: usize) -> String {
    let mut label: String = value
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => c,
            '*' => 'w',
            _ => '-',
        })
        .collect();
    label.truncate(limit);
    let label = label.trim_matches('-').to_owned();
    if label.is_empty() {
        "cert".into()
    } else {
        label
    }
}

fn short_digest(value: &[u8]) -> String {
    Sha256::digest(value)
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn headless_acme_certificate_id(names: &[String]) -> String {
    let mut sorted = names.to_vec();
    sorted.sort();
    format!(
        "hl-acme-{}-{}",
        id_label(names.first().map(String::as_str).unwrap_or("cert"), 40),
        short_digest(sorted.join(",").as_bytes())
    )
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeadlessAcmeEntry {
    pub provider: String,
    pub environment: String,
    pub domains: Vec<String>,
    pub cert_file: String,
    pub key_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_key_type: Option<crate::tls::AcmeCertificateKeyType>,
    #[serde(default)]
    pub issued_at: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

impl HeadlessAcmeEntry {
    pub fn matches(&self, acme: &HeadlessAcme, names: &[String]) -> bool {
        let mut left = self.domains.clone();
        let mut right = names.to_vec();
        left.sort();
        right.sort();
        self.matches_settings(acme) && left == right
    }

    pub fn matches_settings(&self, acme: &HeadlessAcme) -> bool {
        self.provider == acme.provider
            && self.environment == acme.environment
            && self
                .certificate_key_type
                .unwrap_or(crate::tls::AcmeCertificateKeyType::EcdsaP256)
                == acme.certificate_key_type
    }
}

pub type HeadlessAcmeState = std::collections::BTreeMap<String, HeadlessAcmeEntry>;

pub fn read_headless_acme_state(cert_dir: &std::path::Path) -> anyhow::Result<HeadlessAcmeState> {
    use std::io::Read;
    let path = cert_dir.join(HEADLESS_ACME_STATE);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HeadlessAcmeState::new())
        }
        Err(error) => {
            return Err(anyhow::Error::new(error).context(format!("cannot open {}", path.display())))
        }
    };
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.is_file() && meta.len() <= HEADLESS_ACME_STATE_LIMIT,
        "{} must be a regular file up to 256 KiB",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(HEADLESS_ACME_STATE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    let state: HeadlessAcmeState = serde_json::from_slice(&bytes)
        .map_err(|error| anyhow::anyhow!("invalid {}: {error}", path.display()))?;
    for (id, entry) in &state {
        anyhow::ensure!(
            crate::config::valid_id(id)
                && crate::tls::safe_name(&entry.cert_file).is_ok()
                && crate::tls::safe_name(&entry.key_file).is_ok()
                && entry.cert_file.starts_with("acme-")
                && entry.key_file.starts_with("acme-"),
            "invalid entry {id} in {}",
            path.display()
        );
    }
    Ok(state)
}

pub fn write_headless_acme_state(
    cert_dir: &std::path::Path,
    state: &HeadlessAcmeState,
) -> anyhow::Result<()> {
    use std::io::Write;
    let bytes = serde_json::to_vec_pretty(state)?;
    let path = cert_dir.join(HEADLESS_ACME_STATE);
    let temp = cert_dir.join(format!(
        ".{HEADLESS_ACME_STATE}.{}",
        crate::auth::random_secret()
    ));
    let result = (|| -> anyhow::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, &path)?;
        #[cfg(unix)]
        std::fs::File::open(cert_dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn covers(name: &str, host: &str) -> bool {
    name == host
        || name.strip_prefix("*.").is_some_and(|base| {
            host.split_once('.')
                .is_some_and(|(label, rest)| !label.is_empty() && rest == base)
        })
}

pub fn headless_auto_acme_groups(
    config: &config::Config,
    acme: &HeadlessAcme,
    cert_dir: &std::path::Path,
) -> Vec<Vec<String>> {
    let mut covered: Vec<String> = acme.certificates.iter().flatten().cloned().collect();
    for certificate in config
        .tls
        .certificates
        .iter()
        .filter(|certificate| !certificate.id.starts_with("hl-acme-"))
    {
        covered.extend(certificate.hosts.iter().map(|h| h.to_ascii_lowercase()));
        if let Ok(names) = crate::tls::certificate_covered_hosts(cert_dir, &certificate.cert_file) {
            covered.extend(names.into_iter().map(|h| h.to_ascii_lowercase()));
        }
    }
    let mut owners: Vec<Vec<String>> = Vec::new();
    for vhost in config.vhosts.iter().filter(|vhost| vhost.enabled) {
        owners.push(
            vhost
                .routing_hosts()
                .unwrap_or_else(|_| vhost.frontend.hosts.clone()),
        );
    }
    for redirect in config.redirects.iter().filter(|host| host.enabled) {
        owners.push(redirect.frontend.hosts.clone());
    }
    let mut seen = std::collections::HashSet::new();
    let mut groups = Vec::new();
    for hosts in owners {
        let mut names = Vec::new();
        for host in hosts {
            let host = host.to_ascii_lowercase();
            let host = host.trim_end_matches('.').to_owned();
            let base = host.strip_prefix("*.").unwrap_or(&host);
            let eligible = host != crate::config::CATCH_ALL_HOST
                && base.contains('.')
                && !base.contains('*')
                && base.parse::<std::net::IpAddr>().is_err()
                && (acme.provider != "http01" || !host.starts_with("*."))
                && !covered.iter().any(|name| covers(name, &host));
            if eligible && seen.insert(host.clone()) {
                names.push(host);
            }
        }
        for chunk in names.chunks(MAX_HEADLESS_ACME_NAMES) {
            groups.push(chunk.to_vec());
        }
    }
    groups.truncate(MAX_HEADLESS_AUTO_CERTIFICATES);
    groups
}

pub const MAX_HEADLESS_AUTO_CERTIFICATES: usize = 64;

pub fn headless_served_hosts(config: &config::Config) -> std::collections::HashSet<String> {
    let mut hosts = std::collections::HashSet::new();
    for vhost in config.vhosts.iter().filter(|vhost| vhost.enabled) {
        for host in vhost
            .routing_hosts()
            .unwrap_or_else(|_| vhost.frontend.hosts.clone())
        {
            hosts.insert(host.to_ascii_lowercase());
        }
    }
    for redirect in config.redirects.iter().filter(|host| host.enabled) {
        hosts.extend(
            redirect
                .frontend
                .hosts
                .iter()
                .map(|h| h.to_ascii_lowercase()),
        );
    }
    hosts
}

pub fn headless_dns_credential_fields(
    provider: &str,
    path: &std::path::Path,
) -> anyhow::Result<serde_json::Map<String, serde_json::Value>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .map_err(|error| anyhow::anyhow!("cannot open {}: {error}", path.display()))?;
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.is_file() && meta.len() <= 16_384,
        "{} must be a regular file up to 16 KiB",
        path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        anyhow::ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "{} must not be readable by group or others (chmod 600)",
            path.display()
        );
    }
    let mut text = zeroize::Zeroizing::new(String::new());
    file.take(16_385).read_to_string(&mut text)?;
    let mut values = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(
            key.trim().to_ascii_lowercase(),
            zeroize::Zeroizing::new(value.trim().trim_matches('"').to_owned()),
        );
    }
    let get = |key: &str| values.get(key).map(|value| value.as_str().to_owned());
    let require =
        |key: &str| get(key).ok_or_else(|| anyhow::anyhow!("{} is missing {key}", path.display()));
    let mut fields = serde_json::Map::new();
    let mut put = |name: &str, value: serde_json::Value| {
        fields.insert(name.to_owned(), value);
    };
    match provider {
        "cloudflare" => put("api_token", require("dns_cloudflare_api_token")?.into()),
        "ovh" => {
            if let Some(endpoint) = get("dns_ovh_endpoint") {
                put("endpoint", endpoint.into());
            }
            put(
                "application_key",
                require("dns_ovh_application_key")?.into(),
            );
            put(
                "application_secret",
                require("dns_ovh_application_secret")?.into(),
            );
            put("consumer_key", require("dns_ovh_consumer_key")?.into());
        }
        "rfc2136" => {
            put("dns_server", require("dns_rfc2136_server")?.into());
            if let Some(port) = get("dns_rfc2136_port") {
                let port: u64 = port
                    .parse()
                    .map_err(|_| anyhow::anyhow!("invalid dns_rfc2136_port"))?;
                put("dns_port", port.into());
            }
            put(
                "key_name",
                require("dns_rfc2136_name")?
                    .trim_end_matches('.')
                    .to_owned()
                    .into(),
            );
            put("key_secret", require("dns_rfc2136_secret")?.into());
            if let Some(algorithm) = get("dns_rfc2136_algorithm") {
                put("key_algorithm", algorithm.to_ascii_uppercase().into());
            }
            if let Some(sign) = get("dns_rfc2136_sign_query") {
                put(
                    "sign_query",
                    matches!(sign.to_ascii_lowercase().as_str(), "true" | "1" | "yes").into(),
                );
            }
        }
        other => anyhow::bail!("provider {other} does not use DNS credentials"),
    }
    Ok(fields)
}
