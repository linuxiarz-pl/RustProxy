use anyhow::Context as _;

const MAX_BAN_RULES: usize = 1024;
const DEFAULT_BAN_TTL_SECONDS: u64 = 3600;
const MAX_BAN_TTL_SECONDS: u64 = 604_800;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InvalidationOperation {
    Purge,
    Ban,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InvalidationSelector {
    Exact,
    Prefix,
    Tag,
    Regex,
    CacheKey,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvalidationRequest {
    pub operation: InvalidationOperation,
    pub selector: InvalidationSelector,
    pub value: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub vhost: Option<String>,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
    #[serde(default)]
    pub confirm_wide: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct InvalidationResult {
    pub operation: InvalidationOperation,
    pub selector: InvalidationSelector,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vhost: Option<String>,
    pub affected_entries: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ban_id: Option<u64>,
    pub elapsed_ms: u64,
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct BanView {
    pub id: u64,
    pub selector: InvalidationSelector,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vhost: Option<String>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone)]
struct SelectorMatcher {
    selector: InvalidationSelector,
    value: String,
    scheme: Option<String>,
    host: Option<String>,
    vhost: Option<String>,
    regex: Option<regex::Regex>,
}

#[derive(Clone)]
struct BanRule {
    id: u64,
    matcher: SelectorMatcher,
    created_at: SystemTime,
    expires_at: SystemTime,
}

fn canonical_url(scheme: &str, authority: &str, target: &str) -> String {
    format!("{scheme}://{authority}{target}")
}

fn normalized_matcher(request: &InvalidationRequest) -> Result<SelectorMatcher> {
    ensure!(!request.value.is_empty(), "invalidation value is required");
    ensure!(
        request.value.len() <= 8192,
        "invalidation value is too long"
    );
    if let Some(vhost) = &request.vhost {
        ensure!(
            !vhost.is_empty() && vhost.len() <= 64,
            "invalid vhost selector"
        );
    }
    if let Some(host) = &request.host {
        ensure!(
            !host.is_empty() && host.len() <= 253,
            "invalid host selector"
        );
    }
    let mut value = request.value.trim().to_owned();
    let mut scheme = None;
    let mut host = request
        .host
        .as_ref()
        .map(|value| value.to_ascii_lowercase());
    let regex =
        match request.selector {
            InvalidationSelector::Exact | InvalidationSelector::Prefix => {
                if value.starts_with("http://") || value.starts_with("https://") {
                    let url = url::Url::parse(&value).context("invalid purge URL")?;
                    ensure!(
                        url.username().is_empty() && url.password().is_none(),
                        "purge URL must not contain credentials"
                    );
                    ensure!(
                        url.fragment().is_none(),
                        "purge URL must not contain a fragment"
                    );
                    scheme = Some(url.scheme().to_ascii_lowercase());
                    let authority = match url.port() {
                        Some(port) => format!(
                            "{}:{port}",
                            url.host_str().context("purge URL host missing")?
                        ),
                        None => url.host_str().context("purge URL host missing")?.to_owned(),
                    };
                    host = Some(authority.to_ascii_lowercase());
                    value = url.path().to_owned();
                    if let Some(query) = url.query() {
                        value.push('?');
                        value.push_str(query);
                    }
                }
                ensure!(
                    value.starts_with('/'),
                    "exact/prefix invalidation must use an absolute URL or /path target"
                );
                None
            }
            InvalidationSelector::Tag => {
                ensure!(value.len() <= 128, "cache tag is too long");
                ensure!(
                    value.bytes().all(|b| b.is_ascii_alphanumeric()
                        || matches!(b, b'_' | b'-' | b'.' | b':' | b'/')),
                    "invalid cache tag"
                );
                None
            }
            InvalidationSelector::Regex => {
                ensure!(value.len() <= 512, "regex is too long");
                Some(
                    regex::RegexBuilder::new(&value)
                        .size_limit(1 << 20)
                        .build()
                        .context("invalid or too expensive regex")?,
                )
            }
            InvalidationSelector::CacheKey => {
                ensure!(
                    parse_key_hex(&value).is_some(),
                    "cache_key must be 64 hexadecimal characters"
                );
                value.make_ascii_lowercase();
                None
            }
        };
    Ok(SelectorMatcher {
        selector: request.selector,
        value,
        scheme,
        host,
        vhost: request.vhost.clone(),
        regex,
    })
}

fn requires_wide_confirmation(matcher: &SelectorMatcher) -> bool {
    match matcher.selector {
        InvalidationSelector::Prefix => matcher.value == "/",
        InvalidationSelector::Regex => true,
        _ => false,
    }
}

fn host_matches(matcher: &SelectorMatcher, scheme: &str, authority: &str, domain: &str) -> bool {
    if matcher
        .scheme
        .as_ref()
        .is_some_and(|wanted| !wanted.eq_ignore_ascii_case(scheme))
    {
        return false;
    }
    matcher.host.as_ref().is_none_or(|wanted| {
        wanted.eq_ignore_ascii_case(authority) || wanted.eq_ignore_ascii_case(domain)
    })
}

fn matcher_matches(
    matcher: &SelectorMatcher,
    storage_key: &Key,
    base_key: &Key,
    scope: &str,
    scheme: &str,
    authority: &str,
    domain: &str,
    target: &str,
    tags: &[String],
) -> bool {
    if matcher.vhost.as_ref().is_some_and(|wanted| wanted != scope) {
        return false;
    }
    match matcher.selector {
        InvalidationSelector::Exact => {
            host_matches(matcher, scheme, authority, domain) && target == matcher.value
        }
        InvalidationSelector::Prefix => {
            host_matches(matcher, scheme, authority, domain) && target.starts_with(&matcher.value)
        }
        InvalidationSelector::Tag => {
            host_matches(matcher, scheme, authority, domain)
                && tags.iter().any(|tag| tag == &matcher.value)
        }
        InvalidationSelector::Regex => {
            if !host_matches(matcher, scheme, authority, domain) {
                return false;
            }
            matcher
                .regex
                .as_ref()
                .is_some_and(|regex| regex.is_match(&canonical_url(scheme, authority, target)))
        }
        InvalidationSelector::CacheKey => {
            host_matches(matcher, scheme, authority, domain)
                && (key_hex(storage_key) == matcher.value || key_hex(base_key) == matcher.value)
        }
    }
}

impl BanRule {
    fn expired(&self, now: SystemTime) -> bool {
        now >= self.expires_at
    }

    fn matches_hot(&self, key: &Key, entry: &Entry, now: SystemTime) -> bool {
        !self.expired(now)
            && entry.created_at <= self.created_at
            && matcher_matches(
                &self.matcher,
                key,
                &entry.base_key,
                &entry.scope,
                &entry.scheme,
                &entry.authority,
                &entry.domain,
                &entry.target,
                &entry.tags,
            )
    }

    fn matches_cold(&self, key: &Key, entry: &ColdEntry, now: SystemTime) -> bool {
        !self.expired(now)
            && entry.created_at <= self.created_at
            && matcher_matches(
                &self.matcher,
                key,
                &entry.base_key,
                &entry.scope,
                &entry.scheme,
                &entry.authority,
                &entry.domain,
                &entry.target,
                &entry.tags,
            )
    }

    fn view(&self) -> BanView {
        BanView {
            id: self.id,
            selector: self.matcher.selector,
            value: self.matcher.value.clone(),
            scheme: self.matcher.scheme.clone(),
            host: self.matcher.host.clone(),
            vhost: self.matcher.vhost.clone(),
            created_at_ms: self
                .created_at
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64,
            expires_at_ms: self
                .expires_at
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64,
        }
    }
}
