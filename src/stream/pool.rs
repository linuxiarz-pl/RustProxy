// Bounded Layer-4 backend pools. No async locks on the traffic hot path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalanceAlgorithm {
    #[default]
    RoundRobin,
    LeastSessions,
    #[serde(alias = "least_connections")]
    LeastConnections,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthMode {
    #[default]
    Off,
    TcpConnect,
    UdpProbe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HealthCheck {
    pub mode: HealthMode,
    pub interval_seconds: u64,
    pub timeout_ms: u64,
    pub rise: u32,
    pub fall: u32,
    /// Hexadecimal payload sent only to the configured backend when response matching is set.
    pub payload_hex: String,
    /// Exact hex response. Without this, UDP remains unverified and no probes are sent.
    pub expect_hex: Option<String>,
}
impl Default for HealthCheck {
    fn default() -> Self {
        Self {
            mode: HealthMode::Off,
            interval_seconds: 10,
            timeout_ms: 1000,
            rise: 2,
            fall: 2,
            payload_hex: String::new(),
            expect_hex: None,
        }
    }
}
impl HealthCheck {
    fn validate(&self, protocol: Protocol) -> Result<()> {
        ensure!(
            (1..=3600).contains(&self.interval_seconds)
                && (50..=30000).contains(&self.timeout_ms)
                && self.timeout_ms < self.interval_seconds * 1000,
            "invalid stream health interval/timeout"
        );
        ensure!(
            (1..=10).contains(&self.rise) && (1..=10).contains(&self.fall),
            "invalid rise/fall"
        );
        ensure!(
            matches!(
                (protocol, self.mode),
                (Protocol::Tcp, HealthMode::Off | HealthMode::TcpConnect)
                    | (Protocol::Udp, HealthMode::Off | HealthMode::UdpProbe)
            ),
            "health mode does not match stream protocol"
        );
        let payload = decode_probe_hex(&self.payload_hex)?;
        ensure!(payload.len() <= 128, "UDP probe payload exceeds 128 bytes");
        if let Some(expected) = &self.expect_hex {
            ensure!(
                !expected.is_empty() && decode_probe_hex(expected)?.len() <= 128,
                "invalid UDP probe response"
            );
        }
        if self.mode == HealthMode::UdpProbe && self.expect_hex.is_some() {
            ensure!(
                !payload.is_empty(),
                "verified UDP probes require a nonempty payload"
            );
        }
        Ok(())
    }
}

fn decode_probe_hex(value: &str) -> Result<Vec<u8>> {
    ensure!(
        value.len() <= 256 && value.len() % 2 == 0 && value.is_ascii(),
        "invalid probe hex length"
    );
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|chunk| {
            let hex = |byte: u8| -> Option<u8> {
                match byte {
                    b'0'..=b'9' => Some(byte - b'0'),
                    b'a'..=b'f' => Some(byte - b'a' + 10),
                    b'A'..=b'F' => Some(byte - b'A' + 10),
                    _ => None,
                }
            };
            Ok((hex(chunk[0]).context("invalid probe hex")? << 4)
                | hex(chunk[1]).context("invalid probe hex")?)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub address: SocketAddr,
    #[serde(default = "backend_default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub drain: bool,
    #[serde(default = "backend_default_weight")]
    pub weight: u8,
    #[serde(default)]
    pub max_sessions: Option<usize>,
    #[serde(default)]
    pub health: HealthCheck,
    #[serde(default)]
    pub metrics_enabled: Option<bool>,
}
fn backend_default_enabled() -> bool {
    true
}
fn backend_default_weight() -> u8 {
    1
}
impl Default for Backend {
    fn default() -> Self {
        Self {
            id: "primary".into(),
            name: "Primary".into(),
            address: "127.0.0.1:10001".parse().expect("static backend"),
            enabled: true,
            drain: false,
            weight: 1,
            max_sessions: None,
            health: HealthCheck::default(),
            metrics_enabled: None,
        }
    }
}
impl Host {
    pub fn effective_backends(&self) -> Vec<Backend> {
        if self.backends.is_empty() {
            vec![Backend {
                address: self.upstream,
                ..Backend::default()
            }]
        } else {
            self.backends.clone()
        }
    }
}

// health states are distinct from eligibility: an unverified UDP backend may receive
// traffic, but must never be labeled "healthy" by a local UDP connect().
const HEALTH_UNVERIFIED: u8 = 0;
const HEALTH_CHECKING: u8 = 1;
const HEALTH_HEALTHY: u8 = 2;
const HEALTH_UNHEALTHY: u8 = 3;
#[derive(Debug, Default, Clone, Serialize)]
pub struct HealthObservation {
    pub last_checked_unix_ms: Option<u64>,
    pub latency_ms: Option<u64>,
    pub last_result: Option<&'static str>,
    pub last_error: Option<String>,
    pub successful: u64,
    pub failed: u64,
    #[serde(skip)]
    rises: u32,
    #[serde(skip)]
    falls: u32,
}
#[derive(Debug)]
pub struct RuntimeBackend {
    pub id: String,
    pub name: String,
    pub address: SocketAddr,
    pub enabled: bool,
    pub drain: bool,
    pub weight: u8,
    pub max_sessions: Option<usize>,
    pub health: HealthCheck,
    pub detail_enabled: bool,
    state: std::sync::atomic::AtomicU8,
    observation: std::sync::Mutex<HealthObservation>,
    active: AtomicU64,
    total: AtomicU64,
    completed: AtomicU64,
    assignments: AtomicU64,
    rejected: AtomicU64,
    errors: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
    packets_in: AtomicU64,
    packets_out: AtomicU64,
}
#[derive(Debug, Clone, Serialize)]
pub struct BackendView {
    pub id: String,
    pub name: String,
    pub address: SocketAddr,
    pub enabled: bool,
    pub drain: bool,
    pub detail_enabled: bool,
    pub status: &'static str,
    pub active: u64,
    pub sessions_total: Option<u64>,
    pub sessions_completed: Option<u64>,
    pub assignments: Option<u64>,
    pub rejected: Option<u64>,
    pub errors: Option<u64>,
    pub bytes_in: Option<u64>,
    pub bytes_out: Option<u64>,
    pub packets_in: Option<u64>,
    pub packets_out: Option<u64>,
    pub health: HealthObservation,
}
impl RuntimeBackend {
    fn new(config: Backend, host_metrics_enabled: bool) -> Self {
        let checked = match config.health.mode {
            HealthMode::Off => false,
            HealthMode::UdpProbe if config.health.expect_hex.is_none() => false,
            _ => true,
        };
        let initial = if checked {
            HEALTH_CHECKING
        } else {
            HEALTH_UNVERIFIED
        };
        Self {
            id: config.id,
            name: config.name,
            address: config.address,
            enabled: config.enabled,
            drain: config.drain,
            weight: config.weight,
            max_sessions: config.max_sessions,
            detail_enabled: config.metrics_enabled.unwrap_or(host_metrics_enabled),
            health: config.health,
            state: std::sync::atomic::AtomicU8::new(initial),
            observation: std::sync::Mutex::new(HealthObservation::default()),
            active: AtomicU64::new(0),
            total: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            assignments: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
            packets_in: AtomicU64::new(0),
            packets_out: AtomicU64::new(0),
        }
    }
    fn eligible(&self) -> bool {
        self.enabled && !self.drain && self.state.load(Ordering::Relaxed) != HEALTH_UNHEALTHY
    }
    fn reserve(&self) -> bool {
        let capacity = self.max_sessions.map_or(u64::MAX, |n| n as u64);
        let result = self
            .active
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
                (n < capacity).then_some(n + 1)
            });
        if result.is_err() && self.detail_enabled {
            self.rejected.fetch_add(1, Ordering::Relaxed);
        }
        result.is_ok()
    }
    fn view(&self) -> BackendView {
        let load =
            |counter: &AtomicU64| self.detail_enabled.then(|| counter.load(Ordering::Relaxed));
        let state = if !self.enabled {
            "disabled"
        } else {
            match self.state.load(Ordering::Relaxed) {
                HEALTH_CHECKING => "checking",
                HEALTH_HEALTHY => "healthy",
                HEALTH_UNHEALTHY => "unhealthy",
                _ => "unverified",
            }
        };
        BackendView {
            id: self.id.clone(),
            name: self.name.clone(),
            address: self.address,
            enabled: self.enabled,
            drain: self.drain,
            detail_enabled: self.detail_enabled,
            status: state,
            active: self.active.load(Ordering::Relaxed),
            sessions_total: load(&self.total),
            sessions_completed: load(&self.completed),
            assignments: load(&self.assignments),
            rejected: load(&self.rejected),
            errors: load(&self.errors),
            bytes_in: load(&self.bytes_in),
            bytes_out: load(&self.bytes_out),
            packets_in: load(&self.packets_in),
            packets_out: load(&self.packets_out),
            health: self
                .observation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }
}

#[derive(Debug)]
pub struct Pool {
    backends: Vec<Arc<RuntimeBackend>>,
    algorithm: BalanceAlgorithm,
    cursor: AtomicU64,
}
impl Pool {
    fn new(host: &Host) -> Arc<Self> {
        let backends = host
            .effective_backends()
            .into_iter()
            .map(|backend| {
                Arc::new(RuntimeBackend::new(
                    backend,
                    host.metrics_enabled.unwrap_or(false),
                ))
            })
            .collect::<Vec<_>>();
        Arc::new(Self {
            backends,
            algorithm: host.balance,
            cursor: AtomicU64::new(0),
        })
    }
    fn assign(&self, index: usize) -> Option<BackendLease> {
        let backend = &self.backends[index];
        if !backend.eligible() || !backend.reserve() {
            return None;
        }
        // A health result may have arrived after the first eligibility read.
        if !backend.eligible() {
            backend.active.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        backend.total.fetch_add(1, Ordering::Relaxed);
        if backend.detail_enabled {
            backend.assignments.fetch_add(1, Ordering::Relaxed);
        }
        Some(BackendLease {
            runtime: backend.clone(),
        })
    }
    fn choose(&self) -> Option<BackendLease> {
        if self.backends.is_empty() {
            return None;
        }
        let offset = self.cursor.fetch_add(1, Ordering::Relaxed) as usize;
        match self.algorithm {
            BalanceAlgorithm::RoundRobin => {
                // Recompute the bounded eligible weight on each assignment:
                // unhealthy/draining/capacity-full peers do not skew the ratio.
                let available = |b: &Arc<RuntimeBackend>| {
                    b.eligible()
                        && b.max_sessions
                            .is_none_or(|max| b.active.load(Ordering::Relaxed) < max as u64)
                };
                let total_weight: usize = self
                    .backends
                    .iter()
                    .filter(|b| available(b))
                    .map(|b| b.weight as usize)
                    .sum();
                if total_weight == 0 {
                    return None;
                }
                let mut ticket = offset % total_weight;
                let mut preferred = 0;
                for (index, backend) in self.backends.iter().enumerate() {
                    if !available(backend) {
                        continue;
                    }
                    if ticket < backend.weight as usize {
                        preferred = index;
                        break;
                    }
                    ticket -= backend.weight as usize;
                }
                // A concurrent session or health transition may invalidate the
                // preferred peer after the snapshot: try each other peer once.
                for delta in 0..self.backends.len() {
                    let index = (preferred + delta) % self.backends.len();
                    if let Some(lease) = self.assign(index) {
                        return Some(lease);
                    }
                }
            }
            BalanceAlgorithm::LeastSessions | BalanceAlgorithm::LeastConnections => {
                let mut ordered = (0..self.backends.len()).collect::<Vec<_>>();
                ordered.sort_by_key(|&index| {
                    let backend = &self.backends[index];
                    (
                        backend.active.load(Ordering::Relaxed).saturating_mul(16)
                            / backend.weight as u64,
                        (index + self.backends.len() - offset % self.backends.len())
                            % self.backends.len(),
                    )
                });
                for index in ordered {
                    if let Some(lease) = self.assign(index) {
                        return Some(lease);
                    }
                }
            }
        }
        None
    }
    fn views(&self) -> Vec<BackendView> {
        self.backends.iter().map(|b| b.view()).collect()
    }
}

struct BackendLease {
    runtime: Arc<RuntimeBackend>,
}
impl BackendLease {
    fn detail<'a>(&self, value: &'a AtomicU64) -> Option<&'a AtomicU64> {
        self.runtime.detail_enabled.then_some(value)
    }
    fn error(&self) {
        if self.runtime.detail_enabled {
            self.runtime.errors.fetch_add(1, Ordering::Relaxed);
        }
    }
}
impl Drop for BackendLease {
    fn drop(&mut self) {
        self.runtime.active.fetch_sub(1, Ordering::Relaxed);
        self.runtime.completed.fetch_add(1, Ordering::Relaxed);
    }
}
