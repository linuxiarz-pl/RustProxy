use super::{Context, MapDefinition, MapKind, Stage};
use anyhow::{bail, ensure, Context as _, Result};
use http::HeaderName;
use regex::{Regex, RegexBuilder};
use std::{collections::BTreeMap, net::IpAddr, sync::Arc};

pub(super) const MAX_VALUE: usize = 8192;
pub(super) const MAX_REGEX: usize = 4096;

pub(super) fn bounded(value: &str, limit: usize, label: &str) -> Result<()> {
    ensure!(
        value.len() <= limit && !value.chars().any(char::is_control),
        "{label} must be at most {limit} bytes without control characters"
    );
    Ok(())
}
pub(super) fn regex(pattern: &str, fold: bool) -> Result<Regex> {
    bounded(pattern, MAX_REGEX, "regex")?;
    RegexBuilder::new(pattern)
        .case_insensitive(fold)
        .size_limit(256 * 1024)
        .dfa_size_limit(256 * 1024)
        .build()
        .context("invalid or oversized policy regex")
}
pub(super) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
pub(super) fn variable(value: &str) -> bool {
    value.strip_prefix("txn.").is_some_and(identifier)
}

#[derive(Debug, Clone)]
pub(super) enum Sample {
    Text(String),
    Int(i64),
    Bool(bool),
    Ip(IpAddr),
    Invalid,
}
impl Sample {
    pub fn text(&self) -> String {
        match self {
            Self::Text(value) => value.clone(),
            Self::Int(value) => value.to_string(),
            Self::Bool(value) => if *value { "1" } else { "0" }.to_owned(),
            Self::Ip(value) => value.to_string(),
            Self::Invalid => "-".into(),
        }
    }
    pub fn integer(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Bool(value) => Some(i64::from(*value)),
            Self::Text(value) => value.parse().ok(),
            Self::Ip(_) | Self::Invalid => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueType {
    String,
    Integer,
    Ip,
    Boolean,
}

#[derive(Debug, Clone)]
enum Base {
    Header {
        response: bool,
        full: bool,
        count: bool,
        name: Option<HeaderName>,
        occurrence: Option<isize>,
    },
    Cookie {
        response: bool,
        name: String,
    },
    Query(String),
    Property(String),
    Variable(String),
    Literal(Sample),
}
#[derive(Debug, Clone)]
enum Converter {
    Lower,
    Upper,
    Trim,
    Length,
    Map(Arc<CompiledMap>, Option<String>),
    Replace(Regex, String),
}
#[derive(Debug, Clone)]
pub(super) struct Fetch {
    base: Base,
    converters: Vec<Converter>,
    pub kind: ValueType,
    pub private: bool,
}

#[derive(Debug, Clone)]
enum MapKey {
    Exact(String),
    Prefix(String),
    Regex(Regex),
    Ip(ipnet::IpNet),
}
#[derive(Debug, Clone)]
pub(super) struct CompiledMap {
    entries: Vec<(MapKey, String)>,
    default: Option<String>,
    fold: bool,
}
impl CompiledMap {
    pub fn compile(definition: &MapDefinition) -> Result<Self> {
        ensure!(
            definition.entries.len() <= 1024,
            "at most 1024 entries per policy map"
        );
        if let Some(value) = &definition.default {
            bounded(value, MAX_VALUE, "map default")?;
        }
        let mut entries = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in &definition.entries {
            bounded(&entry.key, MAX_REGEX, "map key")?;
            bounded(&entry.value, MAX_VALUE, "map value")?;
            let key = if definition.ignore_case {
                entry.key.to_ascii_lowercase()
            } else {
                entry.key.clone()
            };
            ensure!(
                seen.insert(key.clone()),
                "duplicate policy map key {:?}",
                entry.key
            );
            let key = match definition.kind {
                MapKind::Exact => MapKey::Exact(key),
                MapKind::Prefix => MapKey::Prefix(key),
                MapKind::Regex => MapKey::Regex(regex(&entry.key, definition.ignore_case)?),
                MapKind::Ip => MapKey::Ip(
                    entry
                        .key
                        .parse::<ipnet::IpNet>()
                        .or_else(|_| entry.key.parse::<IpAddr>().map(ipnet::IpNet::from))
                        .context("invalid IP map key")?
                        .trunc(),
                ),
            };
            entries.push((key, entry.value.clone()));
        }
        match definition.kind {
            MapKind::Prefix => entries.sort_by_key(|(key, _)| match key {
                MapKey::Prefix(value) => std::cmp::Reverse(value.len()),
                _ => std::cmp::Reverse(0),
            }),
            MapKind::Ip => entries.sort_by_key(|(key, _)| match key {
                MapKey::Ip(value) => std::cmp::Reverse(value.prefix_len()),
                _ => std::cmp::Reverse(0),
            }),
            _ => {}
        }
        Ok(Self {
            entries,
            default: definition.default.clone(),
            fold: definition.ignore_case,
        })
    }
    fn get(&self, value: &str) -> Option<String> {
        let folded = self.fold.then(|| value.to_ascii_lowercase());
        let text = folded.as_deref().unwrap_or(value);
        self.entries
            .iter()
            .find(|(key, _)| match key {
                MapKey::Exact(key) => key == text,
                MapKey::Prefix(key) => text.starts_with(key),
                MapKey::Regex(key) => key.is_match(value),
                MapKey::Ip(key) => value.parse::<IpAddr>().is_ok_and(|ip| key.contains(&ip)),
            })
            .map(|(_, value)| value.clone())
            .or_else(|| self.default.clone())
    }
}

pub(super) fn split_args(value: &str) -> Result<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => {
                depth += 1;
                ensure!(depth <= 8, "sample expression too deeply nested");
            }
            ')' => {
                ensure!(depth > 0, "unbalanced sample expression");
                depth -= 1;
            }
            ',' if depth == 0 => {
                parts.push(value[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    ensure!(
        depth == 0 && quote.is_none() && !escaped,
        "unbalanced sample expression"
    );
    parts.push(value[start..].trim());
    Ok(parts)
}
fn call(value: &str) -> Option<(&str, &str)> {
    let (name, tail) = value.split_once('(')?;
    Some((name, tail.strip_suffix(')')?))
}
fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

impl Fetch {
    pub fn compile(
        source: &str,
        stage: Stage,
        maps: &BTreeMap<String, Arc<CompiledMap>>,
    ) -> Result<Self> {
        bounded(source, MAX_VALUE, "fetch")?;
        let parts = split_args(source)?;
        ensure!(parts.len() <= 9, "at most 8 converters per sample");
        let first = parts[0];
        let (base, mut kind, private) = if let Some((name, args)) = call(first) {
            if matches!(
                name,
                "req.hdr"
                    | "req.fhdr"
                    | "res.hdr"
                    | "res.fhdr"
                    | "req.hdr_cnt"
                    | "req.fhdr_cnt"
                    | "res.hdr_cnt"
                    | "res.fhdr_cnt"
            ) {
                let response = name.starts_with("res.");
                ensure!(
                    !response || stage.response(),
                    "response fetch is unavailable in {}",
                    stage.label()
                );
                let full = name.contains("fhdr");
                let count = name.ends_with("_cnt");
                let args = split_args(args)?;
                ensure!(
                    args.len() <= if count { 1 } else { 2 },
                    "invalid header fetch arguments"
                );
                let header = if args[0].is_empty() {
                    None
                } else {
                    Some(
                        args[0]
                            .parse::<HeaderName>()
                            .context("invalid sample header name")?,
                    )
                };
                let occurrence = args
                    .get(1)
                    .map(|v| v.parse::<isize>().context("invalid header occurrence"))
                    .transpose()?;
                ensure!(
                    count || header.is_some(),
                    "value fetches require an explicit header name"
                );
                ensure!(
                    occurrence != Some(0),
                    "header occurrence is 1-based, or negative from the end"
                );
                (
                    Base::Header {
                        response,
                        full,
                        count,
                        name: header,
                        occurrence,
                    },
                    if count {
                        ValueType::Integer
                    } else {
                        ValueType::String
                    },
                    !response,
                )
            } else if matches!(name, "req.cook" | "res.cook") {
                let response = name.starts_with("res.");
                ensure!(
                    !response || stage.response(),
                    "response cookie unavailable in request stage"
                );
                ensure!(identifier(args), "invalid cookie name");
                (
                    Base::Cookie {
                        response,
                        name: args.into(),
                    },
                    ValueType::String,
                    !response,
                )
            } else if matches!(name, "url_param" | "req.query") {
                ensure!(identifier(args), "invalid query parameter name");
                (Base::Query(args.into()), ValueType::String, false)
            } else if name == "var" {
                ensure!(variable(args), "only named txn.* variables are supported");
                (Base::Variable(args.into()), ValueType::String, true)
            } else if name == "str" {
                (
                    Base::Literal(Sample::Text(unquote(args).into())),
                    ValueType::String,
                    false,
                )
            } else if name == "int" {
                (
                    Base::Literal(Sample::Int(args.parse().context("invalid integer sample")?)),
                    ValueType::Integer,
                    false,
                )
            } else {
                bail!("unsupported policy fetch {name}");
            }
        } else {
            let property = match first {
                "req.method" => "method",
                "req.path" => "path",
                "req.url" => "url",
                "req.host" => "host",
                "res.status" | "status" => "status",
                "client_ip" => "src",
                "tls" => "ssl_fc",
                other => other,
            };
            let kind = match property {
                "method" | "path" | "url" | "host" | "query" | "country" | "vhost" | "req_id" => {
                    ValueType::String
                }
                "src" => ValueType::Ip,
                "ssl_fc" => ValueType::Boolean,
                "status" => {
                    ensure!(
                        stage.response(),
                        "status is available only in response stages"
                    );
                    ValueType::Integer
                }
                "cache_status" | "backend_time" => {
                    ensure!(
                        matches!(stage, Stage::Deliver | Stage::AfterResponse),
                        "{property} is available only at delivery"
                    );
                    ValueType::String
                }
                "srv_id" | "srv_url" | "lb_algorithm" | "hash_key" => {
                    ensure!(
                        !matches!(stage, Stage::PreRoute | Stage::Request),
                        "{property} is unavailable before backend selection"
                    );
                    ValueType::String
                }
                "location" => {
                    ensure!(
                        stage != Stage::PreRoute,
                        "location is unavailable before routing"
                    );
                    ValueType::String
                }
                _ => bail!("unsupported policy fetch {first}"),
            };
            (
                Base::Property(property.into()),
                kind,
                matches!(
                    property,
                    "src" | "country" | "req_id" | "method" | "ssl_fc" | "hash_key"
                ),
            )
        };
        let mut converters = Vec::new();
        for source in &parts[1..] {
            let converter = match *source {
                "lower" => Converter::Lower,
                "upper" => Converter::Upper,
                "trim" => Converter::Trim,
                "length" => Converter::Length,
                _ => {
                    let (name, args) = call(source).context("invalid sample converter")?;
                    let args = split_args(args)?;
                    match name {
                        "map" => {
                            ensure!(
                                (1..=2).contains(&args.len()) && identifier(args[0]),
                                "map expects a named map and optional default"
                            );
                            let map = maps
                                .get(args[0])
                                .with_context(|| format!("unknown policy map {}", args[0]))?
                                .clone();
                            Converter::Map(map, args.get(1).map(|v| unquote(v).to_owned()))
                        }
                        "regsub" => {
                            ensure!(
                                args.len() == 2,
                                "regsub expects pattern,replacement (global replacement)"
                            );
                            Converter::Replace(
                                regex(unquote(args[0]), false)?,
                                unquote(args[1]).into(),
                            )
                        }
                        _ => bail!("unsupported sample converter {name}"),
                    }
                }
            };
            kind = if matches!(converter, Converter::Length) {
                ValueType::Integer
            } else {
                ValueType::String
            };
            converters.push(converter);
        }
        Ok(Self {
            base,
            converters,
            kind,
            private,
        })
    }

    pub fn samples(&self, ctx: &Context) -> Vec<Sample> {
        let mut values = match &self.base {
            Base::Header {
                response,
                full,
                count,
                name,
                occurrence,
            } => {
                let headers = if *response {
                    &ctx.response_headers
                } else {
                    &ctx.request_headers
                };
                let fields: Vec<_> = match name {
                    Some(name) => headers.get_all(name).iter().collect(),
                    None => headers.values().collect(),
                };
                if *count && *full {
                    vec![Sample::Int(fields.len() as i64)]
                } else {
                    let mut samples: Vec<_> = fields
                        .into_iter()
                        .flat_map(|field| match field.to_str() {
                            Ok(value) => (if *full {
                                vec![value]
                            } else {
                                list_members(value)
                            })
                            .into_iter()
                            .map(|v| Sample::Text(v.to_owned()))
                            .collect(),
                            Err(_) => vec![Sample::Invalid],
                        })
                        .collect();
                    if *count {
                        vec![Sample::Int(samples.len() as i64)]
                    } else if let Some(n) = occurrence {
                        let index = if *n > 0 {
                            *n - 1
                        } else {
                            samples.len() as isize + n
                        };
                        if index >= 0 && (index as usize) < samples.len() {
                            vec![samples.remove(index as usize)]
                        } else {
                            Vec::new()
                        }
                    } else {
                        samples
                    }
                }
            }
            Base::Cookie { response, name } => {
                let mut values = Vec::new();
                let headers = if *response {
                    &ctx.response_headers
                } else {
                    &ctx.request_headers
                };
                for field in headers.get_all(if *response { "set-cookie" } else { "cookie" }) {
                    if let Ok(value) = field.to_str() {
                        for pair in value
                            .split(';')
                            .take(if *response { 1 } else { usize::MAX })
                        {
                            if let Some((key, value)) = pair.trim().split_once('=') {
                                if key == name {
                                    values.push(Sample::Text(value.to_owned()));
                                }
                            }
                        }
                    }
                }
                values
            }
            Base::Query(name) => ctx
                .query
                .as_deref()
                .into_iter()
                .flat_map(|q| q.split('&'))
                .filter_map(|part| {
                    let (key, value) = part.split_once('=').unwrap_or((part, ""));
                    (key == name).then(|| Sample::Text(value.to_owned()))
                })
                .collect(),
            Base::Variable(name) => ctx
                .variables
                .get(name)
                .cloned()
                .map(Sample::Text)
                .into_iter()
                .collect(),
            Base::Literal(value) => vec![value.clone()],
            Base::Property(name) => {
                if name == "src" {
                    ctx.client_ip.map(Sample::Ip).into_iter().collect()
                } else if name == "ssl_fc" {
                    vec![Sample::Bool(ctx.tls)]
                } else if name == "status" {
                    ctx.status
                        .map(|v| Sample::Int(i64::from(v)))
                        .into_iter()
                        .collect()
                } else {
                    let text = match name.as_str() {
                        "method" => Some(ctx.method.clone()),
                        "path" => Some(ctx.path.clone()),
                        "url" => Some(
                            ctx.query
                                .as_ref()
                                .map(|q| format!("{}?{q}", ctx.path))
                                .unwrap_or_else(|| ctx.path.clone()),
                        ),
                        "host" => Some(ctx.host.clone()),
                        "query" => ctx.query.clone(),
                        "country" => ctx.country.clone(),
                        "cache_status" => ctx.cache_status.clone(),
                        "srv_id" => ctx.srv_id.clone(),
                        "srv_url" => ctx.srv_url.clone(),
                        "backend_time" => ctx.backend_time.clone(),
                        "location" => ctx.location.clone(),
                        "vhost" => ctx.vhost.clone(),
                        "req_id" => ctx.req_id.clone(),
                        "lb_algorithm" => ctx.lb_algorithm.clone(),
                        "hash_key" => ctx.hash_key.clone(),
                        _ => None,
                    };
                    text.map(Sample::Text).into_iter().collect()
                }
            }
        };
        for converter in &self.converters {
            values = values
                .into_iter()
                .filter_map(|value| {
                    if matches!(value, Sample::Invalid) {
                        return None;
                    }
                    let text = value.text();
                    let result = match converter {
                        Converter::Lower => Sample::Text(text.to_ascii_lowercase()),
                        Converter::Upper => Sample::Text(text.to_ascii_uppercase()),
                        Converter::Trim => Sample::Text(text.trim().to_owned()),
                        Converter::Length => Sample::Int(text.len() as i64),
                        Converter::Map(map, fallback) => {
                            Sample::Text(map.get(&text).or_else(|| fallback.clone())?)
                        }
                        Converter::Replace(pattern, replacement) => {
                            Sample::Text(replace_bounded(pattern, &text, replacement)?)
                        }
                    };
                    (result.text().len() <= MAX_VALUE).then_some(result)
                })
                .collect();
        }
        values
    }
}

pub(super) fn list_members(value: &str) -> Vec<&str> {
    let mut values = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
        }
        if ch == ',' && !quoted {
            values.push(value[start..index].trim());
            start = index + 1;
        }
    }
    values.push(value[start..].trim());
    values
}

#[derive(Debug, Clone)]
enum Segment {
    Text(String),
    Sample(Fetch),
}
#[derive(Debug, Clone)]
pub(super) struct Template {
    segments: Vec<Segment>,
    pub private: bool,
}
impl Template {
    pub fn compile(
        source: &str,
        stage: Stage,
        maps: &BTreeMap<String, Arc<CompiledMap>>,
    ) -> Result<Self> {
        bounded(source, MAX_VALUE, "policy value")?;
        let mut rest = source;
        let mut segments = Vec::new();
        let mut private = false;
        while let Some(start) = rest.find("%[") {
            segments.push(Segment::Text(rest[..start].to_owned()));
            let after = &rest[start + 2..];
            let end = sample_end(after).context("unterminated policy sample %[...]")?;
            let fetch = Fetch::compile(&after[..end], stage, maps)?;
            private |= fetch.private;
            segments.push(Segment::Sample(fetch));
            ensure!(segments.len() <= 64, "too many samples in policy value");
            rest = &after[end + 1..];
        }
        segments.push(Segment::Text(rest.to_owned()));
        Ok(Self { segments, private })
    }
    pub fn render(&self, ctx: &Context) -> Option<String> {
        let mut result = String::new();
        for segment in &self.segments {
            match segment {
                Segment::Text(value) => result.push_str(value),
                Segment::Sample(fetch) => result.push_str(
                    &fetch
                        .samples(ctx)
                        .last()
                        .map(Sample::text)
                        .unwrap_or_else(|| "-".into()),
                ),
            }
            if result.len() > MAX_VALUE {
                return None;
            }
        }
        (!result.chars().any(char::is_control)).then_some(result)
    }
}

pub(super) fn replace_bounded(pattern: &Regex, text: &str, replacement: &str) -> Option<String> {
    if text.len() > MAX_VALUE || replacement.len() > MAX_VALUE {
        return None;
    }
    let mut result = String::new();
    let mut previous = 0;
    for captures in pattern.captures_iter(text) {
        let matched = captures.get(0)?;
        let unchanged = &text[previous..matched.start()];
        push_bounded(&mut result, unchanged)?;
        expand_bounded(&captures, replacement, &mut result)?;
        previous = matched.end();
    }
    if result.len() + text.len() - previous > MAX_VALUE {
        return None;
    }
    result.push_str(&text[previous..]);
    Some(result)
}

fn push_bounded(out: &mut String, value: &str) -> Option<()> {
    if out.len() + value.len() > MAX_VALUE {
        return None;
    }
    out.push_str(value);
    Some(())
}

fn expand_bounded(captures: &regex::Captures<'_>, mut rest: &str, out: &mut String) -> Option<()> {
    while let Some(at) = rest.find('$') {
        push_bounded(out, &rest[..at])?;
        rest = &rest[at + 1..];
        if let Some(tail) = rest.strip_prefix('$') {
            push_bounded(out, "$")?;
            rest = tail;
            continue;
        }
        let (name, tail) = if let Some(braced) = rest.strip_prefix('{') {
            if let Some(end) = braced.find('}') {
                (&braced[..end], &braced[end + 1..])
            } else {
                push_bounded(out, "$")?;
                continue;
            }
        } else {
            let end = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            if end == 0 {
                push_bounded(out, "$")?;
                continue;
            }
            (&rest[..end], &rest[end..])
        };
        let captured = name
            .parse::<usize>()
            .ok()
            .and_then(|index| captures.get(index))
            .or_else(|| captures.name(name));
        if let Some(captured) = captured {
            push_bounded(out, captured.as_str())?;
        }
        rest = tail;
    }
    push_bounded(out, rest)
}

fn sample_end(source: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (at, ch) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            ']' if depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}
