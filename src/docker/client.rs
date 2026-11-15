#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub os: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kernel: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub runtime_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load1: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load5: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load15: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_available_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_free_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_free_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_rx_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_tx_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_rx_bytes_per_second: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_tx_bytes_per_second: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub containers_running: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub containers_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<u64>,
}

impl SystemInfo {
    fn sanitize(&mut self) {
        for value in [
            &mut self.os,
            &mut self.kernel,
            &mut self.arch,
            &mut self.runtime,
            &mut self.runtime_version,
        ] {
            let clean: String = value
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
            *value = clean.trim().to_string();
        }
        for value in [
            &mut self.load1,
            &mut self.load5,
            &mut self.load15,
            &mut self.cpu_percent,
            &mut self.network_rx_bytes_per_second,
            &mut self.network_tx_bytes_per_second,
        ] {
            if value.is_some_and(|number| !number.is_finite() || number < 0.0) {
                *value = None;
            }
        }
        if let Some(percent) = self.cpu_percent.as_mut() {
            *percent = percent.min(100.0);
        }
        if self
            .cpu_count
            .is_some_and(|count| count == 0 || count > 65_536)
        {
            self.cpu_count = None;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Observation {
    pub agent_id: String,
    pub ok: bool,
    pub checked_at_unix_ms: u64,
    pub last_ok_unix_ms: Option<u64>,
    pub error: Option<String>,
    pub inventory: Option<Inventory>,
}

#[derive(Default)]
pub struct Manager {
    observations: RwLock<BTreeMap<String, Observation>>,
    latest: arc_swap::ArcSwap<BTreeMap<String, Observation>>,
    active_alerts: std::sync::Mutex<std::collections::BTreeSet<String>>,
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

    pub fn latest(&self) -> Arc<BTreeMap<String, Observation>> {
        self.latest.load_full()
    }

    pub fn track_alerts(&self, alerts: &[Alert]) {
        let Ok(mut active) = self.active_alerts.lock() else {
            return;
        };
        let current: std::collections::BTreeSet<String> =
            alerts.iter().map(|alert| alert.key.clone()).collect();
        for alert in alerts.iter().filter(|alert| !active.contains(&alert.key)) {
            tracing::warn!(
                agent = %alert.agent_id,
                kind = %alert.kind,
                service = alert.service.as_deref().unwrap_or(""),
                severity = %alert.severity,
                "Docker alert raised"
            );
        }
        for key in active.difference(&current) {
            tracing::info!(alert = %key, "Docker alert cleared");
        }
        *active = current;
    }

    pub async fn refresh(
        &self,
        settings: &Settings,
        force: bool,
    ) -> (Arc<BTreeMap<String, Observation>>, bool) {
        let now = now_ms();
        let due: Vec<_> = {
            let snapshot = self.observations.read().await;
            settings
                .agents
                .iter()
                .filter(|agent| agent.enabled)
                .filter_map(|agent| {
                    let previous = snapshot.get(&agent.id);
                    let due = force
                        || previous.is_none_or(|observation| {
                            now.saturating_sub(observation.checked_at_unix_ms)
                                >= agent.poll_interval_seconds.saturating_mul(1000)
                        });
                    due.then(|| {
                        (
                            agent.clone(),
                            previous.and_then(|observation| observation.inventory.clone()),
                            previous.and_then(|observation| observation.last_ok_unix_ms),
                        )
                    })
                })
                .collect()
        };
        let futures = due
            .into_iter()
            .map(|(agent, previous_inventory, previous_ok)| async move {
                let checked_at_unix_ms = now_ms();
                match fetch(&agent).await {
                    Ok(inventory) => Observation {
                        agent_id: agent.id,
                        ok: true,
                        checked_at_unix_ms,
                        last_ok_unix_ms: Some(checked_at_unix_ms),
                        error: None,
                        inventory: Some(inventory),
                    },
                    Err(error) => Observation {
                        agent_id: agent.id,
                        ok: false,
                        checked_at_unix_ms,
                        last_ok_unix_ms: previous_ok,
                        error: Some(format!("{error:#}")),
                        inventory: previous_inventory,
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
        if !changed {
            return (self.latest.load_full(), false);
        }
        let latest = Arc::new(state.clone());
        self.latest.store(latest.clone());
        (latest, true)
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

pub async fn probe(endpoint: &str, token: &str, fingerprint: Option<&str>) -> Result<Inventory> {
    let mut agent = Agent {
        id: "probe".into(),
        name: "probe".into(),
        endpoint: endpoint.trim().trim_end_matches('/').to_string(),
        token: token.to_string(),
        tls_fingerprint_sha256: fingerprint
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        ..Default::default()
    };
    validate_endpoint(&mut agent)?;
    fetch(&agent).await
}

#[derive(Deserialize)]
struct EnrollResponse {
    token: String,
    #[serde(default)]
    certificate_sha256: String,
}

pub async fn enroll(endpoint: &str, fingerprint: &str, enrollment_token: &str) -> Result<String> {
    let mut agent = Agent {
        id: "enroll".into(),
        name: "enroll".into(),
        endpoint: endpoint.trim().trim_end_matches('/').to_string(),
        token: enrollment_token.to_string(),
        tls_fingerprint_sha256: Some(fingerprint.trim().to_string()),
        ..Default::default()
    };
    validate_endpoint(&mut agent)?;
    ensure!(
        agent.endpoint.starts_with("https://"),
        "Docker agent enrollment requires an https endpoint with a pinned certificate"
    );
    let uri: Uri = format!("{}/v1/enroll", agent.endpoint)
        .parse()
        .context("invalid Docker enrollment URI")?;
    let request = Request::builder()
        .method(http::Method::POST)
        .uri(uri)
        .header(AUTHORIZATION, format!("Bearer {enrollment_token}"))
        .header("accept", "application/json")
        .body(Body::empty())?;
    let response = tokio::time::timeout(REQUEST_TIMEOUT, client(&agent)?.request(request))
        .await
        .context("Docker agent enrollment timed out")??;
    ensure!(
        response.status().is_success(),
        "Docker agent rejected the enrollment code ({}): it may be expired or already used",
        response.status()
    );
    let bytes = Limited::new(response.into_body(), 16 * 1024)
        .collect()
        .await
        .map_err(|error| anyhow::anyhow!("Docker agent body error: {error}"))?
        .to_bytes();
    let reply: EnrollResponse =
        serde_json::from_slice(&bytes).context("invalid Docker enrollment response")?;
    ensure!(
        reply.token.len() >= 24
            && reply.token.len() <= 512
            && !reply.token.chars().any(char::is_control),
        "Docker agent returned an invalid token"
    );
    if !reply.certificate_sha256.is_empty() {
        ensure!(
            normalize_fingerprint(&reply.certificate_sha256)?
                == normalize_fingerprint(fingerprint)?,
            "Docker agent enrollment certificate fingerprint does not match"
        );
    }
    Ok(reply.token)
}

async fn fetch(agent: &Agent) -> Result<Inventory> {
    let base = agent.endpoint.trim_end_matches('/');
    let uri: Uri = format!("{base}/v1/inventory?system=1")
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
    if let Some(system) = inventory.system.as_mut() {
        system.sanitize();
    }
    for service in &mut inventory.services {
        service.labels.retain(|key, value| {
            key.starts_with("rustproxy.")
                && key.len() <= 64
                && value.len() <= 512
                && !key.chars().any(char::is_control)
                && !value.chars().any(char::is_control)
        });
        while service.labels.len() > 32 {
            let last = service.labels.keys().next_back().cloned();
            if let Some(last) = last {
                service.labels.remove(&last);
            }
        }
        if let Some(container) = service.container.as_mut() {
            container.sanitize();
        }
    }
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
