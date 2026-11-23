// Request conditions of a location (routing rules beyond the path). All conditions of
// a location must hold (AND); each condition matches when any of its values matches
// (OR); `negate` inverts one condition. Locations that do not match are skipped and
// selection continues with the next candidate, so "OR" between rules is written as
// several locations.

/// Request attribute tested by a [`RouteCondition`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConditionSource {
    #[default]
    Header,
    Cookie,
    Query,
    Method,
    /// Client address as determined by RustProxy (trusted forwarding / Cloudflare).
    Ip,
    /// Request host name without port (useful with wildcard vhosts).
    Host,
    /// ISO country code from the GeoIP database or Cloudflare.
    Country,
}
impl ConditionSource {
    pub fn needs_name(self) -> bool {
        matches!(self, Self::Header | Self::Cookie | Self::Query)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    #[default]
    Equals,
    Exists,
    Prefix,
    Suffix,
    Contains,
    Regex,
    /// IP address or CIDR network (only for `ip`).
    Cidr,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RouteCondition {
    pub source: ConditionSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub operator: ConditionOperator,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub negate: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub ignore_case: bool,
}

pub const MAX_ROUTE_CONDITIONS: usize = 16;
const MAX_CONDITION_VALUES: usize = 64;

impl RouteCondition {
    pub fn validate(&self) -> Result<()> {
        self.compile().map(|_| ())
    }
    pub fn compile(&self) -> Result<CompiledCondition> {
        use ConditionOperator as Op;
        use ConditionSource as Src;
        let name = self.name.as_deref().unwrap_or("").trim();
        if self.source.needs_name() {
            ensure!(
                !name.is_empty() && name.len() <= 128,
                "condition on {:?} needs a name (1..128 characters)",
                self.source
            );
            if self.source == Src::Header {
                ensure!(
                    http::HeaderName::from_bytes(name.as_bytes()).is_ok(),
                    "condition header name {name:?} is not a valid HTTP header name"
                );
            } else {
                ensure!(
                    name.bytes()
                        .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b'=' | b'&' | b',')),
                    "condition cookie/query name must be printable ASCII without ; = & or ,"
                );
            }
        } else {
            ensure!(
                name.is_empty(),
                "a name is only used by header, cookie and query conditions"
            );
        }
        let allowed = match self.source {
            Src::Ip => matches!(self.operator, Op::Cidr),
            Src::Method | Src::Country => matches!(self.operator, Op::Equals),
            Src::Host => !matches!(self.operator, Op::Cidr | Op::Exists),
            Src::Header | Src::Cookie | Src::Query => !matches!(self.operator, Op::Cidr),
        };
        ensure!(
            allowed,
            "operator {:?} cannot be used with a {:?} condition",
            self.operator,
            self.source
        );
        let values: Vec<String> = self.values.iter().map(|v| v.trim().to_owned()).collect();
        if self.operator == Op::Exists {
            ensure!(values.is_empty(), "an exists condition takes no values");
        } else {
            ensure!(
                (1..=MAX_CONDITION_VALUES).contains(&values.len()),
                "condition needs 1..{MAX_CONDITION_VALUES} values"
            );
            for value in &values {
                ensure!(
                    !value.is_empty() && value.len() <= 1024 && !value.chars().any(char::is_control),
                    "condition values must be 1..1024 characters without control characters"
                );
            }
        }
        let fold = (self.ignore_case && self.source.needs_name()) || self.source == Src::Host;
        let matcher = match self.operator {
            Op::Exists => Matcher::Exists,
            Op::Cidr => Matcher::Cidr(
                values
                    .iter()
                    .map(|value| {
                        value
                            .parse::<ipnet::IpNet>()
                            .or_else(|_| value.parse::<IpAddr>().map(ipnet::IpNet::from))
                            .map(|net| net.trunc())
                            .map_err(|_| anyhow::anyhow!("invalid IP address or CIDR {value:?}"))
                    })
                    .collect::<Result<_>>()?,
            ),
            Op::Regex => Matcher::Regex(
                values
                    .iter()
                    .map(|value| {
                        regex::RegexBuilder::new(value)
                            .case_insensitive(fold)
                            .size_limit(1024 * 1024)
                            .dfa_size_limit(1024 * 1024)
                            .build()
                            .map_err(|_| anyhow::anyhow!("invalid or too complex regular expression {value:?}"))
                    })
                    .collect::<Result<_>>()?,
            ),
            op => {
                let mut list = values.clone();
                match self.source {
                    Src::Method => {
                        for value in &mut list {
                            *value = value.to_ascii_uppercase();
                            ensure!(
                                http::Method::from_bytes(value.as_bytes()).is_ok(),
                                "invalid HTTP method {value:?}"
                            );
                        }
                    }
                    Src::Country => {
                        for value in &mut list {
                            *value = value.to_ascii_uppercase();
                            ensure!(
                                value.len() == 2 && value.bytes().all(|b| b.is_ascii_uppercase()),
                                "country codes must be two letters (ISO 3166-1 alpha-2)"
                            );
                        }
                    }
                    Src::Host => {
                        for value in &mut list {
                            *value = value.trim_end_matches('.').to_ascii_lowercase();
                        }
                    }
                    _ => {
                        if fold {
                            for value in &mut list {
                                *value = value.to_lowercase();
                            }
                        }
                    }
                }
                match op {
                    Op::Equals => Matcher::Equals(list),
                    Op::Prefix => Matcher::Prefix(list),
                    Op::Suffix => Matcher::Suffix(list),
                    _ => Matcher::Contains(list),
                }
            }
        };
        Ok(CompiledCondition {
            source: self.source,
            name: (!name.is_empty()).then(|| name.to_owned()),
            matcher,
            negate: self.negate,
            fold,
        })
    }
}

#[derive(Debug, Clone)]
enum Matcher {
    Exists,
    Equals(Vec<String>),
    Prefix(Vec<String>),
    Suffix(Vec<String>),
    Contains(Vec<String>),
    Regex(Vec<regex::Regex>),
    Cidr(Vec<ipnet::IpNet>),
}

#[derive(Debug, Clone)]
pub struct CompiledCondition {
    source: ConditionSource,
    name: Option<String>,
    matcher: Matcher,
    negate: bool,
    fold: bool,
}

/// Request attributes available to location conditions.
#[derive(Debug, Clone, Copy)]
pub struct RouteRequest<'a> {
    pub method: &'a http::Method,
    pub headers: &'a http::HeaderMap,
    pub query: Option<&'a str>,
    pub host: &'a str,
    pub client_ip: IpAddr,
    pub country: Option<&'a str>,
}

impl CompiledCondition {
    pub fn source(&self) -> ConditionSource {
        self.source
    }
    fn values<'a>(&self, request: &RouteRequest<'a>) -> Vec<std::borrow::Cow<'a, str>> {
        use std::borrow::Cow;
        let name = self.name.as_deref().unwrap_or("");
        match self.source {
            ConditionSource::Header => request
                .headers
                .get_all(name)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .map(|v| Cow::Borrowed(v.trim()))
                .collect(),
            ConditionSource::Cookie => request
                .headers
                .get_all(http::header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .filter_map(|pair| pair.trim().split_once('='))
                .filter(|(n, _)| *n == name)
                .map(|(_, v)| Cow::Borrowed(v.trim()))
                .collect(),
            ConditionSource::Query => request
                .query
                .into_iter()
                .flat_map(|q| q.split('&'))
                .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
                .filter(|(n, _)| *n == name)
                .map(|(_, v)| Cow::Borrowed(v))
                .collect(),
            ConditionSource::Method => vec![Cow::Borrowed(request.method.as_str())],
            ConditionSource::Host => vec![Cow::Owned(
                request.host.trim_end_matches('.').to_ascii_lowercase(),
            )],
            ConditionSource::Country => request
                .country
                .map(|c| Cow::Owned(c.to_ascii_uppercase()))
                .into_iter()
                .collect(),
            ConditionSource::Ip => vec![Cow::Owned(
                crate::vhost::canonical_ip(request.client_ip).to_string(),
            )],
        }
    }
    pub fn matches(&self, request: &RouteRequest<'_>) -> bool {
        let raw = self.values(request);
        let fold = |value: &str| -> String {
            if self.fold && self.source != ConditionSource::Host {
                value.to_lowercase()
            } else {
                value.to_owned()
            }
        };
        let hit = match &self.matcher {
            Matcher::Exists => !raw.is_empty(),
            Matcher::Cidr(nets) => {
                let ip = crate::vhost::canonical_ip(request.client_ip);
                nets.iter().any(|net| net.contains(&ip))
            }
            Matcher::Regex(list) => raw.iter().any(|v| list.iter().any(|r| r.is_match(v))),
            Matcher::Equals(list) => raw
                .iter()
                .any(|v| list.iter().any(|p| fold(v) == *p)),
            Matcher::Prefix(list) => raw
                .iter()
                .any(|v| list.iter().any(|p| fold(v).starts_with(p.as_str()))),
            Matcher::Suffix(list) => raw
                .iter()
                .any(|v| list.iter().any(|p| fold(v).ends_with(p.as_str()))),
            Matcher::Contains(list) => raw
                .iter()
                .any(|v| list.iter().any(|p| fold(v).contains(p.as_str()))),
        };
        hit != self.negate
    }
}

/// All conditions of one location.
#[derive(Debug, Clone, Default)]
pub struct CompiledConditions(Vec<CompiledCondition>);
impl CompiledConditions {
    pub fn compile(conditions: &[RouteCondition]) -> Result<Option<Self>> {
        ensure!(
            conditions.len() <= MAX_ROUTE_CONDITIONS,
            "at most {MAX_ROUTE_CONDITIONS} conditions per location"
        );
        if conditions.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self(
            conditions
                .iter()
                .enumerate()
                .map(|(index, condition)| {
                    condition
                        .compile()
                        .with_context(|| format!("condition {}", index + 1))
                })
                .collect::<Result<_>>()?,
        )))
    }
    pub fn matches(&self, request: &RouteRequest<'_>) -> bool {
        self.0.iter().all(|condition| condition.matches(request))
    }
    /// Result of every condition, for the panel tester.
    pub fn explain(&self, request: &RouteRequest<'_>) -> Vec<bool> {
        self.0.iter().map(|condition| condition.matches(request)).collect()
    }
    pub fn needs_country(&self) -> bool {
        self.0
            .iter()
            .any(|condition| condition.source == ConditionSource::Country)
    }
}
