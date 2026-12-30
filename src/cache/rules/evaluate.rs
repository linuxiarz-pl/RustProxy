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

/// Which rule decided each aspect so far. A Vhost rule wins over a global one.
#[derive(Default)]
struct Owners<'r>(Vec<(&'static str, &'r CompiledRule)>);
impl<'r> Owners<'r> {
    /// `Err` holds the Vhost rule that wins over `rule`.
    fn claim(
        &mut self,
        aspect: &'static str,
        rule: &'r CompiledRule,
    ) -> Result<(), &'r CompiledRule> {
        match self.0.iter_mut().find(|(known, _)| *known == aspect) {
            Some((_, winner)) if outranks(winner.origin, rule) => return Err(winner),
            Some((_, winner)) => *winner = rule,
            None => self.0.push((aspect, rule)),
        }
        Ok(())
    }
}
fn outranks(owner: RuleOrigin, rule: &CompiledRule) -> bool {
    owner == RuleOrigin::Vhost && rule.origin == RuleOrigin::Global
}
/// The same for header names.
#[derive(Default)]
struct HeaderOwners<'r>(Vec<(&'r http::HeaderName, RuleOrigin)>);
impl<'r> HeaderOwners<'r> {
    fn claim(&mut self, name: &'r http::HeaderName, rule: &CompiledRule) -> bool {
        match self.0.iter_mut().find(|(known, _)| *known == name) {
            Some((_, owner)) if outranks(*owner, rule) => return false,
            Some((_, owner)) => *owner = rule.origin,
            None => self.0.push((name, rule.origin)),
        }
        true
    }
}
fn overridden(aspect: &'static str, winner: &CompiledRule, ignored: &CompiledRule) -> RuleOverride {
    let label = |rule: &CompiledRule| {
        let origin = match rule.origin {
            RuleOrigin::Vhost => "vhost",
            RuleOrigin::Global => "global",
        };
        format!("{origin}:{}", rule.id)
    };
    RuleOverride {
        aspect,
        winner: label(winner),
        ignored: label(ignored),
    }
}
fn edit_headers(headers: &mut HeaderMap, (name, value): &ActionHeader) {
    match value {
        Some(value) => {
            headers.insert(name.clone(), value.clone());
        }
        None => {
            headers.remove(name);
        }
    }
}
fn backend_edit(action: &RuleAction) -> Option<BackendHeaderEdit> {
    Some(match action {
        RuleAction::SetRequestHeader { name, value }
        | RuleAction::SetBackendHeader { name, value } => BackendHeaderEdit::Set {
            name: name.to_ascii_lowercase(),
            value: value.clone(),
        },
        RuleAction::RemoveRequestHeader { name } | RuleAction::RemoveBackendHeader { name } => {
            BackendHeaderEdit::Remove {
                name: name.to_ascii_lowercase(),
            }
        }
        _ => return None,
    })
}

/// What the request rules decided. It borrows from the rules, so that a request costs few
/// allocations; [`RequestRuleOutcome`] is the owned form.
#[derive(Default)]
pub struct RequestDecision<'r> {
    pass: Option<&'r CompiledRule>,
    pass_cookie_guard: bool,
    lookup: Option<&'r CompiledRule>,
    header_edits: Vec<(&'r RuleAction, &'r ActionHeader)>,
    strip_cookies: Option<std::borrow::Cow<'r, [String]>>,
    remove_named_cookies: Vec<&'r str>,
    query_edits: Vec<(&'r [String], bool)>,
    hash: Vec<String>,
    /// Position in the request rules, followed by the hash rules.
    matched: Vec<u32>,
    overridden: Vec<(&'static str, &'r CompiledRule, &'r CompiledRule)>,
}

impl CompiledRules {
    pub fn evaluate_request(&self, request: &RuleRequest, count: bool) -> RequestRuleOutcome {
        let decision = self.decide(request.view(), false);
        if count {
            self.count(&decision.matched);
        }
        decision.to_outcome(self)
    }

    pub fn evaluate_request_without_cookie_guards(
        &self,
        request: &RuleRequest,
    ) -> RequestRuleOutcome {
        self.decide(request.view(), true).to_outcome(self)
    }

    pub fn has_cookie_guards(&self) -> bool {
        self.request.iter().chain(self.hash.iter()).any(|rule| {
            rule.actions
                .iter()
                .any(|action| matches!(action, RuleAction::CookiePass))
        })
    }

    /// Counts one use of each rule in [`RequestDecision::matched`].
    pub fn count(&self, matched: &[u32]) {
        for index in matched {
            self.request_rule(*index)
                .counter
                .fetch_add(1, Ordering::Relaxed);
        }
    }
    fn request_rule(&self, index: u32) -> &CompiledRule {
        let index = index as usize;
        match index.checked_sub(self.request.len()) {
            Some(index) => &self.hash[index],
            None => &self.request[index],
        }
    }

    /// Evaluates the request and hash rules without counting them.
    pub fn decide<'r>(
        &'r self,
        current: RuleView,
        skip_cookie_guards: bool,
    ) -> RequestDecision<'r> {
        self.decide_with(current, skip_cookie_guards, |_, _, _| {})
    }

    /// `seen` gets each rule just before it is tested, with the request as that rule sees it.
    #[inline]
    fn decide_with<'r>(
        &'r self,
        mut current: RuleView,
        skip_cookie_guards: bool,
        mut seen: impl FnMut(&'r CompiledRule, &RuleView, &VclChoices),
    ) -> RequestDecision<'r> {
        let mut decision = RequestDecision::default();
        let mut owners = Owners::default();
        let mut header_owners = HeaderOwners::default();
        let mut choices = vec![NO_BRANCH; self.choices];

        for (is_hash_stage, rules) in [(false, &self.request), (true, &self.hash)] {
            if is_hash_stage && decision.pass.is_some() {
                break;
            }
            for (index, rule) in rules.iter().enumerate() {
                seen(rule, &current, &choices);
                if !rule.matches_with_flow(&current, None, &mut choices) {
                    continue;
                }
                let first = if is_hash_stage { self.request.len() } else { 0 };
                decision.matched.push((first + index) as u32);
                let mut guard_skipped = false;
                for (action, header) in rule.actions.iter().zip(&rule.headers) {
                    if skip_cookie_guards && matches!(action, RuleAction::CookiePass) {
                        guard_skipped = true;
                        continue;
                    }
                    if let Some(aspect) = action.aspect() {
                        if let Err(winner) = owners.claim(aspect, rule) {
                            decision.overridden.push((aspect, winner, rule));
                            continue;
                        }
                    }
                    match action {
                        RuleAction::Pass | RuleAction::CookiePass => {
                            decision.pass = Some(rule);
                            decision.pass_cookie_guard = matches!(action, RuleAction::CookiePass);
                            decision.lookup = None;
                        }
                        RuleAction::Lookup => {
                            decision.lookup = Some(rule);
                            decision.pass = None;
                            decision.pass_cookie_guard = false;
                        }
                        RuleAction::SetRequestHeader { .. }
                        | RuleAction::RemoveRequestHeader { .. } => {
                            let header = header.as_ref().expect("validated request header");
                            if !header_owners.claim(&header.0, rule) {
                                continue;
                            }
                            if header.1.is_some() || current.headers.contains_key(&header.0) {
                                edit_headers(current.headers.to_mut(), header);
                            }
                            decision.header_edits.push((action, header));
                        }
                        RuleAction::StripCookies { keep } => {
                            match &mut decision.strip_cookies {
                                Some(existing) => {
                                    existing.to_mut().retain(|name| keep.contains(name))
                                }
                                None => decision.strip_cookies = Some(keep.as_slice().into()),
                            }
                            decision.rewrite_view_cookies(&mut current);
                        }
                        RuleAction::RemoveNamedCookies { names } => {
                            for name in names {
                                if !decision.remove_named_cookies.contains(&name.as_str()) {
                                    decision.remove_named_cookies.push(name);
                                }
                            }
                            decision.rewrite_view_cookies(&mut current);
                        }
                        RuleAction::StripQuery { params, keep_only } => {
                            decision.query_edits.push((params, *keep_only));
                            if let Some(rewritten) =
                                decision.rewrite_query(current.query.as_deref())
                            {
                                current.query = rewritten.map(std::borrow::Cow::Owned);
                            }
                        }
                        RuleAction::HashHeader { name } => {
                            let mut item = format!("h:{}=", name.to_ascii_lowercase());
                            if let Ok(header) = rule_header_name(name) {
                                let values = current.headers.get_all(&header);
                                let values = values.iter().filter_map(|v| v.to_str().ok());
                                for (index, value) in values.enumerate() {
                                    if index > 0 {
                                        item.push(',');
                                    }
                                    item.push_str(value);
                                }
                            }
                            decision.hash.push(item);
                        }
                        RuleAction::HashCookie { name } => {
                            let value = cookie_values(&current.headers)
                                .find(|(key, _)| key == name)
                                .map(|(_, value)| value)
                                .unwrap_or("");
                            decision.hash.push(format!("c:{name}={value}"));
                        }
                        _ => {}
                    }
                }
                if rule.stop && !guard_skipped {
                    break;
                }
            }
        }
        decision
    }

    /// Runs the response rules. `headers` stay as they are; the caller applies the overrides.
    fn run_response<'r>(
        &'r self,
        request: &RuleView,
        status: StatusCode,
        headers: &HeaderMap,
        count: bool,
        mut seen: impl FnMut(&'r CompiledRule, &HeaderMap, &VclChoices),
        mut matched: impl FnMut(&'r CompiledRule),
        mut ignored: impl FnMut(&'static str, &'r CompiledRule, &'r CompiledRule),
    ) -> ResponseOverrides {
        let mut overrides = ResponseOverrides::NONE;
        let mut owners = Owners::default();
        let mut header_owners = HeaderOwners::default();
        let mut current = std::borrow::Cow::Borrowed(headers);
        let mut choices = vec![NO_BRANCH; self.choices];
        for rule in &self.response {
            seen(rule, &current, &choices);
            if !rule.matches_with_flow(request, Some((status, &current)), &mut choices) {
                continue;
            }
            if count {
                rule.counter.fetch_add(1, Ordering::Relaxed);
            }
            matched(rule);
            for (action, header) in rule.actions.iter().zip(&rule.headers) {
                if let Some(aspect) = action.aspect() {
                    if let Err(winner) = owners.claim(aspect, rule) {
                        ignored(aspect, winner, rule);
                        continue;
                    }
                }
                match action {
                    RuleAction::Ttl { seconds } => overrides.ttl = Some(*seconds),
                    RuleAction::Grace { seconds } => overrides.grace = Some(*seconds),
                    RuleAction::NoStore => overrides.no_store = true,
                    RuleAction::AllowStore => overrides.no_store = false,
                    RuleAction::IgnoreCacheControl => overrides.ignore_cache_control = true,
                    RuleAction::StoreCompression { encoding } => {
                        overrides.store_compression = Some(*encoding)
                    }
                    RuleAction::StripSetCookie => {
                        if header_owners.claim(&http::header::SET_COOKIE, rule) {
                            overrides.strip_set_cookie = true;
                            if current.contains_key(http::header::SET_COOKIE) {
                                current.to_mut().remove(http::header::SET_COOKIE);
                            }
                        }
                    }
                    RuleAction::SetBackendHeader { .. }
                    | RuleAction::RemoveBackendHeader { .. } => {
                        let Some(header) = header else { continue };
                        if !header_owners.claim(&header.0, rule) {
                            continue;
                        }
                        if header.1.is_some() || current.contains_key(&header.0) {
                            edit_headers(current.to_mut(), header);
                        }
                        overrides.header_edits.extend(backend_edit(action));
                    }
                    _ => {}
                }
            }
            if rule.stop {
                break;
            }
        }
        overrides
    }

    /// Runs the deliver rules and applies them to `headers`.
    fn run_deliver<'r>(
        &'r self,
        request: &RuleView,
        status: StatusCode,
        headers: &mut HeaderMap,
        count: bool,
        mut seen: impl FnMut(&'r CompiledRule, &HeaderMap, &VclChoices),
        mut matched: impl FnMut(&'r CompiledRule),
        mut applied: impl FnMut(&'r RuleAction),
    ) {
        let mut header_owners = HeaderOwners::default();
        let mut choices = vec![NO_BRANCH; self.choices];
        for rule in &self.deliver {
            seen(rule, headers, &choices);
            if !rule.matches_with_flow(request, Some((status, headers)), &mut choices) {
                continue;
            }
            if count {
                rule.counter.fetch_add(1, Ordering::Relaxed);
            }
            matched(rule);
            for (action, header) in rule.actions.iter().zip(&rule.headers) {
                if !matches!(
                    action,
                    RuleAction::SetHeader { .. }
                        | RuleAction::DefaultHeader { .. }
                        | RuleAction::RemoveHeader { .. }
                ) {
                    continue;
                }
                let header = header.as_ref().expect("validated header");
                let kept = matches!(action, RuleAction::DefaultHeader { .. })
                    && headers.contains_key(&header.0);
                let outranked = header_owners
                    .0
                    .iter()
                    .any(|(name, owner)| **name == header.0 && outranks(*owner, rule));
                if outranked || kept {
                    continue;
                }
                header_owners.claim(&header.0, rule);
                edit_headers(headers, header);
                applied(action);
            }
            if rule.stop {
                break;
            }
        }
    }

    pub fn response_overrides(
        &self,
        request: &RuleView,
        status: StatusCode,
        headers: &HeaderMap,
    ) -> ResponseOverrides {
        if self.response.is_empty() {
            return ResponseOverrides::NONE;
        }
        self.run_response(
            request,
            status,
            headers,
            true,
            |_, _, _| {},
            |_| {},
            |_, _, _| {},
        )
    }
    pub fn deliver(&self, request: &RuleView, status: StatusCode, headers: &mut HeaderMap) {
        if !self.deliver.is_empty() {
            self.run_deliver(request, status, headers, true, |_, _, _| {}, |_| {}, |_| {});
        }
    }

    pub fn evaluate_response(
        &self,
        request: &RuleRequest,
        status: StatusCode,
        headers: &HeaderMap,
        count: bool,
    ) -> ResponseRuleOutcome {
        let mut matched = Vec::new();
        let mut ignored = Vec::new();
        let overrides = self.run_response(
            &request.view(),
            status,
            headers,
            count,
            |_, _, _| {},
            |rule| matched.push(info(rule)),
            |aspect, winner, rule| ignored.push(overridden(aspect, winner, rule)),
        );
        ResponseRuleOutcome {
            overrides,
            matched,
            overridden: ignored,
        }
    }

    pub fn evaluate_deliver(
        &self,
        request: &RuleRequest,
        status: StatusCode,
        headers: &HeaderMap,
        count: bool,
    ) -> DeliverRuleOutcome {
        let mut outcome = DeliverRuleOutcome::default();
        let mut matched = Vec::new();
        self.run_deliver(
            &request.view(),
            status,
            &mut headers.clone(),
            count,
            |_, _, _| {},
            |rule| matched.push(info(rule)),
            |action| {
                let (kind, name, value) = match action {
                    RuleAction::SetHeader { name, value } => (1, name, value.as_str()),
                    RuleAction::DefaultHeader { name, value } => (2, name, value.as_str()),
                    RuleAction::RemoveHeader { name } => (3, name, ""),
                    _ => return,
                };
                let name = name.to_ascii_lowercase();
                match kind {
                    1 => outcome.set.push((name.clone(), value.to_owned())),
                    2 => outcome.defaults.push((name.clone(), value.to_owned())),
                    _ => outcome.remove.push(name.clone()),
                }
                outcome.edits.push((kind, name, value.to_owned()));
            },
        );
        outcome.matched = matched;
        outcome
    }
}

impl RequestDecision<'_> {
    pub fn passes(&self) -> bool {
        self.pass.is_some()
    }
    pub fn cookie_guard(&self) -> bool {
        self.pass_cookie_guard
    }
    pub fn looks_up(&self) -> bool {
        self.lookup.is_some()
    }
    /// The rules to [count](CompiledRules::count).
    pub fn into_matched(self) -> Vec<u32> {
        self.matched
    }
    /// Whether [`RequestDecision::edit_headers`] can change anything.
    pub fn edits_headers(&self, headers: &HeaderMap) -> bool {
        !self.header_edits.is_empty()
            || (self.strip_cookies.is_some() || !self.remove_named_cookies.is_empty())
                && headers.contains_key(http::header::COOKIE)
    }
    pub fn edit_headers(&self, headers: &mut HeaderMap) {
        for (_, header) in &self.header_edits {
            edit_headers(headers, header);
        }
        self.rewrite_cookies(headers);
    }
    fn rewrite_view_cookies(&self, view: &mut RuleView) {
        if view.headers.contains_key(http::header::COOKIE) {
            self.rewrite_cookies(view.headers.to_mut());
        }
    }
    fn rewrite_cookies(&self, headers: &mut HeaderMap) {
        rewrite_cookies(
            self.strip_cookies.as_deref(),
            &self.remove_named_cookies,
            headers,
        );
    }
    pub fn rewrite_query(&self, query: Option<&str>) -> Option<Option<String>> {
        let edits = self.query_edits.iter().copied();
        (!self.query_edits.is_empty())
            .then(|| rewrite_query(edits, query?))
            .flatten()
    }
    pub fn hash_variant(&self) -> String {
        self.hash.join("\n")
    }
    fn to_outcome(&self, rules: &CompiledRules) -> RequestRuleOutcome {
        RequestRuleOutcome {
            pass: self.pass.map(|rule| rule.id.clone()),
            pass_cookie_guard: self.pass_cookie_guard,
            lookup: self.lookup.map(|rule| rule.id.clone()),
            header_edits: self
                .header_edits
                .iter()
                .filter_map(|(action, _)| backend_edit(action))
                .collect(),
            strip_cookies: self.strip_cookies.as_ref().map(|keep| keep.to_vec()),
            remove_named_cookies: self
                .remove_named_cookies
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            query_edits: self
                .query_edits
                .iter()
                .map(|(params, keep_only)| (params.to_vec(), *keep_only))
                .collect(),
            hash: self.hash.clone(),
            matched: self
                .matched
                .iter()
                .map(|index| info(rules.request_rule(*index)))
                .collect(),
            overridden: self
                .overridden
                .iter()
                .map(|(aspect, winner, ignored)| overridden(aspect, winner, ignored))
                .collect(),
        }
    }
}

/// `remove` are selectors of cookies to drop, `keep` the only names to keep.
fn rewrite_cookies(keep: Option<&[String]>, remove: &[impl AsRef<str>], headers: &mut HeaderMap) {
    let allowed = |name: &str| keep.is_none_or(|keep| keep.iter().any(|item| item == name));
    let mut kept = String::new();
    let mut push = |name: &str, value: Option<&str>| {
        if !kept.is_empty() {
            kept.push_str("; ");
        }
        kept.push_str(name);
        if let Some(value) = value {
            kept.push('=');
            kept.push_str(value);
        }
    };
    if remove.is_empty() {
        if keep.is_none() {
            return;
        }
        for (name, value) in cookie_values(headers).filter(|(name, _)| allowed(name)) {
            push(name, (!value.is_empty()).then_some(value));
        }
        headers.remove(http::header::COOKIE);
        if !kept.is_empty() {
            if let Ok(value) = HeaderValue::try_from(kept) {
                headers.insert(http::header::COOKIE, value);
            }
        }
        return;
    }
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
            let removed = remove
                .iter()
                .any(|selector| cookie_remove_selector_matches(selector.as_ref(), name));
            if !removed && allowed(name) {
                push(name, Some(value));
            }
        }
    }
    let replacement = match kept.is_empty() {
        true => None,
        false => match HeaderValue::try_from(kept) {
            Ok(value) => Some(value),
            Err(_) => return,
        },
    };
    headers.remove(http::header::COOKIE);
    if let Some(value) = replacement {
        headers.insert(http::header::COOKIE, value);
    }
}

/// The query after the edits; `None` when they change nothing.
fn rewrite_query<'e>(
    edits: impl Iterator<Item = (&'e [String], bool)> + Clone,
    query: &str,
) -> Option<Option<String>> {
    let mut kept = String::new();
    let mut any = false;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let name = pair.split_once('=').map_or(pair, |(name, _)| name);
        let keep = edits.clone().all(|(params, keep_only)| {
            !params.is_empty()
                && params
                    .iter()
                    .any(|pattern| query_name_matches(pattern, name))
                    == keep_only
        });
        if keep {
            if any {
                kept.push('&');
            }
            any = true;
            kept.push_str(pair);
        }
    }
    let rewritten = any.then_some(kept);
    (rewritten.as_deref() != Some(query)).then_some(rewritten)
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
        rewrite_cookies(
            self.strip_cookies.as_deref(),
            &self.remove_named_cookies,
            headers,
        );
    }
    pub fn rewrite_query(&self, query: Option<&str>) -> Option<Option<String>> {
        if self.query_edits.is_empty() {
            return None;
        }
        let edits = self
            .query_edits
            .iter()
            .map(|(params, keep_only)| (params.as_slice(), *keep_only));
        rewrite_query(edits, query?)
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
        self.rules
            .response_overrides(&self.request.view(), status, headers)
    }
    pub fn deliver(&self, status: StatusCode, headers: &mut HeaderMap) {
        self.rules.deliver(&self.request.view(), status, headers);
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
