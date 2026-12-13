use crate::cache::{RequestPolicy, Settings};
use http::{HeaderMap, Method};

#[derive(Debug, Clone, Copy)]
pub(super) enum CachePlan {
    Disabled(&'static str),
    Enabled {
        force_cache: bool,
        ignore_cookie: bool,
        vcl_cookie_lookup: bool,
    },
}

impl CachePlan {
    pub(super) fn new(
        disabled_reason: Option<&'static str>,
        settings: &Settings,
        path: &str,
        force_match: impl FnOnce() -> bool,
    ) -> Self {
        if let Some(reason) = disabled_reason {
            return Self::Disabled(reason);
        }
        let force_cache = force_match();
        Self::Enabled {
            force_cache,
            ignore_cookie: !force_cache && settings.ignore_cookie_for_path(path),
            vcl_cookie_lookup: false,
        }
    }

    pub(super) fn with_vcl_cookie_lookup(mut self, allowed: bool) -> Self {
        if let Self::Enabled {
            vcl_cookie_lookup, ..
        } = &mut self
        {
            *vcl_cookie_lookup = allowed;
        }
        self
    }

    pub(super) fn vcl_cookie_lookup(self) -> bool {
        matches!(
            self,
            Self::Enabled {
                vcl_cookie_lookup: true,
                ..
            }
        )
    }

    pub(super) fn force_cache(self) -> bool {
        matches!(
            self,
            Self::Enabled {
                force_cache: true,
                ..
            }
        )
    }

    pub(super) fn ignore_cookie(self) -> bool {
        matches!(
            self,
            Self::Enabled {
                ignore_cookie: true,
                ..
            }
        )
    }

    pub(super) fn vary_cookie(self) -> bool {
        self.force_cache() || self.vcl_cookie_lookup()
    }
    pub(super) fn partition_credentials(self, headers: &HeaderMap, variant: &mut String) {
        use sha2::{Digest, Sha256};
        if !self.vary_cookie() {
            return;
        }
        let mut digest = Sha256::new();
        digest.update(b"rustproxy-credential-partition-v1");
        digest.update([u8::from(self.force_cache())]);
        digest.update((variant.len() as u64).to_be_bytes());
        digest.update(variant.as_bytes());
        for name in ["cookie", "authorization"] {
            if name == "authorization" && !self.force_cache() {
                continue;
            }
            digest.update((name.len() as u64).to_be_bytes());
            digest.update(name.as_bytes());
            let values = headers.get_all(name);
            digest.update((values.iter().count() as u64).to_be_bytes());
            for value in values.iter() {
                digest.update((value.as_bytes().len() as u64).to_be_bytes());
                digest.update(value.as_bytes());
            }
        }
        *variant = format!(
            "credential-v1:{}",
            crate::hex::encode_lower(&digest.finalize())
        );
    }

    pub(super) fn request_policy(
        self,
        method: &Method,
        headers: &HeaderMap,
        body_empty: bool,
        path: &str,
        has_query: bool,
        settings: &Settings,
    ) -> RequestPolicy {
        match self {
            Self::Disabled(reason) => RequestPolicy::Bypass(reason),
            Self::Enabled {
                force_cache: true, ..
            } => crate::cache::forced_request_policy(method, headers, body_empty),
            Self::Enabled {
                vcl_cookie_lookup, ..
            } => crate::cache::request_policy_with_vcl_cookie(
                method,
                headers,
                body_empty,
                path,
                has_query,
                settings,
                vcl_cookie_lookup,
            ),
        }
    }
}

/// VCL-compatible cookie lookup partitions the cache by the Cookie left after rules and adds
/// `Vary: Cookie`. A static asset whose request carries no Cookie after the rules (the client sent
/// none or a rule removed it) has nothing to partition: it uses the ordinary static path instead,
/// so `static_ignore_vary_cookie` applies and browsers/CDNs do not key the asset on cookies.
pub(super) fn vcl_cookie_lookup_allowed(
    rule_lookup: bool,
    settings: &Settings,
    path: &str,
    headers: &HeaderMap,
) -> bool {
    rule_lookup
        && settings.varnish_compatible
        && !(settings.ignore_cookie_for_path(path) && !headers.contains_key(http::header::COOKIE))
}

pub(super) fn require_credential_vary(headers: &mut HeaderMap, cookie: bool, authorization: bool) {
    for (needed, name) in [(cookie, "cookie"), (authorization, "authorization")] {
        if needed && !crate::cache::varies_on(headers, name) {
            headers.append(http::header::VARY, http::HeaderValue::from_static(name));
        }
    }
}

pub(super) fn combine_policy(
    original: RequestPolicy,
    rewritten: impl FnOnce() -> RequestPolicy,
) -> RequestPolicy {
    if matches!(original, RequestPolicy::Bypass(_)) {
        return original;
    }
    match (original, rewritten()) {
        (_, RequestPolicy::Bypass(reason)) => RequestPolicy::Bypass(reason),
        (RequestPolicy::Revalidate(reason), _) => RequestPolicy::Revalidate(reason),
        (_, RequestPolicy::Revalidate(reason)) => RequestPolicy::Revalidate(reason),
        _ => RequestPolicy::Use,
    }
}

pub(super) fn range_selection(
    cache_eligible: bool,
    method: &Method,
    headers: &HeaderMap,
) -> crate::cache::RangeSelection {
    if cache_eligible {
        crate::cache::request_range(method, headers)
    } else if headers.contains_key(::http::header::RANGE) {
        crate::cache::RangeSelection::Unsupported
    } else {
        crate::cache::RangeSelection::None
    }
}

#[cfg(test)]
mod credential_tests;
#[cfg(test)]
mod tests;
