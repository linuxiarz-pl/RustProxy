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
        let Ok(value) = crate::headers::header_value(&retained.join(", ")) else {
            return false;
        };
        candidate.insert(::http::header::VARY, value);
    }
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
    if !settings.caches_status(status)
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
    // Non-200 statuses are stored only with explicit freshness from the origin or a cache rule:
    // no fallback TTL, no `no-cache` override and no store-and-revalidate entries.
    let explicit_freshness = overrides.ttl.is_some()
        || (!forced
            && !override_no_cache
            && (control.contains_key("s-maxage")
                || control.contains_key("max-age")
                || headers.contains_key(::http::header::EXPIRES)));
    if status != StatusCode::OK && (!explicit_freshness || requires_revalidation) {
        return None;
    }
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
    // A TTL set by a cache rule / VCL `set beresp.ttl` is the object's remaining lifetime from
    // the moment it is stored, as in Varnish (VRT_l_beresp_ttl), Fastly, nginx
    // `proxy_cache_valid` and CDN edge TTLs: the upstream `Age` is added back below. Origin
    // freshness (s-maxage, max-age, Expires) and the fallback TTL keep RFC 9111 aging.
    let rule_ttl = overrides.ttl;
    let declared_ttl = if let Some(ttl) = rule_ttl {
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
    } else if control.contains_key("public")
        || (settings.varnish_compatible && settings.default_ttl_seconds > 0)
    {
        Some(settings.default_ttl_seconds)
    } else {
        None
    };
    let age = match headers.get(::http::header::AGE) {
        Some(v) => Some(v.to_str().ok()?.parse::<u64>().ok()?),
        None => None,
    };
    let apparent_age = now.duration_since(date).unwrap_or_default();
    let corrected_age_value =
        Duration::from_secs(age.unwrap_or(0)).saturating_add(response_delay);
    // RFC 9111 takes the larger of the Date-based apparent age and the Age header. A cache in
    // front of the origin (Varnish, CDN) may keep the origin's old Date while its Age shows the
    // real residence, so in Varnish-compatible mode an explicit Age is authoritative, as in
    // Varnish and CDN edges; Date is used only when the response carries no Age.
    let initial_age = match age {
        Some(_) if settings.varnish_compatible => corrected_age_value,
        _ => apparent_age.max(corrected_age_value),
    };

    let declared_ttl = match rule_ttl {
        Some(ttl) => Some(ttl.saturating_add(initial_age.as_secs())),
        None => declared_ttl,
    };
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
