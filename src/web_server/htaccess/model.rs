use super::{
    config::CompiledService, filesystem::path_components, request::RequestContext,
    routing::open_components,
};
use anyhow::{bail, ensure, Context, Result};
use ipnet::IpNet;
use axum::{body::Body, response::Response};
use http::{
    header::{CACHE_CONTROL, EXPIRES, LOCATION},
    HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, SystemTime},
};

const MAX_HTACCESS_FILES: usize = 128;
const MAX_HTACCESS_DEPTH: usize = 16;
const MAX_HTACCESS_FILE_BYTES: u64 = 128 * 1024;
const MAX_HTACCESS_TOTAL_BYTES: u64 = 1024 * 1024;
const MAX_HTACCESS_RULES: usize = 256;
const MAX_HTACCESS_CONDITIONS: usize = 512;
const MAX_HTACCESS_HEADERS: usize = 64;
const MAX_HTACCESS_MIME_TYPES: usize = 128;
const MAX_HTACCESS_ACCESS_SELECTORS: usize = 128;
const MAX_HTACCESS_FILE_RULES: usize = 64;

fn default_filename() -> String {
    ".htaccess".into()
}

fn default_scan_subdirectories() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    #[serde(default = "default_filename")]
    pub filename: String,
    #[serde(default = "default_scan_subdirectories")]
    pub scan_subdirectories: bool,
    pub strict: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            filename: default_filename(),
            scan_subdirectories: true,
            strict: false,
        }
    }
}

pub fn validate(config: &mut Config) -> Result<()> {
    config.filename = config.filename.trim().to_owned();
    ensure!(
        !config.filename.is_empty()
            && config.filename.len() <= 64
            && !config.filename.chars().any(char::is_control)
            && !config.filename.contains('/')
            && !config.filename.contains('\\')
            && config.filename != "."
            && config.filename != "..",
        ".htaccess compatibility filename must be a plain 1..64 byte file name"
    );
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Compiled {
    pub filename: String,
    scopes: Vec<Scope>,
    pub files_loaded: usize,
    pub warnings: Vec<String>,
}

impl Compiled {
    /// No rule looks at the client, the query, other headers or the clock.
    pub(super) fn answers_depend_on_path_only(&self) -> bool {
        self.scopes.iter().all(|scope| {
            scope.rewrites.is_empty()
                && scope.redirects.is_empty()
                && !scope.expires_active
                && scope.legacy_access.is_none()
                && scope.file_rules.iter().all(|rule| rule.legacy_access.is_none())
        })
    }
}

#[derive(Debug, Clone, Default)]
struct Scope {
    components: Vec<String>,
    rewrites: Vec<RewriteRule>,
    redirects: Vec<SimpleRedirect>,
    rewrite_base: Option<String>,
    accept_path_info: Option<AcceptPathInfoMode>,
    error_documents: BTreeMap<u16, String>,
    directory_index: Option<Vec<String>>,
    directory_listing: Option<bool>,
    mime_types: BTreeMap<String, HeaderValue>,
    php_extensions: HashSet<String>,
    headers: Vec<HeaderOp>,
    expires_active: bool,
    expires_default: Option<Duration>,
    expires_by_type: Vec<(String, Duration)>,
    deny_all: Option<bool>,
    legacy_access: Option<LegacyAccess>,
    file_rules: Vec<FileAccessRule>,
}

#[derive(Debug, Clone, Copy)]
enum AcceptPathInfoMode {
    On,
    Off,
    Default,
}

#[derive(Debug, Clone)]
struct FileAccessRule {
    matcher: Regex,
    deny_all: Option<bool>,
    legacy_access: Option<LegacyAccess>,
}
impl FileAccessRule {
    fn denied(&self, client_ip: IpAddr) -> Option<bool> {
        if let Some(legacy) = &self.legacy_access {
            Some(self.deny_all.unwrap_or(false) || legacy.denied(client_ip))
        } else {
            self.deny_all
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
enum LegacyOrder {
    #[default]
    DenyAllow,
    AllowDeny,
    MutualFailure,
}

#[derive(Debug, Clone)]
enum AccessSelector {
    All,
    Network(IpNet),
}

impl AccessSelector {
    fn matches(&self, client_ip: IpAddr) -> bool {
        match self {
            Self::All => true,
            Self::Network(network) => network.contains(&client_ip),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct LegacyAccess {
    order: LegacyOrder,
    allow: Vec<AccessSelector>,
    deny: Vec<AccessSelector>,
}

impl LegacyAccess {
    fn denied(&self, client_ip: IpAddr) -> bool {
        let allowed = self.allow.iter().any(|selector| selector.matches(client_ip));
        let denied = self.deny.iter().any(|selector| selector.matches(client_ip));
        match self.order {
            LegacyOrder::DenyAllow => denied && !allowed,
            LegacyOrder::AllowDeny | LegacyOrder::MutualFailure => !allowed || denied,
        }
    }
}

#[derive(Debug, Clone)]
struct SimpleRedirect {
    matcher: RedirectMatcher,
    replacement: Option<String>,
    status: StatusCode,
}

#[derive(Debug, Clone)]
enum RedirectMatcher {
    Prefix(String),
    Regex(Regex),
}

#[derive(Debug, Clone)]
struct RewriteRule {
    pattern: Regex,
    replacement: String,
    redirect: Option<StatusCode>,
    forbidden: bool,
    last: bool,
    end: bool,
    qsa: bool,
    conditions: Vec<RewriteCondition>,
}

#[derive(Debug, Clone)]
struct RewriteCondition {
    input: String,
    matcher: ConditionMatcher,
    or_next: bool,
}

#[derive(Debug, Clone)]
enum ConditionMatcher {
    Regex {
        regex: Regex,
        negate: bool,
    },
    Exact {
        value: String,
        negate: bool,
        insensitive: bool,
    },
    File {
        kind: FileTest,
        negate: bool,
    },
}

#[derive(Debug, Clone, Copy)]
enum FileTest {
    File,
    Directory,
    NonEmptyFile,
}

#[derive(Debug, Clone)]
enum HeaderOp {
    Set(HeaderName, HeaderValue),
    Add(HeaderName, HeaderValue),
    Unset(HeaderName),
}

#[derive(Debug)]
pub enum RewriteOutcome {
    Internal { path: String, query: Option<String> },
    Redirect(Response),
    Forbidden,
    Status(StatusCode),
}

#[derive(Default)]
struct ParseState {
    rewrite_engine: bool,
    pending_conditions: Vec<RewriteCondition>,
    skip_next_rule: bool,
    file_block: Option<FileAccessRule>,
    unsupported: Vec<String>,
}

fn tokens(value: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            current.push(ch);
            continue;
        }
        if let Some(wanted) = quote {
            if ch == wanted {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    ensure!(quote.is_none(), "unterminated quote in .htaccess");
    if !current.is_empty() {
        out.push(current);
    }
    Ok(out)
}

fn flags(value: Option<&str>) -> Vec<String> {
    value
        .and_then(|value| value.strip_prefix('[').and_then(|v| v.strip_suffix(']')))
        .map(|value| {
            value
                .split(',')
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn ci_regex(pattern: &str, insensitive: bool) -> Result<Regex> {
    if insensitive {
        Regex::new(&format!("(?i:{pattern})")).context("invalid case-insensitive .htaccess regex")
    } else {
        Regex::new(pattern).context("invalid .htaccess regex")
    }
}

fn supported_response_header(name: &HeaderName) -> bool {
    !matches!(
        name.as_str(),
        "connection"
            | "content-length"
            | "content-encoding"
            | "content-range"
            | "transfer-encoding"
            | "upgrade"
            | "keep-alive"
            | "proxy-connection"
            | "vary"
    )
}

fn parse_duration(value: &str) -> Result<Duration> {
    let value = value.trim().trim_matches('"').trim();
    if let Some(seconds) = value
        .strip_prefix('A')
        .or_else(|| value.strip_prefix('a'))
        .filter(|seconds| !seconds.is_empty() && seconds.bytes().all(|byte| byte.is_ascii_digit()))
    {
        let seconds: u64 = seconds.parse().context("invalid Expires duration")?;
        return Ok(Duration::from_secs(seconds));
    }
    let parts = value.split_whitespace().collect::<Vec<_>>();
    ensure!(
        parts.len() >= 4,
        "Expires value must look like 'access plus 1 day' or A3600"
    );
    ensure!(
        parts[0].eq_ignore_ascii_case("access") && parts[1].eq_ignore_ascii_case("plus"),
        "only access-based Expires values are supported"
    );
    let count: u64 = parts[2]
        .parse()
        .context("invalid Expires duration number")?;
    let unit = parts[3].to_ascii_lowercase();
    let seconds = match unit.trim_end_matches('s') {
        "second" => count,
        "minute" => count.saturating_mul(60),
        "hour" => count.saturating_mul(3600),
        "day" => count.saturating_mul(86400),
        "week" => count.saturating_mul(7 * 86400),
        "month" => count.saturating_mul(30 * 86400),
        "year" => count.saturating_mul(365 * 86400),
        _ => bail!("unsupported Expires duration unit"),
    };
    Ok(Duration::from_secs(seconds))
}

fn parse_condition(parts: &[String]) -> Result<RewriteCondition> {
    ensure!(
        parts.len() >= 3,
        "RewriteCond needs a test string and pattern"
    );
    let condition_flags = flags(parts.get(3).map(String::as_str));
    let insensitive = condition_flags
        .iter()
        .any(|flag| flag.eq_ignore_ascii_case("NC"));
    let or_next = condition_flags
        .iter()
        .any(|flag| flag.eq_ignore_ascii_case("OR"));
    for flag in &condition_flags {
        ensure!(
            flag.eq_ignore_ascii_case("NC") || flag.eq_ignore_ascii_case("OR"),
            "unsupported RewriteCond flag [{flag}]"
        );
    }
    let raw = parts[2].as_str();
    let matcher = if let Some(value) = raw.strip_prefix("!=") {
        ConditionMatcher::Exact {
            value: value.to_owned(),
            negate: true,
            insensitive,
        }
    } else if let Some(value) = raw.strip_prefix('=') {
        ConditionMatcher::Exact {
            value: value.to_owned(),
            negate: false,
            insensitive,
        }
    } else {
        let (negate, raw) = raw.strip_prefix('!').map_or((false, raw), |v| (true, v));
        match raw {
            "-f" => ConditionMatcher::File {
                kind: FileTest::File,
                negate,
            },
            "-d" => ConditionMatcher::File {
                kind: FileTest::Directory,
                negate,
            },
            "-s" => ConditionMatcher::File {
                kind: FileTest::NonEmptyFile,
                negate,
            },
            _ => ConditionMatcher::Regex {
                regex: ci_regex(raw, insensitive)?,
                negate,
            },
        }
    };
    Ok(RewriteCondition {
        input: parts[1].clone(),
        matcher,
        or_next,
    })
}

fn parse_rewrite_rule(
    parts: &[String],
    conditions: Vec<RewriteCondition>,
    state: &mut ParseState,
) -> Result<RewriteRule> {
    ensure!(
        parts.len() >= 3,
        "RewriteRule needs a pattern and substitution"
    );
    let rule_flags = flags(parts.get(3).map(String::as_str));
    let mut redirect = None;
    let mut forbidden = false;
    let mut last = false;
    let mut end = false;
    let mut qsa = false;
    let mut insensitive = false;
    for flag in rule_flags {
        let upper = flag.to_ascii_uppercase();
        match upper.as_str() {
            "L" => last = true,
            "END" => { end = true; last = true; }
            "QSA" => qsa = true,
            "NC" => insensitive = true,
            "F" => { forbidden = true; last = true; }
            "R" => { redirect = Some(StatusCode::FOUND); last = true; }
            "PT" | "NE" => {}
            _ if upper.starts_with("R=") => {
                let code: u16 = upper[2..].parse().context("invalid RewriteRule redirect status")?;
                ensure!(matches!(code, 301 | 302 | 307 | 308), "RewriteRule redirect status must be 301, 302, 307 or 308");
                redirect = Some(StatusCode::from_u16(code)?);
                last = true;
            }
            _ if upper.starts_with("E=") => state.unsupported.push(format!("RewriteRule environment flag [{flag}] is accepted as a no-op; request HTTP headers are already forwarded to PHP-FPM")),
            _ => bail!("unsupported RewriteRule flag [{flag}]"),
        }
    }
    Ok(RewriteRule {
        pattern: ci_regex(&parts[1], insensitive)?,
        replacement: parts[2].clone(),
        redirect,
        forbidden,
        last,
        end,
        qsa,
        conditions,
    })
}

fn normalize_extension(value: &str) -> Result<String> {
    let value = value.trim().trim_start_matches('.').to_ascii_lowercase();
    ensure!(
        !value.is_empty()
            && value.len() <= 32
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid extension in .htaccess"
    );
    Ok(value)
}

fn legacy_access_selectors(parts: &[String], path: &Path, line_no: usize) -> Result<Vec<AccessSelector>> {
    ensure!(
        parts.len() >= 3 && parts[1].eq_ignore_ascii_case("from"),
        "{}:{line_no}: {} expects 'from all' or 'from IP/CIDR'",
        path.display(),
        parts[0]
    );
    ensure!(
        parts.len() - 2 <= MAX_HTACCESS_ACCESS_SELECTORS,
        "{}:{line_no}: too many access-control selectors",
        path.display()
    );
    let mut selectors = Vec::with_capacity(parts.len() - 2);
    for value in &parts[2..] {
        if value.eq_ignore_ascii_case("all") {
            selectors.push(AccessSelector::All);
        } else {
            let network = if let Ok(ip) = value.parse::<IpAddr>() {
                IpNet::from(ip)
            } else {
                value.parse::<IpNet>().with_context(|| format!(
                    "{}:{line_no}: unsupported {} source {value:?}; only all, IP and CIDR are supported to avoid weakening access control",
                    path.display(), parts[0]
                ))?
            };
            selectors.push(AccessSelector::Network(network));
        }
    }
    Ok(selectors)
}

fn unsupported(
    state: &mut ParseState,
    config: &Config,
    file: &Path,
    line: usize,
    message: String,
) -> Result<()> {
    if config.strict {
        bail!("{}:{line}: {message}", file.display());
    }
    state
        .unsupported
        .push(format!("{}:{line}: {message}", file.display()));
    Ok(())
}

fn read_htaccess_nofollow(path: &Path) -> Result<String> {
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)
            .with_context(|| format!("cannot safely open {}", path.display()))?
    };
    #[cfg(not(unix))]
    let mut file = {
        let metadata = fs::symlink_metadata(path)?;
        ensure!(
            !metadata.file_type().is_symlink(),
            "{} must not be a symlink",
            path.display()
        );
        fs::File::open(path)?
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file(),
        "{} is not a regular file",
        path.display()
    );
    ensure!(
        metadata.len() <= MAX_HTACCESS_FILE_BYTES,
        "{} exceeds the 128 KiB .htaccess limit",
        path.display()
    );
    let mut content = String::new();
    (&mut file)
        .take(MAX_HTACCESS_FILE_BYTES + 1)
        .read_to_string(&mut content)
        .with_context(|| format!("{} is not valid UTF-8", path.display()))?;
    ensure!(
        content.len() as u64 <= MAX_HTACCESS_FILE_BYTES,
        "{} exceeds the 128 KiB .htaccess limit",
        path.display()
    );
    Ok(content)
}
