fn vcl_duration(value: &str) -> Option<u64> {
    let split = value
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number = number
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0)?;
    let factor = match unit {
        "ms" => 0.001,
        "s" | "" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        "d" => 86_400.0,
        "w" => 604_800.0,
        "y" => 31_536_000.0,
        _ => return None,
    };
    Some((number * factor).round() as u64)
}

fn header_of<'a>(ident: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes
        .iter()
        .find_map(|prefix| ident.strip_prefix(prefix))
}

struct VclAtomResult {
    condition: RuleCondition,
}

fn vcl_atom(
    tokens: &[VclToken],
    stage: RuleStage,
    negate: bool,
) -> std::result::Result<VclAtomResult, String> {
    if let Some((name, values)) = vcl_call(tokens)? {
        return Ok(VclAtomResult {
            condition: vcl_call_condition(name, values, stage, negate)?,
        });
    }
    let ident = match tokens.first() {
        Some(VclToken::Ident(value)) => value.as_str(),
        other => return Err(format!("unsupported condition {other:?}")),
    };
    let lower = ident.to_ascii_lowercase();
    let request_prefixes: &[&str] = &["req.http.", "bereq.http."];
    let response_prefixes: &[&str] = &["beresp.http.", "resp.http.", "obj.http."];
    let (field, name) = if matches!(lower.as_str(), "req.url" | "bereq.url") {
        (ConditionField::Url, None)
    } else if matches!(
        lower.as_str(),
        "req.method" | "req.request" | "bereq.method"
    ) {
        (ConditionField::Method, None)
    } else if matches!(
        lower.as_str(),
        "beresp.status" | "resp.status" | "obj.status"
    ) {
        (ConditionField::Status, None)
    } else if matches!(lower.as_str(), "client.ip") {
        return Err(
            "client.ip with an ACL is not imported; add a client IP condition with the CIDR list"
                .into(),
        );
    } else if let Some(header) = header_of(ident, request_prefixes) {
        if header.eq_ignore_ascii_case("host") {
            (ConditionField::Host, None)
        } else {
            (ConditionField::Header, Some(header.to_owned()))
        }
    } else if let Some(header) = header_of(ident, response_prefixes) {
        if stage == RuleStage::Request {
            return Err(format!("{ident} is not available in vcl_recv"));
        }
        if header.eq_ignore_ascii_case("content-type") {
            (ConditionField::ContentType, None)
        } else {
            (ConditionField::ResponseHeader, Some(header.to_owned()))
        }
    } else {
        return Err(format!("unsupported variable {ident}"));
    };
    let make = |operator, values: Vec<String>, negated: bool| VclAtomResult {
        condition: RuleCondition {
            field,
            name: name.clone(),
            operator,
            values,
            negate: negated,
        },
    };
    if tokens.len() == 1 {
        return if name.is_some() {
            Ok(make(ConditionOperator::Exists, Vec::new(), negate))
        } else {
            Err(format!("bare {ident} test is not supported"))
        };
    }
    let value = match tokens.get(2) {
        Some(VclToken::Str(value)) | Some(VclToken::Num(value)) | Some(VclToken::Ident(value)) => {
            value.clone()
        }
        _ => return Err(format!("unsupported comparison on {ident}")),
    };
    if tokens.len() > 3 {
        return Err(format!("expression on {ident} is too complex"));
    }
    let operator = match tokens.get(1) {
        Some(VclToken::Sym(symbol)) => *symbol,
        _ => return Err(format!("unsupported comparison on {ident}")),
    };
    if field == ConditionField::Status {
        let code = value
            .parse::<u16>()
            .map_err(|_| format!("invalid status {value}"))?;
        let range = match operator {
            "==" => format!("{code}"),
            "!=" => {
                return Ok(make(
                    ConditionOperator::Equals,
                    vec![format!("{code}")],
                    !negate,
                ))
            }
            ">=" => format!("{code}-599"),
            ">" => format!("{}-599", code + 1),
            "<=" => format!("100-{code}"),
            "<" => format!("100-{}", code.saturating_sub(1)),
            _ => return Err(format!("unsupported status comparison {operator}")),
        };
        return Ok(make(ConditionOperator::Equals, vec![range], negate));
    }
    match operator {
        "~" => Ok(make(ConditionOperator::Regex, vec![value], negate)),
        "!~" => Ok(make(ConditionOperator::Regex, vec![value], !negate)),
        "==" => Ok(make(ConditionOperator::Equals, vec![value], negate)),
        "!=" => Ok(make(ConditionOperator::Equals, vec![value], !negate)),
        _ => Err(format!("unsupported operator {operator} on {ident}")),
    }
}

fn vcl_clauses(
    expr: &VclExpr,
    stage: RuleStage,
    negate: bool,
) -> std::result::Result<Vec<Vec<RuleCondition>>, String> {
    match expr {
        VclExpr::Atom(tokens) => Ok(vec![vec![vcl_atom(tokens, stage, negate)?.condition]]),
        VclExpr::Not(inner) => vcl_clauses(inner, stage, !negate),
        VclExpr::And(items) | VclExpr::Or(items) => {
            let product = matches!(expr, VclExpr::And(_)) != negate;
            let mut result: Vec<Vec<RuleCondition>> = vec![Vec::new()];
            for item in items {
                let next = vcl_clauses(item, stage, negate)?;
                if product {
                    let mut joined = Vec::new();
                    for previous in &result {
                        for conditions in &next {
                            if previous.len() + conditions.len() > MAX_RULE_CONDITIONS {
                                return Err("VCL condition is too complex for cache rules".into());
                            }
                            let mut combined = previous.clone();
                            combined.extend(conditions.iter().cloned());
                            joined.push(combined);
                            if joined.len() > MAX_CACHE_RULES {
                                return Err("VCL condition expansion exceeds rule limit".into());
                            }
                        }
                    }
                    result = joined;
                } else {
                    if result.len() == 1 && result[0].is_empty() {
                        result.clear();
                    }
                    result.extend(next);
                    if result.len() > MAX_CACHE_RULES {
                        return Err("VCL condition expansion exceeds rule limit".into());
                    }
                }
            }
            Ok(result)
        }
    }
}

fn query_params_from_regex(pattern: &str) -> Option<Vec<String>> {
    let suffix = pattern
        .strip_prefix(r"(\?|&)(")
        .or_else(|| pattern.strip_prefix("([?&])("))?
        .strip_suffix(")=[^&]*")
        .or_else(|| {
            pattern
                .strip_prefix(r"(\?|&)(")
                .or_else(|| pattern.strip_prefix("([?&])("))?
                .strip_suffix(")=[^&]+")
        })?;
    let mut params = Vec::new();
    for part in suffix.split('|') {
        let item = if let Some(prefix) = part
            .strip_suffix("[a-z]+")
            .or_else(|| part.strip_suffix("[^=&]*"))
            .or_else(|| part.strip_suffix("[^=&]+"))
        {
            format!("{prefix}*")
        } else {
            part.to_owned()
        };
        if item.len() > 64
            || !item.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            || !item
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'*'))
        {
            return None;
        }
        if !params.contains(&item) {
            params.push(item);
        }
    }
    (!params.is_empty()).then_some(params)
}

fn vcl_actions(
    tokens: &[VclToken],
    stage: RuleStage,
) -> std::result::Result<Vec<RuleAction>, String> {
    let words: Vec<String> = tokens
        .iter()
        .map(|token| match token {
            VclToken::Ident(value) | VclToken::Str(value) | VclToken::Num(value) => value.clone(),
            VclToken::Sym(symbol) => (*symbol).to_owned(),
            VclToken::Directive(_) => "@rule".to_owned(),
        })
        .collect();
    let first = words
        .first()
        .map(|word| word.to_ascii_lowercase())
        .unwrap_or_default();
    match (stage, first.as_str()) {
        (_, "return") => {
            let target = match tokens {
                [VclToken::Ident(_), VclToken::Sym("("), VclToken::Ident(target), VclToken::Sym(")")] => {
                    target.to_ascii_lowercase()
                }
                _ => return Err("return requires exactly one action: return(action)".into()),
            };
            match (stage, target.as_str()) {
                (RuleStage::Request, "pass") => Ok(vec![RuleAction::Pass]),
                (RuleStage::Request, "cookie_pass") => Ok(vec![RuleAction::CookiePass]),
                (RuleStage::Request, "hash") => Ok(vec![RuleAction::Lookup]),
                (RuleStage::Request, "lookup") => Ok(vec![RuleAction::Lookup]),
                (RuleStage::Response, "pass" | "hit_for_pass" | "uncacheable") => {
                    Ok(vec![RuleAction::NoStore])
                }
                (RuleStage::Response, "deliver") | (RuleStage::Deliver, "deliver") => {
                    Ok(Vec::new())
                }
                _ => Err(format!("return ({target}) is not supported here")),
            }
        }
        (RuleStage::Request, "unset") => {
            let target = words.get(1).cloned().unwrap_or_default();
            if tokens.len() != 2 {
                return Err(format!("invalid unset {target} statement"));
            }
            if target.eq_ignore_ascii_case("req.http.cookie") {
                Ok(vec![RuleAction::StripCookies { keep: Vec::new() }])
            } else if target.to_ascii_lowercase().starts_with("req.http.") {
                Ok(vec![RuleAction::RemoveRequestHeader {
                    name: target[9..].to_owned(),
                }])
            } else {
                Err(format!("unset {target} is not supported"))
            }
        }
        (RuleStage::Request, "set") => {
            let target = words.get(1).cloned().unwrap_or_default();
            if target.eq_ignore_ascii_case("req.url") {
                let pattern = match tokens {
                    [VclToken::Ident(_), VclToken::Ident(_), VclToken::Sym("="),
                     VclToken::Ident(func), VclToken::Sym("("), VclToken::Ident(url),
                     VclToken::Sym(","), VclToken::Str(pattern), VclToken::Sym(","),
                     VclToken::Str(replacement), VclToken::Sym(")")]
                        if func == "regsuball" && url == "req.url" && replacement == r"\1" => pattern,
                    _ => return Err("req.url: only tracking-query regsuball with replacement backreference 1 is supported".into()),
                };
                let params = query_params_from_regex(pattern).ok_or_else(|| {
                    "req.url regex cannot be safely converted to query stripping".to_owned()
                })?;
                Ok(vec![RuleAction::StripQuery {
                    params,
                    keep_only: false,
                }])
            } else if target.to_ascii_lowercase().starts_with("req.http.") {
                match (tokens.get(2), tokens.get(3), tokens.len()) {
                    (Some(VclToken::Sym("=")), Some(VclToken::Str(value)), 4) => {
                        Ok(vec![RuleAction::SetRequestHeader {
                            name: target[9..].to_owned(),
                            value: value.clone(),
                        }])
                    }
                    _ => Err(format!("set {target} requires a constant string")),
                }
            } else {
                Err(format!("set {target} is not supported"))
            }
        }
        (RuleStage::Request, "remove_req_cookies") => {
            if tokens.len() < 4
                || !matches!(tokens.get(1), Some(VclToken::Sym("(")))
                || !matches!(tokens.last(), Some(VclToken::Sym(")")))
            {
                return Err(
                    "remove_req_cookies requires quoted cookie names or prefix* selectors".into(),
                );
            }
            let args = &tokens[2..tokens.len() - 1];
            if args.len().is_multiple_of(2) {
                return Err("remove_req_cookies expects comma-separated quoted names".into());
            }
            let mut names = Vec::new();
            for (index, arg) in args.iter().enumerate() {
                if index % 2 == 0 {
                    match arg {
                        VclToken::Str(name) => names.push(name.clone()),
                        _ => return Err("remove_req_cookies names must be quoted".into()),
                    }
                } else if !matches!(arg, VclToken::Sym(",")) {
                    return Err("remove_req_cookies expects commas".into());
                }
            }
            Ok(vec![RuleAction::RemoveNamedCookies { names }])
        }
        (RuleStage::Request, "hash_data") => match tokens {
            [VclToken::Ident(_), VclToken::Sym("("), VclToken::Ident(value), VclToken::Sym(")")]
                if value.eq_ignore_ascii_case("req.url") =>
            {
                Ok(Vec::new())
            }
            [VclToken::Ident(_), VclToken::Sym("("), VclToken::Ident(value), VclToken::Sym(")")]
                if value.eq_ignore_ascii_case("req.http.host") =>
            {
                Ok(Vec::new())
            }
            [VclToken::Ident(_), VclToken::Sym("("), VclToken::Ident(value), VclToken::Sym(")")]
                if value.to_ascii_lowercase().starts_with("req.http.") =>
            {
                Ok(vec![RuleAction::HashHeader {
                    name: value[9..].to_owned(),
                }])
            }
            _ => Err("hash_data supports req.url, req.http.Host or one req.http.<header>".into()),
        },
        (RuleStage::Response, "set") => {
            if tokens.len() != 4 || !matches!(tokens.get(2), Some(VclToken::Sym("="))) {
                return Err("set beresp requires exactly one assignment".into());
            }
            let target = words
                .get(1)
                .map(|word| word.to_ascii_lowercase())
                .unwrap_or_default();
            let value = words.get(3).cloned().unwrap_or_default();
            match target.as_str() {
                "beresp.ttl" => vcl_duration(&value)
                    .map(|seconds| vec![RuleAction::Ttl { seconds }])
                    .ok_or_else(|| format!("invalid duration {value}")),
                "beresp.grace" => vcl_duration(&value)
                    .map(|seconds| vec![RuleAction::Grace { seconds }])
                    .ok_or_else(|| format!("invalid duration {value}")),
                "beresp.uncacheable" if value.eq_ignore_ascii_case("true") => {
                    Ok(vec![RuleAction::NoStore])
                }
                "beresp.uncacheable" if value.eq_ignore_ascii_case("false") => {
                    Ok(vec![RuleAction::AllowStore])
                }
                "beresp.do_gzip" | "beresp.do_gunzip" | "beresp.do_brotli" => {
                    use crate::compression::StoreEncoding;
                    let enabled = if value.eq_ignore_ascii_case("true") {
                        true
                    } else if value.eq_ignore_ascii_case("false") {
                        false
                    } else {
                        return Err(format!("set {target} requires true or false"));
                    };
                    let encoding = match (target.as_str(), enabled) {
                        (_, false) => StoreEncoding::Off,
                        ("beresp.do_gzip", true) => StoreEncoding::Gzip,
                        ("beresp.do_brotli", true) => StoreEncoding::Br,
                        _ => StoreEncoding::Identity,
                    };
                    Ok(vec![RuleAction::StoreCompression { encoding }])
                }
                name if name.starts_with("beresp.http.") => {
                    if let (Some(VclToken::Str(value)), 4) = (tokens.get(3), tokens.len()) {
                        Ok(vec![RuleAction::SetBackendHeader {
                            name: words[1][12..].to_owned(),
                            value: value.clone(),
                        }])
                    } else {
                        Err(format!("set {target} requires a constant string"))
                    }
                }
                _ => Err(format!("set {target} is not supported")),
            }
        }
        (RuleStage::Response, "unset") => {
            if tokens.len() != 2 {
                return Err("unset beresp requires exactly one header".into());
            }
            match words.get(1).map(|word| word.to_ascii_lowercase()) {
                Some(word) if word == "beresp.http.set-cookie" => {
                    Ok(vec![RuleAction::StripSetCookie])
                }
                Some(word) if word.starts_with("beresp.http.") => {
                    Ok(vec![RuleAction::RemoveBackendHeader {
                        name: words[1][12..].to_owned(),
                    }])
                }
                Some(word) => Err(format!("unset {word} is not supported")),
                None => Err("unset without a target".into()),
            }
        }
        (RuleStage::Deliver, "set") => {
            let target = words.get(1).cloned().unwrap_or_default();
            let name = target
                .strip_prefix("resp.http.")
                .or_else(|| target.strip_prefix("RESP.HTTP."))
                .ok_or_else(|| format!("set {target} is not supported"))?;
            match (tokens.get(2), tokens.get(3), tokens.len()) {
                (Some(VclToken::Sym("=")), Some(VclToken::Str(value)), 4) => {
                    Ok(vec![RuleAction::SetHeader {
                        name: name.to_owned(),
                        value: value.clone(),
                    }])
                }
                _ => Err(format!(
                    "set resp.http.{name} only supports a constant string"
                )),
            }
        }
        (RuleStage::Deliver, "unset") => {
            if tokens.len() != 2 {
                return Err("unset resp requires exactly one header".into());
            }
            let target = words.get(1).cloned().unwrap_or_default();
            target
                .strip_prefix("resp.http.")
                .map(|name| {
                    vec![RuleAction::RemoveHeader {
                        name: name.to_owned(),
                    }]
                })
                .ok_or_else(|| format!("unset {target} is not supported"))
        }
        _ => Err(format!("statement '{}' is not supported", words.join(" "))),
    }
}

fn vcl_stage(name: &str) -> Option<RuleStage> {
    match name {
        "vcl_recv" | "vcl_hash" => Some(RuleStage::Request),
        "vcl_backend_response" | "vcl_fetch" => Some(RuleStage::Response),
        "vcl_deliver" => Some(RuleStage::Deliver),
        _ => None,
    }
}
