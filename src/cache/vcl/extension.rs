/// `rustproxy.name("a", "b")`: the name and its quoted arguments.
fn vcl_call(tokens: &[VclToken]) -> std::result::Result<Option<(&str, Vec<String>)>, String> {
    let Some(VclToken::Ident(ident)) = tokens.first() else {
        return Ok(None);
    };
    let Some(name) = ident.strip_prefix("rustproxy.") else {
        return Ok(None);
    };
    let usage = || format!("{ident} takes quoted values in parentheses");
    let [_, VclToken::Sym("("), arguments @ .., VclToken::Sym(")")] = tokens else {
        return Err(usage());
    };
    let mut values = Vec::new();
    if !arguments.is_empty() && arguments.len().is_multiple_of(2) {
        return Err(usage());
    }
    for (index, token) in arguments.iter().enumerate() {
        match token {
            VclToken::Str(value) if index % 2 == 0 => values.push(value.clone()),
            VclToken::Sym(",") if index % 2 == 1 => {}
            _ => return Err(usage()),
        }
    }
    Ok(Some((name, values)))
}

/// `rustproxy.<field>.<operator>([name,] values...)`, the exact form of a graphical condition.
fn vcl_call_condition(
    name: &str,
    mut values: Vec<String>,
    stage: RuleStage,
    negate: bool,
) -> std::result::Result<RuleCondition, String> {
    let unknown = || format!("rustproxy.{name} is not a known condition");
    let (field, operator) = name.split_once('.').ok_or_else(unknown)?;
    let field: ConditionField =
        serde_json::from_value(serde_json::json!(field)).map_err(|_| unknown())?;
    let operator: ConditionOperator =
        serde_json::from_value(serde_json::json!(operator)).map_err(|_| unknown())?;
    let name = if field.needs_name() {
        if values.is_empty() {
            return Err(format!("rustproxy.{name} needs a name first"));
        }
        Some(values.remove(0))
    } else {
        None
    };
    let condition = RuleCondition {
        field,
        name,
        operator,
        values,
        negate,
    };
    compile_condition(&condition, stage).map_err(|error| error.to_string())?;
    Ok(condition)
}

fn vcl_call_action(
    name: &str,
    values: Vec<String>,
    stage: RuleStage,
) -> std::result::Result<Vec<RuleAction>, String> {
    let wrong = || format!("rustproxy.{name}: wrong number of values");
    let none = |action: RuleAction| values.is_empty().then_some(action).ok_or_else(wrong);
    let one = || match values.as_slice() {
        [name] => Ok(name.clone()),
        _ => Err(wrong()),
    };
    let two = || match values.as_slice() {
        [name, value] => Ok((name.clone(), value.clone())),
        _ => Err(wrong()),
    };
    let action = match name {
        "stop" if values.is_empty() => return Ok(Vec::new()),
        "pass" => none(RuleAction::Pass)?,
        "cookie_pass" => none(RuleAction::CookiePass)?,
        "lookup" => none(RuleAction::Lookup)?,
        "ignore_cache_control" => none(RuleAction::IgnoreCacheControl)?,
        "keep_cookies" if values.is_empty() => return Err(wrong()),
        "keep_cookies" => RuleAction::StripCookies {
            keep: values.clone(),
        },
        "strip_query" | "keep_query" => RuleAction::StripQuery {
            params: values.clone(),
            keep_only: name == "keep_query",
        },
        "hash_header" => RuleAction::HashHeader { name: one()? },
        "hash_cookie" => RuleAction::HashCookie { name: one()? },
        "remove_request_header" => RuleAction::RemoveRequestHeader { name: one()? },
        "remove_backend_header" => RuleAction::RemoveBackendHeader { name: one()? },
        "remove_header" => RuleAction::RemoveHeader { name: one()? },
        "store_compression" => RuleAction::StoreCompression {
            encoding: serde_json::from_value(serde_json::json!(one()?))
                .map_err(|_| format!("rustproxy.{name}: unknown encoding"))?,
        },
        "set_request_header" => {
            let (name, value) = two()?;
            RuleAction::SetRequestHeader { name, value }
        }
        "set_backend_header" => {
            let (name, value) = two()?;
            RuleAction::SetBackendHeader { name, value }
        }
        "set_header" => {
            let (name, value) = two()?;
            RuleAction::SetHeader { name, value }
        }
        "default_header" => {
            let (name, value) = two()?;
            RuleAction::DefaultHeader { name, value }
        }
        _ => return Err(format!("rustproxy.{name} is not a known action")),
    };
    if action.stage() != stage {
        return Err(format!(
            "rustproxy.{name} is not available in the {} stage",
            stage.label()
        ));
    }
    Ok(vec![action])
}

fn vcl_statement_actions(
    tokens: &[VclToken],
    stage: RuleStage,
    hash_stage: bool,
) -> std::result::Result<Vec<RuleAction>, String> {
    if !hash_stage && matches!(tokens.first(), Some(VclToken::Ident(name)) if name == "hash_data") {
        return Err("hash_data is only supported inside sub vcl_hash".into());
    }
    match vcl_call(tokens)? {
        Some((name, values)) => vcl_call_action(name, values, stage),
        None => vcl_actions(tokens, stage),
    }
}

fn vcl_terminal(tokens: &[VclToken]) -> bool {
    matches!(tokens.first(), Some(VclToken::Ident(word))
        if word.eq_ignore_ascii_case("return") || word == "rustproxy.stop")
}

/// The conditions of one graphical rule: only `&&` or only `||`, or `true` for none.
fn vcl_flat_conditions(
    expr: &VclExpr,
    stage: RuleStage,
) -> std::result::Result<(Option<RuleMatch>, Vec<RuleCondition>), String> {
    let atom = |expr: &VclExpr| {
        let (mut expr, mut negate) = (expr, false);
        while let VclExpr::Not(inner) = expr {
            expr = inner;
            negate = !negate;
        }
        match expr {
            VclExpr::Atom(tokens) => vcl_atom(tokens, stage, negate).map(|atom| atom.condition),
            _ => Err("a @rule takes conditions joined only by && or only by ||; remove the @rule line to import a block".to_owned()),
        }
    };
    match expr {
        VclExpr::Atom(tokens) if matches!(tokens.as_slice(), [VclToken::Ident(word)] if word == "true") => {
            Ok((None, Vec::new()))
        }
        VclExpr::And(items) => Ok((
            Some(RuleMatch::All),
            items
                .iter()
                .map(atom)
                .collect::<std::result::Result<_, _>>()?,
        )),
        VclExpr::Or(items) => Ok((
            Some(RuleMatch::Any),
            items
                .iter()
                .map(atom)
                .collect::<std::result::Result<_, _>>()?,
        )),
        _ => Ok((None, vec![atom(expr)?])),
    }
}
