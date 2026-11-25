const MAX_VCL_BYTES: usize = 256 * 1024;
const MAX_VCL_PARSE_DEPTH: usize = 64;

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
            ensure!(
                index + 1 < bytes.len(),
                "line {line}: unterminated block comment"
            );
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
            index += 1;
            let string_line = line;
            let mut value = String::new();
            let mut terminated = false;
            while index < bytes.len() {
                match bytes[index] {
                    b'"' => {
                        index += 1;
                        terminated = true;
                        break;
                    }
                    b'\\'
                        if index + 1 < bytes.len()
                            && (bytes[index + 1] == b'"' || bytes[index + 1] == b'\\') =>
                    {
                        value.push(bytes[index + 1] as char);
                        index += 2;
                    }
                    _ => {
                        let ch = source[index..].chars().next().expect("valid UTF-8");
                        if ch == '\n' {
                            line += 1;
                        }
                        value.push(ch);
                        index += ch.len_utf8();
                    }
                }
            }
            ensure!(terminated, "line {string_line}: unterminated string");
            tokens.push((VclToken::Str(value), string_line));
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
    block_depth: usize,
    expression_depth: usize,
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
        ensure!(
            self.block_depth < MAX_VCL_PARSE_DEPTH,
            "line {}: VCL block nesting exceeds {MAX_VCL_PARSE_DEPTH}",
            self.line()
        );
        self.block_depth += 1;
        let result = self.block_inner();
        self.block_depth -= 1;
        result
    }
    fn block_inner(&mut self) -> Result<Vec<VclStatement>> {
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
        ensure!(
            self.expression_depth < MAX_VCL_PARSE_DEPTH,
            "line {}: VCL expression nesting exceeds {MAX_VCL_PARSE_DEPTH}",
            self.line()
        );
        self.expression_depth += 1;
        let result = self.unary_inner();
        self.expression_depth -= 1;
        result
    }
    fn unary_inner(&mut self) -> Result<VclExpr> {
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
                name if name.starts_with("beresp.http.") => {
                    if let (Some(VclToken::Str(value)), 4) = (tokens.get(3), tokens.len()) {
                        Ok(vec![RuleAction::SetBackendHeader {
                            name: name[12..].to_owned(),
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
                        name: word[12..].to_owned(),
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

struct VclBuilder {
    rules: Vec<Rule>,
    warnings: Vec<String>,
    ids: HashSet<String>,
    group: String,
}

impl VclBuilder {
    fn push(
        &mut self,
        stage: RuleStage,
        guards: &[VclGuard],
        actions: Vec<RuleAction>,
        stop: bool,
        hash_stage: bool,
        line: usize,
        branches: Vec<VclBranch>,
    ) -> Option<u16> {
        if actions.is_empty() && !stop && branches.is_empty() {
            return None;
        }
        if self.rules.len() >= MAX_CACHE_RULES {
            self.warnings.push(format!(
                "line {line}: rule limit reached, remaining VCL was skipped"
            ));
            return None;
        }
        let condition_count: usize = self
            .rules
            .iter()
            .filter_map(|rule| rule.vcl_flow.as_ref())
            .flat_map(|flow| &flow.branches)
            .chain(branches.iter())
            .flat_map(|branch| &branch.any)
            .map(Vec::len)
            .sum();
        if condition_count > MAX_VCL_FLOW_CONDITIONS {
            self.warnings
                .push(format!("line {line}: VCL flow condition limit reached"));
            return None;
        }
        let base = format!("vcl-{}-{line}", stage.label());
        let mut id = base.clone();
        let mut suffix = 2;
        while !self.ids.insert(id.clone()) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }
        let index = self.rules.len() as u16;
        let marker = !branches.is_empty();
        let rule = Rule {
            id,
            name: format!(
                "VCL {}{} line {line}",
                if hash_stage {
                    "vcl_hash"
                } else {
                    match stage {
                        RuleStage::Request => "vcl_recv",
                        RuleStage::Response => "vcl_backend_response",
                        RuleStage::Deliver => "vcl_deliver",
                    }
                },
                if marker { " branch" } else { "" }
            ),
            enabled: true,
            stage,
            match_mode: RuleMatch::All,
            conditions: Vec::new(),
            actions,
            stop,
            hash_stage,
            vcl_flow: Some(VclFlow {
                version: 1,
                group: self.group.clone(),
                index,
                count: MAX_CACHE_RULES as u16,
                guards: guards.to_vec(),
                branches,
            }),
            vhosts: Vec::new(),
        };
        match compile_rule(&rule, RuleOrigin::Global, "") {
            Ok(_) => {
                self.rules.push(rule);
                Some(index)
            }
            Err(error) => {
                self.warnings.push(format!("line {line}: {error}"));
                None
            }
        }
    }

    fn skipped_statements(
        &mut self,
        stage: RuleStage,
        statements: &[VclStatement],
        hash_stage: bool,
    ) {
        for statement in statements {
            match statement {
                VclStatement::Simple(tokens, line) => {
                    let result = if !hash_stage
                        && matches!(tokens.first(), Some(VclToken::Ident(name)) if name == "hash_data")
                    {
                        Err("hash_data is only supported inside sub vcl_hash".to_owned())
                    } else {
                        vcl_actions(tokens, stage)
                    };
                    if let Err(error) = result {
                        let warning = format!("line {line}: {error}");
                        if !self.warnings.contains(&warning) {
                            self.warnings.push(warning);
                        }
                    }
                }
                VclStatement::If(branches, line) => {
                    for (condition, body) in branches {
                        if let Some(condition) = condition {
                            if let Err(error) = vcl_clauses(condition, stage, false) {
                                let warning = format!("line {line}: {error}");
                                if !self.warnings.contains(&warning) {
                                    self.warnings.push(warning);
                                }
                            }
                        }
                        self.skipped_statements(stage, body, hash_stage);
                    }
                }
            }
        }
    }

    fn statements(
        &mut self,
        stage: RuleStage,
        statements: &[VclStatement],
        guards: &[VclGuard],
        hash_stage: bool,
    ) {
        let mut pending: Vec<RuleAction> = Vec::new();
        let mut pending_line = 0;
        for statement in statements {
            match statement {
                VclStatement::Simple(tokens, line) => match if !hash_stage
                    && matches!(tokens.first(), Some(VclToken::Ident(name)) if name == "hash_data")
                {
                    Err("hash_data is only supported inside sub vcl_hash".to_owned())
                } else {
                    vcl_actions(tokens, stage)
                } {
                    Ok(actions) => {
                        if actions
                            .iter()
                            .any(|action| matches!(action, RuleAction::CookiePass))
                            && !guards
                                .iter()
                                .any(|guard| vcl_guard_requires_cookie(guard, &self.rules))
                        {
                            self.warnings.push(format!("line {line}: cookie_pass needs a branch guaranteed to require Cookie; use pass otherwise"));
                            continue;
                        }
                        if matches!(tokens.get(1), Some(VclToken::Ident(target)) if target == "req.url")
                            && actions
                                .iter()
                                .any(|action| matches!(action, RuleAction::StripQuery { .. }))
                        {
                            self.warnings.push(format!(
                                "line {line}: regsuball(req.url, ...) was converted to strip_query; query separators and empty values can differ; review the rule before saving"
                            ));
                            if tokens.iter().any(|token| {
                                matches!(token,
                                VclToken::Str(value) if value.contains("[a-z]+"))
                            }) {
                                self.warnings.push(format!(
                                    "line {line}: query parameter name class [a-z]+ was approximated as a wildcard"
                                ));
                            }
                            if tokens.iter().any(|token| {
                                matches!(token,
                                VclToken::Str(value) if value.ends_with(")=[^&]+"))
                            }) {
                                self.warnings.push(format!(
                                    "line {line}: the original regex preserves parameters with empty values, while strip_query also removes them"
                                ));
                            }
                        }

                        for action in actions {
                            if let Err(error) = validate_action(&action) {
                                self.warnings.push(format!("line {line}: {error}"));
                                continue;
                            }
                            if pending.len() >= MAX_RULE_ACTIONS {
                                self.push(
                                    stage,
                                    guards,
                                    std::mem::take(&mut pending),
                                    false,
                                    hash_stage,
                                    pending_line,
                                    Vec::new(),
                                );
                            }
                            if pending.is_empty() {
                                pending_line = *line;
                            }
                            pending.push(action);
                        }

                        let terminal = matches!(tokens.first(), Some(VclToken::Ident(word))
                            if word.eq_ignore_ascii_case("return"));
                        if terminal {
                            self.push(
                                stage,
                                guards,
                                std::mem::take(&mut pending),
                                true,
                                hash_stage,
                                *line,
                                Vec::new(),
                            );

                            if guards.is_empty() {
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        self.warnings.push(format!("line {line}: {error}"));
                    }
                },
                VclStatement::If(branches, line) => {
                    if !pending.is_empty() {
                        self.push(
                            stage,
                            guards,
                            std::mem::take(&mut pending),
                            false,
                            hash_stage,
                            pending_line,
                            Vec::new(),
                        );
                    }
                    let mut predicates = Vec::new();
                    let mut valid = true;
                    for (condition, _) in branches {
                        match condition
                            .as_ref()
                            .map(|condition| vcl_clauses(condition, stage, false))
                            .unwrap_or_else(|| Ok(vec![Vec::new()]))
                        {
                            Ok(any) => predicates.push(VclBranch { any }),
                            Err(error) => {
                                self.warnings.push(format!("line {line}: {error}"));
                                valid = false;
                            }
                        }
                    }
                    let entry = valid
                        .then(|| {
                            self.push(
                                stage,
                                guards,
                                Vec::new(),
                                false,
                                hash_stage,
                                *line,
                                predicates,
                            )
                        })
                        .flatten();
                    let Some(entry) = entry else {
                        for (_, body) in branches {
                            self.skipped_statements(stage, body, hash_stage);
                        }
                        continue;
                    };
                    for (branch, (_, body)) in branches.iter().enumerate() {
                        let mut branch_guards = guards.to_vec();
                        branch_guards.push(VclGuard {
                            entry,
                            branch: branch as u16,
                        });
                        self.statements(stage, body, &branch_guards, hash_stage);
                    }
                }
            }
        }
        if !pending.is_empty() {
            self.push(
                stage,
                guards,
                pending,
                false,
                hash_stage,
                pending_line,
                Vec::new(),
            );
        }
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
        block_depth: 0,
        expression_depth: 0,
    };
    let mut builder = VclBuilder {
        rules: Vec::new(),
        warnings: Vec::new(),
        ids: HashSet::new(),
        group: format!("vcl-{:032x}", rand::random::<u128>()),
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
                        builder.statements(stage, &body, &[], name == "vcl_hash");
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
    let count = builder.rules.len() as u16;
    for rule in &mut builder.rules {
        if let Some(flow) = &mut rule.vcl_flow {
            flow.count = count;
        }
    }
    validate_vcl_flows(&builder.rules)?;
    Ok(VclImport {
        rules: builder.rules,
        warnings: builder.warnings,
    })
}
