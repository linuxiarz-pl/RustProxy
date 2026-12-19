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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_compression: Option<crate::compression::StoreEncoding>,
    pub header_edits: Vec<BackendHeaderEdit>,
}

impl ResponseOverrides {
    pub const NONE: Self = Self {
        ttl: None,
        grace: None,
        no_store: false,
        ignore_cache_control: false,
        strip_set_cookie: false,
        store_compression: None,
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
                        crate::headers::header_value(value),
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
                            let value_header = crate::headers::header_value(value)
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
                    RuleAction::StoreCompression { encoding } => {
                        outcome.overrides.store_compression = Some(*encoding)
                    }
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
                            crate::headers::header_value(value),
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
                            crate::headers::header_value(value).expect("validated value"),
                        );
                    }
                    2 => {
                        outcome.defaults.push((name.clone(), value.to_owned()));
                        current.insert(
                            http::HeaderName::from_bytes(name.as_bytes()).expect("validated name"),
                            crate::headers::header_value(value).expect("validated value"),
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
                        crate::headers::header_value(value),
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
                if let Ok(value) = crate::headers::header_value(&kept.join("; ")) {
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
            match crate::headers::header_value(&kept.join("; ")) {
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
                    if let Ok(value) = crate::headers::header_value(value) {
                        headers.insert(header, value);
                    }
                }
                2 => {
                    if !headers.contains_key(&header) {
                        if let Ok(value) = crate::headers::header_value(value) {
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
