
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonClass {
    Security,
    Configuration,
    VclRule,
    VclCookieGuard,
    Cookie,
    RequestPolicy,
    Response,
    Cache,
}

impl ReasonClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Security => "security",
            Self::Configuration => "configuration",
            Self::VclRule => "vcl_rule",
            Self::VclCookieGuard => "vcl_cookie_guard",
            Self::Cookie => "cookie",
            Self::RequestPolicy => "request_policy",
            Self::Response => "response",
            Self::Cache => "cache",
        }
    }
}

pub const REASON_VCL_PASS: &str = "cache_rule";
pub const REASON_VCL_COOKIE_GUARD: &str = "cache_rule_cookie";
pub const REASON_MISS_STATIC_COOKIE: &str = "cache_miss_static_cookie";

pub fn reason_class(reason: &str) -> ReasonClass {
    match reason {
        "admin_control_plane" | "basic_auth" | "sticky_cookie" | "request_authorization" => {
            ReasonClass::Security
        }
        "cache_disabled" | "route_disabled" | "request_upgrade" | "configuration_changed" => {
            ReasonClass::Configuration
        }
        REASON_VCL_PASS | "cache_rule_no_store" | "response_headers_policy" => ReasonClass::VclRule,
        REASON_VCL_COOKIE_GUARD => ReasonClass::VclCookieGuard,
        "request_cookie" => ReasonClass::Cookie,
        reason if reason.starts_with("response_") => ReasonClass::Response,
        reason if reason.starts_with("cache_") => ReasonClass::Cache,
        reason
            if reason.starts_with("request_")
                || matches!(reason, "query_excluded" | "path_excluded") =>
        {
            ReasonClass::RequestPolicy
        }
        _ => ReasonClass::Security,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GateInput {
    pub admin_control_plane: bool,
    pub basic_auth: bool,
    pub auth_provider: Option<&'static str>,
    pub sticky_cookie: bool,
    pub cache_enabled: bool,
    pub route_disabled: bool,
    pub upgrade: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleGate {
    None,
    Pass,
    CookieGuard,
    CookieGuardRelaxed,
}

impl RuleGate {
    pub fn from_decision(decision: &RequestDecision) -> Self {
        match (decision.passes(), decision.cookie_guard()) {
            (false, _) => Self::None,
            (true, false) => Self::Pass,
            (true, true) => Self::CookieGuard,
        }
    }
    pub fn from_outcome(outcome: &RequestRuleOutcome) -> Self {
        match (&outcome.pass, outcome.pass_cookie_guard) {
            (None, _) => Self::None,
            (Some(_), false) => Self::Pass,
            (Some(_), true) => Self::CookieGuard,
        }
    }
}

pub fn request_gate(input: GateInput, rule: RuleGate) -> Option<&'static str> {
    if input.admin_control_plane {
        Some("admin_control_plane")
    } else if input.basic_auth {
        Some("basic_auth")
    } else if let Some(provider) = input.auth_provider {
        Some(provider)
    } else if input.sticky_cookie {
        Some("sticky_cookie")
    } else if !input.cache_enabled {
        Some("cache_disabled")
    } else if input.route_disabled {
        Some("route_disabled")
    } else if input.upgrade {
        Some("request_upgrade")
    } else {
        match rule {
            RuleGate::Pass => Some(REASON_VCL_PASS),
            RuleGate::CookieGuard => Some(REASON_VCL_COOKIE_GUARD),
            RuleGate::None | RuleGate::CookieGuardRelaxed => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StaticCookieRelaxation {
    pub outcome: RequestRuleOutcome,
}

pub fn static_cookie_guard_relaxation(
    rules: &CompiledRules,
    request: &RuleRequest,
    outcome: &RequestRuleOutcome,
    settings: &Settings,
) -> Option<StaticCookieRelaxation> {
    let guarded = outcome.pass.is_some() && outcome.pass_cookie_guard;
    (guarded && cookie_guard_relaxes(rules, &request.view(), settings).is_some()).then(|| {
        StaticCookieRelaxation {
            outcome: rules.evaluate_request_without_cookie_guards(request),
        }
    })
}

/// The decision without cookie guards, when the settings allow a static file to ignore the
/// guard that sent this request past the cache.
pub fn cookie_guard_relaxes<'r>(
    rules: &'r CompiledRules,
    request: &RuleView,
    settings: &Settings,
) -> Option<RequestDecision<'r>> {
    if request.method != Method::GET && request.method != Method::HEAD {
        return None;
    }
    if !settings.ignore_cookie_for_path(request.path)
        || request.headers.contains_key(::http::header::AUTHORIZATION)
        || !request.headers.contains_key(::http::header::COOKIE)
    {
        return None;
    }
    let unguarded = rules.decide(request.clone(), true);
    if unguarded.passes() {
        return None;
    }
    let mut anonymous = request.clone();
    anonymous.headers.to_mut().remove(::http::header::COOKIE);
    (!rules.decide(anonymous, false).passes()).then_some(unguarded)
}

fn explicit_public_freshness(
    headers: &HeaderMap,
    control: &HashMap<String, Option<String>>,
) -> bool {
    if control.contains_key("public") || control.contains_key("s-maxage") {
        return true;
    }
    if control
        .get("max-age")
        .and_then(|value| value.as_deref())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|value| value > 0)
    {
        return true;
    }
    if control.contains_key("max-age") {
        return false;
    }
    let expires = headers
        .get(::http::header::EXPIRES)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok());
    let date = headers
        .get(::http::header::DATE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok())
        .unwrap_or_else(SystemTime::now);
    expires.is_some_and(|expires| expires > date)
}

/// `headers` are the original backend headers. `set_cookie_removed` is true when an explicit rule
/// (`unset beresp.http.Set-Cookie`) removes the field, as in Varnish; every other check stays.
pub fn shared_static_response_reason(
    status: StatusCode,
    headers: &HeaderMap,
    settings: &Settings,
    set_cookie_removed: bool,
) -> Option<&'static str> {
    if !settings.caches_status(status) {
        return Some("response_status");
    }
    if !set_cookie_removed && headers.contains_key(::http::header::SET_COOKIE) {
        return Some("response_set_cookie");
    }
    let Some(control) = directives(headers) else {
        return Some("response_cache_control_invalid");
    };
    if ["no-store", "private", "must-understand"]
        .iter()
        .any(|name| control.contains_key(*name))
    {
        return Some("response_cache_control");
    }
    if settings.varnish_compatible && surrogate_no_store(headers) {
        return Some("response_surrogate_control");
    }
    for value in headers.get_all(::http::header::VARY) {
        let Ok(text) = value.to_str() else {
            return Some("response_vary");
        };
        for name in text.split(',').map(str::trim) {
            if name == "*" || name.eq_ignore_ascii_case("authorization") {
                return Some("response_vary");
            }
        }
    }
    if headers
        .get(::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            let value = value.trim_start().to_ascii_lowercase();
            value.starts_with("text/html") || value.starts_with("application/xhtml+xml")
        })
    {
        return Some("response_static_dynamic");
    }
    if !explicit_public_freshness(headers, &control) {
        return Some("response_static_not_public");
    }
    None
}
