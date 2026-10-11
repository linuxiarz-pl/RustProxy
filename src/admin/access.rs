#[derive(Clone, Debug)]
struct CertificateApiAccess {
    grant: crate::db::CertificateApiGrant,
}

fn valid_certificate_api_token(value: &str) -> bool {
    (32..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'))
}

fn valid_certificate_api_key_id(value: &str) -> bool {
    (3..=64).contains(&value.len()) && crate::config::valid_id(value)
}

fn certificate_api_credentials(headers: &HeaderMap) -> Result<Option<(String, String)>, ()> {
    let authorization_present = headers.contains_key(AUTHORIZATION);
    let key_present = headers.contains_key(CERTIFICATE_API_KEY_HEADER);
    if !authorization_present && !key_present {
        return Ok(None);
    }
    if !authorization_present || !key_present {
        return Err(());
    }
    let authorization = single_header(headers, AUTHORIZATION.as_str()).ok_or(())?;
    let token = authorization.strip_prefix("Bearer ").ok_or(())?;
    if !valid_certificate_api_token(token) {
        return Err(());
    }
    let key_id = single_header(headers, CERTIFICATE_API_KEY_HEADER).ok_or(())?;
    if !valid_certificate_api_key_id(key_id) {
        return Err(());
    }
    Ok(Some((key_id.to_owned(), token.to_owned())))
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        None
    } else {
        Some(value)
    }
}
fn unauthorized(request: &Request) -> Response {
    // Only top-level documentation navigation gets a fixed, same-origin login
    // redirect. API/spec/assets ALWAYS return a small 401, never a login HTML body.
    if (request.method() == Method::GET || request.method() == Method::HEAD)
        && matches!(request.uri().path(), "/docs" | "/docs/")
    {
        axum::response::Redirect::to("/?next=docs").into_response()
    } else {
        reject(StatusCode::UNAUTHORIZED, "auth.required")
    }
}
fn admin_request_authority(request: &Request, tls: bool) -> Result<String, ()> {
    let mut host_values = request.headers().get_all(HOST).iter();
    let header_host = match (host_values.next(), host_values.next()) {
        (None, None) => None,
        (Some(value), None) => Some(value.to_str().map_err(|_| ())?),
        (None, Some(_)) | (Some(_), Some(_)) => return Err(()),
    };

    if matches!(request.version(), Version::HTTP_2 | Version::HTTP_3) {
        // Hyper exposes :authority through the request URI for H2/H3. Browsers do
        // not have to send a legacy Host field, so requiring one here rejects
        // perfectly valid administration requests negotiated over ALPN h2.
        let authority = request.uri().authority().ok_or(())?.as_str();
        if let Some(scheme) = request.uri().scheme_str() {
            if scheme != if tls { "https" } else { "http" } {
                return Err(());
            }
        }
        if let Some(host) = header_host {
            if !host.eq_ignore_ascii_case(authority) {
                return Err(());
            }
        }
        if authority.contains('@') {
            return Err(());
        }
        HeaderValue::from_str(authority).map_err(|_| ())?;
        return Ok(authority.to_owned());
    }

    // The administration listener is an origin server, never a forward proxy.
    // HTTP/1.x therefore keeps the existing exact single-Host requirement and
    // rejects absolute-form targets.
    if request.uri().scheme().is_some() || request.uri().authority().is_some() {
        return Err(());
    }
    let authority = header_host.ok_or(())?;
    if authority.contains('@') {
        return Err(());
    }
    HeaderValue::from_str(authority).map_err(|_| ())?;
    Ok(authority.to_owned())
}

fn admin_host_allowed(
    raw_host: &str,
    configured_addr: std::net::SocketAddr,
    tls: bool,
    allowed_hosts: &[String],
) -> bool {
    raw_host
        .parse::<http::uri::Authority>()
        .ok()
        .is_some_and(|a| {
            let host = a.host().trim_start_matches('[').trim_end_matches(']');
            let configured = configured_addr.ip();
            let dns_without_allowlist = tls
                && allowed_hosts.is_empty()
                && host.parse::<IpAddr>().is_err()
                && crate::config::normalize_host(host).is_ok();
            let direct_host = (host.eq_ignore_ascii_case("localhost")
                && (configured.is_loopback() || configured.is_unspecified()))
                || (!configured.is_unspecified() && host == configured.to_string())
                || (configured.is_unspecified()
                    && host
                        .parse::<IpAddr>()
                        .ok()
                        .is_some_and(|ip| !ip.is_unspecified()));
            let explicit_allowed = allowed_hosts
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(host));
            let port = a.port_u16().unwrap_or(if tls { 443 } else { 80 });

            !a.as_str().contains('@')
                && ((direct_host && port == configured_addr.port())
                    // An explicit DNS allow-list describes the browser-facing
                    // authority. A reverse proxy is therefore free to terminate
                    // on 80/443 (or another external port) while forwarding to
                    // the private administration socket on its configured port.
                    || explicit_allowed
                    // Preserve the historical direct-TLS convenience when no
                    // strict DNS allow-list exists; unlike the explicit list it
                    // remains bound to the actual administration listener port.
                    || (dns_without_allowlist && port == configured_addr.port()))
        })
}

#[derive(Debug, Clone, Copy)]
struct AdminOrigin {
    secure: bool,
}

fn default_origin_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

fn authority_matches_origin(actual: &http::uri::Authority, expected: &str, scheme: &str) -> bool {
    let Ok(expected) = expected.parse::<http::uri::Authority>() else {
        return false;
    };
    let Some(default_port) = default_origin_port(scheme) else {
        return false;
    };
    actual.host().eq_ignore_ascii_case(expected.host())
        && actual.port_u16().unwrap_or(default_port) == expected.port_u16().unwrap_or(default_port)
}

fn admin_origin_matches(value: &str, scheme: &str, authority: &str) -> bool {
    let Ok(origin) = value.parse::<http::Uri>() else {
        return false;
    };
    if origin.scheme_str() != Some(scheme)
        || origin.query().is_some()
        || !matches!(origin.path(), "" | "/")
    {
        return false;
    }
    origin
        .authority()
        .is_some_and(|actual| authority_matches_origin(actual, authority, scheme))
}

fn trusted_admin_proxy(state: &App, peer: Option<PeerAddr>) -> bool {
    let Some(peer) = peer else {
        return false;
    };
    let ip = peer.0.ip();
    ip.is_loopback() || state.config.load().forwarding.trusted(ip)
}

fn trusted_admin_forwarded_proto(state: &App, peer: Option<PeerAddr>) -> bool {
    let Some(peer) = peer else {
        return false;
    };
    let ip = peer.0.ip();
    ip.is_loopback() || state.config.load().forwarding.trusted_forwarded_proto(ip)
}

fn external_admin_authority(
    state: &App,
    headers: &HeaderMap,
    peer: Option<PeerAddr>,
    raw_host: &str,
    secure: bool,
) -> Result<String, ()> {
    if trusted_admin_proxy(state, peer) && headers.contains_key("x-forwarded-host") {
        let forwarded = single_header(headers, "x-forwarded-host").ok_or(())?;
        if admin_host_allowed(
            forwarded,
            state.policy.admin_addr,
            secure,
            &state.active_administration.allowed_hosts,
        ) {
            return Ok(forwarded.to_owned());
        }
        return Err(());
    }
    if admin_host_allowed(
        raw_host,
        state.policy.admin_addr,
        secure,
        &state.active_administration.allowed_hosts,
    ) {
        Ok(raw_host.to_owned())
    } else {
        Err(())
    }
}

// In pinned-origin mode accept only bounded, consistent proxy-hop metadata:
// the first hop must report browser HTTPS, later internal hops may use HTTP.
// We still do NOT pick a trusted scheme from these values; the explicit pin
// defines the panel origin. A clear public HTTP or unknown value fails closed.
fn pinned_admin_proto_compatible(headers: &HeaderMap) -> bool {
    let mut hops = 0;
    for value in headers.get_all("x-forwarded-proto").iter() {
        let Ok(value) = value.to_str() else { return false; };
        for part in value.split(',') {
            hops += 1;
            if hops > 8 { return false; }
            let scheme = part.trim();
            if (hops == 1 && scheme != "https")
                || !matches!(scheme, "http" | "https")
            {
                return false;
            }
        }
    }
    true
}

/// A configured panel URL is authoritative only for an explicitly trusted
/// direct reverse-proxy peer. In this mode X-Forwarded-Proto is deliberately
/// ignored: conflicting hop values such as "https, http" are not evidence of
/// the browser scheme. The public URL comes from administrator configuration,
/// not from a user-controlled header.
fn configured_admin_public_authority(
    state: &App,
    headers: &HeaderMap,
    peer: Option<PeerAddr>,
    raw_host: &str,
    transport: Transport,
) -> Result<Option<String>, ()> {
    let Some(origin) = state.active_administration.public_origin.as_deref() else {
        return Ok(None);
    };
    if !trusted_admin_proxy(state, peer) {
        // Never apply the pin to arbitrary direct/untrusted connections.
        return Ok(None);
    }
    if !admin_host_allowed(
        raw_host,
        state.policy.admin_addr,
        transport.tls,
        &state.active_administration.allowed_hosts,
    ) {
        return Err(());
    }
    let authority = origin.strip_prefix("https://").ok_or(())?;
    if !pinned_admin_proto_compatible(headers) {
        return Err(());
    }
    if headers.contains_key("x-forwarded-host") {
        let forwarded = single_header(headers, "x-forwarded-host").ok_or(())?;
        if forwarded.contains('@') {
            return Err(());
        }
        let candidate = forwarded.parse::<http::uri::Authority>().map_err(|_| ())?;
        if !authority_matches_origin(&candidate, authority, "https") {
            return Err(());
        }
    }
    Ok(Some(authority.to_owned()))
}

fn external_admin_scheme(
    state: &App,
    headers: &HeaderMap,
    peer: Option<PeerAddr>,
    transport: Transport,
) -> Result<&'static str, ()> {
    if transport.tls {
        return Ok("https");
    }
    if !trusted_admin_forwarded_proto(state, peer) || !headers.contains_key("x-forwarded-proto") {
        return Ok("http");
    }
    match single_header(headers, "x-forwarded-proto") {
        Some("https") => Ok("https"),
        Some("http") => Ok("http"),
        _ => Err(()),
    }
}

/// Plain HTTP requests accepted on an HTTPS administration socket are redirected
/// to the same authority/path. The TLS server only selects this router after it
/// has positively identified a non-TLS first byte, so admin content is never
/// served over this path.
pub fn https_redirect_router() -> Router {
    Router::new().fallback(|request: Request| async move {
        let raw_host = request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        let authority = raw_host.parse::<http::uri::Authority>();
        if request.headers().get_all(HOST).iter().count() != 1
            || authority.as_ref().is_err()
            || raw_host.contains('@')
        {
            return reject(StatusCode::BAD_REQUEST, "auth.invalid_host");
        }
        let path = request
            .uri()
            .path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/");
        let location = format!("https://{raw_host}{path}");
        match HeaderValue::from_str(&location) {
            Ok(location) => {
                let mut response = StatusCode::PERMANENT_REDIRECT.into_response();
                response
                    .headers_mut()
                    .insert(http::header::LOCATION, location);
                response.headers_mut().insert(
                    http::header::CACHE_CONTROL,
                    HeaderValue::from_static("no-store"),
                );
                response
            }
            Err(_) => reject(StatusCode::BAD_REQUEST, "auth.invalid_host"),
        }
    })
}
