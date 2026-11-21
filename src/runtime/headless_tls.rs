// Headless TLS sources given on the command line (or in the service
// environment): certificate files, certificate directories and certificates
// issued by the headless ACME loop. They are merged into the configuration
// read from `--config` on every start, reload and `config validate`; the file
// itself is never changed.

/// File in `<data-dir>/certs` recording the certificates issued in headless mode.
pub const HEADLESS_ACME_STATE: &str = "headless-acme.json";
const HEADLESS_ACME_STATE_LIMIT: u64 = 262_144;
const MAX_HEADLESS_TLS_CERTIFICATES: usize = 256;
pub const MAX_HEADLESS_ACME_CERTIFICATES: usize = 32;
const MAX_HEADLESS_ACME_NAMES: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadlessTls {
    /// Absolute (certificate chain, private key) pairs.
    pub cert_files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    /// Absolute directories scanned for certificate/key pairs on every load.
    pub cert_dirs: Vec<std::path::PathBuf>,
    pub acme: Option<HeadlessAcme>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessAcme {
    /// One entry per certificate; each holds 1..=16 normalized names
    /// (`*.example.com` for wildcards).
    pub certificates: Vec<Vec<String>>,
    pub email: String,
    /// `production` or `staging`.
    pub environment: String,
    /// `http01`, `cloudflare`, `ovh` or `rfc2136`.
    pub provider: String,
    /// Certbot-style INI credentials for DNS-01 providers.
    pub dns_credentials: Option<std::path::PathBuf>,
    pub propagation_seconds: u64,
    pub renew_before_days: i64,
    /// Also issue certificates for every vhost/redirect host that no other
    /// certificate covers (like a Traefik certificate resolver on all routers).
    pub auto: bool,
}

impl HeadlessTls {
    pub fn is_empty(&self) -> bool {
        self.cert_files.is_empty() && self.cert_dirs.is_empty() && self.acme.is_none()
    }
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

/// Parses one `--acme-domains` value (`example.com,www.example.com`).
pub fn parse_headless_acme_names(value: &str) -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for raw in value.split(',').map(str::trim).filter(|raw| !raw.is_empty()) {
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

/// Stable certificate id of a headless ACME certificate (independent of name order).
pub fn headless_acme_certificate_id(names: &[String]) -> String {
    let mut sorted = names.to_vec();
    sorted.sort();
    format!(
        "hl-acme-{}-{}",
        id_label(names.first().map(String::as_str).unwrap_or("cert"), 40),
        short_digest(sorted.join(",").as_bytes())
    )
}

fn headless_file_certificate_id(label: &str, cert: &std::path::Path) -> String {
    format!(
        "hl-file-{}-{}",
        id_label(label, 40),
        short_digest(cert.as_os_str().as_encoded_bytes())
    )
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeadlessAcmeEntry {
    pub provider: String,
    pub environment: String,
    pub domains: Vec<String>,
    pub cert_file: String,
    pub key_file: String,
    #[serde(default)]
    pub issued_at: i64,
    /// Issued by `acme.auto` for vhost hosts rather than listed explicitly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

impl HeadlessAcmeEntry {
    pub fn matches(&self, acme: &HeadlessAcme, names: &[String]) -> bool {
        let mut left = self.domains.clone();
        let mut right = names.to_vec();
        left.sort();
        right.sort();
        self.provider == acme.provider && self.environment == acme.environment && left == right
    }

    pub fn matches_settings(&self, acme: &HeadlessAcme) -> bool {
        self.provider == acme.provider && self.environment == acme.environment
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

fn headless_pair(id: String, cert: &std::path::Path, key: &std::path::Path) -> crate::tls::Certificate {
    crate::tls::Certificate {
        issuer: None,
        id,
        covered_hosts: Vec::new(),
        hosts: Vec::new(),
        cert_file: cert.to_string_lossy().into_owned(),
        key_file: key.to_string_lossy().into_owned(),
    }
}

/// Finds certificate/key pairs in a directory. Supported layouts:
/// - the directory itself holds `fullchain.pem` + `privkey.pem` (one Certbot lineage),
/// - subdirectories with `fullchain.pem` + `privkey.pem` (Certbot `/etc/letsencrypt/live`),
/// - subdirectories `<name>/` with `fullchain.cer` + `<name>.key` (acme.sh),
/// - flat files `<name>.crt|.pem|.cer` + `<name>.key`.
pub fn scan_headless_certificate_dir(
    dir: &std::path::Path,
) -> anyhow::Result<Vec<crate::tls::Certificate>> {
    anyhow::ensure!(
        dir.is_absolute(),
        "--tls-cert-dir requires an absolute path: {}",
        dir.display()
    );
    let lineage = |path: &std::path::Path| -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let cert = path.join("fullchain.pem");
        let key = path.join("privkey.pem");
        (cert.is_file() && key.is_file()).then_some((cert, key))
    };
    let label = |path: &std::path::Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    if let Some((cert, key)) = lineage(dir) {
        return Ok(vec![headless_pair(
            headless_file_certificate_id(&label(dir), &cert),
            &cert,
            &key,
        )]);
    }
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| {
            anyhow::anyhow!("cannot read --tls-cert-dir {}: {error}", dir.display())
        })?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    let mut found = Vec::new();
    for path in entries {
        let name = label(&path);
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if let Some((cert, key)) = lineage(&path) {
                found.push(headless_pair(
                    headless_file_certificate_id(&name, &cert),
                    &cert,
                    &key,
                ));
                continue;
            }
            let cert = path.join("fullchain.cer");
            let key = path.join(format!("{name}.key"));
            if cert.is_file() && key.is_file() {
                found.push(headless_pair(
                    headless_file_certificate_id(&name, &cert),
                    &cert,
                    &key,
                ));
            }
            continue;
        }
        let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
            continue;
        };
        if !matches!(extension, "crt" | "pem" | "cer") || !path.is_file() {
            continue;
        }
        let key = path.with_extension("key");
        if key.is_file() {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            found.push(headless_pair(
                headless_file_certificate_id(&stem, &path),
                &path,
                &key,
            ));
        }
    }
    Ok(found)
}

/// Certificates that the headless TLS options contribute right now.
pub fn headless_tls_certificates(
    tls: &HeadlessTls,
    cert_dir: Option<&std::path::Path>,
) -> anyhow::Result<Vec<crate::tls::Certificate>> {
    let mut certificates = Vec::new();
    for (cert, key) in &tls.cert_files {
        anyhow::ensure!(
            cert.is_absolute() && key.is_absolute(),
            "--tls-cert-file/--tls-key-file require absolute paths"
        );
        let label = cert
            .parent()
            .filter(|_| {
                cert.file_name()
                    .is_some_and(|name| name == "fullchain.pem" || name == "cert.pem")
            })
            .unwrap_or(cert)
            .file_stem()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        certificates.push(headless_pair(
            headless_file_certificate_id(&label, cert),
            cert,
            key,
        ));
    }
    for dir in &tls.cert_dirs {
        let found = scan_headless_certificate_dir(dir)?;
        if found.is_empty() {
            tracing::warn!(directory = %dir.display(), "--tls-cert-dir contains no certificate/key pairs");
        }
        certificates.extend(found);
    }
    if let (Some(acme), Some(cert_dir)) = (&tls.acme, cert_dir) {
        let state = read_headless_acme_state(cert_dir)?;
        let mut selected: Vec<(String, &HeadlessAcmeEntry)> = Vec::new();
        for names in &acme.certificates {
            let id = headless_acme_certificate_id(names);
            if let Some(entry) = state.get(&id).filter(|entry| entry.matches(acme, names)) {
                selected.push((id, entry));
            }
        }
        if acme.auto {
            for (id, entry) in state.iter().filter(|(_, entry)| {
                entry.auto && entry.provider == acme.provider && entry.environment == acme.environment
            }) {
                selected.push((id.clone(), entry));
            }
        }
        for (id, entry) in selected {
            if cert_dir.join(&entry.cert_file).is_file() && cert_dir.join(&entry.key_file).is_file()
            {
                certificates.push(crate::tls::Certificate {
                    issuer: None,
                    id,
                    covered_hosts: Vec::new(),
                    hosts: Vec::new(),
                    cert_file: entry.cert_file.clone(),
                    key_file: entry.key_file.clone(),
                });
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    certificates.retain(|certificate| seen.insert(certificate.id.clone()));
    anyhow::ensure!(
        certificates.len() <= MAX_HEADLESS_TLS_CERTIFICATES,
        "headless TLS options provide more than {MAX_HEADLESS_TLS_CERTIFICATES} certificates"
    );
    Ok(certificates)
}

/// Adds the headless TLS certificates to a configuration read from the file.
/// Host names are taken from each certificate's subject alternative names, so
/// a vhost whose host the certificate covers serves it without any binding.
pub fn apply_headless_tls(
    config: &mut config::Config,
    tls: &HeadlessTls,
    cert_dir: Option<&std::path::Path>,
) -> anyhow::Result<usize> {
    let added = headless_tls_certificates(tls, cert_dir)?;
    let count = added.len();
    for certificate in added {
        anyhow::ensure!(
            !config
                .tls
                .certificates
                .iter()
                .any(|existing| existing.id == certificate.id),
            "certificate id {} from a headless TLS option is already used in the configuration file",
            certificate.id
        );
        config.tls.certificates.push(certificate);
    }
    Ok(count)
}

/// ACME settings as given on the command line or in the `headless.acme`
/// section of the configuration file; merged and validated into [`HeadlessAcme`].
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessAcmeSettings {
    /// One entry per certificate: a list of names or a comma-separated string.
    pub domains: Vec<HeadlessNames>,
    pub auto: bool,
    pub email: Option<String>,
    pub agree_tos: bool,
    pub staging: bool,
    pub provider: Option<String>,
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

    /// `primary` (command line) wins for single values; lists are joined.
    fn merge(primary: &Self, secondary: &Self) -> Self {
        let mut domains = primary.domains.clone();
        domains.extend(secondary.domains.iter().cloned());
        Self {
            domains,
            auto: primary.auto || secondary.auto,
            email: primary.email.clone().or_else(|| secondary.email.clone()),
            agree_tos: primary.agree_tos || secondary.agree_tos,
            staging: primary.staging || secondary.staging,
            provider: primary.provider.clone().or_else(|| secondary.provider.clone()),
            dns_credentials: primary
                .dns_credentials
                .clone()
                .or_else(|| secondary.dns_credentials.clone()),
            propagation_seconds: primary.propagation_seconds.or(secondary.propagation_seconds),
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
        let email = self
            .email
            .clone()
            .ok_or_else(|| anyhow::anyhow!("ACME requires a contact e-mail (--acme-email or \"email\")"))?;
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
            environment: if self.staging { "staging" } else { "production" }.into(),
            provider: self.provider.clone().unwrap_or_else(|| "http01".into()),
            dns_credentials: self.dns_credentials.as_ref().map(|path| absolute_in(base, path)),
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

/// The optional top-level `"headless"` object of a headless configuration
/// file. It is removed before the rest is read as a normal configuration, so
/// the panel format is unchanged. Relative paths are relative to the file.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessFileSettings {
    pub tls: HeadlessFileTls,
    pub acme: HeadlessAcmeSettings,
    pub watch: bool,
}

/// `--route HOSTS=URLS`: a vhost generated without a configuration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessRoute {
    pub hosts: Vec<String>,
    pub backends: Vec<String>,
}

impl HeadlessRoute {
    /// Parses `app.example.com,www.app.example.com=http://10.0.0.1:3000,http://10.0.0.2:3000`.
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        let (hosts, backends) = value.split_once('=').ok_or_else(|| {
            anyhow::anyhow!("--route expects HOSTS=URLS, for example app.example.com=http://127.0.0.1:3000")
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

    /// The vhost as configuration JSON (defaults are applied by the normal parser).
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

/// Headless options from the command line / service environment.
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

    /// Effective TLS sources: command line first, then the file section.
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
        cert_dirs.extend(file.tls.directories.iter().map(|dir| absolute_in(file_dir, dir)));
        // Command-line relative paths were already resolved against the working directory.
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

/// Registers the command-line headless options of the running service (once, at start).
pub fn configure_headless_options(options: HeadlessOptions, cert_dir: std::path::PathBuf) -> bool {
    HEADLESS_OPTIONS.set((options, cert_dir)).is_ok()
}

pub fn headless_options() -> Option<&'static HeadlessOptions> {
    HEADLESS_OPTIONS.get().map(|(options, _)| options)
}

pub fn headless_cert_dir() -> Option<&'static std::path::Path> {
    HEADLESS_OPTIONS.get().map(|(_, dir)| dir.as_path())
}

/// Records the TLS sources of the configuration that is now active and wakes
/// the headless ACME and watch tasks.
pub fn publish_headless_tls(tls: HeadlessTls, watch: bool) {
    if let Ok(mut slot) = HEADLESS_EFFECTIVE.lock() {
        *slot = Some((tls, watch));
    }
    HEADLESS_CHANGED.notify_one();
}

/// TLS sources of the active configuration (`None` before the first load).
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

/// Waits until the active headless configuration changes.
pub async fn headless_changed() {
    HEADLESS_CHANGED.notified().await;
}

fn covers(name: &str, host: &str) -> bool {
    name == host
        || name.strip_prefix("*.").is_some_and(|base| {
            host.split_once('.')
                .is_some_and(|(label, rest)| !label.is_empty() && rest == base)
        })
}

/// Host names that `acme.auto` should request: hosts of enabled vhosts and
/// redirects that no other certificate (configured, file or explicit ACME)
/// covers. One certificate per vhost (split into groups of 16 names).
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
        owners.push(vhost.routing_hosts().unwrap_or_else(|_| vhost.frontend.hosts.clone()));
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

/// Every host name served by enabled vhosts and redirects (lower case).
pub fn headless_served_hosts(config: &config::Config) -> std::collections::HashSet<String> {
    let mut hosts = std::collections::HashSet::new();
    for vhost in config.vhosts.iter().filter(|vhost| vhost.enabled) {
        for host in vhost.routing_hosts().unwrap_or_else(|_| vhost.frontend.hosts.clone()) {
            hosts.insert(host.to_ascii_lowercase());
        }
    }
    for redirect in config.redirects.iter().filter(|host| host.enabled) {
        hosts.extend(redirect.frontend.hosts.iter().map(|h| h.to_ascii_lowercase()));
    }
    hosts
}

/// Reads a Certbot-style DNS credentials INI file and returns the matching
/// ACME request fields for the provider.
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
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[')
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
    let require = |key: &str| {
        get(key).ok_or_else(|| anyhow::anyhow!("{} is missing {key}", path.display()))
    };
    let mut fields = serde_json::Map::new();
    let mut put = |name: &str, value: serde_json::Value| {
        fields.insert(name.to_owned(), value);
    };
    match provider {
        "cloudflare" => put(
            "api_token",
            require("dns_cloudflare_api_token")?.into(),
        ),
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
