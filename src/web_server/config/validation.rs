impl FastCgiEndpoint {
    pub(super) fn parse(value: &str) -> Result<Self> {
        if let Some(path) = value.strip_prefix("unix:") {
            ensure!(!path.trim().is_empty(), "FastCGI Unix socket path is empty");
            #[cfg(unix)]
            {
                return Ok(Self::Unix(PathBuf::from(path)));
            }
            #[cfg(not(unix))]
            anyhow::bail!("FastCGI Unix sockets require a Unix platform");
        }
        if let Some(address) = value.strip_prefix("tcp:") {
            let address = address
                .parse::<std::net::SocketAddr>()
                .context("FastCGI TCP endpoint must be an IP socket address")?;
            ensure!(
                address.ip().is_loopback(),
                "FastCGI TCP endpoint must use a loopback address"
            );
            return Ok(Self::Tcp(address));
        }
        anyhow::bail!("FastCGI endpoint must start with unix: or tcp:")
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CompiledPhp {
    pub(super) extensions: HashSet<String>,
    pub(super) path_info: bool,
    pub(super) endpoint: FastCgiEndpoint,
    pub(super) handler: FastCgiHandler,
    pub(super) script_name_prefix: String,
    pub(super) connect_timeout: Duration,
    pub(super) request_timeout: Duration,
    pub(crate) permits: Arc<Semaphore>,
    pub(crate) max_concurrent: usize,
    pub(super) pass_authorization: bool,
    pub(super) max_request_body_bytes: u64,
    pub(super) max_response_header_bytes: usize,
    pub(super) stderr_log_bytes: usize,
    pub(super) custom_params: BTreeMap<String, String>,
    pub(super) php_values: BTreeMap<String, String>,
    pub(super) php_admin_values: BTreeMap<String, String>,
    pub(crate) metrics: Arc<crate::web_server::metrics::PhpMetrics>,
}

#[derive(Debug, Clone)]
pub struct CompiledService {
    pub id: String,
    pub(crate) web_metrics: Arc<crate::web_server::metrics::PhpMetrics>,
    pub name: String,
    pub sendfile: SendfileMode,
    pub(super) root: PathBuf,
    pub(super) index: Vec<String>,
    pub(super) directory_listing: bool,
    pub(super) mime_types: BTreeMap<String, HeaderValue>,
    pub(super) default_mime_type: HeaderValue,
    pub(super) cache_control: Option<HeaderValue>,
    pub(super) cache_rules: Vec<CompiledCacheRule>,
    pub(super) response_headers: Vec<(HeaderName, HeaderValue)>,
    pub(super) try_files: Vec<String>,
    pub(super) rewrites: Vec<CompiledRewriteRule>,
    pub(super) precompressed: Precompressed,
    pub compression: crate::compression::Overrides,
    pub(super) download_extensions: HashSet<String>,
    pub(super) symlink_policy: SymlinkPolicy,
    pub(super) accel_redirect: bool,
    pub(super) internal_locations: Vec<CompiledInternalLocation>,
    pub(super) script_extensions: HashSet<String>,
    pub(crate) php: Option<CompiledPhp>,
    pub(super) htaccess: Option<htaccess::Compiled>,
    pub(super) hardening: Hardening,
    #[cfg(unix)]
    pub(super) root_handle: Arc<super::filesystem::RootHandle>,
    #[cfg(unix)]
    pub(super) file_cache: Arc<super::file_cache::FileCache>,
}

#[derive(Debug, Clone)]
pub(super) struct CompiledAlias {
    pub(super) directory: PathBuf,
    #[cfg(unix)]
    pub(super) handle: Arc<super::filesystem::RootHandle>,
}

#[derive(Debug, Clone)]
pub(super) struct CompiledInternalLocation {
    pub(super) prefix: String,
    pub(super) alias: Option<CompiledAlias>,
}

impl CompiledService {
    pub(super) fn internal_location(&self, path: &str) -> Option<&CompiledInternalLocation> {
        self.internal_locations.iter().find(|location| {
            path.starts_with(&location.prefix)
                || path == location.prefix.trim_end_matches('/')
        })
    }

    pub fn htaccess_diagnostics(&self) -> Option<(usize, &[String])> {
        self.htaccess.as_ref().map(|compiled| (compiled.files_loaded, compiled.warnings.as_slice()))
    }
}
