pub const MAX_CACHE_RULES: usize = 128;

const MAX_RULE_CONDITIONS: usize = 16;

const MAX_RULE_ACTIONS: usize = 16;

const MAX_RULE_VALUES: usize = 64;

const MAX_RULE_VALUE_BYTES: usize = 512;

const MAX_RULE_REGEX_BYTES: usize = 1 << 16;

const MAX_RULE_TTL_SECONDS: u64 = 365 * 86_400;

const MAX_VCL_FLOW_BRANCHES: usize = 16;

const MAX_VCL_FLOW_CONDITIONS: usize = MAX_CACHE_RULES * MAX_RULE_CONDITIONS;

fn yes_rule() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleStage {
    #[default]
    Request,
    Response,
    Deliver,
}

impl RuleStage {
    fn label(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Deliver => "deliver",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleMatch {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionField {
    Host,
    Url,
    Path,
    Extension,
    Method,
    Query,
    Header,
    Cookie,
    ClientIp,
    Status,
    ContentType,
    ResponseHeader,
}

impl ConditionField {
    fn needs_name(self) -> bool {
        matches!(
            self,
            Self::Query | Self::Header | Self::Cookie | Self::ResponseHeader
        )
    }
    fn response_only(self) -> bool {
        matches!(
            self,
            Self::Status | Self::ContentType | Self::ResponseHeader
        )
    }
    fn case_insensitive(self) -> bool {
        matches!(
            self,
            Self::Host | Self::Method | Self::Extension | Self::ContentType
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    Equals,
    Prefix,
    Suffix,
    Contains,
    Glob,
    Regex,
    Exists,
    Cidr,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuleCondition {
    pub field: ConditionField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub operator: ConditionOperator,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleAction {
    Pass,
    CookiePass,
    Lookup,
    SetRequestHeader {
        name: String,
        value: String,
    },
    RemoveRequestHeader {
        name: String,
    },
    StripCookies {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keep: Vec<String>,
    },

    RemoveNamedCookies {
        names: Vec<String>,
    },
    StripQuery {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        params: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_only: bool,
    },
    HashHeader {
        name: String,
    },
    HashCookie {
        name: String,
    },
    Ttl {
        seconds: u64,
    },
    Grace {
        seconds: u64,
    },
    NoStore,
    AllowStore,
    IgnoreCacheControl,
    StripSetCookie,
    StoreCompression {
        encoding: crate::compression::StoreEncoding,
    },
    SetBackendHeader {
        name: String,
        value: String,
    },
    RemoveBackendHeader {
        name: String,
    },
    SetHeader {
        name: String,
        value: String,
    },
    RemoveHeader {
        name: String,
    },
    DefaultHeader {
        name: String,
        value: String,
    },
}

impl RuleAction {
    fn stage(&self) -> RuleStage {
        match self {
            Self::Pass
            | Self::CookiePass
            | Self::Lookup
            | Self::SetRequestHeader { .. }
            | Self::RemoveRequestHeader { .. }
            | Self::StripCookies { .. }
            | Self::RemoveNamedCookies { .. }
            | Self::StripQuery { .. }
            | Self::HashHeader { .. }
            | Self::HashCookie { .. } => RuleStage::Request,
            Self::Ttl { .. }
            | Self::Grace { .. }
            | Self::NoStore
            | Self::AllowStore
            | Self::IgnoreCacheControl
            | Self::StripSetCookie
            | Self::StoreCompression { .. }
            | Self::SetBackendHeader { .. }
            | Self::RemoveBackendHeader { .. } => RuleStage::Response,
            Self::SetHeader { .. } | Self::RemoveHeader { .. } | Self::DefaultHeader { .. } => {
                RuleStage::Deliver
            }
        }
    }
    fn aspect(&self) -> Option<&'static str> {
        match self {
            Self::Pass | Self::CookiePass | Self::Lookup => Some("request_routing"),
            Self::StripCookies { .. } | Self::RemoveNamedCookies { .. } => Some("request_cookies"),
            Self::StripQuery { .. } => Some("request_query"),
            Self::Ttl { .. } => Some("ttl"),
            Self::Grace { .. } => Some("grace"),
            Self::NoStore | Self::AllowStore => Some("store"),
            Self::StoreCompression { .. } => Some("store_compression"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default = "yes_rule")]
    pub enabled: bool,
    #[serde(default)]
    pub stage: RuleStage,
    #[serde(default, rename = "match")]
    pub match_mode: RuleMatch,
    #[serde(default)]
    pub conditions: Vec<RuleCondition>,
    pub actions: Vec<RuleAction>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hash_stage: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcl_flow: Option<VclFlow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vhosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VclFlow {
    pub version: u8,
    pub group: String,
    pub index: u16,
    pub count: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<VclGuard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<VclBranch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VclGuard {
    pub entry: u16,
    pub branch: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VclBranch {
    pub any: Vec<Vec<RuleCondition>>,
}
