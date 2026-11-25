use super::{
    compile::{CompiledAction, HeaderOp},
    expression::MAX_VALUE,
    *,
};
use http::{HeaderMap, HeaderName, HeaderValue};

impl CompiledPolicy {
    pub fn apply(&self, stage: Stage, context: &mut Context, trace: bool) -> Outcome {
        let mut outcome = Outcome::default();
        for rule in self.rules.iter().filter(|r| r.stage == stage) {
            let matched = rule.condition.matches(context);
            let mut entry = TraceEntry {
                rule: rule.id.clone(),
                stage,
                matched,
                actions: Vec::new(),
                warnings: Vec::new(),
            };
            if matched {
                if !trace {
                    rule.matches
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                for action in &rule.actions {
                    match apply_action(action, stage, context, &mut outcome) {
                        Ok(()) => {
                            if trace {
                                entry.actions.push(action.label().into());
                            }
                        }
                        Err(warning) => {
                            if !trace {
                                rule.errors
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            if trace {
                                entry.warnings.push(warning);
                            }
                        }
                    }
                    if outcome.stopped || outcome.terminal.is_some() {
                        break;
                    }
                }
                outcome.stopped |= rule.stop;
            }
            if trace {
                outcome.trace.push(entry);
            }
            if outcome.stopped || outcome.terminal.is_some() {
                break;
            }
        }
        outcome
    }
}

fn render(template: &super::expression::Template, context: &Context) -> Result<String, String> {
    template.render(context).ok_or_else(|| {
        "rendered policy value exceeded limits or contained controls; action skipped".into()
    })
}
fn apply_action(
    action: &CompiledAction,
    stage: Stage,
    context: &mut Context,
    outcome: &mut Outcome,
) -> Result<(), String> {
    let vary_edit = match action {
        CompiledAction::Header(_, name, _) | CompiledAction::Replace(name, _, _, _) => {
            name == http::header::VARY
        }
        _ => false,
    };
    if vary_edit && matches!(stage, Stage::Deliver | Stage::AfterResponse) {
        let before = context.response_headers.clone();
        let required = vary_tokens(&before)?;
        apply_action_inner(action, stage, context, outcome)?;
        let valid = vary_tokens(&context.response_headers).is_ok_and(|current| {
            current.contains("*") || (!required.contains("*") && required.is_subset(&current))
        });
        if !valid {
            context.response_headers = before;
            return Err("delivery Vary edit would remove a variation dimension or introduce malformed Vary; action skipped".into());
        }
        return Ok(());
    }
    apply_action_inner(action, stage, context, outcome)
}
fn vary_tokens(headers: &HeaderMap) -> Result<std::collections::HashSet<String>, String> {
    let mut tokens = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in headers.get_all(http::header::VARY) {
        add_tokens(
            value
                .to_str()
                .map_err(|_| "non-text Vary left unchanged".to_owned())?,
            &mut tokens,
            &mut seen,
        )?;
    }
    Ok(seen)
}
fn apply_action_inner(
    action: &CompiledAction,
    stage: Stage,
    context: &mut Context,
    outcome: &mut Outcome,
) -> Result<(), String> {
    match action {
        CompiledAction::Header(op, name, value) => {
            let text = value.as_ref().map(|t| render(t, context)).transpose()?;
            let headers = if stage.response() {
                &mut context.response_headers
            } else {
                &mut context.request_headers
            };
            match op {
                HeaderOp::Remove => {
                    headers.remove(name);
                }
                HeaderOp::Set | HeaderOp::Append | HeaderOp::Default => {
                    if matches!(op, HeaderOp::Default) && headers.contains_key(name) {
                        return Ok(());
                    }
                    let value = HeaderValue::from_str(text.as_deref().unwrap_or_default())
                        .map_err(|_| "invalid rendered HTTP header; action skipped".to_owned())?;
                    if matches!(op, HeaderOp::Append) {
                        headers.append(name.clone(), value);
                    } else {
                        headers.insert(name.clone(), value);
                    }
                }
                HeaderOp::Normalize | HeaderOp::Merge | HeaderOp::RemoveValue => {
                    normalize(headers, name, *op, text.as_deref())?;
                }
            }
        }
        CompiledAction::Replace(name, pattern, replacement, list) => {
            let replacement = render(replacement, context)?;
            let headers = if stage.response() {
                &mut context.response_headers
            } else {
                &mut context.request_headers
            };
            let mut values = Vec::new();
            for value in headers.get_all(name) {
                let text = value
                    .to_str()
                    .map_err(|_| "non-text HTTP header; replacement skipped".to_owned())?;
                let replaced = if *list {
                    let mut joined = String::new();
                    for (index, item) in super::expression::list_members(text).iter().enumerate() {
                        let part = super::expression::replace_bounded(pattern, item, &replacement)
                            .ok_or_else(|| {
                                "replacement exceeds header limit; action skipped".to_owned()
                            })?;
                        let separator = if index == 0 { "" } else { ", " };
                        if joined.len() + separator.len() + part.len() > MAX_VALUE {
                            return Err("replacement exceeds header limit; action skipped".into());
                        }
                        joined.push_str(separator);
                        joined.push_str(&part);
                    }
                    joined
                } else {
                    super::expression::replace_bounded(pattern, text, &replacement).ok_or_else(
                        || "replacement exceeds header limit; action skipped".to_owned(),
                    )?
                };
                if replaced.len() > MAX_VALUE {
                    return Err("replacement exceeded header limit; action skipped".into());
                }
                values.push(
                    HeaderValue::from_str(&replaced)
                        .map_err(|_| "invalid replacement header; action skipped".to_owned())?,
                );
            }
            if !values.is_empty() {
                headers.remove(name);
                for value in values {
                    headers.append(name.clone(), value);
                }
            }
        }
        CompiledAction::SetVar(name, value) => {
            let value = render(value, context)?;
            if !context.variables.contains_key(name) && context.variables.len() >= 64 {
                return Err("transaction variable count exceeded; action skipped".into());
            }
            let bytes = context
                .variables
                .iter()
                .filter(|(key, _)| *key != name)
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
                + name.len()
                + value.len();
            if bytes > 64 * 1024 {
                return Err("transaction variable budget exceeded; action skipped".into());
            }
            context.variables.insert(name.clone(), value);
        }
        CompiledAction::UnsetVar(name) => {
            context.variables.remove(name);
        }
        CompiledAction::Path(value) => {
            let value = render(value, context)?;
            if !value.starts_with('/')
                || value.starts_with("//")
                || value.contains(['?', '#', '\\'])
                || value.parse::<http::uri::PathAndQuery>().is_err()
            {
                return Err("invalid rewritten origin-form path; action skipped".into());
            }
            context.path = value;
        }
        CompiledAction::Query(value) => {
            let value = render(value, context)?;
            if value.contains('#')
                || format!("/?{value}")
                    .parse::<http::uri::PathAndQuery>()
                    .is_err()
            {
                return Err("invalid rewritten query; action skipped".into());
            }
            context.query = (!value.is_empty()).then_some(value);
        }
        CompiledAction::Backend(id) => {
            outcome.backend = Some(id.clone());
            outcome.cache.pass = true;
            outcome.cache.lookup = false;
        }
        CompiledAction::Terminal(status, body, location) => {
            let body = body
                .as_ref()
                .map(|t| render(t, context))
                .transpose()?
                .unwrap_or_default();
            let location = location.as_ref().map(|t| render(t, context)).transpose()?;
            if let Some(location) = &location {
                if location.is_empty() || HeaderValue::from_str(location).is_err() {
                    return Err("invalid redirect Location; action skipped".into());
                }
                // Literal local paths and absolute HTTP(S) URLs only; prevent
                // network-path targets or non-HTTP URI schemes.
                let local = location.starts_with('/')
                    && !location.starts_with("//")
                    && !location.contains('\\');
                let absolute = location.parse::<http::Uri>().is_ok_and(|u| {
                    matches!(u.scheme_str(), Some("http" | "https")) && u.authority().is_some()
                });
                if !local && !absolute {
                    return Err(
                        "redirect requires a local path or HTTP(S) URL; action skipped".into(),
                    );
                }
            }
            outcome.terminal = Some(TerminalResponse {
                status: *status,
                body,
                location,
            });
            outcome.cache.pass = true;
        }
        CompiledAction::Pass => {
            outcome.cache.pass = true;
            outcome.cache.lookup = false;
        }
        CompiledAction::Lookup => {
            if !outcome.cache.pass {
                outcome.cache.lookup = true;
            }
        }
        CompiledAction::NoStore => {
            outcome.cache.no_store = true;
        }
        CompiledAction::Ttl(value) => {
            outcome.cache.ttl = Some(*value);
        }
        CompiledAction::Grace(value) => {
            outcome.cache.grace = Some(*value);
        }
        CompiledAction::HashHeader(name) => {
            if !outcome.cache.hash_headers.contains(name) {
                outcome.cache.hash_headers.push(name.clone());
            }
        }
        CompiledAction::DisableCompression => {
            outcome.disable_compression = true;
        }
        CompiledAction::Stop => {
            outcome.stopped = true;
        }
    }
    Ok(())
}

fn normalize(
    headers: &mut HeaderMap,
    name: &HeaderName,
    operation: HeaderOp,
    value: Option<&str>,
) -> Result<(), String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for field in headers.get_all(name) {
        let text = field
            .to_str()
            .map_err(|_| "non-text token-list header; action skipped".to_owned())?;
        add_tokens(text, &mut tokens, &mut seen)?;
    }
    match operation {
        HeaderOp::Merge => add_tokens(value.unwrap_or_default(), &mut tokens, &mut seen)?,
        HeaderOp::RemoveValue => {
            let mut remove = Vec::new();
            let mut unique = std::collections::HashSet::new();
            add_tokens(value.unwrap_or_default(), &mut remove, &mut unique)?;
            if name == http::header::VARY && unique.contains("*") {
                return Err("Vary wildcard cannot be removed by a list operation".into());
            }
            tokens.retain(|token| !unique.contains(&token.to_ascii_lowercase()));
        }
        _ => {}
    }
    // Wildcard Vary remains uncacheable, irrespective of any other tokens.
    if name == http::header::VARY && tokens.iter().any(|token| token == "*") {
        tokens = vec!["*".into()];
    }
    if tokens.is_empty() {
        headers.remove(name);
        return Ok(());
    }
    let text = tokens.join(", ");
    if text.len() > MAX_VALUE {
        return Err("normalized header exceeds limit; action skipped".into());
    }
    let value = HeaderValue::from_str(&text)
        .map_err(|_| "invalid normalized header; action skipped".to_owned())?;
    headers.insert(name.clone(), value);
    Ok(())
}
fn add_tokens(
    text: &str,
    tokens: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
) -> Result<(), String> {
    for token in text.split(',') {
        let token = token.trim();
        if token.is_empty() || token.parse::<HeaderName>().is_err() {
            return Err("malformed token-list header left unchanged".into());
        }
        if seen.insert(token.to_ascii_lowercase()) {
            tokens.push(token.to_owned());
        }
    }
    Ok(())
}
