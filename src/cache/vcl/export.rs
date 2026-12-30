#[derive(Debug, Clone, Serialize)]
pub struct VclExport {
    pub vcl: String,
    /// The importer turns `vcl` back into exactly the same rules.
    pub lossless: bool,
}

/// Writes cache rules as VCL that [`import_vcl`] reads back without loss. Standard statements are
/// used where they mean the same; everything else is a `rustproxy.*` call, never an approximation.
pub fn export_vcl(rules: &[Rule]) -> Result<VclExport> {
    validate_rules(rules, true)?;
    let mut rules = rules.to_vec();
    for rule in &mut rules {
        for condition in &mut rule.conditions {
            condition.name = condition.name.take().filter(|name| !name.trim().is_empty());
        }
    }
    let mut writer = VclWriter {
        out: String::from("vcl 4.1;\n"),
        depth: 0,
    };
    let mut position = 0;
    let mut open: Option<(RuleStage, bool)> = None;
    while let Some(rule) = rules.get(position) {
        let hook = (rule.stage, rule.hash_stage);
        if let Some(flow) = &rule.vcl_flow {
            if open.take().is_some() {
                writer.close();
            }
            let end = position + usize::from(flow.count);
            writer.block(&rules[position..end]);
            position = end;
            continue;
        }
        if open == Some(hook) {
            writer.out.push('\n');
        } else {
            if open.is_some() {
                writer.close();
            }
            writer.sub(hook);
            open = Some(hook);
        }
        writer.flat(rule);
        position += 1;
    }
    if open.is_some() {
        writer.close();
    }
    let lossless = rules.is_empty()
        || import_vcl(&writer.out)
            .is_ok_and(|back| back.warnings.is_empty() && back.rules == rules);
    Ok(VclExport {
        vcl: writer.out,
        lossless,
    })
}

struct VclWriter {
    out: String,
    depth: usize,
}

impl VclWriter {
    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push_str("    ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }
    fn close(&mut self) {
        self.depth -= 1;
        self.line("}");
    }
    fn sub(&mut self, (stage, hash_stage): (RuleStage, bool)) {
        if self.out.ends_with("}\n") || self.out.ends_with(";\n") {
            self.out.push('\n');
        }
        self.line(&format!("sub {} {{", vcl_hook(stage, hash_stage)));
        self.depth += 1;
    }
    fn flat(&mut self, rule: &Rule) {
        let mut directive = vcl_rule_directive(rule);
        if rule.match_mode == RuleMatch::Any && rule.conditions.len() < 2 {
            directive.push_str(" match=\"any\"");
        }
        directive.push_str(&vcl_scope_directive(rule));
        self.line(&directive);
        let conditions: Vec<String> = rule
            .conditions
            .iter()
            .map(|condition| vcl_condition_text(condition, rule.stage))
            .collect();
        let joined = match rule.match_mode {
            _ if conditions.is_empty() => "true".to_owned(),
            RuleMatch::All => conditions.join(" && "),
            RuleMatch::Any => conditions.join(" || "),
        };
        self.line(&format!("if ({joined}) {{"));
        self.depth += 1;
        self.actions(rule);
        self.close();
    }
    fn actions(&mut self, rule: &Rule) {
        let returned = rule.stop
            && matches!(
                rule.actions.last(),
                Some(RuleAction::Pass | RuleAction::CookiePass | RuleAction::Lookup)
            );
        for (index, action) in rule.actions.iter().enumerate() {
            let text = if returned && index + 1 == rule.actions.len() {
                match action {
                    RuleAction::Pass => "return (pass)".to_owned(),
                    RuleAction::CookiePass => "return (cookie_pass)".to_owned(),
                    _ if rule.hash_stage => "return (lookup)".to_owned(),
                    _ => "return (hash)".to_owned(),
                }
            } else {
                vcl_action_text(action, rule.hash_stage)
            };
            self.line(&format!("{text};"));
        }
        if rule.stop && !returned {
            self.line(if rule.stage == RuleStage::Request {
                "rustproxy.stop();"
            } else {
                "return (deliver);"
            });
        }
    }
    /// One imported block. It can span several hooks; each part repeats the `@block` line.
    fn block(&mut self, group: &[Rule]) {
        let mut start = 0;
        while let Some(first) = group.get(start) {
            let hook = (first.stage, first.hash_stage);
            let end = group[start..]
                .iter()
                .position(|rule| (rule.stage, rule.hash_stage) != hook)
                .map_or(group.len(), |offset| start + offset);
            let name = first.vcl_flow.as_ref().map_or("", |flow| &flow.group);
            self.out.push('\n');
            self.line(&format!(
                "# @block group={}{}",
                vcl_json(name),
                vcl_scope_directive(first)
            ));
            self.sub(hook);
            self.nested(group, start, end, 0);
            self.close();
            start = end;
        }
    }
    fn nested(&mut self, group: &[Rule], start: usize, end: usize, depth: usize) {
        let mut index = start;
        while index < end {
            let rule = &group[index];
            if index > start {
                self.out.push('\n');
            }
            self.line(&vcl_rule_directive(rule));
            let branches = rule
                .vcl_flow
                .as_ref()
                .map_or(&[][..], |flow| flow.branches.as_slice());
            if branches.is_empty() {
                self.actions(rule);
                index += 1;
                continue;
            }
            let mut next = index + 1;
            for (branch, predicate) in branches.iter().enumerate() {
                let from = next;
                while next < end
                    && group[next]
                        .vcl_flow
                        .as_ref()
                        .and_then(|flow| flow.guards.get(depth))
                        .is_some_and(|guard| {
                            usize::from(guard.entry) == index && usize::from(guard.branch) == branch
                        })
                {
                    next += 1;
                }
                let head = if predicate.any.iter().all(Vec::is_empty) && branch > 0 {
                    "else".to_owned()
                } else {
                    let clauses: Vec<String> = predicate
                        .any
                        .iter()
                        .map(|clause| {
                            let text = clause
                                .iter()
                                .map(|condition| vcl_condition_text(condition, rule.stage))
                                .collect::<Vec<_>>()
                                .join(" && ");
                            if clause.len() > 1 && predicate.any.len() > 1 {
                                format!("({text})")
                            } else {
                                text
                            }
                        })
                        .collect();
                    format!(
                        "{} ({})",
                        if branch == 0 { "if" } else { "elsif" },
                        clauses.join(" || ")
                    )
                };
                if branch == 0 {
                    self.line(&format!("{head} {{"));
                } else {
                    self.line(&format!("}} {head} {{"));
                }
                self.depth += 1;
                self.nested(group, from, next, depth + 1);
                self.depth -= 1;
            }
            self.line("}");
            index = next;
        }
    }
}

fn vcl_hook(stage: RuleStage, hash_stage: bool) -> &'static str {
    match stage {
        RuleStage::Request if hash_stage => "vcl_hash",
        RuleStage::Request => "vcl_recv",
        RuleStage::Response => "vcl_backend_response",
        RuleStage::Deliver => "vcl_deliver",
    }
}

fn vcl_json<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn vcl_rule_directive(rule: &Rule) -> String {
    let mut text = format!("# @rule id={}", vcl_json(&rule.id));
    if !rule.name.is_empty() {
        text.push_str(&format!(" name={}", vcl_json(&rule.name)));
    }
    text
}

fn vcl_scope_directive(rule: &Rule) -> String {
    let mut text = String::new();
    if !rule.enabled {
        text.push_str(" enabled=false");
    }
    if !rule.vhosts.is_empty() {
        text.push_str(&format!(" vhosts={}", vcl_json(&rule.vhosts)));
    }
    text
}

/// A quoted string for [`vcl_tokens`], which keeps a backslash unless it precedes `"` or `\`.
fn vcl_quote(value: &str) -> String {
    let mut text = String::from("\"");
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' || (ch == '\\' && matches!(chars.peek(), None | Some('"' | '\\'))) {
            text.push('\\');
        }
        text.push(ch);
    }
    text.push('"');
    text
}

fn vcl_call_text<'a>(name: &str, values: impl IntoIterator<Item = &'a str>) -> String {
    let values: Vec<String> = values.into_iter().map(vcl_quote).collect();
    format!("rustproxy.{name}({})", values.join(", "))
}

fn vcl_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn vcl_condition_text(condition: &RuleCondition, stage: RuleStage) -> String {
    if let Some(text) = vcl_standard_condition(condition, stage) {
        return text;
    }
    let label = |value: serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    let name = format!(
        "{}.{}",
        label(serde_json::json!(condition.field)),
        label(serde_json::json!(condition.operator))
    );
    let values = condition.name.iter().chain(&condition.values);
    format!(
        "{}{}",
        if condition.negate { "!" } else { "" },
        vcl_call_text(&name, values.map(String::as_str))
    )
}

/// The plain VCL comparison, when the importer reads it as this very condition.
fn vcl_standard_condition(condition: &RuleCondition, stage: RuleStage) -> Option<String> {
    let response = if stage == RuleStage::Deliver {
        "resp"
    } else {
        "beresp"
    };
    let name = condition.name.as_deref().unwrap_or_default();
    let plain = |reserved: &str| vcl_plain_name(name) && !name.eq_ignore_ascii_case(reserved);
    let variable = match condition.field {
        ConditionField::Url => "req.url".to_owned(),
        ConditionField::Method => "req.method".to_owned(),
        ConditionField::Host => "req.http.host".to_owned(),
        ConditionField::Status => format!("{response}.status"),
        ConditionField::ContentType => format!("{response}.http.Content-Type"),
        ConditionField::Header if plain("host") => format!("req.http.{name}"),
        ConditionField::ResponseHeader if plain("content-type") => {
            format!("{response}.http.{name}")
        }
        _ => return None,
    };
    let not = if condition.negate { "!" } else { "" };
    if condition.operator == ConditionOperator::Exists {
        return Some(format!("{not}{variable}"));
    }
    let [value] = condition.values.as_slice() else {
        return None;
    };
    let equals = if condition.negate { "!=" } else { "==" };
    if condition.field == ConditionField::Status {
        let code = |text: &str| {
            (text.len() == 3 && text.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| text.to_owned())
        };
        if let Some(code) = code(value) {
            return Some(format!("{variable} {equals} {code}"));
        }
        let (operator, code) = match value.split_once('-')? {
            (low, "599") => (">=", code(low)?),
            ("100", high) => ("<=", code(high)?),
            _ => return None,
        };
        return Some(if condition.negate {
            format!("!({variable} {operator} {code})")
        } else {
            format!("{variable} {operator} {code}")
        });
    }
    let operator = match condition.operator {
        ConditionOperator::Equals => equals,
        ConditionOperator::Regex if condition.negate => "!~",
        ConditionOperator::Regex => "~",
        _ => return None,
    };
    Some(format!("{variable} {operator} {}", vcl_quote(value)))
}

fn vcl_action_text(action: &RuleAction, hash_stage: bool) -> String {
    use crate::compression::StoreEncoding;
    let list =
        |name: &str, values: &[String]| vcl_call_text(name, values.iter().map(String::as_str));
    let set = |object: &str, call: &str, name: &str, value: &str| {
        if vcl_plain_name(name) {
            format!("set {object}.http.{name} = {}", vcl_quote(value))
        } else {
            vcl_call_text(call, [name, value])
        }
    };
    let unset = |object: &str, call: &str, name: &str| {
        if vcl_plain_name(name) {
            format!("unset {object}.http.{name}")
        } else {
            vcl_call_text(call, [name])
        }
    };
    match action {
        RuleAction::Pass => "rustproxy.pass()".into(),
        RuleAction::CookiePass => "rustproxy.cookie_pass()".into(),
        RuleAction::Lookup => "rustproxy.lookup()".into(),
        RuleAction::SetRequestHeader { name, value } => {
            set("req", "set_request_header", name, value)
        }
        RuleAction::RemoveRequestHeader { name } => unset("req", "remove_request_header", name),
        RuleAction::StripCookies { keep } if keep.is_empty() => "unset req.http.Cookie".into(),
        RuleAction::StripCookies { keep } => list("keep_cookies", keep),
        RuleAction::RemoveNamedCookies { names } => {
            let names: Vec<String> = names.iter().map(|name| vcl_quote(name)).collect();
            format!("remove_req_cookies({})", names.join(", "))
        }
        RuleAction::StripQuery { params, keep_only } => list(
            if *keep_only {
                "keep_query"
            } else {
                "strip_query"
            },
            params,
        ),
        RuleAction::HashHeader { name }
            if hash_stage && vcl_plain_name(name) && !name.eq_ignore_ascii_case("host") =>
        {
            format!("hash_data(req.http.{name})")
        }
        RuleAction::HashHeader { name } => vcl_call_text("hash_header", [name.as_str()]),
        RuleAction::HashCookie { name } => vcl_call_text("hash_cookie", [name.as_str()]),
        RuleAction::Ttl { seconds } => format!("set beresp.ttl = {seconds}s"),
        RuleAction::Grace { seconds } => format!("set beresp.grace = {seconds}s"),
        RuleAction::NoStore => "set beresp.uncacheable = true".into(),
        RuleAction::AllowStore => "set beresp.uncacheable = false".into(),
        RuleAction::IgnoreCacheControl => "rustproxy.ignore_cache_control()".into(),
        RuleAction::StripSetCookie => "unset beresp.http.Set-Cookie".into(),
        RuleAction::StoreCompression { encoding } => match encoding {
            StoreEncoding::Gzip => "set beresp.do_gzip = true".into(),
            StoreEncoding::Br => "set beresp.do_brotli = true".into(),
            StoreEncoding::Identity => "set beresp.do_gunzip = true".into(),
            StoreEncoding::Off => "set beresp.do_gzip = false".into(),
            other => vcl_call_text(
                "store_compression",
                [serde_json::json!(other).as_str().unwrap_or_default()],
            ),
        },
        RuleAction::SetBackendHeader { name, value } => {
            set("beresp", "set_backend_header", name, value)
        }
        RuleAction::RemoveBackendHeader { name } => unset("beresp", "remove_backend_header", name),
        RuleAction::SetHeader { name, value } => set("resp", "set_header", name, value),
        RuleAction::RemoveHeader { name } => unset("resp", "remove_header", name),
        RuleAction::DefaultHeader { name, value } => {
            vcl_call_text("default_header", [name.as_str(), value.as_str()])
        }
    }
}
