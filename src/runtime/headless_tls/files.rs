const MAX_HEADLESS_TLS_CERTIFICATES: usize = 256;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadlessTls {
    pub cert_files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    pub cert_dirs: Vec<std::path::PathBuf>,
    pub acme: Option<HeadlessAcme>,
}

impl HeadlessTls {
    pub fn is_empty(&self) -> bool {
        self.cert_files.is_empty() && self.cert_dirs.is_empty() && self.acme.is_none()
    }
}

fn headless_file_certificate_id(label: &str, cert: &std::path::Path) -> String {
    format!(
        "hl-file-{}-{}",
        id_label(label, 40),
        short_digest(cert.as_os_str().as_encoded_bytes())
    )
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
