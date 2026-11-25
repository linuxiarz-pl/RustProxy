pub const MAX_CACHE_RULES: usize = 128;
const MAX_RULE_CONDITIONS: usize = 16;
const MAX_RULE_ACTIONS: usize = 16;
const MAX_RULE_VALUES: usize = 64;
const MAX_RULE_VALUE_BYTES: usize = 512;
const MAX_RULE_REGEX_BYTES: usize = 1 << 16;
const MAX_RULE_TTL_SECONDS: u64 = 365 * 86_400;
const MAX_VCL_FLOW_BRANCHES: usize = 16;
const MAX_VCL_FLOW_CONDITIONS: usize = MAX_CACHE_RULES * MAX_RULE_CONDITIONS;
const PROTECTED_RULE_HEADERS: &[&str] = &[
    "connection",
    "content-length",
    "content-encoding",
    "content-range",
    "date",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "set-cookie",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "alt-svc",
];

fn request_rule_header_name(value: &str) -> Result<http::HeaderName> {
    let header = rule_header_name(value)?;
    let name = header.as_str();
    ensure!(
        !PROTECTED_RULE_HEADERS.contains(&name)
            && !matches!(
                name,
                "authorization"
                    | "cookie"
                    | "cache-control"
                    | "pragma"
                    | "range"
                    | "if-match"
                    | "if-none-match"
                    | "if-modified-since"
                    | "if-unmodified-since"
                    | "if-range"
                    | "forwarded"
                    | "via"
                    | "x-real-ip"
                    | "x-client-ip"
                    | "true-client-ip"
                    | "cf-connecting-ip"
                    | "content-type"
                    | "expect"
            )
            && !name.starts_with("x-forwarded-")
            && !name.starts_with("proxy-")
            && !name.starts_with("x-rustproxy-")
            && !name.starts_with("sec-")
            && !name.starts_with("if-"),
        "request header {header} cannot be changed by cache rules"
    );
    Ok(header)
}

fn yes_rule() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleStage {
    #[default]
    Request,
    Response,
    Deliver,
}

impl RuleStage {
    fn label(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Deliver => "deliver",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleMatch {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionField {
    Host,
    Url,
    Path,
    Extension,
    Method,
    Query,
    Header,
    Cookie,
    ClientIp,
    Status,
    ContentType,
    ResponseHeader,
}

impl ConditionField {
    fn needs_name(self) -> bool {
        matches!(
            self,
            Self::Query | Self::Header | Self::Cookie | Self::ResponseHeader
        )
    }
    fn response_only(self) -> bool {
        matches!(
            self,
            Self::Status | Self::ContentType | Self::ResponseHeader
        )
    }
    fn case_insensitive(self) -> bool {
        matches!(
            self,
            Self::Host | Self::Method | Self::Extension | Self::ContentType
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    Equals,
    Prefix,
    Suffix,
    Contains,
    Glob,
    Regex,
    Exists,
    Cidr,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuleCondition {
    pub field: ConditionField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub operator: ConditionOperator,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleAction {
    Pass,
    CookiePass,
    Lookup,
    SetRequestHeader {
        name: String,
        value: String,
    },
    RemoveRequestHeader {
        name: String,
    },
    StripCookies {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keep: Vec<String>,
    },

    RemoveNamedCookies {
        names: Vec<String>,
    },
    StripQuery {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        params: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_only: bool,
    },
    HashHeader {
        name: String,
    },
    HashCookie {
        name: String,
    },
    Ttl {
        seconds: u64,
    },
    Grace {
        seconds: u64,
    },
    NoStore,
    AllowStore,
    IgnoreCacheControl,
    StripSetCookie,
    SetBackendHeader {
        name: String,
        value: String,
    },
    RemoveBackendHeader {
        name: String,
    },
    SetHeader {
        name: String,
        value: String,
    },
    RemoveHeader {
        name: String,
    },
    DefaultHeader {
        name: String,
        value: String,
    },
}

impl RuleAction {
    fn stage(&self) -> RuleStage {
        match self {
            Self::Pass
            | Self::CookiePass
            | Self::Lookup
            | Self::SetRequestHeader { .. }
            | Self::RemoveRequestHeader { .. }
            | Self::StripCookies { .. }
            | Self::RemoveNamedCookies { .. }
            | Self::StripQuery { .. }
            | Self::HashHeader { .. }
            | Self::HashCookie { .. } => RuleStage::Request,
            Self::Ttl { .. }
            | Self::Grace { .. }
            | Self::NoStore
            | Self::AllowStore
            | Self::IgnoreCacheControl
            | Self::StripSetCookie
            | Self::SetBackendHeader { .. }
            | Self::RemoveBackendHeader { .. } => RuleStage::Response,
            Self::SetHeader { .. } | Self::RemoveHeader { .. } | Self::DefaultHeader { .. } => {
                RuleStage::Deliver
            }
        }
    }
    fn aspect(&self) -> Option<&'static str> {
        match self {
            Self::Pass | Self::CookiePass | Self::Lookup => Some("request_routing"),
            Self::StripCookies { .. } | Self::RemoveNamedCookies { .. } => Some("request_cookies"),
            Self::StripQuery { .. } => Some("request_query"),
            Self::Ttl { .. } => Some("ttl"),
            Self::Grace { .. } => Some("grace"),
            Self::NoStore | Self::AllowStore => Some("store"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default = "yes_rule")]
    pub enabled: bool,
    #[serde(default)]
    pub stage: RuleStage,
    #[serde(default, rename = "match")]
    pub match_mode: RuleMatch,
    #[serde(default)]
    pub conditions: Vec<RuleCondition>,
    pub actions: Vec<RuleAction>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hash_stage: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcl_flow: Option<VclFlow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vhosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VclFlow {
    pub version: u8,
    pub group: String,
    pub index: u16,
    pub count: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<VclGuard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<VclBranch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VclGuard {
    pub entry: u16,
    pub branch: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VclBranch {
    pub any: Vec<Vec<RuleCondition>>,
}

fn validate_vcl_flow_node(rule: &Rule) -> Result<()> {
    let Some(flow) = &rule.vcl_flow else {
        return Ok(());
    };
    ensure!(
        flow.version == 1,
        "cache rule {}: unsupported VCL flow version",
        rule.id
    );
    ensure!(
        flow.group.len() <= 64 && crate::config::valid_id(&flow.group),
        "cache rule {}: invalid VCL flow group",
        rule.id
    );
    ensure!(
        flow.count > 0 && usize::from(flow.count) <= MAX_CACHE_RULES && flow.index < flow.count,
        "cache rule {}: invalid VCL flow position",
        rule.id
    );
    ensure!(
        rule.conditions.is_empty() && rule.match_mode == RuleMatch::All,
        "cache rule {}: VCL flow conditions belong to branch-entry markers",
        rule.id
    );
    ensure!(
        flow.guards.len() <= MAX_RULE_CONDITIONS,
        "cache rule {}: VCL flow nesting exceeds {MAX_RULE_CONDITIONS}",
        rule.id
    );
    ensure!(
        flow.branches.len() <= MAX_VCL_FLOW_BRANCHES,
        "cache rule {}: too many VCL branches",
        rule.id
    );
    if !flow.branches.is_empty() {
        ensure!(
            rule.actions.is_empty() && !rule.stop,
            "cache rule {}: VCL branch-entry markers cannot contain actions or stop",
            rule.id
        );
    }
    let mut conditions = 0;
    for (branch_index, branch) in flow.branches.iter().enumerate() {
        ensure!(
            !branch.any.is_empty() && branch.any.len() <= MAX_CACHE_RULES,
            "cache rule {}: invalid VCL branch clause count",
            rule.id
        );
        for clause in &branch.any {
            ensure!(
                clause.len() <= MAX_RULE_CONDITIONS,
                "cache rule {}: too many conditions in a VCL clause",
                rule.id
            );
            if clause.is_empty() {
                ensure!(
                    branch.any.len() == 1 && branch_index + 1 == flow.branches.len(),
                    "cache rule {}: unconditional VCL branch must be the final branch",
                    rule.id
                );
            }
            conditions += clause.len();
        }
    }
    ensure!(
        conditions <= MAX_VCL_FLOW_CONDITIONS,
        "cache rule {}: VCL flow condition limit exceeded",
        rule.id
    );
    Ok(())
}

fn vcl_branch_without_cookie(branch: &VclBranch) -> Option<bool> {
    let mut unknown_clause = false;
    for clause in &branch.any {
        let mut unknown_atom = false;
        let mut false_atom = false;
        for condition in clause {
            let cookie = condition.field == ConditionField::Cookie
                || (condition.field == ConditionField::Header
                    && condition
                        .name
                        .as_deref()
                        .is_some_and(|name| name.trim().eq_ignore_ascii_case("cookie")));
            if cookie {
                if !condition.negate {
                    false_atom = true;
                    break;
                }
            } else {
                unknown_atom = true;
            }
        }
        if !false_atom {
            if !unknown_atom {
                return Some(true);
            }
            unknown_clause = true;
        }
    }
    if unknown_clause {
        None
    } else {
        Some(false)
    }
}

fn vcl_guard_requires_cookie(guard: &VclGuard, group: &[Rule]) -> bool {
    let Some(entry) = group
        .get(usize::from(guard.entry))
        .and_then(|rule| rule.vcl_flow.as_ref())
    else {
        return false;
    };
    entry
        .branches
        .get(usize::from(guard.branch))
        .is_some_and(|branch| vcl_branch_without_cookie(branch) == Some(false))
        || entry
            .branches
            .iter()
            .take(usize::from(guard.branch))
            .any(|branch| vcl_branch_without_cookie(branch) == Some(true))
}

fn validate_vcl_flows(rules: &[Rule]) -> Result<()> {
    let mut groups = HashSet::new();
    let mut position = 0;
    while let Some(first) = rules.get(position) {
        let Some(first_flow) = &first.vcl_flow else {
            position += 1;
            continue;
        };
        validate_vcl_flow_node(first)?;
        ensure!(
            first_flow.index == 0 && groups.insert(first_flow.group.as_str()),
            "VCL flow group {} is reordered, incomplete or duplicated; keep each import together",
            first_flow.group
        );
        let end = position + usize::from(first_flow.count);
        ensure!(
            end <= rules.len(),
            "VCL flow group {} is incomplete",
            first_flow.group
        );
        let group = &rules[position..end];
        let mut open = vec![false; group.len()];
        let mut last_branch = vec![None; group.len()];
        let mut condition_count = 0usize;
        for (index, rule) in group.iter().enumerate() {
            let flow = rule.vcl_flow.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "VCL flow group {} is interrupted by a flat rule",
                    first_flow.group
                )
            })?;
            validate_vcl_flow_node(rule)?;
            ensure!(
                flow.group == first_flow.group
                    && flow.count == first_flow.count
                    && usize::from(flow.index) == index,
                "VCL flow group {} must remain complete and in its original order",
                first_flow.group
            );
            ensure!(
                rule.enabled == first.enabled && rule.vhosts == first.vhosts,
                "VCL flow group {} must use one enabled state and vhost scope",
                first_flow.group
            );
            for (depth, guard) in flow.guards.iter().enumerate() {
                let entry_index = usize::from(guard.entry);
                ensure!(
                    entry_index < index && open[entry_index],
                    "cache rule {}: VCL guard must reference an open earlier branch entry",
                    rule.id
                );
                let entry_rule = &group[entry_index];
                let entry = entry_rule
                    .vcl_flow
                    .as_ref()
                    .expect("earlier group node validated");
                ensure!(
                    entry_rule.stage == rule.stage && entry_rule.hash_stage == rule.hash_stage,
                    "cache rule {}: VCL guard cannot cross hooks",
                    rule.id
                );
                ensure!(
                    usize::from(guard.branch) < entry.branches.len()
                        && entry.guards.as_slice() == &flow.guards[..depth],
                    "cache rule {}: invalid VCL guard ancestry or branch",
                    rule.id
                );
                ensure!(
                    last_branch[entry_index].is_none_or(|previous| guard.branch >= previous),
                    "cache rule {}: VCL branches cannot be reordered or re-entered",
                    rule.id
                );
                last_branch[entry_index] = Some(guard.branch);
            }
            for (entry, active) in open.iter_mut().enumerate().take(index) {
                if !flow
                    .guards
                    .iter()
                    .any(|guard| usize::from(guard.entry) == entry)
                {
                    *active = false;
                }
            }
            open[index] = !flow.branches.is_empty();
            condition_count += flow
                .branches
                .iter()
                .flat_map(|branch| &branch.any)
                .map(Vec::len)
                .sum::<usize>();
            ensure!(
                condition_count <= MAX_VCL_FLOW_CONDITIONS,
                "VCL flow group {} exceeds {MAX_VCL_FLOW_CONDITIONS} condition nodes",
                flow.group
            );
            if rule
                .actions
                .iter()
                .any(|action| matches!(action, RuleAction::CookiePass))
            {
                ensure!(flow.guards.iter().any(|guard| vcl_guard_requires_cookie(guard, group)),
                    "cache rule {}: cookie_pass needs a branch guaranteed to require Cookie; use pass otherwise", rule.id);
            }
        }
        position = end;
    }
    Ok(())
}

fn rule_header_name(value: &str) -> Result<http::HeaderName> {
    let name = http::HeaderName::from_bytes(value.trim().as_bytes())
        .map_err(|_| anyhow::anyhow!("invalid header name {value:?}"))?;
    Ok(name)
}

fn valid_cookie_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&byte))
}

fn valid_cookie_remove_selector(value: &str) -> bool {
    if value.len() > 128 {
        return false;
    }
    match value.strip_suffix('*') {
        Some(prefix) => prefix.len() >= 3 && !prefix.contains('*') && valid_cookie_name(prefix),
        None => !value.contains('*') && valid_cookie_name(value),
    }
}

fn cookie_remove_selector_matches(selector: &str, name: &str) -> bool {
    match selector.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => selector == name,
    }
}

fn valid_query_pattern(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'&' && byte != b'=' && byte != b'#')
}

pub fn validate_rules(rules: &[Rule], global: bool) -> Result<()> {
    ensure!(
        rules.len() <= MAX_CACHE_RULES,
        "at most {MAX_CACHE_RULES} cache rules are supported"
    );
    let mut ids = HashSet::new();
    for rule in rules {
        compile_rule(rule, RuleOrigin::Global, "")?;
        ensure!(
            ids.insert(rule.id.as_str()),
            "duplicate cache rule id {}",
            rule.id
        );
        ensure!(
            global || rule.vhosts.is_empty(),
            "vhost cache rule {} cannot list vhosts",
            rule.id
        );
        for vhost in &rule.vhosts {
            ensure!(
                crate::config::valid_id(vhost),
                "cache rule {} lists an invalid vhost id",
                rule.id
            );
        }
    }
    validate_vcl_flows(rules)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOrigin {
    Vhost,
    Global,
}

#[derive(Debug)]
enum Matcher {
    Exact(Vec<String>),
    Prefix(Vec<String>),
    Suffix(Vec<String>),
    Contains(Vec<String>),
    Glob(Vec<Vec<String>>),
    Regex(regex::Regex),
    Exists,
    Cidr(Vec<ipnet::IpNet>),
    Status(Vec<(u16, u16)>),
}

impl Matcher {
    fn test(&self, value: &str) -> bool {
        match self {
            Self::Exact(values) => values.iter().any(|item| item == value),
            Self::Prefix(values) => values.iter().any(|item| value.starts_with(item.as_str())),
            Self::Suffix(values) => values.iter().any(|item| value.ends_with(item.as_str())),
            Self::Contains(values) => values.iter().any(|item| value.contains(item.as_str())),
            Self::Glob(patterns) => patterns.iter().any(|parts| glob_match(parts, value)),
            Self::Regex(regex) => regex.is_match(value),
            Self::Exists => true,
            Self::Cidr(nets) => value
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| nets.iter().any(|net| net.contains(&ip))),
            Self::Status(ranges) => value.parse::<u16>().is_ok_and(|code| {
                ranges
                    .iter()
                    .any(|(low, high)| (*low..=*high).contains(&code))
            }),
        }
    }
}

fn glob_parts(pattern: &str) -> Vec<String> {
    pattern.split('*').map(str::to_owned).collect()
}

fn glob_match(parts: &[String], value: &str) -> bool {
    if parts.len() == 1 {
        return parts[0] == value;
    }
    let (first, rest) = parts.split_first().unwrap_or((&parts[0], &[]));
    let Some(mut remaining) = value.strip_prefix(first.as_str()) else {
        return false;
    };
    let (last, middle) = rest.split_last().unwrap_or((&parts[0], &[]));
    for part in middle {
        match remaining.find(part.as_str()) {
            Some(index) => remaining = &remaining[index + part.len()..],
            None => return false,
        }
    }
    remaining.len() >= last.len() && remaining.ends_with(last.as_str())
}

fn status_range(value: &str) -> Option<(u16, u16)> {
    let value = value.trim().to_ascii_lowercase();
    if value.len() == 3 && value.ends_with("xx") {
        let class = value[..1]
            .parse::<u16>()
            .ok()
            .filter(|class| (1..=5).contains(class))?;
        return Some((class * 100, class * 100 + 99));
    }
    if let Some((low, high)) = value.split_once('-') {
        let low = low.trim().parse::<u16>().ok()?;
        let high = high.trim().parse::<u16>().ok()?;
        return ((100..=599).contains(&low) && (low..=599).contains(&high)).then_some((low, high));
    }
    let code = value
        .parse::<u16>()
        .ok()
        .filter(|code| (100..=599).contains(code))?;
    Some((code, code))
}

#[derive(Debug)]
struct CompiledCondition {
    field: ConditionField,
    name: Option<String>,
    header: Option<http::HeaderName>,
    matcher: Matcher,
    negate: bool,
}

#[derive(Debug)]
pub struct CompiledRule {
    pub id: String,
    pub name: String,
    pub origin: RuleOrigin,
    pub stage: RuleStage,
    match_mode: RuleMatch,
    conditions: Vec<CompiledCondition>,
    actions: Vec<RuleAction>,
    stop: bool,
    hash_stage: bool,
    vcl_flow: Option<CompiledVclFlow>,
    counter: Arc<AtomicU64>,
}

#[derive(Debug)]
struct CompiledVclFlow {
    group: String,
    index: u16,
    guards: Vec<VclGuard>,
    branches: Vec<Vec<Vec<CompiledCondition>>>,
}

type VclChoices<'a> = HashMap<(RuleOrigin, &'a str, u16), Option<u16>>;

fn compile_condition(condition: &RuleCondition, stage: RuleStage) -> Result<CompiledCondition> {
    ensure!(
        !(condition.field.response_only() && stage == RuleStage::Request),
        "response conditions cannot be used in request rules"
    );
    let name = condition
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    ensure!(
        condition.field.needs_name() == name.is_some(),
        "condition {:?} {} a name",
        condition.field,
        if condition.field.needs_name() {
            "needs"
        } else {
            "does not take"
        }
    );
    let mut header = None;
    if let Some(name) = name {
        match condition.field {
            ConditionField::Header | ConditionField::ResponseHeader => {
                header = Some(rule_header_name(name)?)
            }
            ConditionField::Cookie => ensure!(valid_cookie_name(name), "invalid cookie name"),
            ConditionField::Query => {
                ensure!(valid_query_pattern(name), "invalid query parameter name")
            }
            _ => {}
        }
    }
    ensure!(
        condition.values.len() <= MAX_RULE_VALUES,
        "too many condition values"
    );
    ensure!(
        condition.values.iter().all(
            |value| value.len() <= MAX_RULE_VALUE_BYTES && !value.chars().any(char::is_control)
        ),
        "condition values must be at most {MAX_RULE_VALUE_BYTES} bytes without control characters"
    );
    let fold = condition.field.case_insensitive();
    let values: Vec<String> = condition
        .values
        .iter()
        .map(|value| {
            let value = if condition.field == ConditionField::Extension {
                value.trim().trim_start_matches('.')
            } else {
                value.as_str()
            };
            if fold {
                value.to_ascii_lowercase()
            } else {
                value.to_owned()
            }
        })
        .collect();
    let needs_values = condition.operator != ConditionOperator::Exists;
    ensure!(
        needs_values == !values.is_empty(),
        "operator {:?} {} values",
        condition.operator,
        if needs_values {
            "needs"
        } else {
            "does not take"
        }
    );
    ensure!(
        condition.operator != ConditionOperator::Exists || condition.field.needs_name(),
        "exists is only available for query, header and cookie conditions"
    );
    ensure!(
        (condition.operator == ConditionOperator::Cidr)
            == (condition.field == ConditionField::ClientIp),
        "client IP conditions use the cidr operator only"
    );
    let matcher = match condition.operator {
        ConditionOperator::Equals if condition.field == ConditionField::Status => Matcher::Status(
            values
                .iter()
                .map(|value| {
                    status_range(value).ok_or_else(|| anyhow::anyhow!("invalid status {value:?}"))
                })
                .collect::<Result<_>>()?,
        ),
        _ if condition.field == ConditionField::Status => {
            anyhow::bail!("status conditions use the equals operator (200, 4xx, 500-599)")
        }
        ConditionOperator::Equals => Matcher::Exact(values),
        ConditionOperator::Prefix => Matcher::Prefix(values),
        ConditionOperator::Suffix => Matcher::Suffix(values),
        ConditionOperator::Contains => Matcher::Contains(values),
        ConditionOperator::Glob => {
            Matcher::Glob(values.iter().map(|value| glob_parts(value)).collect())
        }
        ConditionOperator::Regex => {
            let joined = if values.len() == 1 {
                values[0].clone()
            } else {
                values
                    .iter()
                    .map(|value| format!("(?:{value})"))
                    .collect::<Vec<_>>()
                    .join("|")
            };
            let regex = regex::RegexBuilder::new(&joined)
                .case_insensitive(fold)
                .size_limit(MAX_RULE_REGEX_BYTES * 16)
                .dfa_size_limit(MAX_RULE_REGEX_BYTES * 16)
                .build()
                .map_err(|error| anyhow::anyhow!("invalid regular expression: {error}"))?;
            Matcher::Regex(regex)
        }
        ConditionOperator::Exists => Matcher::Exists,
        ConditionOperator::Cidr => Matcher::Cidr(
            values
                .iter()
                .map(|value| {
                    let value = value.trim();
                    if value.contains('/') {
                        value
                            .parse::<ipnet::IpNet>()
                            .map_err(|_| anyhow::anyhow!("invalid CIDR {value:?}"))
                    } else {
                        value
                            .parse::<std::net::IpAddr>()
                            .map(ipnet::IpNet::from)
                            .map_err(|_| anyhow::anyhow!("invalid IP address {value:?}"))
                    }
                })
                .collect::<Result<_>>()?,
        ),
    };
    Ok(CompiledCondition {
        field: condition.field,
        name: name.map(str::to_owned),
        header,
        matcher,
        negate: condition.negate,
    })
}

fn validate_action(action: &RuleAction) -> Result<()> {
    match action {
        RuleAction::SetRequestHeader { name, value } => {
            request_rule_header_name(name)?;
            ensure!(
                value.len() <= 1024 && HeaderValue::from_str(value).is_ok(),
                "invalid request header value"
            );
        }
        RuleAction::RemoveRequestHeader { name } => {
            request_rule_header_name(name)?;
        }
        RuleAction::StripCookies { keep } => {
            ensure!(keep.len() <= MAX_RULE_VALUES, "too many cookie names");
            ensure!(
                keep.iter().all(|name| valid_cookie_name(name)),
                "invalid cookie name"
            );
        }
        RuleAction::RemoveNamedCookies { names } => {
            ensure!(
                !names.is_empty() && names.len() <= MAX_RULE_VALUES,
                "remove_named_cookies requires 1 to 64 cookie names or prefix* selectors"
            );
            ensure!(
                names.iter().all(|name| valid_cookie_remove_selector(name)),
                "invalid cookie removal selector (use an exact name or prefix*)"
            );
        }
        RuleAction::StripQuery { params, keep_only } => {
            ensure!(
                !params.is_empty() || !keep_only,
                "keep only needs at least one parameter"
            );
            ensure!(params.len() <= MAX_RULE_VALUES, "too many query parameters");
            ensure!(
                params.iter().all(|name| valid_query_pattern(name)),
                "invalid query parameter pattern"
            );
        }
        RuleAction::HashHeader { name } => {
            let header = rule_header_name(name)?;
            ensure!(
                header != http::header::AUTHORIZATION,
                "Authorization cannot be added to a shared cache key"
            );
        }
        RuleAction::HashCookie { name } => ensure!(valid_cookie_name(name), "invalid cookie name"),
        RuleAction::Ttl { seconds } | RuleAction::Grace { seconds } => {
            ensure!(
                *seconds <= MAX_RULE_TTL_SECONDS,
                "TTL and grace are limited to one year"
            )
        }
        RuleAction::SetBackendHeader { name, value }
        | RuleAction::SetHeader { name, value }
        | RuleAction::DefaultHeader { name, value } => {
            let header = rule_header_name(name)?;
            ensure!(
                !PROTECTED_RULE_HEADERS.contains(&header.as_str()),
                "header {header} cannot be changed by cache rules"
            );
            ensure!(
                value.len() <= 1024 && HeaderValue::from_str(value).is_ok(),
                "invalid header value"
            );
        }
        RuleAction::RemoveBackendHeader { name } | RuleAction::RemoveHeader { name } => {
            let header = rule_header_name(name)?;
            ensure!(
                !PROTECTED_RULE_HEADERS.contains(&header.as_str()),
                "header {header} cannot be changed by cache rules"
            );
        }
        RuleAction::Pass
        | RuleAction::CookiePass
        | RuleAction::Lookup
        | RuleAction::NoStore
        | RuleAction::AllowStore
        | RuleAction::IgnoreCacheControl
        | RuleAction::StripSetCookie => {}
    }
    Ok(())
}

static RULE_COUNTERS: std::sync::LazyLock<Mutex<HashMap<String, Arc<AtomicU64>>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

fn rule_counter(origin: RuleOrigin, scope: &str, id: &str) -> Arc<AtomicU64> {
    let key = match origin {
        RuleOrigin::Global => format!("global:{id}"),
        RuleOrigin::Vhost => format!("vhost:{scope}:{id}"),
    };
    let mut counters = RULE_COUNTERS.lock().unwrap_or_else(|e| e.into_inner());
    if counters.len() > 16_384 && !counters.contains_key(&key) {
        counters.retain(|_, counter| Arc::strong_count(counter) > 1);
    }
    counters
        .entry(key)
        .or_insert_with(|| Arc::new(AtomicU64::new(0)))
        .clone()
}

pub fn rule_hit_counts() -> BTreeMap<String, u64> {
    RULE_COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(key, counter)| (key.clone(), counter.load(Ordering::Relaxed)))
        .collect()
}

fn condition_tests_cookie(condition: &RuleCondition) -> bool {
    !condition.negate
        && match condition.field {
            ConditionField::Cookie => true,
            ConditionField::Header => condition
                .name
                .as_deref()
                .is_some_and(|name| name.trim().eq_ignore_ascii_case("cookie")),
            _ => false,
        }
}

fn compile_rule(rule: &Rule, origin: RuleOrigin, scope: &str) -> Result<CompiledRule> {
    validate_vcl_flow_node(rule)?;
    ensure!(
        crate::config::valid_id(&rule.id),
        "invalid cache rule id {:?}",
        rule.id
    );
    ensure!(
        rule.name.len() <= 96 && !rule.name.chars().any(char::is_control),
        "cache rule names must be at most 96 characters"
    );
    ensure!(
        rule.conditions.len() <= MAX_RULE_CONDITIONS,
        "cache rule {} has too many conditions",
        rule.id
    );
    ensure!(
        (!rule.actions.is_empty()
            || rule.stop
            || rule
                .vcl_flow
                .as_ref()
                .is_some_and(|flow| !flow.branches.is_empty()))
            && rule.actions.len() <= MAX_RULE_ACTIONS,
        "cache rule {} needs 1-{MAX_RULE_ACTIONS} actions, or a terminal return",
        rule.id
    );
    ensure!(
        !rule.hash_stage || rule.stage == RuleStage::Request,
        "cache rule {}: hash_stage requires the request stage",
        rule.id
    );
    for action in &rule.actions {
        ensure!(
            action.stage() == rule.stage,
            "cache rule {}: action is not available in the {} stage",
            rule.id,
            rule.stage.label()
        );
        validate_action(action)
            .map_err(|error| anyhow::anyhow!("cache rule {}: {error}", rule.id))?;
    }
    if rule.vcl_flow.is_none()
        && rule
            .actions
            .iter()
            .any(|action| matches!(action, RuleAction::CookiePass))
    {
        ensure!(
            rule.conditions.iter().any(condition_tests_cookie),
            "cache rule {}: cookie_pass needs at least one non-negated Cookie condition; use pass for other bypass rules",
            rule.id
        );
    }
    let conditions = rule
        .conditions
        .iter()
        .map(|condition| compile_condition(condition, rule.stage))
        .collect::<Result<Vec<_>>>()
        .map_err(|error| anyhow::anyhow!("cache rule {}: {error}", rule.id))?;
    let vcl_flow = rule
        .vcl_flow
        .as_ref()
        .map(|flow| {
            let branches = flow
                .branches
                .iter()
                .map(|branch| {
                    branch
                        .any
                        .iter()
                        .map(|clause| {
                            clause
                                .iter()
                                .map(|condition| compile_condition(condition, rule.stage))
                                .collect::<Result<Vec<_>>>()
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<Vec<_>>>()?;
            Ok::<_, anyhow::Error>(CompiledVclFlow {
                group: flow.group.clone(),
                index: flow.index,
                guards: flow.guards.clone(),
                branches,
            })
        })
        .transpose()
        .map_err(|error| anyhow::anyhow!("cache rule {}: {error}", rule.id))?;
    Ok(CompiledRule {
        id: rule.id.clone(),
        name: rule.name.clone(),
        origin,
        stage: rule.stage,
        match_mode: rule.match_mode,
        conditions,
        actions: rule.actions.clone(),
        stop: rule.stop,
        hash_stage: rule.hash_stage,
        vcl_flow,
        counter: rule_counter(origin, scope, &rule.id),
    })
}

#[derive(Debug, Default)]
pub struct CompiledRules {
    request: Vec<CompiledRule>,
    hash: Vec<CompiledRule>,
    response: Vec<CompiledRule>,
    deliver: Vec<CompiledRule>,
}

impl CompiledRules {
    pub fn compile(
        vhost_id: &str,
        vhost: &[Rule],
        global: &[Rule],
        ignore_global: bool,
    ) -> Result<Self> {
        validate_vcl_flows(vhost)?;
        validate_vcl_flows(global)?;
        let mut compiled = Self::default();
        let globals = global
            .iter()
            .filter(|rule| {
                !ignore_global
                    && (rule.vhosts.is_empty() || rule.vhosts.iter().any(|id| id == vhost_id))
            })
            .map(|rule| (rule, RuleOrigin::Global));
        for (rule, origin) in vhost
            .iter()
            .map(|rule| (rule, RuleOrigin::Vhost))
            .chain(globals)
        {
            if !rule.enabled {
                continue;
            }
            let item = compile_rule(rule, origin, vhost_id)?;
            match item.stage {
                RuleStage::Request if item.hash_stage => compiled.hash.push(item),
                RuleStage::Request => compiled.request.push(item),
                RuleStage::Response => compiled.response.push(item),
                RuleStage::Deliver => compiled.deliver.push(item),
            }
        }
        Ok(compiled)
    }
    pub fn is_empty(&self) -> bool {
        self.request.is_empty()
            && self.hash.is_empty()
            && self.response.is_empty()
            && self.deliver.is_empty()
    }
    pub fn has_deliver_rules(&self) -> bool {
        !self.deliver.is_empty()
    }
    pub fn has_late_rules(&self) -> bool {
        !self.response.is_empty() || !self.deliver.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct RuleRequest {
    pub host: String,
    pub path: String,
    pub query: Option<String>,
    pub method: Method,
    pub headers: HeaderMap,
    pub client_ip: Option<std::net::IpAddr>,
}

fn cookie_values(headers: &HeaderMap) -> impl Iterator<Item = (&str, &str)> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| {
            let pair = pair.trim();
            if pair.is_empty() {
                return None;
            }
            Some(pair.split_once('=').unwrap_or((pair, "")))
        })
}

fn query_pairs(query: &str) -> impl Iterator<Item = (&str, &str)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
}

fn query_name_matches(pattern: &str, name: &str) -> bool {
    if pattern.contains('*') {
        glob_match(&glob_parts(pattern), name)
    } else {
        pattern == name
    }
}

impl CompiledCondition {
    fn values<'a>(
        &self,
        request: &'a RuleRequest,
        response: Option<(StatusCode, &'a HeaderMap)>,
    ) -> Vec<std::borrow::Cow<'a, str>> {
        use std::borrow::Cow;
        let name = self.name.as_deref().unwrap_or("");
        match self.field {
            ConditionField::Host => vec![Cow::Owned(request.host.to_ascii_lowercase())],
            ConditionField::Url => vec![match &request.query {
                Some(query) => Cow::Owned(format!("{}?{}", request.path, query)),
                None => Cow::Borrowed(request.path.as_str()),
            }],
            ConditionField::Path => vec![Cow::Borrowed(request.path.as_str())],
            ConditionField::Extension => {
                let last = request.path.rsplit('/').next().unwrap_or("");
                vec![Cow::Owned(
                    last.rsplit_once('.')
                        .map(|(_, ext)| ext.to_ascii_lowercase())
                        .unwrap_or_default(),
                )]
            }
            ConditionField::Method => {
                vec![Cow::Owned(request.method.as_str().to_ascii_lowercase())]
            }
            ConditionField::Query => request
                .query
                .as_deref()
                .map(|query| {
                    query_pairs(query)
                        .filter(|(key, _)| query_name_matches(name, key))
                        .map(|(_, value)| Cow::Borrowed(value))
                        .collect()
                })
                .unwrap_or_default(),
            ConditionField::Header => self
                .header
                .as_ref()
                .map(|header| {
                    if header.as_str() == http::header::COOKIE.as_str() {
                        let mut parts = Vec::new();
                        for value in request.headers.get_all(header).iter() {
                            match value.to_str() {
                                Ok(text) => parts.push(text),
                                Err(_) => return vec![Cow::Borrowed("")],
                            }
                        }
                        return if parts.is_empty() {
                            Vec::new()
                        } else {
                            vec![Cow::Owned(parts.join("; "))]
                        };
                    }
                    request
                        .headers
                        .get_all(header)
                        .iter()
                        .filter_map(|v| v.to_str().ok())
                        .map(Cow::Borrowed)
                        .collect()
                })
                .unwrap_or_default(),
            ConditionField::Cookie => cookie_values(&request.headers)
                .filter(|(key, _)| *key == name)
                .map(|(_, value)| Cow::Borrowed(value))
                .collect(),
            ConditionField::ClientIp => request
                .client_ip
                .map(|ip| vec![Cow::Owned(ip.to_string())])
                .unwrap_or_default(),
            ConditionField::Status => response
                .map(|(status, _)| vec![Cow::Owned(status.as_u16().to_string())])
                .unwrap_or_default(),
            ConditionField::ContentType => response
                .and_then(|(_, headers)| headers.get(http::header::CONTENT_TYPE))
                .and_then(|value| value.to_str().ok())
                .map(|value| {
                    vec![Cow::Owned(
                        value
                            .split(';')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase(),
                    )]
                })
                .unwrap_or_default(),
            ConditionField::ResponseHeader => match (response, self.header.as_ref()) {
                (Some((_, headers)), Some(header)) => headers
                    .get_all(header)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .map(Cow::Borrowed)
                    .collect(),
                _ => Vec::new(),
            },
        }
    }
    fn matches(&self, request: &RuleRequest, response: Option<(StatusCode, &HeaderMap)>) -> bool {
        let values = self.values(request, response);
        let found = match self.matcher {
            Matcher::Exists => !values.is_empty(),
            _ => values.iter().any(|value| self.matcher.test(value)),
        };
        found != self.negate
    }
}

impl CompiledRule {
    fn matches_with_flow<'a>(
        &'a self,
        request: &RuleRequest,
        response: Option<(StatusCode, &HeaderMap)>,
        choices: &mut VclChoices<'a>,
    ) -> bool {
        let Some(flow) = &self.vcl_flow else {
            return self.matches(request, response);
        };
        if !flow.guards.iter().all(|guard| {
            choices.get(&(self.origin, flow.group.as_str(), guard.entry))
                == Some(&Some(guard.branch))
        }) {
            return false;
        }
        if !flow.branches.is_empty() {
            let selected = flow
                .branches
                .iter()
                .position(|branch| {
                    branch.iter().any(|clause| {
                        clause
                            .iter()
                            .all(|condition| condition.matches(request, response))
                    })
                })
                .map(|branch| branch as u16);
            choices.insert((self.origin, flow.group.as_str(), flow.index), selected);
            return false;
        }
        self.matches(request, response)
    }

    fn matches(&self, request: &RuleRequest, response: Option<(StatusCode, &HeaderMap)>) -> bool {
        if self.conditions.is_empty() {
            return true;
        }
        match self.match_mode {
            RuleMatch::All => self
                .conditions
                .iter()
                .all(|condition| condition.matches(request, response)),
            RuleMatch::Any => self
                .conditions
                .iter()
                .any(|condition| condition.matches(request, response)),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RuleMatchInfo {
    pub id: String,
    pub name: String,
    pub origin: RuleOrigin,
    pub stage: RuleStage,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RuleOverride {
    pub aspect: &'static str,
    pub winner: String,
    pub ignored: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RequestRuleOutcome {
    pub pass: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pass_cookie_guard: bool,
    pub lookup: Option<String>,
    pub header_edits: Vec<BackendHeaderEdit>,
    pub strip_cookies: Option<Vec<String>>,
    pub remove_named_cookies: Vec<String>,
    pub query_edits: Vec<(Vec<String>, bool)>,
    pub hash: Vec<String>,
    pub matched: Vec<RuleMatchInfo>,
    pub overridden: Vec<RuleOverride>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackendHeaderEdit {
    Set { name: String, value: String },
    Remove { name: String },
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct ResponseOverrides {
    pub ttl: Option<u64>,
    pub grace: Option<u64>,
    pub no_store: bool,
    pub ignore_cache_control: bool,
    pub strip_set_cookie: bool,
    /// Ordered backend header mutations. Global rules cannot replace vhost edits.
    pub header_edits: Vec<BackendHeaderEdit>,
}

impl ResponseOverrides {
    pub const NONE: Self = Self {
        ttl: None,
        grace: None,
        no_store: false,
        ignore_cache_control: false,
        strip_set_cookie: false,
        header_edits: Vec::new(),
    };
    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }
    pub fn apply_headers(&self, headers: &mut HeaderMap) {
        for edit in &self.header_edits {
            match edit {
                BackendHeaderEdit::Set { name, value } => {
                    if let (Ok(header), Ok(value)) = (
                        http::HeaderName::from_bytes(name.as_bytes()),
                        HeaderValue::from_str(value),
                    ) {
                        headers.insert(header, value);
                    }
                }
                BackendHeaderEdit::Remove { name } => {
                    headers.remove(name.as_str());
                }
            }
        }
        if self.strip_set_cookie {
            headers.remove(http::header::SET_COOKIE);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ResponseRuleOutcome {
    pub overrides: ResponseOverrides,
    pub matched: Vec<RuleMatchInfo>,
    pub overridden: Vec<RuleOverride>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DeliverRuleOutcome {
    pub set: Vec<(String, String)>,
    pub defaults: Vec<(String, String)>,
    pub remove: Vec<String>,
    pub matched: Vec<RuleMatchInfo>,
    #[serde(skip)]
    edits: Vec<(u8, String, String)>,
}

fn info(rule: &CompiledRule) -> RuleMatchInfo {
    RuleMatchInfo {
        id: rule.id.clone(),
        name: rule.name.clone(),
        origin: rule.origin,
        stage: rule.stage,
    }
}

fn claim(
    owners: &mut HashMap<&'static str, String>,
    overridden: &mut Vec<RuleOverride>,
    aspect: &'static str,
    rule: &CompiledRule,
) -> bool {
    let label = format!(
        "{}:{}",
        match rule.origin {
            RuleOrigin::Vhost => "vhost",
            RuleOrigin::Global => "global",
        },
        rule.id
    );
    match owners.get(aspect) {
        Some(winner) if winner.starts_with("vhost:") && rule.origin == RuleOrigin::Global => {
            overridden.push(RuleOverride {
                aspect,
                winner: winner.clone(),
                ignored: label,
            });
            false
        }
        _ => {
            owners.insert(aspect, label);
            true
        }
    }
}

impl CompiledRules {
    pub fn evaluate_request(&self, request: &RuleRequest, count: bool) -> RequestRuleOutcome {
        self.evaluate_request_mode(request, count, false)
    }

    pub fn evaluate_request_without_cookie_guards(
        &self,
        request: &RuleRequest,
    ) -> RequestRuleOutcome {
        self.evaluate_request_mode(request, false, true)
    }

    pub fn has_cookie_guards(&self) -> bool {
        self.request.iter().chain(self.hash.iter()).any(|rule| {
            rule.actions
                .iter()
                .any(|action| matches!(action, RuleAction::CookiePass))
        })
    }

    fn evaluate_request_mode(
        &self,
        request: &RuleRequest,
        count: bool,
        skip_cookie_guards: bool,
    ) -> RequestRuleOutcome {
        let mut outcome = RequestRuleOutcome::default();
        let mut owners = HashMap::new();
        let mut header_owners: HashMap<String, RuleOrigin> = HashMap::new();
        let mut current = request.clone();
        let mut choices = VclChoices::new();

        for (is_hash_stage, rules) in [(false, &self.request), (true, &self.hash)] {
            if is_hash_stage && outcome.pass.is_some() {
                break;
            }
            for rule in rules.iter() {
                if !rule.matches_with_flow(&current, None, &mut choices) {
                    continue;
                }
                if count {
                    rule.counter.fetch_add(1, Ordering::Relaxed);
                }
                outcome.matched.push(info(rule));
                let mut guard_skipped = false;
                for action in &rule.actions {
                    if skip_cookie_guards && matches!(action, RuleAction::CookiePass) {
                        guard_skipped = true;
                        continue;
                    }
                    if let Some(aspect) = action.aspect() {
                        if !claim(&mut owners, &mut outcome.overridden, aspect, rule) {
                            continue;
                        }
                    }
                    match action {
                        RuleAction::Pass => {
                            outcome.pass = Some(rule.id.clone());
                            outcome.pass_cookie_guard = false;
                            outcome.lookup = None;
                        }
                        RuleAction::CookiePass => {
                            outcome.pass = Some(rule.id.clone());
                            outcome.pass_cookie_guard = true;
                            outcome.lookup = None;
                        }
                        RuleAction::Lookup => {
                            outcome.lookup = Some(rule.id.clone());
                            outcome.pass = None;
                            outcome.pass_cookie_guard = false;
                        }
                        RuleAction::SetRequestHeader { name, value } => {
                            let key = name.to_ascii_lowercase();
                            if header_owners.get(&key) == Some(&RuleOrigin::Vhost)
                                && rule.origin != RuleOrigin::Vhost
                            {
                                continue;
                            }
                            header_owners.insert(key.clone(), rule.origin);
                            let header = http::HeaderName::from_bytes(key.as_bytes())
                                .expect("validated request header");
                            let value_header = HeaderValue::from_str(value)
                                .expect("validated request header value");
                            current.headers.insert(header, value_header);
                            outcome.header_edits.push(BackendHeaderEdit::Set {
                                name: key,
                                value: value.clone(),
                            });
                        }
                        RuleAction::RemoveRequestHeader { name } => {
                            let key = name.to_ascii_lowercase();
                            if header_owners.get(&key) == Some(&RuleOrigin::Vhost)
                                && rule.origin != RuleOrigin::Vhost
                            {
                                continue;
                            }
                            header_owners.insert(key.clone(), rule.origin);
                            current.headers.remove(key.as_str());
                            outcome
                                .header_edits
                                .push(BackendHeaderEdit::Remove { name: key });
                        }
                        RuleAction::StripCookies { keep } => {
                            match &mut outcome.strip_cookies {
                                Some(existing) => existing.retain(|name| keep.contains(name)),
                                None => outcome.strip_cookies = Some(keep.clone()),
                            }
                            outcome.rewrite_cookies(&mut current.headers);
                        }
                        RuleAction::RemoveNamedCookies { names } => {
                            for name in names {
                                if !outcome.remove_named_cookies.contains(name) {
                                    outcome.remove_named_cookies.push(name.clone());
                                }
                            }
                            outcome.rewrite_cookies(&mut current.headers);
                        }
                        RuleAction::StripQuery { params, keep_only } => {
                            outcome.query_edits.push((params.clone(), *keep_only));
                            if let Some(rewritten) = outcome.rewrite_query(current.query.as_deref())
                            {
                                current.query = rewritten;
                            }
                        }
                        RuleAction::HashHeader { name } => {
                            let value = rule_header_name(name)
                                .ok()
                                .map(|header| {
                                    current
                                        .headers
                                        .get_all(&header)
                                        .iter()
                                        .filter_map(|v| v.to_str().ok())
                                        .collect::<Vec<_>>()
                                        .join(",")
                                })
                                .unwrap_or_default();
                            outcome
                                .hash
                                .push(format!("h:{}={value}", name.to_ascii_lowercase()));
                        }
                        RuleAction::HashCookie { name } => {
                            let value = cookie_values(&current.headers)
                                .find(|(key, _)| key == name)
                                .map(|(_, value)| value)
                                .unwrap_or("");
                            outcome.hash.push(format!("c:{name}={value}"));
                        }
                        _ => {}
                    }
                }
                if rule.stop && !guard_skipped {
                    break;
                }
            }
        }
        outcome
    }

    pub fn evaluate_response(
        &self,
        request: &RuleRequest,
        status: StatusCode,
        headers: &HeaderMap,
        count: bool,
    ) -> ResponseRuleOutcome {
        let mut outcome = ResponseRuleOutcome::default();
        let mut owners = HashMap::new();
        let mut header_owners: HashMap<String, RuleOrigin> = HashMap::new();
        let mut current = headers.clone();
        let mut choices = VclChoices::new();
        for rule in &self.response {
            if !rule.matches_with_flow(request, Some((status, &current)), &mut choices) {
                continue;
            }
            if count {
                rule.counter.fetch_add(1, Ordering::Relaxed);
            }
            outcome.matched.push(info(rule));
            for action in &rule.actions {
                if let Some(aspect) = action.aspect() {
                    if !claim(&mut owners, &mut outcome.overridden, aspect, rule) {
                        continue;
                    }
                }
                match action {
                    RuleAction::Ttl { seconds } => outcome.overrides.ttl = Some(*seconds),
                    RuleAction::Grace { seconds } => outcome.overrides.grace = Some(*seconds),
                    RuleAction::NoStore => outcome.overrides.no_store = true,
                    RuleAction::AllowStore => outcome.overrides.no_store = false,
                    RuleAction::IgnoreCacheControl => outcome.overrides.ignore_cache_control = true,
                    RuleAction::StripSetCookie => {
                        if header_owners.get("set-cookie") != Some(&RuleOrigin::Vhost)
                            || rule.origin == RuleOrigin::Vhost
                        {
                            header_owners.insert("set-cookie".into(), rule.origin);
                            outcome.overrides.strip_set_cookie = true;
                            current.remove(http::header::SET_COOKIE);
                        }
                    }
                    RuleAction::SetBackendHeader { name, value } => {
                        let key = name.to_ascii_lowercase();
                        if header_owners.get(&key) == Some(&RuleOrigin::Vhost)
                            && rule.origin != RuleOrigin::Vhost
                        {
                            continue;
                        }
                        header_owners.insert(key.clone(), rule.origin);
                        if let (Ok(header), Ok(value_header)) = (
                            http::HeaderName::from_bytes(key.as_bytes()),
                            HeaderValue::from_str(value),
                        ) {
                            current.insert(header, value_header);
                            outcome.overrides.header_edits.push(BackendHeaderEdit::Set {
                                name: key,
                                value: value.clone(),
                            });
                        }
                    }
                    RuleAction::RemoveBackendHeader { name } => {
                        let key = name.to_ascii_lowercase();
                        if header_owners.get(&key) == Some(&RuleOrigin::Vhost)
                            && rule.origin != RuleOrigin::Vhost
                        {
                            continue;
                        }
                        header_owners.insert(key.clone(), rule.origin);
                        current.remove(key.as_str());
                        outcome
                            .overrides
                            .header_edits
                            .push(BackendHeaderEdit::Remove { name: key });
                    }
                    _ => {}
                }
            }
            if rule.stop {
                break;
            }
        }
        outcome
    }

    pub fn evaluate_deliver(
        &self,
        request: &RuleRequest,
        status: StatusCode,
        headers: &HeaderMap,
        count: bool,
    ) -> DeliverRuleOutcome {
        let mut outcome = DeliverRuleOutcome::default();
        let mut ownership: HashMap<String, RuleOrigin> = HashMap::new();
        let mut current = headers.clone();
        let mut choices = VclChoices::new();
        for rule in &self.deliver {
            if !rule.matches_with_flow(request, Some((status, &current)), &mut choices) {
                continue;
            }
            if count {
                rule.counter.fetch_add(1, Ordering::Relaxed);
            }
            outcome.matched.push(info(rule));
            for action in &rule.actions {
                let (kind, name, value) = match action {
                    RuleAction::SetHeader { name, value } => (1, name, value.as_str()),
                    RuleAction::DefaultHeader { name, value } => (2, name, value.as_str()),
                    RuleAction::RemoveHeader { name } => (3, name, ""),
                    _ => continue,
                };
                let name = name.to_ascii_lowercase();
                if ownership.get(&name) == Some(&RuleOrigin::Vhost)
                    && rule.origin != RuleOrigin::Vhost
                {
                    continue;
                }
                if kind == 2 && current.contains_key(name.as_str()) {
                    continue;
                }
                ownership.insert(name.clone(), rule.origin);
                match kind {
                    1 => {
                        outcome.set.push((name.clone(), value.to_owned()));
                        current.insert(
                            http::HeaderName::from_bytes(name.as_bytes()).expect("validated name"),
                            HeaderValue::from_str(value).expect("validated value"),
                        );
                    }
                    2 => {
                        outcome.defaults.push((name.clone(), value.to_owned()));
                        current.insert(
                            http::HeaderName::from_bytes(name.as_bytes()).expect("validated name"),
                            HeaderValue::from_str(value).expect("validated value"),
                        );
                    }
                    _ => {
                        outcome.remove.push(name.clone());
                        current.remove(name.as_str());
                    }
                }
                outcome.edits.push((kind, name, value.to_owned()));
            }
            if rule.stop {
                break;
            }
        }
        outcome
    }
}

impl RequestRuleOutcome {
    pub fn apply_headers(&self, headers: &mut HeaderMap) {
        for edit in &self.header_edits {
            match edit {
                BackendHeaderEdit::Set { name, value } => {
                    if let (Ok(name), Ok(value)) = (
                        http::HeaderName::from_bytes(name.as_bytes()),
                        HeaderValue::from_str(value),
                    ) {
                        headers.insert(name, value);
                    }
                }
                BackendHeaderEdit::Remove { name } => {
                    headers.remove(name.as_str());
                }
            }
        }
    }
    pub fn rewrite_cookies(&self, headers: &mut HeaderMap) {
        if self.remove_named_cookies.is_empty() {
            let Some(keep) = &self.strip_cookies else {
                return;
            };
            let kept: Vec<String> = cookie_values(headers)
                .filter(|(name, _)| keep.iter().any(|item| item == name))
                .map(|(name, value)| {
                    if value.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{name}={value}")
                    }
                })
                .collect();
            headers.remove(http::header::COOKIE);
            if !kept.is_empty() {
                if let Ok(value) = HeaderValue::from_str(&kept.join("; ")) {
                    headers.insert(http::header::COOKIE, value);
                }
            }
            return;
        }

        let mut kept = Vec::new();
        for header in headers.get_all(http::header::COOKIE).iter() {
            let Ok(raw) = header.to_str() else {
                return;
            };
            for part in raw.split(';') {
                let Some((name, value)) = part.trim().split_once('=') else {
                    return;
                };

                if !valid_cookie_name(name) {
                    return;
                }
                if self
                    .remove_named_cookies
                    .iter()
                    .any(|selector| cookie_remove_selector_matches(selector, name))
                {
                    continue;
                }
                if self
                    .strip_cookies
                    .as_ref()
                    .is_some_and(|allow| !allow.iter().any(|item| item == name))
                {
                    continue;
                }
                kept.push(format!("{name}={value}"));
            }
        }
        let replacement = if kept.is_empty() {
            None
        } else {
            match HeaderValue::from_str(&kept.join("; ")) {
                Ok(value) => Some(value),
                Err(_) => return,
            }
        };
        headers.remove(http::header::COOKIE);
        if let Some(value) = replacement {
            headers.insert(http::header::COOKIE, value);
        }
    }
    pub fn rewrite_query(&self, query: Option<&str>) -> Option<Option<String>> {
        let query = query?;
        if self.query_edits.is_empty() {
            return None;
        }
        let kept: Vec<&str> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .filter(|pair| {
                let name = pair.split_once('=').map(|(name, _)| name).unwrap_or(pair);
                self.query_edits.iter().all(|(params, keep_only)| {
                    if params.is_empty() {
                        return false;
                    }
                    let listed = params
                        .iter()
                        .any(|pattern| query_name_matches(pattern, name));
                    if *keep_only {
                        listed
                    } else {
                        !listed
                    }
                })
            })
            .collect();
        let rewritten = (!kept.is_empty()).then(|| kept.join("&"));
        (rewritten.as_deref() != Some(query)).then_some(rewritten)
    }
    pub fn hash_variant(&self) -> String {
        self.hash.join("\n")
    }
}

impl DeliverRuleOutcome {
    pub fn apply(&self, headers: &mut HeaderMap) {
        for (kind, name, value) in &self.edits {
            let Ok(header) = http::HeaderName::from_bytes(name.as_bytes()) else {
                continue;
            };
            match kind {
                1 => {
                    if let Ok(value) = HeaderValue::from_str(value) {
                        headers.insert(header, value);
                    }
                }
                2 => {
                    if !headers.contains_key(&header) {
                        if let Ok(value) = HeaderValue::from_str(value) {
                            headers.insert(header, value);
                        }
                    }
                }
                _ => {
                    headers.remove(header);
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuleContext {
    pub rules: Arc<CompiledRules>,
    pub request: RuleRequest,
}

impl RuleContext {
    pub fn response_overrides(&self, status: StatusCode, headers: &HeaderMap) -> ResponseOverrides {
        if self.rules.response.is_empty() {
            return ResponseOverrides::NONE;
        }
        self.rules
            .evaluate_response(&self.request, status, headers, true)
            .overrides
    }
    pub fn deliver(&self, status: StatusCode, headers: &mut HeaderMap) {
        if self.rules.deliver.is_empty() {
            return;
        }
        let outcome = self
            .rules
            .evaluate_deliver(&self.request, status, headers, true);
        outcome.apply(headers);
    }
}

#[derive(Clone, Default)]
pub struct RuleSink(Arc<Mutex<Option<Arc<RuleContext>>>>);

impl RuleSink {
    pub fn set(&self, context: Arc<RuleContext>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(context);
    }
    pub fn apply(&self, response: &mut Response) {
        let context = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(context) = context {
            let status = response.status();
            context.deliver(status, response.headers_mut());
        }
    }
}
