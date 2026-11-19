impl Plan {
    pub fn ttl(&self) -> u64 {
        self.ttl
    }
    pub fn grace(&self) -> u64 {
        self.stale_while_revalidate
    }
    pub fn remaining_ttl(&self) -> u64 {
        self.ttl.saturating_sub(self.initial_age.as_secs())
    }

    pub fn with_vary(mut self, name: &str) -> Self {
        if !self
            .vary
            .iter()
            .any(|value| value.eq_ignore_ascii_case(name))
        {
            self.vary.push(name.to_ascii_lowercase());
            self.vary.sort();
        }
        self
    }

    pub fn without_vary(mut self, name: &str) -> Self {
        self.vary.retain(|value| !value.eq_ignore_ascii_case(name));
        self
    }

    pub fn restrict(mut self, transformed: Self) -> Self {
        self.ttl = self.ttl.min(transformed.ttl);
        self.stale_while_revalidate = self
            .stale_while_revalidate
            .min(transformed.stale_while_revalidate);
        self.stale_if_error = self.stale_if_error.min(transformed.stale_if_error);
        self.must_revalidate |= transformed.must_revalidate;
        self.proxy_revalidate |= transformed.proxy_revalidate;
        self.requires_revalidation |= transformed.requires_revalidation;
        self.vary.extend(transformed.vary);
        self.vary.sort();
        self.vary.dedup();
        self.expected_length = transformed.expected_length;
        if transformed.received >= self.received {
            let carried = self
                .initial_age
                .saturating_add(transformed.received.duration_since(self.received));
            self.received = transformed.received;
            self.initial_age = carried.max(transformed.initial_age);
        } else {
            let carried = transformed
                .initial_age
                .saturating_add(self.received.duration_since(transformed.received));
            self.initial_age = self.initial_age.max(carried);
        }
        self
    }
}
/// For cookie-independent static files only: remove Cookie from the Vary schema
/// presented to both RustProxy and downstream caches. A backend's public cache
/// policy must be explicit; private/Set-Cookie/no-store responses are untouched.
/// The caller is responsible for applying this only to configured static paths.
pub fn normalize_static_cookie_vary(
    status: StatusCode,
    headers: &mut HeaderMap,
    settings: &Settings,
    response_delay: Duration,
    ignore_static_cookie: bool,
    overrides: &ResponseOverrides,
) -> bool {
    if !ignore_static_cookie
        || !settings.static_ignore_vary_cookie
        || !varies_on(headers, "cookie")
        || headers.contains_key(::http::header::SET_COOKIE)
    {
        return false;
    }
    let Some(control) = directives(headers) else {
        return false;
    };
    if !control.contains_key("public")
        || control.contains_key("private")
        || control.contains_key("no-store")
        || control.contains_key("must-understand")
        || (settings.varnish_compatible && surrogate_no_store(headers))
    {
        return false;
    }

    let mut retained = Vec::new();
    for field in headers.get_all(::http::header::VARY) {
        let Ok(text) = field.to_str() else { return false; };
        for part in text.split(',') {
            let name = part.trim();
            if name == "*" || name.parse::<http::HeaderName>().is_err() {
                return false;
            }
            if !name.eq_ignore_ascii_case("cookie") {
                retained.push(name);
            }
        }
    }
    let mut candidate = headers.clone();
    candidate.remove(::http::header::VARY);
    if !retained.is_empty() {
        let Ok(value) = HeaderValue::from_str(&retained.join(", ")) else {
            return false;
        };
        candidate.insert(::http::header::VARY, value);
    }
    // A response may have a storage plan with zero freshness (e.g. `public`
    // with no fallback TTL, or `max-age=0`). Such a response must retain the
    // origin's Vary: Cookie. The same applies when reuse needs revalidation.
    let Some(plan) = plan_with(status, &candidate, settings, response_delay, overrides) else {
        return false;
    };
    if plan.remaining_ttl() == 0 || plan.requires_revalidation {
        return false;
    }
    *headers = candidate;
    true
}

pub fn plan(
    status: StatusCode,
    headers: &HeaderMap,
    settings: &Settings,
    response_delay: Duration,
) -> Option<Plan> {
    plan_with(
        status,
        headers,
        settings,
        response_delay,
        &ResponseOverrides::NONE,
    )
}

pub fn plan_with(
    status: StatusCode,
    headers: &HeaderMap,
    settings: &Settings,
    response_delay: Duration,
    overrides: &ResponseOverrides,
) -> Option<Plan> {
    if overrides.no_store {
        return None;
    }
    let forced = overrides.ignore_cache_control;
    if ["age", "date", "expires", "content-length"]
        .iter()
        .any(|name| headers.get_all(*name).iter().count() > 1)
    {
        return None;
    }
    if status != StatusCode::OK
        || headers.contains_key(::http::header::SET_COOKIE)
        || headers.contains_key(::http::header::CONTENT_RANGE)
        || headers.contains_key(::http::header::TRAILER)
    {
        return None;
    }
    let bytes: usize = headers
        .iter()
        .map(|(k, v)| k.as_str().len() + v.as_bytes().len() + 32)
        .sum();
    if bytes > MAX_HEADER_BYTES {
        return None;
    }
    if headers
        .get(::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let v = v.trim_start().to_ascii_lowercase();
            v.starts_with("text/event-stream") || v.starts_with("application/grpc")
        })
    {
        return None;
    }
    let vary = vary_names(headers)?;
    let control = directives(headers)?;
    if !forced
        && ["no-store", "private", "must-understand"]
            .iter()
            .any(|name| control.contains_key(*name))
    {
        return None;
    }
    if !forced && settings.varnish_compatible && surrogate_no_store(headers) {
        return None;
    }
    // Explicit compatibility-mode fallback overrides origin no-cache even when
    // it does not contain public. Strict mode always follows RFC 9111.
    let override_no_cache = settings.varnish_compatible
        && control.contains_key("no-cache")
        && (settings.default_ttl_seconds > 0 || overrides.ttl.is_some_and(|ttl| ttl > 0));
    let requires_revalidation =
        !forced && control.contains_key("no-cache") && !override_no_cache;
    let must_revalidate = !forced && control.contains_key("must-revalidate");
    let proxy_revalidate = !forced && control.contains_key("proxy-revalidate");
    let parse_window = |name: &str| -> Option<u64> {
        match control.get(name) {
            None => Some(0),
            Some(Some(value)) => value.parse::<u64>().ok().map(|v| v.min(604_800)),
            Some(None) => None,
        }
    };
    let mut stale_while_revalidate = parse_window("stale-while-revalidate")?;
    let stale_if_error = parse_window("stale-if-error")?;
    if requires_revalidation
        && !headers.contains_key(::http::header::ETAG)
        && !headers.contains_key(::http::header::LAST_MODIFIED)
    {
        return None;
    }
    let now = SystemTime::now();
    let date = match headers.get(::http::header::DATE) {
        Some(v) => httpdate::parse_http_date(v.to_str().ok()?).ok()?,
        None => now,
    };
    let declared_ttl = if let Some(ttl) = overrides.ttl {
        Some(ttl)
    } else if forced {
        (settings.default_ttl_seconds > 0).then_some(settings.default_ttl_seconds)
    } else if override_no_cache {
        Some(settings.default_ttl_seconds)
    } else if let Some(value) = control.get("s-maxage").or_else(|| control.get("max-age")) {
        Some(value.as_ref()?.parse::<u64>().ok()?)
    } else if let Some(expires) = headers.get(::http::header::EXPIRES) {
        Some(
            httpdate::parse_http_date(expires.to_str().ok()?)
                .ok()?
                .duration_since(date)
                .ok()?
                .as_secs(),
        )
    } else if control.contains_key("public") {
        Some(settings.default_ttl_seconds)
    } else if settings.varnish_compatible && settings.default_ttl_seconds > 0 {
        // In compatibility mode a configured default TTL can also be used
        // for headerless, otherwise eligible 200s (Varnish default_ttl style).
        Some(settings.default_ttl_seconds)
    } else {
        None
    };
    let age = match headers.get(::http::header::AGE) {
        Some(v) => v.to_str().ok()?.parse::<u64>().ok()?,
        None => 0,
    };
    let apparent_age = now.duration_since(date).unwrap_or_default();
    let corrected_age_value = Duration::from_secs(age).saturating_add(response_delay);
    let initial_age = apparent_age.max(corrected_age_value);

    let ttl = match declared_ttl {
        Some(value) => value.min(
            initial_age
                .as_secs()
                .saturating_add(settings.max_ttl_seconds),
        ),
        None if requires_revalidation => 0,
        None => return None,
    };
    if settings.varnish_compatible
        && !control.contains_key("stale-while-revalidate")
        && !control.contains_key("no-cache")
        && initial_age.as_secs() < ttl
    {
        stale_while_revalidate = settings.varnish_grace_seconds;
    }
    if let Some(grace) = overrides.grace {
        stale_while_revalidate = grace;
    }
    if !requires_revalidation
        && initial_age.as_secs()
            >= retention_deadline(
                ttl,
                stale_while_revalidate,
                stale_if_error,
                has_validator(headers),
            )
    {
        return None;
    }
    let expected_length = match headers.get(::http::header::CONTENT_LENGTH) {
        Some(v) => Some(v.to_str().ok()?.parse::<usize>().ok()?),
        None => None,
    };
    if expected_length.is_some_and(|n| n > settings.max_object_bytes) {
        return None;
    }
    Some(Plan {
        received: Instant::now(),
        initial_age,
        ttl,
        stale_while_revalidate,
        stale_if_error,
        must_revalidate,
        proxy_revalidate,
        expected_length,
        requires_revalidation,
        vary,
    })
}
