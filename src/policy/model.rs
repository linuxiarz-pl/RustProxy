use http::HeaderMap;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::IpAddr};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub acls: BTreeMap<String, Condition>,
    pub maps: BTreeMap<String, MapDefinition>,
    pub rules: Vec<Rule>,
}

impl Settings {
    pub fn is_empty(&self) -> bool {
        self.acls.is_empty() && self.maps.is_empty() && self.rules.is_empty()
    }
    pub fn compile(&self) -> anyhow::Result<super::CompiledPolicy> {
        super::compile::compile(self)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    PreRoute,
    #[default]
    Request,
    BackendRequest,
    BackendResponse,
    Deliver,
    AfterResponse,
}

impl Stage {
    pub fn response(self) -> bool {
        matches!(
            self,
            Self::BackendResponse | Self::Deliver | Self::AfterResponse
        )
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::PreRoute => "pre_route",
            Self::Request => "request",
            Self::BackendRequest => "backend_request",
            Self::BackendResponse => "backend_response",
            Self::Deliver => "deliver",
            Self::AfterResponse => "after_response",
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub stage: Stage,
    #[serde(default)]
    pub when: Condition,
    pub actions: Vec<Action>,
    #[serde(default)]
    pub stop: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Condition {
    All {
        all: Vec<Condition>,
    },
    Any {
        any: Vec<Condition>,
    },
    Not {
        not: Box<Condition>,
    },
    Acl {
        acl: String,
    },
    Compare {
        fetch: String,
        operator: Operator,
        #[serde(default)]
        values: Vec<String>,
        #[serde(default)]
        ignore_case: bool,
    },
}
impl Default for Condition {
    fn default() -> Self {
        Self::All { all: Vec::new() }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    Equals,
    Contains,
    Prefix,
    Suffix,
    Regex,
    Exists,
    Cidr,
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapKind {
    #[default]
    Exact,
    Prefix,
    Regex,
    Ip,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MapDefinition {
    pub kind: MapKind,
    pub entries: Vec<MapEntry>,
    pub default: Option<String>,
    pub ignore_case: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SetHeader {
        name: String,
        value: String,
    },
    AppendHeader {
        name: String,
        value: String,
    },
    RemoveHeader {
        name: String,
    },
    SetIfMissing {
        name: String,
        value: String,
    },
    NormalizeHeader {
        name: String,
    },
    MergeHeader {
        name: String,
        value: String,
    },
    RemoveValue {
        name: String,
        value: String,
    },
    ReplaceHeader {
        name: String,
        pattern: String,
        replacement: String,
    },
    ReplaceValue {
        name: String,
        pattern: String,
        replacement: String,
    },
    SetVar {
        name: String,
        value: String,
    },
    UnsetVar {
        name: String,
    },
    SetPath {
        value: String,
    },
    SetQuery {
        value: String,
    },
    UseBackend {
        id: String,
    },
    Deny {
        #[serde(default = "forbidden")]
        status: u16,
    },
    Return {
        status: u16,
        #[serde(default)]
        body: String,
    },
    Redirect {
        #[serde(default = "found")]
        status: u16,
        location: String,
    },
    Pass,
    Lookup,
    NoStore,
    SetTtl {
        seconds: u64,
    },
    SetGrace {
        seconds: u64,
    },
    HashHeader {
        name: String,
    },
    DisableCompression,
    Stop,
}
fn forbidden() -> u16 {
    403
}
fn found() -> u16 {
    302
}

#[derive(Debug, Clone, Default)]
pub struct Context {
    pub request_headers: HeaderMap,
    pub response_headers: HeaderMap,
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub host: String,
    pub client_ip: Option<IpAddr>,
    pub country: Option<String>,
    pub tls: bool,
    pub status: Option<u16>,
    pub cache_status: Option<String>,
    pub srv_id: Option<String>,
    pub srv_url: Option<String>,
    pub backend_time: Option<String>,
    pub location: Option<String>,
    pub vhost: Option<String>,
    pub req_id: Option<String>,
    pub lb_algorithm: Option<String>,
    pub hash_key: Option<String>,
    pub variables: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CacheEffects {
    pub pass: bool,
    pub lookup: bool,
    pub no_store: bool,
    pub ttl: Option<u64>,
    pub grace: Option<u64>,
    pub hash_headers: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct TerminalResponse {
    pub status: u16,
    pub body: String,
    pub location: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Outcome {
    pub terminal: Option<TerminalResponse>,
    pub backend: Option<String>,
    pub cache: CacheEffects,
    pub disable_compression: bool,
    pub stopped: bool,
    pub trace: Vec<TraceEntry>,
}
#[derive(Debug, Clone, Serialize)]
pub struct TraceEntry {
    pub rule: String,
    pub stage: Stage,
    pub matched: bool,
    pub actions: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleStats {
    pub id: String,
    pub stage: Stage,
    pub matches: u64,
    pub errors: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub policy: Settings,
    pub warnings: Vec<String>,
}
