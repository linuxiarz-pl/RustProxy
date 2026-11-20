// Central request-gate decision for the shared cache.
//
// Every reason that can keep a request away from the HOT/COLD cache is
// classified here, and its precedence is fixed in one place. The proxy request
// path (`proxy/forward/route_cache.rs`) and the administrator "Test a request"
// API (`admin/cache_rules.rs`) both use these functions, so diagnostics in the
// panel match what live traffic does.
//
// Precedence, strongest first:
//
// 1. Security       - control-plane traffic, Basic auth, external auth
//                     providers, sticky-cookie pools. Never relaxed.
// 2. Configuration  - cache disabled globally / per route, protocol upgrade.
// 3. VCL `pass`     - an explicit `return(pass)` rule. Never relaxed.
// 4. VCL `cookie_pass` - a Cookie/session guard. Relaxed **only** for a public
//                     static asset under the "Ignore request cookies for
//                     static files" option, and only when no other rule would
//                     bypass the same request (see
//                     `static_cookie_guard_relaxation`).
// 5. Default request policy (`request_policy_with_vcl_cookie`): method,
//    body, Authorization, Cookie, path/query exclusions, client directives.
// 6. Backend response policy (`plan_with`, `response_reason`) and, for a
//    static request whose Cookie was ignored, `shared_static_response_reason`.

/// Broad class of a cache reason, for diagnostics and documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonClass {
    /// Absolute security bypass (authentication, credentials, control plane).
    Security,
    /// Cache or route disabled by configuration.
    Configuration,
    /// Explicit VCL / cache-rule `pass` or rule `no_store`.
    VclRule,
    /// VCL / cache-rule Cookie guard (`cookie_pass`).
    VclCookieGuard,
    /// RustProxy's built-in Cookie policy.
    Cookie,
    /// Other default request policy (method, body, directives, exclusions).
    RequestPolicy,
    /// Backend response properties (status, Cache-Control, Set-Cookie, Vary).
    Response,
    /// HIT / MISS / revalidation outcomes that are not a bypass.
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

/// `X-Cache-Reason` for an unrelaxed explicit `pass` (unchanged since 0.2x).
pub const REASON_VCL_PASS: &str = "cache_rule";
/// `X-Cache-Reason` for an unrelaxed `cookie_pass` guard.
pub const REASON_VCL_COOKIE_GUARD: &str = "cache_rule_cookie";
/// MISS reason when a `cookie_pass` guard was relaxed for a public static.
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
        // External authentication provider identifiers (tinyauth, authentik,
        // oidc, ...) are reported verbatim and are security bypasses.
        _ => ReasonClass::Security,
    }
}

/// Inputs to the request gate that precede cache-rule evaluation results.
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

/// Effective VCL routing decision after the static-cookie relaxation step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleGate {
    /// No request-rule bypass.
    None,
    /// Explicit `pass`: absolute for every resource type.
    Pass,
    /// Unrelaxed `cookie_pass` guard.
    CookieGuard,
    /// `cookie_pass` guard relaxed for a public static asset. Treated as
    /// `None` by the gate; the request continues to the default policy.
    CookieGuardRelaxed,
}

impl RuleGate {
    pub fn from_outcome(outcome: &RequestRuleOutcome) -> Self {
        match (&outcome.pass, outcome.pass_cookie_guard) {
            (None, _) => Self::None,
            (Some(_), false) => Self::Pass,
            (Some(_), true) => Self::CookieGuard,
        }
    }
}

/// Request-gate reason, or `None` when the default request policy decides.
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

/// Result of relaxing a `cookie_pass` guard for a public static asset.
#[derive(Debug, Clone)]
pub struct StaticCookieRelaxation {
    /// Request-rule outcome without Cookie guards. Its request edits (header,
    /// cookie and query rewrites, hash variants) replace the guarded outcome,
    /// so the forwarded request and cache key match what every other client
    /// gets for the same URL.
    pub outcome: RequestRuleOutcome,
}

/// Decide whether a `cookie_pass` bypass may be relaxed for this request.
///
/// `request` must be the request **as received** (before rule edits). All of
/// the following must hold, otherwise the guard keeps BYPASS:
///
/// * the winning bypass is a `cookie_pass` guard (never an explicit `pass`);
/// * GET or HEAD; no `Authorization`; a `Cookie` header is present;
/// * "Ignore request cookies for static files" is on and the path has one of
///   the configured static extensions (the query string does not matter);
/// * re-evaluating the rules with every Cookie guard removed produces no
///   `pass` (so explicit rules after a terminal guard still apply);
/// * re-evaluating the rules with the Cookie header removed produces no
///   `pass` (the resource is cacheable for an anonymous client as well).
///
/// The extension is only a *candidate* signal. Public storage is decided
/// later from the backend response (`shared_static_response_reason`).
pub fn static_cookie_guard_relaxation(
    rules: &CompiledRules,
    request: &RuleRequest,
    outcome: &RequestRuleOutcome,
    settings: &Settings,
) -> Option<StaticCookieRelaxation> {
    if outcome.pass.is_none() || !outcome.pass_cookie_guard {
        return None;
    }
    if request.method != Method::GET && request.method != Method::HEAD {
        return None;
    }
    if !settings.ignore_cookie_for_path(&request.path)
        || request.headers.contains_key(::http::header::AUTHORIZATION)
        || !request.headers.contains_key(::http::header::COOKIE)
    {
        return None;
    }
    let unguarded = rules.evaluate_request_without_cookie_guards(request);
    if unguarded.pass.is_some() {
        return None;
    }
    let mut anonymous = request.clone();
    anonymous.headers.remove(::http::header::COOKIE);
    if rules.evaluate_request(&anonymous, false).pass.is_some() {
        return None;
    }
    Some(StaticCookieRelaxation { outcome: unguarded })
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
        // An explicit max-age (including 0) overrides Expires (RFC 9111 5.3).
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

/// Extra storage guard for a static request that carried a Cookie which the
/// cache key ignored (the static-cookie policy). Such an object will be served
/// to clients with *other* cookies, including anonymous ones, so the backend
/// must positively declare it shareable. Evaluated on the backend response
/// **before** VCL response rules, so `strip_set_cookie` or
/// `ignore_cache_control` cannot turn a private reply into a shared one.
///
/// Returns the `X-Cache-Reason` when storage must be refused.
pub fn shared_static_response_reason(
    status: StatusCode,
    headers: &HeaderMap,
    settings: &Settings,
) -> Option<&'static str> {
    if status != StatusCode::OK {
        return Some("response_status");
    }
    if headers.contains_key(::http::header::SET_COOKIE) {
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
    // Dynamic documents served under a static-looking name (SPA fallbacks,
    // error pages rendered with 200, "/user.css" generated per session).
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
