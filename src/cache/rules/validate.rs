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

fn validate_action(action: &RuleAction) -> Result<()> {
    match action {
        RuleAction::SetRequestHeader { name, value } => {
            request_rule_header_name(name)?;
            ensure!(
                value.len() <= 1024 && crate::headers::header_value(value).is_ok(),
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
                value.len() <= 1024 && crate::headers::header_value(value).is_ok(),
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
        | RuleAction::StripSetCookie
        | RuleAction::StoreCompression { .. } => {}
    }
    Ok(())
}
