use anyhow::{ensure, Context, Result};
use arc_swap::ArcSwap;
use axum::body::Body;
use http::{Request, StatusCode, Uri};
use http_body_util::{BodyExt, Limited};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{
    client::legacy::{connect::HttpConnector, Client},
    rt::TokioExecutor,
};
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Write as IoWrite},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs::File,
    io::AsyncWriteExt,
    net::TcpStream,
    sync::{broadcast, mpsc, watch},
};
use tokio_util::sync::CancellationToken;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::{layer::Context as LayerContext, Layer};

pub const LIVE_WINDOW: usize = 256;
pub const HISTORY_CAPACITY: usize = 4096;
pub const LIVE_STREAM_CAPACITY: usize = 4096;
const SINK_QUEUE: usize = 512;
const SINK_TIMEOUT: Duration = Duration::from_secs(5);
const LOKI_BATCH_EVENTS: usize = 64;
const LOKI_BATCH_BYTES: usize = 128 * 1024;
const LOKI_FLUSH_INTERVAL: Duration = Duration::from_millis(500);
const LOKI_RETRY_DELAY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileSink {
    pub enabled: bool,
    pub path: String,
    #[serde(default)]
    pub per_vhost: bool,
    #[serde(default = "default_vhost_log_directory")]
    pub directory: String,
    pub format: Option<JsonFormat>,
}
fn default_vhost_log_directory() -> String {
    "/var/log/rustproxy/vhosts".into()
}
impl Default for FileSink {
    fn default() -> Self {
        Self {
            enabled: false,
            path: "/var/log/rustproxy/access.jsonl".into(),
            per_vhost: false,
            directory: default_vhost_log_directory(),
            format: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogstashSink {
    pub enabled: bool,
    pub address: String,
    pub format: Option<JsonFormat>,
}
impl Default for LogstashSink {
    fn default() -> Self {
        Self {
            enabled: false,
            address: "127.0.0.1:5044".into(),
            format: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LokiSink {
    pub enabled: bool,
    pub url: String,
    pub bearer_token_env: Option<String>,
    pub tenant_id: Option<String>,
    pub labels: BTreeMap<String, String>,
    pub format: Option<JsonFormat>,
}
impl Default for LokiSink {
    fn default() -> Self {
        Self {
            enabled: false,
            url: "http://127.0.0.1:3100/loki/api/v1/push".into(),
            bearer_token_env: None,
            tenant_id: None,
            labels: BTreeMap::from([("job".into(), "rustproxy".into())]),
            format: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JsonFormat {
    pub fields: BTreeMap<String, String>,
    pub static_fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub capture_user_agent: bool,
    pub capture_country: bool,
    pub server_id: Option<String>,
    pub file: FileSink,
    pub logstash: LogstashSink,
    pub loki: LokiSink,
    pub format: JsonFormat,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            capture_user_agent: true,
            capture_country: false,
            server_id: None,
            file: FileSink::default(),
            logstash: LogstashSink::default(),
            loki: LokiSink::default(),
            format: JsonFormat::default(),
        }
    }
}
impl Settings {
    pub fn enabled(&self) -> bool {
        self.file.enabled || self.logstash.enabled || self.loki.enabled
    }
    pub fn file_format(&self) -> &JsonFormat {
        self.file.format.as_ref().unwrap_or(&self.format)
    }
    pub fn logstash_format(&self) -> &JsonFormat {
        self.logstash.format.as_ref().unwrap_or(&self.format)
    }
    pub fn loki_format(&self) -> &JsonFormat {
        self.loki.format.as_ref().unwrap_or(&self.format)
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(id) = &self.server_id {
            ensure!(
                !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
                "logging.server_id must be 1..64 ASCII letters, numbers, '.', '-' or '_'"
            );
            ensure!(
                self.loki
                    .labels
                    .get("server_id")
                    .is_none_or(|value| value == id),
                "logging.loki.labels.server_id conflicts with logging.server_id"
            );
        }
        if self.file.enabled {
            if self.file.per_vhost {
                ensure!(
                    !self.file.directory.trim().is_empty() && self.file.directory.len() <= 1024,
                    "logging.file.directory must be 1..1024 bytes in per-vhost mode"
                );
            } else {
                ensure!(
                    !self.file.path.trim().is_empty() && self.file.path.len() <= 1024,
                    "logging.file.path must be 1..1024 bytes"
                );
            }
        }
        if self.logstash.enabled {
            let authority = self
                .logstash
                .address
                .parse::<http::uri::Authority>()
                .context("logging.logstash.address must be host:port")?;
            ensure!(
                !authority.host().is_empty()
                    && authority.port_u16().is_some()
                    && !authority.as_str().contains('@'),
                "logging.logstash.address must be host:port"
            );
        }
        if self.loki.enabled {
            ensure!(self.loki.url.len() <= 2048, "logging.loki.url is too long");
            let url = url::Url::parse(&self.loki.url).context("invalid logging.loki.url")?;
            ensure!(
                matches!(url.scheme(), "http" | "https") && url.host().is_some(),
                "logging.loki.url must be HTTP(S)"
            );
            ensure!(
                url.username().is_empty() && url.password().is_none(),
                "credentials in logging.loki.url are forbidden; use bearer_token_env"
            );
        }
        if let Some(name) = &self.loki.bearer_token_env {
            ensure!(
                !name.is_empty()
                    && name.len() <= 128
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "logging.loki.bearer_token_env must be a simple environment variable name"
            );
        }
        if let Some(id) = &self.loki.tenant_id {
            ensure!(
                !id.is_empty()
                    && id.len() <= 150
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
                "logging.loki.tenant_id must be 1..150 ASCII letters, numbers, '.', '-' or '_'"
            );
        }
        let additional_server_label =
            usize::from(self.server_id.is_some() && !self.loki.labels.contains_key("server_id"));
        ensure!(
            self.loki.labels.len() + additional_server_label <= 32,
            "at most 32 Loki labels are allowed (including optional server_id)"
        );
        for (key, value) in &self.loki.labels {
            ensure!(
                !key.is_empty()
                    && key.len() <= 64
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Loki label names must be 1..64 letters, numbers or underscores"
            );
            ensure!(
                value.len() <= 256,
                "Loki label values must be at most 256 bytes"
            );
        }
        validate_json_format(&self.format).context("logging.format")?;
        for (path, override_format) in [
            ("logging.file.format", &self.file.format),
            ("logging.logstash.format", &self.logstash.format),
            ("logging.loki.format", &self.loki.format),
        ] {
            if let Some(format) = override_format {
                validate_json_format(format).with_context(|| path.to_owned())?;
            }
        }
        Ok(())
    }
}
fn validate_json_format(format: &JsonFormat) -> Result<()> {
    ensure!(
        format.fields.len() <= 32 && format.static_fields.len() <= 32,
        "structured log format allows at most 32 mapped and 32 static fields"
    );
    for (output, source) in &format.fields {
        validate_json_key(output)?;
        ensure!(
            source_value_name(source),
            "unknown structured log source field: {source}"
        );
    }
    for (key, value) in &format.static_fields {
        validate_json_key(key)?;
        ensure!(
            value.len() <= 1024,
            "structured log static value is too long"
        );
    }
    Ok(())
}
fn validate_json_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty() && key.len() <= 128 && !key.chars().any(char::is_control),
        "structured log output field names must be 1..128 bytes without controls"
    );
    Ok(())
}
fn source_value_name(name: &str) -> bool {
    matches!(
        name,
        "event"
            | "server_id"
            | "protocol_error"
            | "reason"
            | "error_detail"
            | "error"
            | "local_addr"
            | "tls_sni"
            | "sni"
            | "authority"
            | "matched_by"
            | "vhost"
            | "route"
            | "cache_effective_enabled"
            | "transform_effective_enabled"
            | "backend"
            | "id"
            | "request_id"
            | "time_ms"
            | "method"
            | "host"
            | "path"
            | "http_version"
            | "transport"
            | "websocket_bootstrap"
            | "websocket_phase"
            | "websocket_error"
            | "h3_reset_code"
            | "upstream_status"
            | "upstream_error"
            | "client_ip"
            | "user_agent"
            | "country"
            | "status"
            | "duration_ms"
            | "request_bytes"
            | "response_bytes"
            | "outcome"
            | "cache"
            | "cache_reason"
            | "redirect_host"
            | "local_host"
    )
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ErrorLogFormat {
    #[default]
    #[serde(rename = "JSON")]
    Json,
    #[serde(rename = "RAW")]
    Raw,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ErrorLogSettings {
    pub enabled: bool,
    pub path: String,
    pub format: ErrorLogFormat,
}
impl Default for ErrorLogSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            path: "/var/log/rustproxy/error.log".into(),
            format: ErrorLogFormat::Json,
        }
    }
}
impl ErrorLogSettings {
    pub fn validate(&self) -> Result<()> {
        if self.enabled {
            ensure!(
                !self.path.trim().is_empty()
                    && self.path.len() <= 1024
                    && !self.path.chars().any(char::is_control),
                "error_log.path must be 1..1024 bytes without controls"
            );
        }
        Ok(())
    }
}

/// Separate file for backend failures with full detail (since 0.51.1): `read_error` and other
/// body/connection errors with the underlying error chain, timeouts, HTTP 5xx, passive ejections,
/// health transitions and optionally failed active probes, each with backend, origin, request id,
/// vhost, method, host and path (without query string).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct BackendLogSettings {
    pub enabled: bool,
    pub path: String,
    pub format: ErrorLogFormat,
    /// Log responses with HTTP status 500..599 from backends.
    pub http_5xx: bool,
    /// Log every failed active health probe (not only health transitions).
    pub active_probe_failures: bool,
}
impl Default for BackendLogSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            path: "/var/log/rustproxy/backends.log".into(),
            format: ErrorLogFormat::Json,
            http_5xx: true,
            active_probe_failures: false,
        }
    }
}
impl BackendLogSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if self.enabled {
            ensure!(
                !self.path.trim().is_empty()
                    && self.path.len() <= 1024
                    && !self.path.chars().any(char::is_control),
                "backend_log.path must be 1..1024 bytes without controls"
            );
        }
        Ok(())
    }
}

const ERROR_LOG_QUEUE: usize = 512;
const ERROR_LOG_RETRY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize)]
pub struct ErrorLogStats {
    pub queue_capacity: usize,
    pub queue_dropped: u64,
    pub written: u64,
    pub errors: u64,
}

#[derive(Debug)]
struct ErrorEvent {
    timestamp: String,
    level: String,
    target: String,
    message: String,
    fields: BTreeMap<String, String>,
}

pub struct ErrorLogController {
    settings: Arc<ArcSwap<ErrorLogSettings>>,
    settings_changed: watch::Sender<()>,
    sender: mpsc::Sender<ErrorEvent>,
    dropped: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
    errors: Arc<AtomicU64>,
}
impl ErrorLogController {
    pub fn start() -> Arc<Self> {
        let (sender, receiver) = mpsc::channel(ERROR_LOG_QUEUE);
        let (settings_changed, settings_watch) = watch::channel(());
        let settings = Arc::new(ArcSwap::from_pointee(ErrorLogSettings::default()));
        let dropped = Arc::new(AtomicU64::new(0));
        let written = Arc::new(AtomicU64::new(0));
        let errors = Arc::new(AtomicU64::new(0));
        tokio::spawn(error_log_loop(
            receiver,
            settings.clone(),
            settings_watch,
            written.clone(),
            errors.clone(),
        ));
        Arc::new(Self {
            settings,
            settings_changed,
            sender,
            dropped,
            written,
            errors,
        })
    }
    pub fn configure(&self, settings: ErrorLogSettings) {
        self.settings.store(Arc::new(settings));
        self.settings_changed.send_replace(());
    }
    pub fn console_enabled_for(&self, level: &Level) -> bool {
        !matches!(*level, Level::WARN | Level::ERROR) || !self.settings.load().enabled
    }
    fn push(&self, event: ErrorEvent) {
        let config = self.settings.load();
        if !config.enabled {
            return;
        }
        if let Err(error) = self.sender.try_send(event) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            write_error_fallback(&error.into_inner(), config.format);
        }
    }
    pub fn stats(&self) -> ErrorLogStats {
        ErrorLogStats {
            queue_capacity: ERROR_LOG_QUEUE,
            queue_dropped: self.dropped.load(Ordering::Relaxed),
            written: self.written.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        }
    }
}

static ERROR_LOG: OnceLock<Arc<ErrorLogController>> = OnceLock::new();

pub fn install_error_log_controller(controller: Arc<ErrorLogController>) -> Result<()> {
    ERROR_LOG
        .set(controller)
        .map_err(|_| anyhow::anyhow!("error logger already initialized"))
}
pub fn configure_error_log(settings: ErrorLogSettings) {
    if let Some(controller) = ERROR_LOG.get() {
        controller.configure(settings);
    }
}
pub fn error_log_stats() -> Option<ErrorLogStats> {
    ERROR_LOG.get().map(|controller| controller.stats())
}

static BACKEND_LOG: OnceLock<Arc<ErrorLogController>> = OnceLock::new();
static BACKEND_LOG_SETTINGS: OnceLock<ArcSwap<BackendLogSettings>> = OnceLock::new();

fn backend_log_settings() -> &'static ArcSwap<BackendLogSettings> {
    BACKEND_LOG_SETTINGS.get_or_init(|| ArcSwap::from_pointee(BackendLogSettings::default()))
}
pub fn install_backend_log_controller(controller: Arc<ErrorLogController>) -> Result<()> {
    BACKEND_LOG
        .set(controller)
        .map_err(|_| anyhow::anyhow!("backend logger already initialized"))
}
pub fn configure_backend_log(settings: BackendLogSettings) {
    if let Some(controller) = BACKEND_LOG.get() {
        controller.configure(ErrorLogSettings {
            enabled: settings.enabled,
            path: settings.path.clone(),
            format: settings.format,
        });
    }
    backend_log_settings().store(Arc::new(settings));
}
pub fn backend_log_stats() -> Option<ErrorLogStats> {
    BACKEND_LOG.get().map(|controller| controller.stats())
}
/// Which backend events are written; `None` when the backend log is off (cheap check before
/// building an event).
pub fn backend_log_filter() -> Option<Arc<BackendLogSettings>> {
    BACKEND_LOG.get()?;
    let settings = backend_log_settings().load_full();
    settings.enabled.then_some(settings)
}
/// Writes one backend event. Values are redacted like the error log; callers pass paths without
/// query strings.
pub fn backend_event(level: Level, message: &str, fields: Vec<(&'static str, String)>) {
    let Some(controller) = BACKEND_LOG.get() else {
        return;
    };
    let fields = fields
        .into_iter()
        .map(|(key, value)| {
            let value = if is_secret_field(key) {
                "[REDACTED]".into()
            } else {
                redact_text(&value)
            };
            (key.to_owned(), value)
        })
        .collect();
    controller.push(ErrorEvent {
        timestamp: rfc3339_now(),
        level: level.as_str().to_owned(),
        target: "backend".into(),
        message: message.to_owned(),
        fields,
    });
}
/// Formats an error with its `source()` chain, e.g.
/// `error reading a body from connection: Connection reset by peer (os error 104)`.
pub fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    let mut depth = 0;
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.ends_with(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
        depth += 1;
        if depth >= 8 {
            break;
        }
    }
    text
}

#[derive(Clone)]
pub struct ErrorLogLayer {
    controller: Arc<ErrorLogController>,
}
impl ErrorLogLayer {
    pub fn new(controller: Arc<ErrorLogController>) -> Self {
        Self { controller }
    }
}

#[derive(Default)]
struct EventVisitor {
    message: Option<String>,
    fields: BTreeMap<String, String>,
}
impl tracing::field::Visit for EventVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let value = format!("{value:?}");
        if field.name() == "message" {
            self.message = Some(value);
        } else {
            self.fields.insert(field.name().to_owned(), value);
        }
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_owned());
        } else {
            self.fields
                .insert(field.name().to_owned(), value.to_owned());
        }
    }
    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.fields
            .insert(field.name().to_owned(), value.to_string());
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.fields
            .insert(field.name().to_owned(), value.to_string());
    }
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.fields
            .insert(field.name().to_owned(), value.to_string());
    }
    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.fields
            .insert(field.name().to_owned(), value.to_string());
    }
}
impl<S: Subscriber> Layer<S> for ErrorLogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: LayerContext<'_, S>) {
        if !matches!(*event.metadata().level(), Level::ERROR | Level::WARN) {
            return;
        }
        let mut visitor = EventVisitor::default();
        event.record(&mut visitor);
        let mut fields = visitor.fields;
        for (key, value) in &mut fields {
            *value = if is_secret_field(key) {
                "[REDACTED]".into()
            } else {
                redact_text(value)
            };
        }
        self.controller.push(ErrorEvent {
            timestamp: rfc3339_now(),
            level: event.metadata().level().as_str().to_owned(),
            target: event.metadata().target().to_owned(),
            message: redact_text(visitor.message.as_deref().unwrap_or("error")),
            fields,
        });
    }
}

#[derive(Clone, Copy, Default)]
pub struct RedactingStderr;
pub struct RedactingWriter {
    buffer: Vec<u8>,
}
