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
    /// Header name and value of each action that has one, parsed once.
    headers: Vec<Option<ActionHeader>>,
    counter: Arc<AtomicU64>,
}
type ActionHeader = (http::HeaderName, Option<http::HeaderValue>);

#[derive(Debug)]
struct CompiledVclFlow {
    group: String,
    index: u16,
    guards: Vec<VclGuard>,
    /// Places of this decision and of those in `guards` in [`VclChoices`].
    slot: usize,
    guard_slots: Vec<usize>,
    branches: Vec<Vec<Vec<CompiledCondition>>>,
}

/// The branch taken by each `if` chain of imported VCL, or [`NO_BRANCH`].
type VclChoices = Vec<u16>;
const NO_BRANCH: u16 = u16::MAX;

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

fn action_header(action: &RuleAction) -> Option<ActionHeader> {
    let (name, value) = match action {
        RuleAction::SetRequestHeader { name, value }
        | RuleAction::SetBackendHeader { name, value }
        | RuleAction::SetHeader { name, value }
        | RuleAction::DefaultHeader { name, value } => (name, Some(value)),
        RuleAction::RemoveRequestHeader { name }
        | RuleAction::RemoveBackendHeader { name }
        | RuleAction::RemoveHeader { name } => (name, None),
        _ => return None,
    };
    let name = http::HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes()).ok()?;
    let value = match value {
        Some(value) => Some(crate::headers::header_value(value).ok()?),
        None => None,
    };
    Some((name, value))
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
                slot: 0,
                guard_slots: Vec::new(),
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
        headers: rule.actions.iter().map(action_header).collect(),
        counter: rule_counter(origin, scope, &rule.id),
    })
}

#[derive(Debug, Default)]
pub struct CompiledRules {
    request: Vec<CompiledRule>,
    hash: Vec<CompiledRule>,
    response: Vec<CompiledRule>,
    deliver: Vec<CompiledRule>,
    /// Number of `if` chains, the length of [`VclChoices`].
    choices: usize,
    /// See [`CompiledRules::fits_short_path`].
    short_path: bool,
    /// A response or deliver rule tests a header or cookie of the request.
    late_reads_request: bool,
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
        compiled.number_choices();
        let short_path = compiled.all().all(CompiledRule::fits_short_path);
        compiled.short_path = short_path;
        compiled.late_reads_request =
            (compiled.response.iter().chain(&compiled.deliver)).any(|rule| {
                rule.all_conditions().any(|condition| {
                    matches!(
                        condition.field,
                        ConditionField::Header | ConditionField::Cookie
                    )
                })
            });
        Ok(compiled)
    }
    fn all(&self) -> impl Iterator<Item = &CompiledRule> {
        self.request
            .iter()
            .chain(&self.hash)
            .chain(&self.response)
            .chain(&self.deliver)
    }
    fn number_choices(&mut self) {
        let mut slots: HashMap<(RuleOrigin, String, u16), usize> = HashMap::new();
        let mut slot = |origin, group: &str, index| {
            let next = slots.len();
            *slots
                .entry((origin, group.to_owned(), index))
                .or_insert(next)
        };
        for rule in self
            .request
            .iter_mut()
            .chain(&mut self.hash)
            .chain(&mut self.response)
            .chain(&mut self.deliver)
        {
            if let Some(flow) = &mut rule.vcl_flow {
                flow.slot = slot(rule.origin, &flow.group, flow.index);
                flow.guard_slots = flow
                    .guards
                    .iter()
                    .map(|guard| slot(rule.origin, &flow.group, guard.entry))
                    .collect();
            }
        }
        self.choices = slots.len();
    }
    /// Whether the short request path can apply these rules. It does not when a rule reads or
    /// changes a request header that only the general path has in its final form, or changes one
    /// that decides how the stored copy may be used.
    pub fn fits_short_path(&self) -> bool {
        self.short_path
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
    pub fn late_rules_read_request_headers(&self) -> bool {
        self.late_reads_request
    }
    pub fn has_late_rules(&self) -> bool {
        !self.response.is_empty() || !self.deliver.is_empty()
    }
}
impl CompiledRule {
    fn all_conditions(&self) -> impl Iterator<Item = &CompiledCondition> {
        let branches = self.vcl_flow.iter().flat_map(|flow| &flow.branches);
        self.conditions.iter().chain(branches.flatten().flatten())
    }
    fn fits_short_path(&self) -> bool {
        let reads = |condition: &CompiledCondition| {
            condition.field == ConditionField::Header
                && condition.header.as_ref().is_some_and(general_only_header)
        };
        !self.all_conditions().any(reads)
            && self
                .actions
                .iter()
                .zip(&self.headers)
                .all(|(action, header)| match action {
                    RuleAction::SetRequestHeader { .. }
                    | RuleAction::RemoveRequestHeader { .. } => {
                        header.as_ref().is_some_and(|(name, _)| {
                            !general_only_header(name)
                                && !matches!(
                                    *name,
                                    http::header::AUTHORIZATION
                                        | http::header::CACHE_CONTROL
                                        | http::header::PRAGMA
                                        | http::header::RANGE
                                        | http::header::IF_RANGE
                                        | http::header::IF_MATCH
                                        | http::header::IF_NONE_MATCH
                                        | http::header::IF_MODIFIED_SINCE
                                        | http::header::IF_UNMODIFIED_SINCE
                                )
                        })
                    }
                    RuleAction::HashHeader { name } => {
                        rule_header_name(name).is_ok_and(|name| !general_only_header(&name))
                    }
                    _ => true,
                })
    }
}

/// The proxy sets these itself before the rules see them, or replaces them for the backend.
fn general_only_header(name: &http::HeaderName) -> bool {
    *name == http::header::FORWARDED
        || *name == http::header::HOST
        || name == "x-request-id"
        || name == "x-real-ip"
        || name.as_str().starts_with("x-forwarded-")
}
