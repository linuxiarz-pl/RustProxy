use anyhow::{bail, ensure, Context, Result};
use http::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Set,
    Append,
    Remove,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub op: Operation,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderRules {
    #[serde(default)]
    pub request: Vec<Rule>,
    #[serde(default)]
    pub response: Vec<Rule>,
}
#[derive(Debug, Clone)]
pub struct CompiledRule {
    op: Operation,
    name: HeaderName,
    value: Option<HeaderValue>,
    /// Value with `%[variable]` placeholders, rendered per request.
    template: Option<Template>,
    /// Applied only on the wire (final delivery): `Age` and every response rule with
    /// variables, so per-request values are never stored in the cache.
    wire_only: bool,
}

/// Variables available in header values as `%[name]` (HAProxy-style sample fetches).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Var {
    SrvId,
    SrvUrl,
    Location,
    Vhost,
    LbAlgorithm,
    HashKey,
    ClientIp,
    Country,
    ReqId,
    Method,
    Host,
    Path,
    CacheStatus,
    BackendTime,
}
impl Var {
    pub const ALL: [(&'static str, Var); 14] = [
        ("srv_id", Var::SrvId),
        ("srv_url", Var::SrvUrl),
        ("location", Var::Location),
        ("vhost", Var::Vhost),
        ("lb_algorithm", Var::LbAlgorithm),
        ("hash_key", Var::HashKey),
        ("client_ip", Var::ClientIp),
        ("country", Var::Country),
        ("req_id", Var::ReqId),
        ("method", Var::Method),
        ("host", Var::Host),
        ("path", Var::Path),
        ("cache_status", Var::CacheStatus),
        ("backend_time", Var::BackendTime),
    ];
    fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map(|(_, var)| *var)
    }
    /// Known only once the response exists.
    fn response_only(self) -> bool {
        matches!(self, Var::CacheStatus | Var::BackendTime)
    }
}
#[derive(Debug, Clone)]
enum Segment {
    Text(String),
    Var(Var),
}
#[derive(Debug, Clone)]
pub struct Template(Vec<Segment>);
impl Template {
    fn parse(value: &str) -> Result<Option<Self>> {
        if !value.contains("%[") {
            return Ok(None);
        }
        let mut segments = Vec::new();
        let mut rest = value;
        while let Some(start) = rest.find("%[") {
            if start > 0 {
                segments.push(Segment::Text(rest[..start].to_owned()));
            }
            let after = &rest[start + 2..];
            let end = after
                .find(']')
                .context("unterminated %[variable] in header value")?;
            let name = &after[..end];
            let var = Var::parse(name).with_context(|| {
                format!(
                    "unknown header variable %[{name}]; available: {}",
                    Var::ALL
                        .iter()
                        .map(|(n, _)| format!("%[{n}]"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
            segments.push(Segment::Var(var));
            rest = &after[end + 1..];
        }
        if !rest.is_empty() {
            segments.push(Segment::Text(rest.to_owned()));
        }
        Ok(Some(Self(segments)))
    }
    pub fn uses(&self, var: Var) -> bool {
        self.0
            .iter()
            .any(|segment| matches!(segment, Segment::Var(v) if *v == var))
    }
    fn render(&self, vars: &Vars<'_>) -> Option<HeaderValue> {
        let mut out = String::new();
        for segment in &self.0 {
            match segment {
                Segment::Text(text) => out.push_str(text),
                Segment::Var(var) => out.push_str(vars.get(*var).unwrap_or("-")),
            }
        }
        // Values reflected from the request are visible ASCII; anything that is not a
        // valid header value (e.g. control characters) drops the header.
        HeaderValue::from_str(&out).ok()
    }
}
/// Values for header variables; `None` renders as `-`.
#[derive(Debug, Default, Clone)]
pub struct Vars<'a> {
    pub srv_id: Option<&'a str>,
    pub srv_url: Option<&'a str>,
    pub location: Option<&'a str>,
    pub vhost: Option<&'a str>,
    pub lb_algorithm: Option<&'a str>,
    pub hash_key: Option<&'a str>,
    pub client_ip: Option<&'a str>,
    pub country: Option<&'a str>,
    pub req_id: Option<&'a str>,
    pub method: Option<&'a str>,
    pub host: Option<&'a str>,
    pub path: Option<&'a str>,
    pub cache_status: Option<&'a str>,
    pub backend_time: Option<&'a str>,
}
impl Vars<'_> {
    fn get(&self, var: Var) -> Option<&str> {
        match var {
            Var::SrvId => self.srv_id,
            Var::SrvUrl => self.srv_url,
            Var::Location => self.location,
            Var::Vhost => self.vhost,
            Var::LbAlgorithm => self.lb_algorithm,
            Var::HashKey => self.hash_key,
            Var::ClientIp => self.client_ip,
            Var::Country => self.country,
            Var::ReqId => self.req_id,
            Var::Method => self.method,
            Var::Host => self.host,
            Var::Path => self.path,
            Var::CacheStatus => self.cache_status,
            Var::BackendTime => self.backend_time,
        }
        .filter(|value| !value.is_empty())
    }
}
/// Request facts captured when the request is routed, for response-side variables.
#[derive(Debug, Default, Clone)]
pub struct RequestVars {
    pub location: Option<String>,
    pub vhost: Option<String>,
    pub lb_algorithm: Option<String>,
    pub hash_key: Option<String>,
    pub client_ip: Option<String>,
    pub country: Option<String>,
    pub method: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
}
#[derive(Debug, Clone, Default)]
pub struct CompiledHeaders {
    pub request: Vec<CompiledRule>,
    pub response: Vec<CompiledRule>,
}
impl CompiledHeaders {
    /// True when a rule value uses `var`.
    pub fn uses(&self, var: Var) -> bool {
        self.request
            .iter()
            .chain(&self.response)
            .any(|rule| rule.template.as_ref().is_some_and(|t| t.uses(var)))
    }
    pub fn has_templates(&self) -> bool {
        self.request
            .iter()
            .chain(&self.response)
            .any(|rule| rule.template.is_some())
    }
}
impl HeaderRules {
    pub fn is_empty(&self) -> bool {
        self.request.is_empty() && self.response.is_empty()
    }
    pub fn compile(&self) -> Result<CompiledHeaders> {
        Ok(CompiledHeaders {
            request: compile_rules(&self.request, Direction::Request)?,
            response: compile_rules(&self.response, Direction::Response)?,
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Request,
    Response,
}
fn protected(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "connection"
            | "content-length"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "content-encoding"
            | "content-range"
            | "upgrade"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "forwarded"
            | "x-real-ip"
            | "x-request-id"
            | "x-rustproxy-backend"
            | "x-rust-proxy-backend"
            | "x-rust-proxy-backend-time"
            | "x-rustproxy-backend-time"
    ) || name.starts_with("x-forwarded-")
        || name.starts_with("sec-websocket-")
}
fn compile_rules(rules: &[Rule], direction: Direction) -> Result<Vec<CompiledRule>> {
    ensure!(
        rules.len() <= 32,
        "at most 32 header rules per direction and scope"
    );
    rules
        .iter()
        .map(|rule| {
            ensure!(rule.name.len() <= 128, "header name is too long");
            let name: HeaderName = rule.name.parse().context("invalid header name")?;
            ensure!(
                !protected(name.as_str()),
                "transport/identity header cannot be changed: {}",
                name
            );
            let (value, template) = match (&rule.op, &rule.value) {
                (Operation::Remove, None) => (None, None),
                (Operation::Remove, Some(_)) => bail!("remove header rule cannot include a value"),
                (_, Some(value)) => {
                    ensure!(value.len() <= 8192, "header value too long");
                    match Template::parse(value)? {
                        Some(template) => {
                            // The literal parts must form a valid header value too.
                            let _: HeaderValue = value
                                .replace("%[", "")
                                .replace(']', "")
                                .parse()
                                .context("invalid header value")?;
                            if direction == Direction::Request {
                                if let Some(var) =
                                    template.0.iter().find_map(|segment| match segment {
                                        Segment::Var(var) if var.response_only() => Some(*var),
                                        _ => None,
                                    })
                                {
                                    bail!(
                                        "%[{}] is only available in response header rules",
                                        Var::ALL
                                            .iter()
                                            .find(|(_, v)| *v == var)
                                            .map(|(n, _)| *n)
                                            .unwrap_or("?")
                                    );
                                }
                            }
                            (None, Some(template))
                        }
                        None => (Some(value.parse().context("invalid header value")?), None),
                    }
                }
                (_, None) => bail!("set/append header rule requires a value"),
            };
            let dynamic = template.is_some();
            Ok(CompiledRule {
                op: rule.op,
                name,
                value,
                template,
                wire_only: direction == Direction::Response
                    && (dynamic || rule.name.eq_ignore_ascii_case("age")),
            })
        })
        .collect()
}
fn apply_rule(headers: &mut HeaderMap, rule: &CompiledRule) {
    if rule.template.is_some() {
        // Templates need request values; see apply_with_vars / apply_wire.
        return;
    }
    match (&rule.op, &rule.value) {
        (Operation::Remove, _) => {
            headers.remove(&rule.name);
        }
        (Operation::Set, Some(value)) => {
            headers.insert(rule.name.clone(), value.clone());
        }
        (Operation::Append, Some(value)) => {
            headers.append(rule.name.clone(), value.clone());
        }
        _ => unreachable!("only compiled header rules reach the request path"),
    }
}
pub fn apply(headers: &mut HeaderMap, rules: &[CompiledRule]) {
    for rule in rules {
        if !rule.wire_only {
            apply_rule(headers, rule);
        }
    }
}
fn apply_template(headers: &mut HeaderMap, rule: &CompiledRule, vars: &Vars<'_>) {
    let Some(template) = &rule.template else {
        return;
    };
    let Some(value) = template.render(vars) else {
        return;
    };
    match rule.op {
        Operation::Set => {
            headers.insert(rule.name.clone(), value);
        }
        Operation::Append => {
            headers.append(rule.name.clone(), value);
        }
        Operation::Remove => {}
    }
}
/// Request rules with variables (static request rules use [`apply`]).
pub fn apply_with_vars(headers: &mut HeaderMap, rules: &[CompiledRule], vars: &Vars<'_>) {
    for rule in rules {
        apply_template(headers, rule, vars);
    }
}
/// Final-delivery stage for response rules: `Age` rules and rules with variables.
pub fn apply_wire(headers: &mut HeaderMap, rules: &[CompiledRule], vars: &Vars<'_>) {
    for rule in rules {
        if rule.wire_only {
            if rule.template.is_some() {
                apply_template(headers, rule, vars);
            } else {
                apply_rule(headers, rule);
            }
        }
    }
}
pub fn apply_wire_age(headers: &mut HeaderMap, rules: &[CompiledRule]) {
    apply_wire(headers, rules, &Vars::default());
}
#[cfg(test)]
include!("tests.rs");
