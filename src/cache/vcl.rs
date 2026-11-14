const MAX_VCL_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
enum VclToken {
    Ident(String),
    Str(String),
    Num(String),
    Sym(&'static str),
}

#[derive(Debug, Clone, Serialize)]
pub struct VclImport {
    pub rules: Vec<Rule>,
    pub warnings: Vec<String>,
}

fn vcl_tokens(source: &str) -> Result<Vec<(VclToken, usize)>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut line = 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            line += 1;
            index += 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'#' || (byte == b'/' && bytes.get(index + 1) == Some(&b'/')) {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                if bytes[index] == b'\n' {
                    line += 1;
                }
                index += 1;
            }
            index += 2;
            continue;
        }
        if byte == b'{' && bytes.get(index + 1) == Some(&b'"') {
            let start = index + 2;
            let end = source[start..]
                .find("\"}")
                .map(|offset| start + offset)
                .ok_or_else(|| anyhow::anyhow!("line {line}: unterminated long string"))?;
            line += source[start..end].matches('\n').count();
            tokens.push((VclToken::Str(source[start..end].to_owned()), line));
            index = end + 2;
            continue;
        }
        if byte == b'"' {
            let start = index + 1;
            let end = source[start..]
                .find('"')
                .map(|offset| start + offset)
                .ok_or_else(|| anyhow::anyhow!("line {line}: unterminated string"))?;
            tokens.push((VclToken::Str(source[start..end].to_owned()), line));
            index = end + 1;
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric()
                    || matches!(bytes[index], b'_' | b'.' | b'-' | b':'))
            {
                index += 1;
            }
            tokens.push((VclToken::Ident(source[start..index].to_owned()), line));
            continue;
        }
        if byte.is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'.')
            {
                index += 1;
            }
            tokens.push((VclToken::Num(source[start..index].to_owned()), line));
            continue;
        }
        let two = source.get(index..index + 2).unwrap_or("");
        let symbol = match two {
            "==" => Some("=="),
            "!=" => Some("!="),
            "!~" => Some("!~"),
            "&&" => Some("&&"),
            "||" => Some("||"),
            ">=" => Some(">="),
            "<=" => Some("<="),
            _ => None,
        };
        if let Some(symbol) = symbol {
            tokens.push((VclToken::Sym(symbol), line));
            index += 2;
            continue;
        }
        let symbol = match byte {
            b'{' => "{",
            b'}' => "}",
            b'(' => "(",
            b')' => ")",
            b';' => ";",
            b'=' => "=",
            b'~' => "~",
            b'!' => "!",
            b',' => ",",
            b'>' => ">",
            b'<' => "<",
            b'+' => "+",
            b'.' => ".",
            b'-' => "-",
            b'*' => "*",
            b'/' => "/",
            b'%' => "%",
            _ => anyhow::bail!("line {line}: unexpected character {:?}", byte as char),
        };
        tokens.push((VclToken::Sym(symbol), line));
        index += 1;
    }
    Ok(tokens)
}

#[derive(Debug, Clone)]
enum VclStatement {
    If(Vec<(Option<VclExpr>, Vec<VclStatement>)>, usize),
    Simple(Vec<VclToken>, usize),
}

#[derive(Debug, Clone)]
enum VclExpr {
    And(Vec<VclExpr>),
    Or(Vec<VclExpr>),
    Not(Box<VclExpr>),
    Atom(Vec<VclToken>),
}

struct VclParser {
    tokens: Vec<(VclToken, usize)>,
    position: usize,
}

impl VclParser {
    fn peek(&self) -> Option<&VclToken> {
        self.tokens.get(self.position).map(|(token, _)| token)
    }
    fn line(&self) -> usize {
        self.tokens
            .get(self.position)
            .or(self.tokens.last())
            .map(|(_, line)| *line)
            .unwrap_or(0)
    }
    fn next(&mut self) -> Option<VclToken> {
        let token = self
            .tokens
            .get(self.position)
            .map(|(token, _)| token.clone());
        self.position += 1;
        token
    }
    fn is_sym(&self, symbol: &str) -> bool {
        matches!(self.peek(), Some(VclToken::Sym(value)) if *value == symbol)
    }
    fn is_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Some(VclToken::Ident(value)) if value == name)
    }
    fn expect(&mut self, symbol: &str) -> Result<()> {
        let line = self.line();
        match self.next() {
            Some(VclToken::Sym(value)) if value == symbol => Ok(()),
            other => anyhow::bail!("line {line}: expected {symbol:?}, found {other:?}"),
        }
    }
    fn block(&mut self) -> Result<Vec<VclStatement>> {
        self.expect("{")?;
        let mut statements = Vec::new();
        while !self.is_sym("}") {
            ensure!(
                self.peek().is_some(),
                "unexpected end of VCL inside a block"
            );
            statements.push(self.statement()?);
        }
        self.expect("}")?;
        Ok(statements)
    }
    fn statement(&mut self) -> Result<VclStatement> {
        let line = self.line();
        if self.is_ident("if") {
            self.next();
            let mut branches = vec![(Some(self.condition()?), self.block()?)];
            loop {
                if self.is_ident("elsif") || self.is_ident("elseif") {
                    self.next();
                    branches.push((Some(self.condition()?), self.block()?));
                } else if self.is_ident("else") {
                    self.next();
                    if self.is_ident("if") {
                        self.next();
                        branches.push((Some(self.condition()?), self.block()?));
                    } else {
                        branches.push((None, self.block()?));
                        break;
                    }
                } else {
                    break;
                }
            }
            return Ok(VclStatement::If(branches, line));
        }
        let mut tokens = Vec::new();
        let mut depth = 0usize;
        loop {
            match self.next() {
                None => anyhow::bail!("line {line}: missing ';'"),
                Some(VclToken::Sym(";")) if depth == 0 => break,
                Some(token) => {
                    if token == VclToken::Sym("(") {
                        depth += 1;
                    } else if token == VclToken::Sym(")") {
                        depth = depth.saturating_sub(1);
                    }
                    tokens.push(token);
                }
            }
        }
        Ok(VclStatement::Simple(tokens, line))
    }
    fn condition(&mut self) -> Result<VclExpr> {
        self.expect("(")?;
        let expr = self.or_expr()?;
        self.expect(")")?;
        Ok(expr)
    }
    fn or_expr(&mut self) -> Result<VclExpr> {
        let mut items = vec![self.and_expr()?];
        while self.is_sym("||") {
            self.next();
            items.push(self.and_expr()?);
        }
        Ok(if items.len() == 1 {
            items.remove(0)
        } else {
            VclExpr::Or(items)
        })
    }
    fn and_expr(&mut self) -> Result<VclExpr> {
        let mut items = vec![self.unary()?];
        while self.is_sym("&&") {
            self.next();
            items.push(self.unary()?);
        }
        Ok(if items.len() == 1 {
            items.remove(0)
        } else {
            VclExpr::And(items)
        })
    }
    fn unary(&mut self) -> Result<VclExpr> {
        if self.is_sym("!") {
            self.next();
            return Ok(VclExpr::Not(Box::new(self.unary()?)));
        }
        if self.is_sym("(") {
            self.next();
            let expr = self.or_expr()?;
            self.expect(")")?;
            return Ok(expr);
        }
        let mut atom = Vec::new();
        while let Some(token) = self.peek() {
            if matches!(
                token,
                VclToken::Sym("&&") | VclToken::Sym("||") | VclToken::Sym(")")
            ) {
                break;
            }
            atom.push(self.next().unwrap_or(VclToken::Sym(";")));
        }
        ensure!(!atom.is_empty(), "line {}: empty condition", self.line());
        Ok(VclExpr::Atom(atom))
    }
}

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

fn vcl_conditions(
    expr: &VclExpr,
    stage: RuleStage,
) -> std::result::Result<(RuleMatch, Vec<RuleCondition>), String> {
    let single = |expr: &VclExpr| -> std::result::Result<RuleCondition, String> {
        match expr {
            VclExpr::Atom(tokens) => vcl_atom(tokens, stage, false).map(|atom| atom.condition),
            VclExpr::Not(inner) => match inner.as_ref() {
                VclExpr::Atom(tokens) => vcl_atom(tokens, stage, true).map(|atom| atom.condition),
                _ => Err("negated groups are not supported".into()),
            },
            _ => Err("nested && / || groups are not supported".into()),
        }
    };
    match expr {
        VclExpr::And(items) => Ok((
            RuleMatch::All,
            items
                .iter()
                .map(single)
                .collect::<std::result::Result<_, _>>()?,
        )),
        VclExpr::Or(items) => Ok((
            RuleMatch::Any,
            items
                .iter()
                .map(single)
                .collect::<std::result::Result<_, _>>()?,
        )),
        other => Ok((RuleMatch::All, vec![single(other)?])),
    }
}

fn query_params_from_regex(pattern: &str) -> Vec<String> {
    static CLASS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\[[^\]]*\][+*]?|\.\*|\.\+").expect("static regex")
    });
    let simplified = CLASS.replace_all(pattern, "*");
    let mut params = Vec::new();
    for token in
        simplified.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '*')))
    {
        if token.len() > 64
            || !token
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            continue;
        }
        let token = token.to_owned();
        if !params.contains(&token) {
            params.push(token);
        }
    }
    params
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
        })
        .collect();
    let first = words
        .first()
        .map(|word| word.to_ascii_lowercase())
        .unwrap_or_default();
    let joined = words.join(" ").to_ascii_lowercase();
    match (stage, first.as_str()) {
        (_, "return") => {
            let target = words
                .get(2)
                .map(|word| word.to_ascii_lowercase())
                .unwrap_or_default();
            match (stage, target.as_str()) {
                (RuleStage::Request, "pass" | "pipe") => Ok(vec![RuleAction::Pass]),
                (RuleStage::Request, "hash" | "lookup") => Ok(Vec::new()),
                (RuleStage::Response, "pass" | "hit_for_pass" | "uncacheable") => {
                    Ok(vec![RuleAction::NoStore])
                }
                (RuleStage::Response, "deliver") | (RuleStage::Deliver, "deliver") => {
                    Ok(Vec::new())
                }
                _ => Err(format!("return ({target}) is not supported here")),
            }
        }
        (RuleStage::Request, "unset")
            if words
                .get(1)
                .is_some_and(|word| word.eq_ignore_ascii_case("req.http.cookie")) =>
        {
            Ok(vec![RuleAction::StripCookies { keep: Vec::new() }])
        }
        (RuleStage::Request, "set")
            if words
                .get(1)
                .is_some_and(|word| word.eq_ignore_ascii_case("req.url"))
                && joined.contains("regsub") =>
        {
            let pattern = words
                .iter()
                .find(|word| word.contains('?') || word.contains('&') || word.contains("utm"))
                .cloned()
                .unwrap_or_default();
            let params = query_params_from_regex(&pattern);
            if params.is_empty() {
                Err("req.url rewrite not recognised as query parameter removal".into())
            } else {
                Ok(vec![RuleAction::StripQuery {
                    params,
                    keep_only: false,
                }])
            }
        }
        (RuleStage::Request, "hash_data") => match words.get(2) {
            Some(word)
                if word.to_ascii_lowercase().starts_with("req.http.")
                    && !word.eq_ignore_ascii_case("req.http.cookie") =>
            {
                Ok(vec![RuleAction::HashHeader {
                    name: word[9..].to_owned(),
                }])
            }
            _ => Err("hash_data is only imported for a single request header".into()),
        },
        (RuleStage::Response, "set") => {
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
                _ => Err(format!("set {target} is not supported")),
            }
        }
        (RuleStage::Response, "unset") => {
            match words.get(1).map(|word| word.to_ascii_lowercase()) {
                Some(word) if word == "beresp.http.set-cookie" => {
                    Ok(vec![RuleAction::StripSetCookie])
                }
                Some(word)
                    if word == "beresp.http.cache-control"
                        || word == "beresp.http.expires"
                        || word == "beresp.http.pragma" =>
                {
                    Ok(vec![RuleAction::IgnoreCacheControl])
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
            match (tokens.get(3), tokens.len()) {
                (Some(VclToken::Str(value)), 4) => Ok(vec![RuleAction::SetHeader {
                    name: name.to_owned(),
                    value: value.clone(),
                }]),
                _ => Err(format!(
                    "set resp.http.{name} only supports a constant string"
                )),
            }
        }
        (RuleStage::Deliver, "unset") => {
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

struct VclBuilder {
    rules: Vec<Rule>,
    warnings: Vec<String>,
    ids: HashSet<String>,
}

impl VclBuilder {
    fn push(
        &mut self,
        stage: RuleStage,
        match_mode: RuleMatch,
        conditions: Vec<RuleCondition>,
        actions: Vec<RuleAction>,
        line: usize,
    ) {
        if actions.is_empty() {
            return;
        }
        if self.rules.len() >= MAX_CACHE_RULES {
            self.warnings.push(format!(
                "line {line}: rule limit reached, the rest of the VCL was skipped"
            ));
            return;
        }
        let base = format!("vcl-{}-{line}", stage.label());
        let mut id = base.clone();
        let mut index = 2;
        while !self.ids.insert(id.clone()) {
            id = format!("{base}-{index}");
            index += 1;
        }
        let rule = Rule {
            id: id.clone(),
            name: format!(
                "VCL {} line {line}",
                match stage {
                    RuleStage::Request => "vcl_recv",
                    RuleStage::Response => "vcl_backend_response",
                    RuleStage::Deliver => "vcl_deliver",
                }
            ),
            enabled: true,
            stage,
            match_mode,
            conditions,
            actions,
            stop: false,
            vhosts: Vec::new(),
        };
        match compile_rule(&rule, RuleOrigin::Global, "") {
            Ok(_) => self.rules.push(rule),
            Err(error) => self.warnings.push(format!("line {line}: {error}")),
        }
    }

    fn statements(
        &mut self,
        stage: RuleStage,
        statements: &[VclStatement],
        inherited: Option<(RuleMatch, Vec<RuleCondition>)>,
    ) {
        let mut pending: Vec<RuleAction> = Vec::new();
        let mut pending_line = 0;
        let flush = |builder: &mut Self,
                     pending: &mut Vec<RuleAction>,
                     line: usize,
                     inherited: &Option<(RuleMatch, Vec<RuleCondition>)>| {
            let (mode, conditions) = inherited.clone().unwrap_or((RuleMatch::All, Vec::new()));
            builder.push(stage, mode, conditions, std::mem::take(pending), line);
        };
        for statement in statements {
            match statement {
                VclStatement::Simple(tokens, line) => match vcl_actions(tokens, stage) {
                    Ok(actions) => {
                        if pending.is_empty() {
                            pending_line = *line;
                        }
                        pending.extend(actions);
                    }
                    Err(error) => self.warnings.push(format!("line {line}: {error}")),
                },
                VclStatement::If(branches, line) => {
                    flush(self, &mut pending, pending_line, &inherited);
                    if inherited.is_some() {
                        self.warnings.push(format!(
                            "line {line}: nested if is not imported; flatten it into one condition"
                        ));
                        continue;
                    }
                    let mut previous: Vec<RuleCondition> = Vec::new();
                    let mut previous_ok = true;
                    for (index, (condition, body)) in branches.iter().enumerate() {
                        let parsed = match condition {
                            Some(expr) => vcl_conditions(expr, stage),
                            None => {
                                if previous.len() == 1 && previous_ok {
                                    let mut negated = previous[0].clone();
                                    negated.negate = !negated.negate;
                                    Ok((RuleMatch::All, vec![negated]))
                                } else {
                                    Err("else branch after a complex condition is not imported"
                                        .into())
                                }
                            }
                        };
                        match parsed {
                            Ok((mode, conditions)) => {
                                if index == 0 || condition.is_none() {
                                    previous = conditions.clone();
                                } else {
                                    previous_ok = false;
                                }
                                self.statements(stage, body, Some((mode, conditions)));
                            }
                            Err(error) => {
                                previous_ok = false;
                                self.warnings.push(format!("line {line}: {error}"));
                            }
                        }
                    }
                }
            }
        }
        flush(self, &mut pending, pending_line, &inherited);
    }
}

pub fn import_vcl(source: &str) -> Result<VclImport> {
    ensure!(
        source.len() <= MAX_VCL_BYTES,
        "VCL is limited to {} KiB",
        MAX_VCL_BYTES / 1024
    );
    let tokens = vcl_tokens(source)?;
    let mut parser = VclParser {
        tokens,
        position: 0,
    };
    let mut builder = VclBuilder {
        rules: Vec::new(),
        warnings: Vec::new(),
        ids: HashSet::new(),
    };
    let mut found = false;
    while let Some(token) = parser.next() {
        match token {
            VclToken::Ident(word) if word == "sub" => {
                let line = parser.line();
                let name = match parser.next() {
                    Some(VclToken::Ident(name)) => name,
                    other => {
                        anyhow::bail!("line {line}: expected subroutine name, found {other:?}")
                    }
                };
                let body = parser.block()?;
                match vcl_stage(&name) {
                    Some(stage) => {
                        found = true;
                        builder.statements(stage, &body, None);
                    }
                    None => builder
                        .warnings
                        .push(format!("line {line}: sub {name} is not imported")),
                }
            }
            VclToken::Ident(word) if matches!(word.as_str(), "vcl" | "import" | "include") => {
                while !matches!(parser.next(), Some(VclToken::Sym(";")) | None) {}
            }
            VclToken::Ident(word) if matches!(word.as_str(), "backend" | "acl" | "probe") => {
                let line = parser.line();
                parser.next();
                parser.block()?;
                builder.warnings.push(format!("line {line}: {word} definitions are not imported; configure backends and ACLs in RustProxy"));
            }
            other => anyhow::bail!("line {}: unexpected {other:?} at top level", parser.line()),
        }
    }
    ensure!(
        found,
        "no vcl_recv, vcl_backend_response or vcl_deliver subroutine found"
    );
    Ok(VclImport {
        rules: builder.rules,
        warnings: builder.warnings,
    })
}
