use super::*;
use anyhow::{bail, ensure, Context as _, Result};

pub fn import_haproxy(source: &str) -> Result<ImportResult> {
    ensure!(
        source.len() <= 256 * 1024,
        "HAProxy policy source exceeds 256 KiB"
    );
    let mut policy = Settings::default();
    let mut warnings = Vec::new();
    let mut lines = Vec::new();
    let mut pending = String::new();
    let mut first_line = 0;
    for (index, line) in source.lines().enumerate() {
        if pending.is_empty() {
            first_line = index + 1;
        }
        let line = line.trim_end();
        if line.ends_with('\\') && !line.ends_with("\\\\") {
            pending.push_str(&line[..line.len() - 1]);
            pending.push(' ');
        } else {
            pending.push_str(line);
            lines.push((first_line, std::mem::take(&mut pending)));
        }
    }
    ensure!(
        pending.is_empty(),
        "line {first_line}: unfinished line continuation"
    );
    for (line, text) in lines {
        let tokens = tokens(&text).with_context(|| format!("line {line}"))?;
        if tokens.is_empty() {
            continue;
        }
        let result = import_line(&tokens, line, &mut policy, &mut warnings);
        result.with_context(|| format!("line {line}"))?;
    }
    policy
        .compile()
        .context("imported policy did not validate (no rules were activated)")?;
    Ok(ImportResult { policy, warnings })
}

fn tokens(line: &str) -> Result<Vec<String>> {
    let mut result = Vec::new();
    let mut value = String::new();
    let mut quote = None;
    let mut in_token = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
                continue;
            }
            if ch == '\\' && delimiter == '"' {
                let next = chars.next().context("unterminated quoted escape")?;
                if matches!(next, '"' | '\\') {
                    value.push(next);
                } else {
                    value.push('\\');
                    value.push(next);
                }
            } else {
                value.push(ch);
            }
            continue;
        }
        match ch {
            '#' => break,
            '\'' | '"' => {
                quote = Some(ch);
                in_token = true;
            }
            '\\' => {
                let next = chars.next().context("unfinished escape")?;
                if next.is_whitespace() || matches!(next, '#' | '\'' | '"' | '\\') {
                    value.push(next);
                } else {
                    value.push('\\');
                    value.push(next);
                }
                in_token = true;
            }
            ch if ch.is_whitespace() => {
                if in_token {
                    result.push(std::mem::take(&mut value));
                    in_token = false;
                }
            }
            _ => {
                value.push(ch);
                in_token = true;
            }
        }
    }
    ensure!(quote.is_none(), "unterminated quoted string");
    if in_token {
        result.push(value);
    }
    ensure!(result.len() <= 256, "too many tokens on one policy line");
    Ok(result)
}

fn import_line(
    tokens: &[String],
    line: usize,
    settings: &mut Settings,
    warnings: &mut Vec<String>,
) -> Result<()> {
    if tokens[0] == "acl" {
        ensure!(tokens.len() >= 3, "acl needs a name and sample expression");
        let name = &tokens[1];
        ensure!(super::expression::identifier(name), "invalid ACL name");
        let condition = acl_condition(&tokens[2..])?;
        if let Some(previous) = settings.acls.remove(name) {
            let mut any = match previous {
                Condition::Any { any } => any,
                other => vec![other],
            };
            any.push(condition);
            settings.acls.insert(name.clone(), Condition::Any { any });
        } else {
            settings.acls.insert(name.clone(), condition);
        }
        ensure!(settings.acls.len() <= 128, "too many named ACLs");
        return Ok(());
    }
    let (mut stage, body, top_backend) = match tokens[0].as_str() {
        "http-request" => (Stage::Request, &tokens[1..], false),
        "http-response" => (Stage::BackendResponse, &tokens[1..], false),
        "http-after-response" => (Stage::AfterResponse, &tokens[1..], false),
        "http-pre-route" => { warnings.push(format!("line {line}: http-pre-route is a RustProxy extension")); (Stage::PreRoute, &tokens[1..], false) },
        "http-backend-request" => { warnings.push(format!("line {line}: http-backend-request is a RustProxy extension")); (Stage::BackendRequest, &tokens[1..], false) },
        "http-deliver" => { warnings.push(format!("line {line}: http-deliver is a RustProxy extension")); (Stage::Deliver, &tokens[1..], false) },
        "use_backend" | "use-server" => (Stage::Request, tokens, true),
        other => bail!("unsupported directive {other:?}; only named ACLs and supported HTTP policy rules may be imported"),
    };
    ensure!(!body.is_empty(), "HTTP policy directive needs an action");
    let (action, consumed, extension) = parse_action(body, top_backend)?;
    if extension {
        warnings.push(format!(
            "line {line}: {} is a RustProxy policy extension",
            body[0]
        ));
    }
    if matches!(action, Action::SetPath { .. } | Action::SetQuery { .. }) && stage == Stage::Request
    {
        stage = Stage::PreRoute;
        warnings.push(format!("line {line}: URI rewrite runs in pre_route before route/access selection; review ordering against other request rules"));
    }
    if matches!(action, Action::UseBackend { .. }) {
        warnings.push(format!("line {line}: backend target is a configured RustProxy member ID; selecting it bypasses shared cache"));
    }
    let rest = &body[consumed..];
    let when = if rest.is_empty() {
        Condition::default()
    } else {
        ensure!(
            matches!(rest[0].as_str(), "if" | "unless"),
            "unexpected extra action operands"
        );
        ensure!(rest.len() > 1, "empty ACL condition");
        let mut parser = BooleanParser {
            tokens: &rest[1..],
            at: 0,
            depth: 0,
        };
        let condition = parser.disjunction()?;
        ensure!(
            parser.at == parser.tokens.len(),
            "unexpected condition token {:?}",
            parser.tokens.get(parser.at)
        );
        if rest[0] == "unless" {
            Condition::Not {
                not: Box::new(condition),
            }
        } else {
            condition
        }
    };
    settings.rules.push(Rule {
        id: format!("haproxy-line-{line}"),
        name: format!("HAProxy line {line}"),
        enabled: true,
        stage,
        when,
        actions: vec![action],
        stop: false,
    });
    ensure!(settings.rules.len() <= 128, "too many policy rules");
    Ok(())
}

fn parse_action(tokens: &[String], top_backend: bool) -> Result<(Action, usize, bool)> {
    let arg = |n: usize| {
        tokens
            .get(n)
            .cloned()
            .with_context(|| format!("{} lacks operand {n}", tokens[0]))
    };
    let name = tokens[0].as_str();
    if top_backend {
        return Ok((Action::UseBackend { id: arg(1)? }, 2, name == "use_backend"));
    }
    Ok(match name {
        "set-header" => (
            Action::SetHeader {
                name: arg(1)?,
                value: arg(2)?,
            },
            3,
            false,
        ),
        "add-header" => (
            Action::AppendHeader {
                name: arg(1)?,
                value: arg(2)?,
            },
            3,
            false,
        ),
        "del-header" => (Action::RemoveHeader { name: arg(1)? }, 2, false),
        "set-header-if-missing" => (
            Action::SetIfMissing {
                name: arg(1)?,
                value: arg(2)?,
            },
            3,
            true,
        ),
        "normalize-header" => (Action::NormalizeHeader { name: arg(1)? }, 2, true),
        "merge-header" => (
            Action::MergeHeader {
                name: arg(1)?,
                value: arg(2)?,
            },
            3,
            true,
        ),
        "remove-value" => (
            Action::RemoveValue {
                name: arg(1)?,
                value: arg(2)?,
            },
            3,
            true,
        ),
        "replace-header" | "replace-value" => {
            let name = arg(1)?;
            let pattern = arg(2)?;
            let replacement = replacement(&arg(3)?);
            let action = if tokens[0] == "replace-value" {
                Action::ReplaceValue {
                    name,
                    pattern,
                    replacement,
                }
            } else {
                Action::ReplaceHeader {
                    name,
                    pattern,
                    replacement,
                }
            };
            (action, 4, false)
        }
        "set-path" => (Action::SetPath { value: arg(1)? }, 2, false),
        "set-query" => (Action::SetQuery { value: arg(1)? }, 2, false),
        "use-backend" => (Action::UseBackend { id: arg(1)? }, 2, true),
        "deny" => {
            if tokens.get(1).is_some_and(|v| v == "deny_status") {
                (
                    Action::Deny {
                        status: arg(2)?.parse().context("invalid deny status")?,
                    },
                    3,
                    false,
                )
            } else {
                (Action::Deny { status: 403 }, 1, false)
            }
        }
        "return" => {
            ensure!(
                arg(1)? == "status",
                "return requires status <code> [string <body>]"
            );
            let status = arg(2)?.parse().context("invalid return status")?;
            if tokens.get(3).is_some_and(|v| v == "string") {
                (
                    Action::Return {
                        status,
                        body: arg(4)?,
                    },
                    5,
                    false,
                )
            } else {
                (
                    Action::Return {
                        status,
                        body: String::new(),
                    },
                    3,
                    false,
                )
            }
        }
        "redirect" => {
            ensure!(arg(1)? == "location", "only redirect location is supported");
            let location = arg(2)?;
            if tokens.get(3).is_some_and(|v| v == "code") {
                (
                    Action::Redirect {
                        status: arg(4)?.parse().context("invalid redirect status")?,
                        location,
                    },
                    5,
                    false,
                )
            } else {
                (
                    Action::Redirect {
                        status: 302,
                        location,
                    },
                    3,
                    false,
                )
            }
        }
        "allow" => (Action::Stop, 1, false),
        "stop" => (Action::Stop, 1, true),
        "cache-pass" => (Action::Pass, 1, true),
        "cache-lookup" => (Action::Lookup, 1, true),
        "cache-no-store" => (Action::NoStore, 1, true),
        "cache-ttl" => (
            Action::SetTtl {
                seconds: duration(&arg(1)?)?,
            },
            2,
            true,
        ),
        "cache-grace" => (
            Action::SetGrace {
                seconds: duration(&arg(1)?)?,
            },
            2,
            true,
        ),
        "cache-hash-header" => (Action::HashHeader { name: arg(1)? }, 2, true),
        "disable-compression" => (Action::DisableCompression, 1, true),
        _ => {
            if let Some(variable) = name
                .strip_prefix("set-var(")
                .and_then(|v| v.strip_suffix(')'))
            {
                (
                    Action::SetVar {
                        name: variable.into(),
                        value: format!("%[{}]", arg(1)?),
                    },
                    2,
                    false,
                )
            } else if let Some(variable) = name
                .strip_prefix("set-var-fmt(")
                .and_then(|v| v.strip_suffix(')'))
            {
                (
                    Action::SetVar {
                        name: variable.into(),
                        value: arg(1)?,
                    },
                    2,
                    false,
                )
            } else if let Some(variable) = name
                .strip_prefix("unset-var(")
                .and_then(|v| v.strip_suffix(')'))
            {
                (
                    Action::UnsetVar {
                        name: variable.into(),
                    },
                    1,
                    false,
                )
            } else {
                bail!("unsupported HTTP action {name:?}");
            }
        }
    })
}

fn duration(value: &str) -> Result<u64> {
    let (number, unit) = value.trim().split_at(
        value
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(value.len()),
    );
    let n: u64 = number.parse().context("invalid duration")?;
    let factor = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => bail!("duration units: s, m, h, d"),
    };
    n.checked_mul(factor).context("duration overflow")
}
fn replacement(value: &str) -> String {
    let mut result = String::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek().is_some_and(char::is_ascii_digit) {
            result.push('$');
            result.push('{');
            result.push(chars.next().unwrap());
            result.push('}');
        } else if ch == '$' {
            result.push_str("$$");
        } else {
            result.push(ch);
        }
    }
    result
}

fn acl_condition(tokens: &[String]) -> Result<Condition> {
    ensure!(!tokens.is_empty(), "empty inline ACL");
    let original = &tokens[0];
    let (fetch, default_operator) = match original.as_str() {
        "path_beg" => ("path".into(), Operator::Prefix),
        "path_end" => ("path".into(), Operator::Suffix),
        "path_sub" => ("path".into(), Operator::Contains),
        "path_reg" => ("path".into(), Operator::Regex),
        "url_beg" => ("url".into(), Operator::Prefix),
        "url_end" => ("url".into(), Operator::Suffix),
        "url_sub" => ("url".into(), Operator::Contains),
        "url_reg" => ("url".into(), Operator::Regex),
        "src" => (original.clone(), Operator::Cidr),
        "status" | "res.status" | "ssl_fc" => (original.clone(), Operator::Eq),
        _ => (
            original.clone(),
            if original.contains("_cnt(")
                || original.ends_with(",length")
                || original.starts_with("int(")
            {
                Operator::Eq
            } else {
                Operator::Equals
            },
        ),
    };
    let mut operator = default_operator;
    let mut ignore_case = false;
    let mut at = 1;
    while at < tokens.len() {
        match tokens[at].as_str() {
            "-i" => {
                ignore_case = true;
                at += 1;
            }
            "-m" => {
                at += 1;
                operator = match tokens
                    .get(at)
                    .context("-m needs a matching method")?
                    .as_str()
                {
                    "str" => Operator::Equals,
                    "sub" => Operator::Contains,
                    "beg" => Operator::Prefix,
                    "end" => Operator::Suffix,
                    "reg" => Operator::Regex,
                    "int" | "bool" => Operator::Eq,
                    "ip" => Operator::Cidr,
                    "found" => Operator::Exists,
                    other => bail!("unsupported ACL matching method {other}"),
                };
                at += 1;
            }
            "--" => {
                at += 1;
                break;
            }
            option
                if option.starts_with('-')
                    && option
                        .as_bytes()
                        .get(1)
                        .is_some_and(|b| !b.is_ascii_digit()) =>
            {
                bail!("unsupported ACL option {option}")
            }
            _ => break,
        }
    }
    if operator == Operator::Eq && at < tokens.len() {
        let comparison = match tokens[at].as_str() {
            "eq" => Some(Operator::Eq),
            "ne" => Some(Operator::Ne),
            "gt" => Some(Operator::Gt),
            "ge" => Some(Operator::Ge),
            "lt" => Some(Operator::Lt),
            "le" => Some(Operator::Le),
            _ => None,
        };
        if let Some(comparison) = comparison {
            operator = comparison;
            at += 1;
        }
    }
    let mut values = tokens[at..].to_vec();
    if original == "ssl_fc" && values.is_empty() {
        values.push("1".into());
    }
    ensure!(
        operator == Operator::Exists || !values.is_empty(),
        "ACL needs comparison values (use -m found for existence)"
    );
    ensure!(
        operator != Operator::Exists || values.is_empty(),
        "-m found takes no pattern"
    );
    Ok(Condition::Compare {
        fetch,
        operator,
        values,
        ignore_case,
    })
}

struct BooleanParser<'a> {
    tokens: &'a [String],
    at: usize,
    depth: usize,
}
impl BooleanParser<'_> {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.at).map(String::as_str)
    }
    fn disjunction(&mut self) -> Result<Condition> {
        let mut any = vec![self.conjunction()?];
        while matches!(self.peek(), Some("or" | "||")) {
            self.at += 1;
            any.push(self.conjunction()?);
        }
        Ok(if any.len() == 1 {
            any.remove(0)
        } else {
            Condition::Any { any }
        })
    }
    fn conjunction(&mut self) -> Result<Condition> {
        let mut all = Vec::new();
        while self.peek().is_some_and(|t| !matches!(t, "or" | "||" | ")")) {
            if self.peek() == Some("&&") {
                ensure!(!all.is_empty(), "missing operand before &&");
                self.at += 1;
                ensure!(
                    self.peek()
                        .is_some_and(|t| !matches!(t, "or" | "||" | ")" | "&&")),
                    "missing operand after &&"
                );
            }
            all.push(self.atom()?);
        }
        ensure!(!all.is_empty(), "empty condition branch");
        Ok(if all.len() == 1 {
            all.remove(0)
        } else {
            Condition::All { all }
        })
    }
    fn atom(&mut self) -> Result<Condition> {
        self.depth += 1;
        ensure!(self.depth <= 16, "condition nesting exceeds 16");
        let token = self
            .tokens
            .get(self.at)
            .context("missing condition")?
            .clone();
        self.at += 1;
        let result = if token == "!" {
            Condition::Not {
                not: Box::new(self.atom()?),
            }
        } else if token == "(" {
            let group = self.disjunction()?;
            ensure!(self.peek() == Some(")"), "unclosed condition group");
            self.at += 1;
            group
        } else if token == "{" || token == "!{" {
            let start = self.at;
            while self.peek().is_some_and(|t| t != "}") {
                self.at += 1;
            }
            ensure!(self.peek() == Some("}"), "unclosed inline ACL");
            let predicate = acl_condition(&self.tokens[start..self.at])?;
            self.at += 1;
            if token == "!{" {
                Condition::Not {
                    not: Box::new(predicate),
                }
            } else {
                predicate
            }
        } else {
            let (negate, name) = token
                .strip_prefix('!')
                .map(|v| (true, v))
                .unwrap_or((false, token.as_str()));
            let predicate = match name {
                "TRUE" => Condition::default(),
                "FALSE" => Condition::Any { any: Vec::new() },
                _ => {
                    ensure!(
                        super::expression::identifier(name),
                        "invalid named ACL reference {name:?}"
                    );
                    Condition::Acl { acl: name.into() }
                }
            };
            if negate {
                Condition::Not {
                    not: Box::new(predicate),
                }
            } else {
                predicate
            }
        };
        self.depth -= 1;
        Ok(result)
    }
}
