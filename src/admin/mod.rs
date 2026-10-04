//! Local control plane. Never mounted on the public proxy listener.
mod documentation;
mod public;
use crate::{
    auth::{self, Session},
    config::Update,
    runtime::{ApiError, App},
    server::{PeerAddr, Transport},
};
use axum::{
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use http::{
    header::{AUTHORIZATION, HOST, ORIGIN, SET_COOKIE},
    HeaderMap, HeaderValue, Method, StatusCode, Version,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    net::IpAddr,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

pub fn router(state: Arc<App>) -> Router {
    let authentication = Router::new()
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/setup", post(setup))
        .route("/api/auth/login", post(login))
        .route("/api/auth/session", get(session))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/logout-all", post(logout_all))
        .route("/api/auth/password", post(password))
        .layer(DefaultBodyLimit::max(4096));
    Router::new()
        .merge(authentication)
        .route("/", get(public::index))
        .route("/overview", get(public::index))
        .route("/vhosts", get(public::index))
        .route("/web-server", get(public::index))
        .route("/docker-vhosts", get(public::index))
        .route("/redirects", get(public::index))
        .route("/404-hosts", get(public::index))
        .route("/streams", get(public::index))
        .route("/acl-profiles", get(public::index))
        .route("/configuration", get(public::index))
        .route("/tls", get(public::index))
        .route("/traffic", get(public::index))
        .route("/cache", get(public::index))
        .route("/transform", get(public::index))
        .route("/logging", get(public::index))
        .route("/settings", get(public::index))
        .route(
            "/assets/login.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/login.js"),
                )
            }),
        )
        .route(
            "/assets/login-langs.json",
            get(|| async {
                (
                    [("content-type", "application/json; charset=utf-8")],
                    include_str!(concat!(env!("OUT_DIR"), "/login-langs.json")),
                )
            }),
        )
        .route("/docs", get(documentation::index))
        .route("/docs/", get(documentation::index))
        .route("/docs/openapi.json", get(documentation::schema))
        .route("/docs/content.json", get(documentation::content))
        .route("/docs/init.js", get(documentation::script))
        .route("/docs/style.css", get(documentation::style))
        .route(
            "/docs/swagger-ui-bundle.js",
            get(|| async { documentation::asset("swagger-ui-bundle.js") }),
        )
        .route(
            "/docs/swagger-ui.css",
            get(|| async { documentation::asset("swagger-ui.css") }),
        )
        .route(
            "/docs/licenses.txt",
            get(|| async { documentation::asset("licenses.txt") }),
        )
        .route(
            "/assets/langs.json",
            get(|| async {
                (
                    [("content-type", "application/json; charset=utf-8")],
                    include_str!(concat!(env!("OUT_DIR"), "/langs.json")),
                )
            }),
        )
        .route(
            "/assets/app.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/app.js"),
                )
            }),
        )
        .route(
            "/assets/management.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/management.js"),
                )
            }),
        )
        .route(
            "/assets/integrations.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/integrations.js"),
                )
            }),
        )
        .route(
            "/assets/traffic-panel.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/traffic-panel.js"),
                )
            }),
        )
        .route(
            "/assets/cache-panel.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/cache-panel.js"),
                )
            }),
        )
        .route(
            "/assets/transform-panel.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/transform-panel.js"),
                )
            }),
        )
        .route(
            "/assets/settings.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/settings.js"),
                )
            }),
        )
        .route(
            "/assets/acme.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/acme.js"),
                )
            }),
        )
        .route(
            "/assets/vhosts.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/vhosts.js"),
                )
            }),
        )
        .route(
            "/assets/web-server.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/web-server.js"),
                )
            }),
        )
        .route(
            "/assets/docker.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/docker.js"),
                )
            }),
        )
        .route(
            "/assets/streams.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/streams.js"),
                )
            }),
        )
        .route(
            "/assets/redirects.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/redirects.js"),
                )
            }),
        )
        .route(
            "/assets/host404.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("web/host404.js"),
                )
            }),
        )
        .route(
            "/assets/style.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("web/style.css"),
                )
            }),
        )
        .route(
            "/favicon.svg",
            get(|| async {
                (
                    [("content-type", "image/svg+xml")],
                    include_str!("web/favicon.svg"),
                )
            }),
        )
        .route("/healthz", get(|| async { Json(json!({"status":"ok"})) }))
        .route("/api/status", get(status))
        .route("/api/backends", get(backend_status))
        .route("/api/docker", get(docker_status))
        .route("/api/docker/refresh", post(docker_refresh))
        .route("/api/certificates", get(certificate_inventory))
        .route(
            "/api/basic-auth/hash",
            post(basic_hash).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/acme", get(acme_status))
        .route(
            "/api/acme/renew",
            post(acme_renew).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/acme/issue",
            post(acme_issue).layer(DefaultBodyLimit::max(16384)),
        )
        .route(
            "/api/certificates/upload",
            post(certificate_upload).layer(DefaultBodyLimit::max(300 * 1024)),
        )
        .route(
            "/api/certificates/deploy",
            post(certificate_deploy).layer(DefaultBodyLimit::max(300 * 1024)),
        )
        .route(
            "/api/certificates/reload",
            post(certificate_reload).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/certificates/{certificate_id}/reload",
            post(certificate_reload_one).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/certificate-api",
            get(certificate_api_status)
                .put(certificate_api_rotate)
                .delete(certificate_api_revoke_all)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/certificate-api/{key_id}",
            delete(certificate_api_revoke).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/traffic", get(traffic_status))
        .route("/api/cache", get(cache_status))
        .route("/api/transform", get(transform_status))
        .route("/api/cache/purge", post(cache_purge))
        .route(
            "/api/cache/invalidate",
            post(cache_invalidate).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/cache/bans", get(cache_bans))
        .route("/api/cache/bans/{id}", delete(cache_ban_delete))
        .route("/api/tunnels", get(active_tunnels))
        .route(
            "/api/tunnels/{id}/kill",
            post(kill_tunnel).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/cache/cold/cleanup",
            post(cache_cold_cleanup).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/cache/cold/cleanup/{id}", get(cache_cold_cleanup_job))
        .route("/api/config", get(configuration).merge(put(update)))
        .route("/api/config/{section}", put(update_section))
        .route("/api/logs", get(logs))
        .route("/api/live-logs", get(live_logs_stream))
        .route("/api/preferences", get(preferences).put(update_preferences))
        .route("/api/audit", get(audit))
        .route("/api/events", get(events))
        .route("/metrics", get(metrics))
        .route("/api/metrics", get(metrics))
        .fallback(|| async { reject(StatusCode::NOT_FOUND, "not_found") })
        .layer(DefaultBodyLimit::max(
            crate::config::MAX_CONFIG_BYTES + 1024,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .layer(middleware::from_fn_with_state(state.clone(), observe_admin))
        .with_state(state)
}
// Separate from proxy exchanges: measure only time to admin response headers,
// including access denials. SSE stream lifetime is intentionally not included.
async fn observe_admin(State(state): State<Arc<App>>, request: Request, next: Next) -> Response {
    use std::sync::atomic::Ordering;
    state.metrics.admin_requests.fetch_add(1, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let class = (response.status().as_u16() as usize / 100).clamp(1, 5) - 1;
    state.metrics.admin_status[class].fetch_add(1, Ordering::Relaxed);
    state.metrics.admin_header_duration_us.fetch_add(
        started.elapsed().as_micros().min(u64::MAX as u128) as u64,
        Ordering::Relaxed,
    );
    state
        .metrics
        .admin_response_headers
        .fetch_add(1, Ordering::Relaxed);
    response
}
fn reject(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error":message}))).into_response()
}
fn secure(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(
        "cache-control",
        HeaderValue::from_static("private, no-store, no-cache"),
    );
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("content-security-policy", HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"));
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    // Do not let downstream middleware add implementation/version fingerprints.
    h.remove("server");
    h.remove("x-powered-by");
    response
}
// This is a method-and-path allowlist, NOT a path prefix. Everything else,
// including unknown routes, schema, metrics, assets and method mismatches,
// requires an active administrator session before extractors read a body.
fn panel_document_path(path: &str) -> bool {
    matches!(
        path,
        "/" | "/overview"
            | "/vhosts"
            | "/web-server"
            | "/docker-vhosts"
            | "/redirects"
            | "/404-hosts"
            | "/streams"
            | "/acl-profiles"
            | "/configuration"
            | "/tls"
            | "/traffic"
            | "/cache"
            | "/transform"
            | "/logging"
            | "/settings"
    )
}
fn anonymous_allowed(method: &Method, path: &str) -> bool {
    if method == Method::GET || method == Method::HEAD {
        panel_document_path(path)
            || matches!(
                path,
                "/assets/login.js"
                    | "/assets/login-langs.json"
                    | "/assets/style.css"
                    | "/favicon.svg"
                    | "/healthz"
                    | "/api/auth/status"
            )
    } else {
        method == Method::POST && matches!(path, "/api/auth/setup" | "/api/auth/login")
    }
}

const CERTIFICATE_API_KEY_HEADER: &str = "x-rustproxy-certificate-key";

fn certificate_api_operation(method: &Method, path: &str) -> bool {
    if method != Method::POST {
        return false;
    }
    matches!(path, "/api/certificates/deploy" | "/api/certificates/reload")
        || path
            .strip_prefix("/api/certificates/")
            .and_then(|tail| tail.strip_suffix("/reload"))
            .is_some_and(crate::config::valid_id)
}

fn valid_certificate_api_token(value: &str) -> bool {
    (32..=128).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
        })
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

async fn guard(State(state): State<Arc<App>>, mut request: Request, next: Next) -> Response {
    let transport = request
        .extensions()
        .get::<Transport>()
        .copied()
        .unwrap_or_default();
    let peer = request.extensions().get::<PeerAddr>().copied();
    let raw_host = match admin_request_authority(&request, transport.tls) {
        Ok(value) => value,
        Err(()) => return secure(reject(StatusCode::FORBIDDEN, "auth.invalid_host")),
    };
    let headers = request.headers();
    let scheme = match external_admin_scheme(&state, headers, peer, transport) {
        Ok(value) => value,
        Err(()) => return secure(reject(StatusCode::FORBIDDEN, "auth.invalid_origin")),
    };
    let external_authority =
        match external_admin_authority(&state, headers, peer, &raw_host, scheme == "https") {
            Ok(value) => value,
            Err(()) => return secure(reject(StatusCode::FORBIDDEN, "auth.invalid_host")),
        };
    if headers.get_all(ORIGIN).iter().count() > 1
        || headers.get(ORIGIN).is_some_and(|h| {
            h.to_str()
                .ok()
                .is_none_or(|origin| !admin_origin_matches(origin, scheme, &external_authority))
        })
    {
        return secure(reject(StatusCode::FORBIDDEN, "auth.invalid_origin"));
    }
    if headers
        .get("sec-fetch-site")
        .is_some_and(|h| h == "cross-site")
    {
        return secure(reject(StatusCode::FORBIDDEN, "auth.invalid_origin"));
    }
    let path = request.uri().path().to_owned();
    let public = anonymous_allowed(request.method(), &path);
    let unsafe_method = request.method() != Method::GET
        && request.method() != Method::HEAD
        && request.method() != Method::OPTIONS;
    let secret = auth::cookie_secret(headers);
    let certificate_api_session = if certificate_api_operation(request.method(), &path) {
        match certificate_api_credentials(headers) {
            Ok(None) => None,
            Ok(Some((key_id, token))) => {
                if peer.is_some_and(|peer| !peer.0.ip().is_loopback()) && scheme != "https" {
                    return secure(reject(StatusCode::FORBIDDEN, "certificate_api.https_required"));
                }
                let token_hash = auth::secret_hash(&token);
                match state
                    .store
                    .verify_certificate_api_credential(&key_id, &token_hash)
                    .await
                {
                    Ok(true) => Some(Session {
                        token_hash,
                        csrf: String::new(),
                        username: format!("certificate-api:{key_id}"),
                        expires_at: auth::now().saturating_add(60),
                        generation: 0,
                    }),
                    Ok(false) => {
                        return secure(reject(
                            StatusCode::UNAUTHORIZED,
                            "certificate_api.invalid_token",
                        ))
                    }
                    Err(error) => return secure(auth::internal(error).into_response()),
                }
            }
            Err(()) => {
                return secure(reject(
                    StatusCode::UNAUTHORIZED,
                    "certificate_api.invalid_token",
                ))
            }
        }
    } else {
        None
    };
    let external_certificate_api = certificate_api_session.is_some();
    let session_seconds = state
        .config
        .load()
        .envelope
        .config
        .administration
        .session_seconds();
    // Panel document routes optionally authenticate so a direct refresh can choose
    // the application shell when the browser still has a valid cookie. Public static
    // login resources and capability discovery never load operational state.
    let session = if certificate_api_session.is_some() {
        certificate_api_session
    } else if !public || panel_document_path(&path) {
        match secret.as_deref() {
            Some(secret) => match state
                .store
                .session_at_with_browser_lifetime(secret, auth::now(), session_seconds)
                .await
            {
                Ok(value) => value,
                Err(error) => return secure(auth::internal(error).into_response()),
            },
            None => None,
        }
    } else {
        None
    };
    if !public && session.is_none() {
        return secure(unauthorized(&request));
    }
    if unsafe_method && !external_certificate_api {
        if single_header(headers, "origin")
            .is_none_or(|origin| !admin_origin_matches(origin, scheme, &external_authority))
            || single_header(headers, "x-rustproxy-request") != Some("1")
        {
            return secure(reject(StatusCode::FORBIDDEN, "auth.csrf"));
        }
        if !public
            && !session.as_ref().is_some_and(|session| {
                single_header(headers, "x-csrf-token")
                    .is_some_and(|provided| auth::equal_secret(provided, &session.csrf))
            })
        {
            return secure(reject(StatusCode::FORBIDDEN, "auth.csrf"));
        }
    }
    if let Some(session) = session.clone() {
        request.extensions_mut().insert(session);
    }
    let admin_origin = AdminOrigin {
        secure: scheme == "https",
    };
    request.extensions_mut().insert(admin_origin);
    request.extensions_mut().insert(transport);
    let mut response = secure(next.run(request).await);
    let refresh_session_cookie = !matches!(
        path.as_str(),
        "/api/auth/logout" | "/api/auth/logout-all" | "/api/auth/password"
    );
    if refresh_session_cookie {
        if let (Some(secret), Some(session)) = (secret.as_deref(), session.as_ref()) {
            let remaining = session.expires_at.saturating_sub(auth::now());
            if remaining > 0 {
                if let Ok(cookie) = HeaderValue::from_str(&auth::session_cookie(
                    secret,
                    admin_origin.secure,
                    remaining,
                )) {
                    response.headers_mut().append(SET_COOKIE, cookie);
                }
            }
        }
    }
    if matches!(path.as_str(), "/docs" | "/docs/") && response.status().is_success() {
        // Swagger UI sets inline layout styles. This exception is limited to the
        // authenticated documentation document; scripts remain self-only/no-eval.
        response.headers_mut().insert("content-security-policy", HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; font-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"));
    }
    response
}
async fn auth_status(State(state): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    // The one bit needed to render first-account setup; no version, paths, names,
    // listeners, provider state, metrics or configuration before authentication.
    Ok(Json(
        json!({"setup_required":state.store.admin_record().await.map_err(auth::internal)?.is_none()}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    token: String,
    username: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    username: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChange {
    current_password: String,
    new_password: String,
}
async fn setup(
    State(state): State<Arc<App>>,
    input: Result<Json<Setup>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(input) = input.map_err(public::invalid_json)?;
    state
        .auth
        .setup(&input.token, &input.username, input.password)
        .await?;
    Ok(Json(json!({"initialized":true})))
}
fn session_payload(session: &Session, session_seconds: i64) -> Value {
    json!({"username":session.username, "csrf_token":session.csrf, "expires_at":session.expires_at,
        "idle_timeout_seconds":session_seconds, "session_lifetime_seconds":session_seconds})
}
async fn login(
    State(state): State<Arc<App>>,
    Extension(origin): Extension<AdminOrigin>,
    headers: HeaderMap,
    input: Result<Json<Login>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(input) = input.map_err(public::invalid_json)?;
    let previous = auth::cookie_secret(&headers);
    let session_seconds = state
        .config
        .load()
        .envelope
        .config
        .administration
        .session_seconds();
    let issued = state
        .auth
        .login(
            &input.username,
            input.password,
            previous.as_deref(),
            session_seconds,
        )
        .await?;
    let mut response = Json(session_payload(&issued.session, session_seconds)).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        auth::session_cookie(&issued.secret, origin.secure, session_seconds)
            .parse()
            .map_err(auth::internal)?,
    );
    Ok(response)
}
async fn session(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Json<Value> {
    let session_seconds = state
        .config
        .load()
        .envelope
        .config
        .administration
        .session_seconds();
    Json(session_payload(&session, session_seconds))
}

const LIVE_LOG_COLUMNS: &[&str] = &[
    "time",
    "request",
    "host",
    "source_ip",
    "vhost",
    "backend",
    "status",
    "duration",
    "cache",
    "outcome",
    "transport",
    "websocket",
    "upstream_error",
];

fn default_admin_theme() -> String {
    "dark".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminPreferences {
    live_log_columns: Vec<String>,
    #[serde(default = "default_admin_theme")]
    theme: String,
}

impl Default for AdminPreferences {
    fn default() -> Self {
        Self {
            live_log_columns: LIVE_LOG_COLUMNS
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            theme: default_admin_theme(),
        }
    }
}

fn validate_admin_preferences(preferences: &AdminPreferences) -> Result<(), ApiError> {
    if preferences.live_log_columns.is_empty()
        || preferences.live_log_columns.len() > LIVE_LOG_COLUMNS.len()
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "at least one live-log column must be visible".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for column in &preferences.live_log_columns {
        if !LIVE_LOG_COLUMNS.contains(&column.as_str()) || !seen.insert(column.as_str()) {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid live-log column preference".into(),
            ));
        }
    }
    if !matches!(preferences.theme.as_str(), "dark" | "light") {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid administration theme preference".into(),
        ));
    }
    Ok(())
}

async fn preferences(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Result<Json<AdminPreferences>, ApiError> {
    let stored = state
        .store
        .admin_preferences(&session.username)
        .await
        .map_err(auth::internal)?;
    let preferences = match stored {
        Some(document) => match serde_json::from_str::<AdminPreferences>(&document) {
            Ok(preferences) if validate_admin_preferences(&preferences).is_ok() => preferences,
            Ok(_) | Err(_) => {
                tracing::warn!(user = %session.username, "invalid admin view preferences ignored");
                AdminPreferences::default()
            }
        },
        None => AdminPreferences::default(),
    };
    Ok(Json(preferences))
}

async fn update_preferences(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    input: Result<Json<AdminPreferences>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<AdminPreferences>, ApiError> {
    let Json(preferences) = input.map_err(public::invalid_json)?;
    validate_admin_preferences(&preferences)?;
    let document = serde_json::to_string(&preferences).map_err(auth::internal)?;
    if !state
        .store
        .save_admin_preferences(&session.username, &document)
        .await
        .map_err(auth::internal)?
    {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "auth.invalid_credentials".into(),
        ));
    }
    Ok(Json(preferences))
}
fn logged_out(secure_cookie: bool) -> Response {
    let mut response = Json(json!({"logged_out":true})).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&auth::expired_cookie(secure_cookie))
            .expect("static cookie attributes"),
    );
    response
}
async fn logout(
    State(state): State<Arc<App>>,
    Extension(origin): Extension<AdminOrigin>,
    Extension(session): Extension<Session>,
) -> Result<Response, ApiError> {
    state
        .store
        .end_session(&session)
        .await
        .map_err(auth::internal)?;
    Ok(logged_out(origin.secure))
}
async fn logout_all(
    State(state): State<Arc<App>>,
    Extension(origin): Extension<AdminOrigin>,
    Extension(session): Extension<Session>,
) -> Result<Response, ApiError> {
    state
        .store
        .revoke_all_sessions(&session.username)
        .await
        .map_err(auth::internal)?;
    Ok(logged_out(origin.secure))
}
async fn password(
    State(state): State<Arc<App>>,
    Extension(origin): Extension<AdminOrigin>,
    Extension(session): Extension<Session>,
    Json(input): Json<PasswordChange>,
) -> Result<Response, ApiError> {
    state
        .auth
        .change_password(&session, input.current_password, input.new_password)
        .await?;
    Ok(logged_out(origin.secure))
}
fn status_payload(state: &App) -> Value {
    let snapshot = state.config.load_full();
    let listeners = json!({
        "default_http":state.startup_listeners.0.to_string(),
        "default_https":state.startup_listeners.1.map(|v| v.to_string()),
        "locked_http":state.startup_locks.http.map(|v| v.to_string()),
        "locked_https":state.startup_locks.https.map(|v| v.to_string()),
        "active_endpoints":state.active_listeners,
        "desired_endpoints":snapshot.listeners,
        "named_endpoints":snapshot.envelope.config.listeners.endpoints,
        "restart_required":snapshot.listeners != state.active_listeners
    });
    let mut features = serde_json::Map::new();
    for name in [
        "http1",
        "streaming",
        "hot_reload",
        "sqlite",
        "admin_accounts",
        "acl",
        "headers",
        "live_sse",
        "http2",
        "tls",
        "websocket",
        "dns_backends",
        "https_backends",
        "cache",
        "compression",
        "system_diagnostics",
        "language_packs",
        "vhosts",
        "redirect_hosts",
        "not_found_hosts",
        "ip_bindings",
        "backend_pools",
        "health_checks",
        "sticky_sessions",
        "security_headers",
        "http3",
        "tinyauth",
        "trusted_forwarding",
        "named_listeners",
        "stream_proxy",
        "certificate_library",
        "vhost_server_header",
        "diagnostic_header_controls",
        "cache_dashboard",
        "transform_dashboard",
        "cache_reasons",
        "acme_http01",
        "acme_cloudflare",
        "acme_ovh",
        "prometheus_exporter",
        "vhosts_only",
        "acme_rfc2136",
        "certificate_upload",
        "vhost_cache",
        "selective_purge",
        "custom_pages",
        "rate_limit",
        "country_access",
        "cloudflare_client_ip",
        "server_timing",
        "static_cookie_cache",
        "per_vhost_http3",
        "structured_log_sinks",
        "admin_https",
        "tls_policy",
        "cache_resident_age",
    ] {
        features.insert(name.into(), Value::Bool(true));
    }
    features.insert(
        "tls_enabled".into(),
        Value::Bool(state.active_listeners.iter().any(|l| l.tls)),
    );
    features.insert("docker".into(), Value::Bool(true));
    let mut payload = json!({"version":env!("CARGO_PKG_VERSION"), "project":"RustProxy", "mode":"standalone",
        "auth":"argon2id_cookie_session", "uptime_seconds":state.started.elapsed().as_secs(),
        "revision":snapshot.envelope.revision, "proxy_listen":state.policy.proxy_addr.to_string(),
        "admin_listen":state.policy.admin_addr.to_string(), "tls_listen":state.policy.tls_addr.map(|v| v.to_string()),
        "certificate_bindings":snapshot.envelope.config.tls.certificates.len(),
        "vhosts":snapshot.envelope.config.vhosts.len(),
        "redirect_hosts":snapshot.envelope.config.redirects.len(),
        "not_found_hosts":snapshot.envelope.config.not_found_hosts.len()});
    payload["listeners"] = listeners;
    let stream_metrics = state
        .active_streams
        .iter()
        .filter_map(|stream| {
            state
                .stream_metrics
                .get(&stream.id)
                .map(|metrics| (stream.id.clone(), metrics.view()))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    payload["streams"] = json!({
        "active": state.active_streams,
        "desired": snapshot.envelope.config.streams,
        "restart_required": snapshot.envelope.config.streams != state.active_streams,
        "metrics": stream_metrics
    });
    payload["prometheus"] = json!({"active": state.active_prometheus,
        "desired": snapshot.envelope.config.prometheus,
        "restart_required": snapshot.envelope.config.prometheus.restart_differs(&state.active_prometheus)});
    let mut desired_admin = snapshot.envelope.config.administration.clone();
    desired_admin.listen = Some(desired_admin.resolved_listen(state.policy.admin_addr));
    if let Some(id) = desired_admin.certificate_id.as_deref() {
        if let Some(certificate) = snapshot
            .envelope
            .config
            .tls
            .certificates
            .iter()
            .find(|certificate| certificate.id == id)
        {
            desired_admin
                .allowed_hosts
                .extend(certificate.hosts.clone());
            desired_admin.allowed_hosts.sort();
            desired_admin.allowed_hosts.dedup();
        }
    }
    let desired_admin_certificate_files = desired_admin
        .certificate_id
        .as_deref()
        .and_then(|id| {
            snapshot
                .envelope
                .config
                .tls
                .certificates
                .iter()
                .find(|certificate| certificate.id == id)
        })
        .map(|certificate| (certificate.cert_file.clone(), certificate.key_file.clone()));
    let administration_restart_required = desired_admin
        .restart_differs(&state.active_administration)
        || (state.active_administration.tls
            && snapshot.envelope.config.tls.policy != state.active_administration_tls_policy)
        || (state.active_administration.tls
            && desired_admin_certificate_files != state.active_administration_certificate_files);
    payload["administration"] = json!({
        "active": state.active_administration,
        "desired": desired_admin,
        "restart_required": administration_restart_required,
        "listen_locked": state.startup_locks.administration.is_some(),
        "locked_listen": state.startup_locks.administration.map(|value| value.to_string())
    });
    payload["features"] = Value::Object(features);
    let cache_view = state.cache.view();
    let transform_resources = crate::transform::resource_usage(&snapshot.envelope.config.transform);
    payload["cache"] = json!(&cache_view);
    payload["transform_resources"] = json!(&transform_resources);
    payload["geoip"] = json!(state.geoip.view());
    let system = state.diagnostics.view();
    let cache_ram_bytes = (cache_view.hot_allocated_bytes as u64)
        .saturating_add(cache_view.transient_bytes);
    let non_cache_rss_bytes = system
        .process_rss_bytes
        .map(|rss| rss.saturating_sub(cache_ram_bytes));
    payload["memory_accounting"] = json!({
        "process_rss_bytes": system.process_rss_bytes,
        "cache_hot_bytes": cache_view.hot_allocated_bytes,
        "cache_hot_limit_bytes": cache_view.hot_limit_bytes,
        "cache_transient_bytes": cache_view.transient_bytes,
        "cache_transient_limit_bytes": cache_view.transient_limit_bytes,
        "cache_total_bytes": cache_ram_bytes,
        "transform_reserved_bytes": transform_resources.memory_reserved_bytes,
        "transform_budget_bytes": transform_resources.memory_budget_bytes,
        "transform_inflight": transform_resources.inflight,
        "transform_max_inflight": transform_resources.max_inflight,
        "non_cache_rss_bytes": non_cache_rss_bytes,
        "non_cache_rss_includes_transform": true,
        "method": "rss_minus_accounted_cache; transform reservation is an overlapping estimate"
    });
    payload["runtime"] = json!({
        "platform": system.platform,
        "statistics_source": system.source,
        "data_directory": state.policy.data_dir.as_ref().map(|path| path.display().to_string()),
        "database_path": state.policy.data_dir.as_ref().map(|path| path.join("config.sqlite3").display().to_string())
    });
    payload["system"] = json!(system);
    payload["backend_pools"] = json!(snapshot.pools.iter().map(|p| p.view()).collect::<Vec<_>>());
    payload["vhost_metrics"] = json!(snapshot
        .vhost_metrics
        .iter()
        .map(|(id, metrics)| (id.clone(), metrics.view()))
        .collect::<std::collections::BTreeMap<_, _>>());
    let mut backend_pool_domains = std::collections::BTreeMap::new();
    for agent in &snapshot.envelope.config.docker_agents.agents {
        for assignment in agent
            .assignments
            .iter()
            .filter(|assignment| assignment.enabled)
        {
            if let Ok(hosts) = crate::docker::assignment_hosts(assignment, &agent.base_domain) {
                if let Some(host) = hosts.first() {
                    backend_pool_domains.insert(
                        crate::docker::generated_id(&agent.id, &assignment.service_key),
                        host.clone(),
                    );
                }
            }
        }
    }
    payload["backend_pool_domains"] = json!(backend_pool_domains);
    payload["backends"] = json!(snapshot
        .envelope
        .config
        .vhosts
        .iter()
        .map(|h| h.backends.len())
        .sum::<usize>());
    payload["routes"] = json!(snapshot
        .envelope
        .config
        .vhosts
        .iter()
        .map(|h| h.routes.len())
        .sum::<usize>());
    payload["enabled_routes"] = json!(snapshot
        .envelope
        .config
        .vhosts
        .iter()
        .filter(|h| h.enabled)
        .map(|h| h.routes.iter().filter(|r| r.enabled).count())
        .sum::<usize>());
    payload["metrics"] = json!(state.metrics.view());
    payload["transform_metrics"] = json!(state.transform_metrics.total());
    payload["logs_dropped"] = json!(state.logs.dropped.load(Ordering::Relaxed));
    payload["software_update"] = json!(state.software_update.snapshot());
    payload["logging"] = json!({
        "settings": &snapshot.envelope.config.logging,
        "sinks": state.logs.stats(),
        "error_file": crate::logging::error_log_stats(),
    });
    payload["tls"] = json!({
        "policy": &snapshot.envelope.config.tls.policy,
        "cipher_suites": crate::tls::cipher_suite_names(),
        "effective_cipher_suites": snapshot.envelope.config.tls.policy.effective_cipher_suites()
    });
    payload
}
async fn status(State(state): State<Arc<App>>) -> Json<Value> {
    Json(status_payload(&state))
}
async fn backend_status(State(state): State<Arc<App>>) -> Json<Value> {
    let snapshot = state.config.load_full();
    Json(
        json!({"pools":snapshot.pools.iter().map(|p| p.view()).collect::<Vec<_>>(),
        "active_frontends":state.active_listeners, "desired_frontends":snapshot.listeners}),
    )
}
fn docker_runtime_views(state: &Arc<App>) -> (Vec<Value>, Vec<Value>) {
    let snapshot = state.config.load_full();
    let mut routes = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for agent in &snapshot.envelope.config.docker_agents.agents {
        for assignment in &agent.assignments {
            let pool_id = crate::docker::generated_id(&agent.id, &assignment.service_key);
            ids.insert(pool_id.clone());
            routes.push(json!({"agent_id": &agent.id, "service_key": &assignment.service_key, "pool_id": pool_id}));
        }
    }
    let pools = snapshot
        .pools
        .iter()
        .filter(|pool| ids.contains(&pool.id))
        .map(|pool| pool.view())
        .collect();
    (pools, routes)
}
async fn docker_status(State(state): State<Arc<App>>) -> Json<Value> {
    let (pools, pool_routes) = docker_runtime_views(&state);
    Json(
        json!({"observations": state.docker.view().await, "pools": pools, "pool_routes": pool_routes}),
    )
}
async fn docker_refresh(State(state): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    let observations = state.refresh_docker().await?;
    let (pools, pool_routes) = docker_runtime_views(&state);
    Ok(Json(
        json!({"observations": observations, "pools": pools, "pool_routes": pool_routes}),
    ))
}
async fn certificate_inventory(State(state): State<Arc<App>>) -> Json<Value> {
    let snapshot = state.config.load_full();
    let config = &snapshot.envelope.config;
    let configured_certificates = config.tls.certificates.clone();
    let certificate_directory = state.policy.cert_dir.clone();
    // Inspect only public certificate files on a blocking worker; never read keys.
    // Live PEM coverage wins so in-place renewals are reflected immediately; stored
    // metadata is only a fallback when the public certificate file cannot be read.
    let inspected_metadata = tokio::task::spawn_blocking(move || {
        configured_certificates
            .into_iter()
            .filter_map(|cert| {
                certificate_directory.as_deref().and_then(|directory| {
                    crate::tls::certificate_metadata(directory, &cert.cert_file)
                        .ok()
                        .map(|metadata| (cert.id, metadata))
                })
            })
            .collect::<std::collections::HashMap<_, _>>()
    })
    .await
    .unwrap_or_default();
    let renewals = state.acme.renewal_view();
    let entries: Vec<_> = config.tls.certificates.iter().map(|cert| {
        let assigned: Vec<_> = config.vhosts.iter().filter(|v|v.certificate_id.as_deref()==Some(cert.id.as_str()))
            .map(|v|json!({"id":v.id,"hosts":v.frontend.hosts})).collect();
        let metadata = inspected_metadata.get(&cert.id);
        let covered_hosts = metadata.map(|value| value.covered_hosts.clone()).unwrap_or_else(|| cert.covered_hosts.clone());
        let renewal = renewals.get(&cert.id);
        json!({"id":cert.id,"hosts":cert.hosts,"covered_hosts":covered_hosts,"cert_file":cert.cert_file,"key_file":cert.key_file,
            "issuer":cert.issuer,"certificate_issuer":metadata.and_then(|value| value.issuer.clone()),
            "not_before":metadata.and_then(|value| value.not_before.clone()),"not_after":metadata.and_then(|value| value.not_after.clone()),
            "not_before_unix":metadata.and_then(|value| value.not_before_unix),"not_after_unix":metadata.and_then(|value| value.not_after_unix),
            "days_remaining":metadata.and_then(|value| value.days_remaining),"expiry_status":metadata.map(|value| value.expiry_status).unwrap_or("unknown"),
            "renewal":renewal,"renewal_status":renewal.map(|value| value.status.as_str()),
            "last_renewal_attempt":renewal.map(|value| value.last_checked).filter(|value| *value > 0),
            "last_renewal_error":renewal.filter(|value| value.status == "failed").map(|value| value.message.as_str()),
            "default":config.tls.default_certificate.as_deref()==Some(cert.id.as_str()),"assigned_vhosts":assigned})
    }).collect();
    Json(
        json!({"revision":snapshot.envelope.revision,"certificates":entries,"acme":true, "providers":["http01", "cloudflare", "ovh", "rfc2136"]}),
    )
}
async fn configuration(State(state): State<Arc<App>>) -> Json<crate::config::Envelope> {
    Json(state.config.load().envelope.clone())
}
async fn update(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<Update>,
) -> Result<Json<crate::config::Envelope>, ApiError> {
    state.update_as(input, session.username).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SectionUpdate {
    expected_revision: u64,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResponseSection {
    server_header: crate::settings::ServerHeader,
    diagnostic_headers: crate::settings::DiagnosticHeaders,
    compression: crate::compression::Settings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoggingSection {
    logging: crate::logging::Settings,
    error_log: crate::logging::ErrorLogSettings,
}

fn invalid_section(section: &str, error: serde_json::Error) -> ApiError {
    ApiError(
        StatusCode::BAD_REQUEST,
        format!("invalid {section} configuration: {error}"),
    )
}

async fn update_section(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(section): Path<String>,
    Json(input): Json<SectionUpdate>,
) -> Result<Json<crate::config::Envelope>, ApiError> {
    let current = state.config.load_full();
    if current.envelope.revision != input.expected_revision {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "configuration changed; reload before saving".into(),
        ));
    }
    let mut config = current.envelope.config.clone();
    let value = input.value;
    match section.as_str() {
        "listeners" => {
            config.listeners =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "docker-agents" => {
            config.docker_agents =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "http2" => {
            config.http2 =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "response" => {
            let part: ResponseSection =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?;
            config.server_header = part.server_header;
            config.diagnostic_headers = part.diagnostic_headers;
            config.compression = part.compression;
        }
        "pages" => {
            config.pages =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "cache" => {
            config.cache =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "transform" => {
            config.transform =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "logging" => {
            if value.get("logging").is_some() || value.get("error_log").is_some() {
                let part: LoggingSection =
                    serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?;
                config.logging = part.logging;
                config.error_log = part.error_log;
            } else {
                // Backward compatibility for clients that still send only the
                // historical access-logging object to /api/config/logging.
                config.logging =
                    serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?;
            }
        }
        "forwarding" => {
            config.forwarding =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "headers" => {
            config.headers =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "prometheus" => {
            config.prometheus =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "administration" => {
            config.administration =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "tls" => {
            config.tls = serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "vhosts" => {
            config.vhosts =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "web-services" => {
            config.web_services =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "redirects" => {
            config.redirects =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "not_found_hosts" => {
            config.not_found_hosts =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "streams" => {
            config.streams =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "acl-profiles" => {
            config.acl_profiles =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        "host-policies" => {
            config.host_policies =
                serde_json::from_value(value).map_err(|e| invalid_section(&section, e))?
        }
        _ => {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "unknown configuration section".into(),
            ))
        }
    }
    state
        .update_as(
            Update {
                expected_revision: input.expected_revision,
                config,
            },
            session.username,
        )
        .await
        .map(Json)
}
fn logs_payload(state: &App) -> Value {
    json!({
        "entries": state.logs.recent_limit(crate::logging::LIVE_WINDOW),
        "capacity": crate::logging::HISTORY_CAPACITY,
        "window": crate::logging::LIVE_WINDOW,
        "dropped": state.logs.dropped.load(Ordering::Relaxed)
    })
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LogFilter {
    vhost: Option<String>,
    q: Option<String>,
    status: Option<u16>,
    cache: Option<String>,
    limit: Option<usize>,
}
async fn logs(
    State(state): State<Arc<App>>,
    Query(filter): Query<LogFilter>,
) -> Result<Json<Value>, ApiError> {
    if filter.q.as_ref().is_some_and(|q| q.len() > 256)
        || filter
            .vhost
            .as_ref()
            .is_some_and(|v| !crate::config::valid_id(v))
        || filter
            .cache
            .as_ref()
            .is_some_and(|v| !matches!(v.as_str(), "HIT" | "MISS" | "BYPASS" | "-"))
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid log filter".into(),
        ));
    }
    let q = filter.q.unwrap_or_default().to_ascii_lowercase();
    let limit = filter
        .limit
        .unwrap_or(crate::logging::LIVE_WINDOW)
        .clamp(1, crate::logging::HISTORY_CAPACITY);
    let entries: Vec<_> = state
        .logs
        .recent()
        .into_iter()
        .filter(|e| {
            filter
                .vhost
                .as_ref()
                .is_none_or(|v| e.vhost.as_ref() == Some(v))
                && filter.status.is_none_or(|v| e.status == v)
                && filter.cache.as_ref().is_none_or(|v| e.cache == v.as_str())
                && (q.is_empty()
                    || format!(
                        "{} {} {} {}",
                        e.method,
                        e.host,
                        e.path,
                        e.backend.as_deref().unwrap_or("")
                    )
                    .to_ascii_lowercase()
                    .contains(&q))
        })
        .take(limit)
        .collect();
    Ok(Json(
        json!({
            "entries": entries,
            "capacity": crate::logging::HISTORY_CAPACITY,
            "window": crate::logging::LIVE_WINDOW,
            "dropped": state.logs.dropped.load(Ordering::Relaxed)
        }),
    ))
}

async fn live_logs_stream(
    State(state): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let secret = auth::cookie_secret(&headers)
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "auth.required".into()))?;
    let permit = state
        .viewer_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "events.too_many_viewers".into()))?;
    let receiver = state.logs.subscribe();
    let next_auth_check = tokio::time::Instant::now() + Duration::from_secs(10);
    let stream = futures_util::stream::unfold(
        (state, secret, permit, receiver, next_auth_check),
        |(state, secret, permit, mut receiver, mut next_auth_check)| async move {
            if tokio::time::Instant::now() >= next_auth_check {
                let session_seconds = state
                    .config
                    .load()
                    .envelope
                    .config
                    .administration
                    .session_seconds();
                match state
                    .store
                    .session_at_with_browser_lifetime(&secret, auth::now(), session_seconds)
                    .await
                {
                    Ok(Some(_)) => {
                        next_auth_check = tokio::time::Instant::now() + Duration::from_secs(10);
                    }
                    _ => return None,
                }
            }
            let event = tokio::select! {
                received = receiver.recv() => match received {
                    Ok(entry) => Event::default()
                        .event("log")
                        .data(serde_json::to_string(&entry).unwrap_or_else(|_| "{}".into())),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                        Event::default().event("gap").data(json!({"dropped": dropped}).to_string())
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                },
                _ = tokio::time::sleep_until(next_auth_check) => {
                    let session_seconds = state
                        .config
                        .load()
                        .envelope
                        .config
                        .administration
                        .session_seconds();
                    match state
                        .store
                        .session_at_with_browser_lifetime(&secret, auth::now(), session_seconds)
                        .await
                    {
                        Ok(Some(_)) => {
                            next_auth_check = tokio::time::Instant::now() + Duration::from_secs(10);
                            Event::default().event("heartbeat").data("{}")
                        }
                        _ => return None,
                    }
                }
            };
            Some((
                Ok::<Event, Infallible>(event),
                (state, secret, permit, receiver, next_auth_check),
            ))
        },
    );
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(5)))
        .into_response())
}

async fn audit(State(state): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"entries":state.store.recent_audit().await.map_err(auth::internal)?,"capacity":crate::db::AUDIT_CAPACITY}),
    ))
}
async fn metrics(State(state): State<Arc<App>>) -> Response {
    crate::prometheus::response(&state)
}
async fn events(State(state): State<Arc<App>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let secret = auth::cookie_secret(&headers)
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "auth.required".into()))?;
    let permit = state
        .viewer_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "events.too_many_viewers".into(),
            )
        })?;
    // One bounded snapshot, produced only when the consumer polls. No per-client queue.
    // Absolute expiry/revocation is rechecked on every snapshot; no immortal SSE sessions.
    let stream = futures_util::stream::unfold(
        (state, secret, permit, false),
        |(state, secret, permit, delayed)| async move {
            if delayed {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let session_seconds = state
                .config
                .load()
                .envelope
                .config
                .administration
                .session_seconds();
            match state
                .store
                .session_at_with_browser_lifetime(&secret, auth::now(), session_seconds)
                .await
            {
                Ok(Some(_)) => {}
                _ => return None,
            }
            let payload =
                json!({"status":status_payload(&state), "logs":logs_payload(&state)}).to_string();
            let event = Event::default().event("snapshot").data(payload);
            Some((
                Ok::<Event, Infallible>(event),
                (state, secret, permit, true),
            ))
        },
    );
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{self, Config, ValidationPolicy},
        db::Store,
    };
    use axum::body::Body;
    use http::Request;
    use tower::ServiceExt;
    async fn fixture() -> (Router, Store, tempfile::TempDir, String, String) {
        fixture_with_config(Config::default()).await
    }
    async fn fixture_with_config(
        config: Config,
    ) -> (Router, Store, tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let policy = ValidationPolicy {
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        };
        let store = Store::open(&dir.path().join("db"), &config).await.unwrap();
        store
            .initialize_admin("owner", "unused-test-hash", "test")
            .await
            .unwrap();
        let auth = auth::Auth::new(store.clone(), dir.path().to_path_buf())
            .await
            .unwrap();
        let issued = store
            .create_session(1, "browser", None)
            .await
            .unwrap()
            .unwrap();
        let snapshot = config::compile(config, 0, &policy).unwrap();
        let state = App::new(
            store.clone(),
            snapshot,
            policy,
            auth,
            10,
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(300),
        );
        (
            router(state),
            store,
            dir,
            issued.secret,
            issued.session.csrf,
        )
    }
    async fn fixture_with_certificate_storage(
        config: Config,
    ) -> (Router, Store, tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let certificate_directory = dir.path().join("certs");
        crate::tls::initialize_default(&certificate_directory).unwrap();
        let policy = ValidationPolicy {
            tls_addr: None,
            cert_dir: Some(certificate_directory),
            data_dir: None,
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        };
        let store = Store::open(&dir.path().join("db"), &config).await.unwrap();
        store
            .initialize_admin("owner", "unused-test-hash", "test")
            .await
            .unwrap();
        let auth = auth::Auth::new(store.clone(), dir.path().to_path_buf())
            .await
            .unwrap();
        let issued = store
            .create_session(1, "browser", None)
            .await
            .unwrap()
            .unwrap();
        let snapshot = config::compile(config, 0, &policy).unwrap();
        let state = App::new(
            store.clone(),
            snapshot,
            policy,
            auth,
            10,
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(300),
        );
        (
            router(state),
            store,
            dir,
            issued.secret,
            issued.session.csrf,
        )
    }
    fn request(path: &str) -> http::request::Builder {
        Request::builder()
            .uri(path)
            .header("host", "127.0.0.1:9090")
    }
    #[test]
    fn administration_authority_uses_http2_pseudo_authority_without_legacy_host() {
        let request = Request::builder()
            .version(Version::HTTP_2)
            .uri("https://192.0.2.10:9090/healthz")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            admin_request_authority(&request, true).unwrap(),
            "192.0.2.10:9090"
        );

        let conflicting = Request::builder()
            .version(Version::HTTP_2)
            .uri("https://192.0.2.10:9090/healthz")
            .header(HOST, "panel.example.test:9090")
            .body(Body::empty())
            .unwrap();
        assert!(admin_request_authority(&conflicting, true).is_err());

        let h1_absolute = Request::builder()
            .uri("https://192.0.2.10:9090/healthz")
            .header(HOST, "192.0.2.10:9090")
            .body(Body::empty())
            .unwrap();
        assert!(admin_request_authority(&h1_absolute, true).is_err());
    }
    #[tokio::test]
    async fn administration_https_health_accepts_http2_authority_without_host_header() {
        let (router, _store, _dir, _secret, _csrf) = fixture().await;
        let request = Request::builder()
            .version(Version::HTTP_2)
            .uri("https://127.0.0.1:9090/healthz")
            .extension(Transport { tls: true })
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(request).await.unwrap().status(),
            StatusCode::OK
        );
    }
    #[test]
    fn tls_admin_accepts_dns_without_allowlist_but_keeps_explicit_lists_strict() {
        let wildcard: std::net::SocketAddr = "0.0.0.0:9090".parse().unwrap();
        assert!(admin_host_allowed("127.0.0.1:9090", wildcard, true, &[]));
        assert!(admin_host_allowed("192.0.2.10:9090", wildcard, true, &[]));
        assert!(admin_host_allowed(
            "example.test:9090",
            wildcard,
            true,
            &["example.test".into()]
        ));
        assert!(admin_host_allowed("example.test:9090", wildcard, true, &[]));
        assert!(!admin_host_allowed(
            "example.test:9090",
            wildcard,
            false,
            &[]
        ));
        assert!(!admin_host_allowed("0.0.0.0:9091", wildcard, true, &[]));
        assert!(!admin_host_allowed("0.0.0.0:9090", wildcard, true, &[]));
        assert!(admin_host_allowed("localhost:9090", wildcard, true, &[]));

        let concrete: std::net::SocketAddr = "192.0.2.10:9090".parse().unwrap();
        assert!(admin_host_allowed("localhost:9090", concrete, true, &[]));
        assert!(admin_host_allowed(
            "localhost:9090",
            concrete,
            true,
            &["localhost".into()]
        ));
        assert!(!admin_host_allowed(
            "other.test:9090",
            concrete,
            true,
            &["localhost".into()]
        ));
    }

    #[test]
    fn reverse_proxy_dns_allowlist_uses_external_port_and_keeps_direct_port_available() {
        let wildcard: std::net::SocketAddr = "0.0.0.0:9090".parse().unwrap();
        let allowed = vec!["panel.example.test".to_owned()];
        assert!(admin_host_allowed(
            "panel.example.test",
            wildcard,
            false,
            &allowed
        ));
        assert!(admin_host_allowed(
            "panel.example.test:443",
            wildcard,
            true,
            &allowed
        ));
        assert!(admin_host_allowed(
            "panel.example.test:8443",
            wildcard,
            true,
            &allowed
        ));
        assert!(admin_host_allowed(
            "192.0.2.10:9090",
            wildcard,
            false,
            &allowed
        ));
        assert!(admin_host_allowed(
            "localhost:9090",
            wildcard,
            false,
            &allowed
        ));
        assert!(!admin_host_allowed(
            "192.0.2.10:443",
            wildcard,
            true,
            &allowed
        ));
        assert!(!admin_host_allowed(
            "other.example.test:443",
            wildcard,
            true,
            &allowed
        ));
    }

    #[test]
    fn origin_matching_normalizes_default_ports_without_weakening_host_checks() {
        assert!(admin_origin_matches(
            "https://panel.example.test",
            "https",
            "panel.example.test:443"
        ));
        assert!(admin_origin_matches(
            "https://PANEL.EXAMPLE.TEST:443/",
            "https",
            "panel.example.test"
        ));
        assert!(!admin_origin_matches(
            "https://panel.example.test:8443",
            "https",
            "panel.example.test"
        ));
        assert!(!admin_origin_matches(
            "http://panel.example.test",
            "https",
            "panel.example.test"
        ));
    }

    #[tokio::test]
    async fn trusted_https_reverse_proxy_accepts_external_origin_and_refreshes_secure_cookie() {
        let mut config = Config::default();
        config.administration.allowed_hosts = vec!["panel.example.test".into()];
        let (router, store, _dir, secret, _) = fixture_with_config(config).await;
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header("host", "127.0.0.1:9090")
                    .header("x-forwarded-host", "panel.example.test")
                    .header("x-forwarded-proto", "https")
                    .header("origin", "https://panel.example.test")
                    .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                    .extension(PeerAddr("127.0.0.1:45000".parse().unwrap()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let refreshed = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|value| value.starts_with(auth::COOKIE_NAME))
            .expect("session cookie refreshed");
        assert!(refreshed.contains("; Secure"));
        store.close().await;
    }

    #[tokio::test]
    async fn https_redirect_router_preserves_authority_path_and_query() {
        let request = Request::builder()
            .uri("/api/status?view=compact")
            .header("host", "panel.example.test:9090")
            .body(Body::empty())
            .unwrap();
        let response = https_redirect_router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            response.headers().get(http::header::LOCATION).unwrap(),
            "https://panel.example.test:9090/api/status?view=compact"
        );
        assert_eq!(
            response.headers().get(http::header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
    }

    #[tokio::test]
    async fn status_exposes_runtime_memory_accounting_and_cold_limits() {
        let (router, store, _dir, secret, _) = fixture().await;
        let response = router
            .oneshot(
                request("/api/status")
                    .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        assert_eq!(body["transform_resources"]["memory_budget_bytes"], 128 * 1024 * 1024);
        assert_eq!(body["transform_resources"]["max_inflight"], 32);
        assert_eq!(body["memory_accounting"]["transform_budget_bytes"], 128 * 1024 * 1024);
        assert_eq!(body["memory_accounting"]["cache_hot_limit_bytes"], 256 * 1024 * 1024);
        assert_eq!(body["cache"]["cold_limit_bytes"], 4_u64 * 1024 * 1024 * 1024);
        assert_eq!(body["cache"]["cold_limit_entries"], 50_000);
        assert_eq!(body["memory_accounting"]["non_cache_rss_includes_transform"], true);
        store.close().await;
    }

    #[tokio::test]
    async fn rejects_legacy_token_rebinding_and_cross_origin() {
        let (router, store, _dir, secret, _) = fixture().await;
        let old = request("/api/status")
            .header("authorization", format!("Bearer {}", "a".repeat(64)))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(old).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let evil = Request::builder()
            .uri("/healthz")
            .header("host", "evil.test:9090")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(evil).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let req = request("/api/status")
            .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
            .header("origin", "http://evil.test")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let req = request("/api/status")
            .header("cookie", format!("{}={secret}", auth::COOKIE_NAME))
            .body(Body::empty())
            .unwrap();
        assert_eq!(router.oneshot(req).await.unwrap().status(), StatusCode::OK);
        store.close().await;
    }
    #[tokio::test]
    async fn login_bundle_is_public_but_cache_mutations_require_session_and_csrf() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let public = request("/assets/login-langs.json")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(public).await.unwrap().status(),
            StatusCode::OK
        );
        let anonymous = request("/api/cache").body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let anonymous = request("/api/traffic").body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let anonymous = request("/api/transform").body(Body::empty()).unwrap();
        assert_eq!(
            router.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for valid in [false, true] {
            let req = request("/api/cache/purge")
                .method("POST")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header(
                    "x-csrf-token",
                    if valid { csrf.as_str() } else { "invalid" },
                )
                .body(Body::empty())
                .unwrap();
            let expected = if valid {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            };
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                expected
            );
        }
        let cleanup = request("/api/cache/cold/cleanup")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", "invalid")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"oldest":1,"hits_zero":false}"#))
            .unwrap();
        assert_eq!(
            router.clone().oneshot(cleanup).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let cleanup_status = request("/api/cache/cold/cleanup/1")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(cleanup_status).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        store.close().await;
    }
    #[tokio::test]
    async fn selective_cache_invalidation_api_manages_bans_and_rejects_wide_rules_without_confirmation() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let mutate = |path: &str, method: &str, body: Body| {
            request(path)
                .method(method)
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("x-csrf-token", &csrf)
                .body(body)
                .unwrap()
        };

        let create = router
            .clone()
            .oneshot(mutate(
                "/api/cache/invalidate",
                "POST",
                Body::from(
                    r#"{"operation":"ban","selector":"exact","value":"/asset.js?v=1","host":"example.test","ttl_seconds":60}"#,
                ),
            ))
            .await
            .unwrap();
        assert_eq!(create.status(), StatusCode::OK);
        let created = json_body(create).await;
        let ban_id = created["result"]["ban_id"].as_u64().expect("ban id");
        assert_eq!(created["result"]["status"], "active");
        assert_eq!(created["bans"].as_array().unwrap().len(), 1);

        let list = router
            .clone()
            .oneshot(
                request("/api/cache/bans")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list.status(), StatusCode::OK);
        assert_eq!(json_body(list).await["bans"].as_array().unwrap().len(), 1);

        let wide = router
            .clone()
            .oneshot(mutate(
                "/api/cache/invalidate",
                "POST",
                Body::from(r#"{"operation":"purge","selector":"regex","value":".*"}"#),
            ))
            .await
            .unwrap();
        assert_eq!(wide.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let remove = router
            .clone()
            .oneshot(mutate(
                &format!("/api/cache/bans/{ban_id}"),
                "DELETE",
                Body::empty(),
            ))
            .await
            .unwrap();
        assert_eq!(remove.status(), StatusCode::OK);
        assert!(json_body(remove).await["bans"].as_array().unwrap().is_empty());

        let missing = router
            .clone()
            .oneshot(mutate(
                "/api/cache/bans/999999",
                "DELETE",
                Body::empty(),
            ))
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        store.close().await;
    }

    #[tokio::test]
    async fn section_updates_are_revisioned_and_do_not_require_full_config_payloads() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let logging = Config::default().logging;
        let body = serde_json::to_vec(&json!({
            "expected_revision": 0,
            "value": logging,
        }))
        .unwrap();
        let response = router
            .clone()
            .oneshot(
                request("/api/config/logging")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["revision"], 1);

        let http2 = crate::settings::Http2Connections {
            idle_timeout_seconds: 120,
            max_connection_lifetime_seconds: 7_200,
            drain_timeout_seconds: 15,
        };
        let response = router
            .clone()
            .oneshot(
                request("/api/config/http2")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(&json!({"expected_revision":1,"value":http2})).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let updated = json_body(response).await;
        assert_eq!(updated["revision"], 2);
        assert_eq!(updated["config"]["http2"]["max_connection_lifetime_seconds"], 7_200);

        let stale = router
            .clone()
            .oneshot(
                request("/api/config/logging")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"expected_revision":0,"value":Config::default().logging}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);

        let unknown = router
            .clone()
            .oneshot(
                request("/api/config/not-a-section")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(r#"{"expected_revision":2,"value":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        store.close().await;
    }

    #[tokio::test]
    async fn logging_section_persists_error_log_settings_atomically() {
        let (router, store, dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let logging = Config::default().logging;
        let mut error_log = Config::default().error_log;
        error_log.enabled = true;
        error_log.path = "/tmp/rustproxy-error.log".into();

        let response = router
            .clone()
            .oneshot(
                request("/api/config/logging")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "expected_revision": 0,
                            "value": {
                                "logging": logging,
                                "error_log": error_log,
                            },
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let updated = json_body(response).await;
        assert_eq!(updated["revision"], 1);
        assert_eq!(updated["config"]["error_log"]["enabled"], true);
        assert_eq!(updated["config"]["error_log"]["path"], "/tmp/rustproxy-error.log");

        let configuration = router
            .oneshot(
                request("/api/config")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let persisted = json_body(configuration).await;
        assert_eq!(persisted["config"]["error_log"]["enabled"], true);
        assert_eq!(persisted["config"]["error_log"]["path"], "/tmp/rustproxy-error.log");
        drop(router);
        store.close().await;
        let reopened = Store::open(&dir.path().join("db"), &Config::default())
            .await
            .unwrap();
        let persisted = reopened.load().await.unwrap();
        assert_eq!(persisted.revision, 1);
        assert!(persisted.config.error_log.enabled);
        assert_eq!(persisted.config.error_log.path, "/tmp/rustproxy-error.log");
        reopened.close().await;
    }

    #[tokio::test]
    async fn error_log_is_not_a_standalone_configuration_section() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let response = router
            .oneshot(
                request("/api/config/error_log")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(r#"{"expected_revision":0,"value":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        store.close().await;
    }

    #[tokio::test]
    async fn default_pages_section_accepts_the_standard_value_payload() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let pages = Config::default().pages;
        let response = router
            .clone()
            .oneshot(
                request("/api/config/pages")
                    .method("PUT")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "expected_revision": 0,
                            "value": pages,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["revision"], 1);
        store.close().await;
    }

    #[tokio::test]
    async fn panel_subpage_routes_survive_browser_refresh() {
        let (router, store, _dir, secret, _) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for path in [
            "/overview",
            "/vhosts",
            "/web-server",
            "/docker-vhosts",
            "/redirects",
            "/404-hosts",
            "/streams",
            "/acl-profiles",
            "/configuration",
            "/tls",
            "/traffic",
            "/cache",
            "/transform",
            "/logging",
            "/settings",
        ] {
            let public = router
                .clone()
                .oneshot(request(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(public.status(), StatusCode::OK, "anonymous {path}");
            let public_body = axum::body::to_bytes(public.into_body(), 100_000)
                .await
                .unwrap();
            assert!(std::str::from_utf8(&public_body)
                .unwrap()
                .contains("/assets/login.js"));

            let private = router
                .clone()
                .oneshot(
                    request(path)
                        .header("cookie", &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(private.status(), StatusCode::OK, "authenticated {path}");
            let private_body = axum::body::to_bytes(private.into_body(), 2 * 1024 * 1024)
                .await
                .unwrap();
            assert!(std::str::from_utf8(&private_body)
                .unwrap()
                .contains("/assets/app.js"));
        }
        store.close().await;
    }
    #[tokio::test]
    async fn csrf_required_and_logout_revokes_cookie() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let req = request("/api/auth/logout")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let req = request("/api/auth/logout")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", csrf)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
        let req = request("/api/status")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(req).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        store.close().await;
    }
    #[tokio::test]
    async fn upload_and_scoped_queries_keep_control_plane_guards() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for (path, body) in [
            (
                "/api/certificates/upload",
                r#"{"cert_pem":"test","key_pem":"test","hosts":["app.localhost"]}"#,
            ),
            (
                "/api/certificates/deploy",
                r#"{"certificate_id":"shared","cert_pem":"test","key_pem":"test"}"#,
            ),
        ] {
            for (authenticated, valid_csrf, expected) in
                [(false, false, 401), (true, false, 403), (true, true, 409)]
            {
                let mut req = request(path)
                    .method("POST")
                    .header("content-type", "application/json")
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1");
                if authenticated {
                    req = req.header("cookie", &cookie);
                }
                if valid_csrf {
                    req = req.header("x-csrf-token", &csrf);
                }
                assert_eq!(
                    router
                        .clone()
                        .oneshot(req.body(Body::from(body)).unwrap())
                        .await
                        .unwrap()
                        .status()
                        .as_u16(),
                    expected
                );
            }
        }
        for (path, expected) in [
            ("/api/logs?vhost=demo&limit=8", 200),
            ("/api/logs?cache=BAD", 400),
            ("/api/traffic", 200),
            ("/api/cache", 200),
            ("/api/transform", 200),
        ] {
            let req = request(path)
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status().as_u16(),
                expected
            );
        }
        let req = request("/api/cache/purge?vhost=missing")
            .method("POST")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9090")
            .header("x-rustproxy-request", "1")
            .header("x-csrf-token", &csrf)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(req).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        store.close().await;
    }

    #[tokio::test]
    async fn certificate_reload_keeps_configuration_revision_stable() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let response = router
            .clone()
            .oneshot(
                request("/api/certificates/reload")
                    .method("POST")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let payload = json_body(response).await;
        assert_eq!(payload["reloaded"], true);
        assert_eq!(payload["revision"], 0);

        let configuration = router
            .oneshot(
                request("/api/config")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(json_body(configuration).await["revision"], 0);
        store.close().await;
    }
    #[tokio::test]
    async fn manual_certificate_can_be_reloaded_by_id_without_revision_change() {
        let mut config = Config::default();
        config.tls.certificates.push(crate::tls::Certificate {
            issuer: None,
            id: "manual-file".into(),
            covered_hosts: Vec::new(),
            hosts: Vec::new(),
            cert_file: "default.pem".into(),
            key_file: "default.key".into(),
        });
        let (router, store, _dir, secret, csrf) = fixture_with_certificate_storage(config).await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let response = router
            .clone()
            .oneshot(
                request("/api/certificates/manual-file/reload")
                    .method("POST")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let payload = json_body(response).await;
        assert_eq!(payload["certificate_id"], "manual-file");
        assert_eq!(payload["revision"], 0);
        assert_eq!(payload["reloaded"], true);

        let api_token = "c".repeat(64);
        store
            .upsert_certificate_api_credential(
                "file-renewer",
                &crate::auth::secret_hash(&api_token),
                "external file renewal hook",
                "owner",
            )
            .await
            .unwrap();
        let external = router
            .clone()
            .oneshot(
                request("/api/certificates/manual-file/reload")
                    .method("POST")
                    .header("authorization", format!("Bearer {api_token}"))
                    .header("x-rustproxy-certificate-key", "file-renewer")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(external.status(), StatusCode::OK);
        assert_eq!(json_body(external).await["certificate_id"], "manual-file");
        store.close().await;
    }

    #[tokio::test]
    async fn certificate_api_tokens_are_scoped_commented_and_individually_revocable() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let token = "a".repeat(64);
        let token_two = "b".repeat(64);
        let invalid_key = router
            .clone()
            .oneshot(
                request("/api/certificate-api")
                    .method("PUT")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"key_id":"x","token":token}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid_key.status(), StatusCode::UNPROCESSABLE_ENTITY);

        for (key_id, value, comment) in [
            ("certbot-main", token.as_str(), "production certbot"),
            ("deploy-hook", token_two.as_str(), "secondary deploy hook"),
        ] {
            let rotated = router
                .clone()
                .oneshot(
                    request("/api/certificate-api")
                        .method("PUT")
                        .header("cookie", &cookie)
                        .header("origin", "http://127.0.0.1:9090")
                        .header("x-rustproxy-request", "1")
                        .header("x-csrf-token", &csrf)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({"key_id":key_id,"token":value,"comment":comment}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(rotated.status(), StatusCode::OK);
            let rotated = json_body(rotated).await;
            assert_eq!(rotated["configured"], true);
            assert_eq!(rotated["credential"]["key_id"], key_id);
            assert_eq!(rotated["credential"]["comment"], comment);
            assert_eq!(rotated["token"], value);
        }

        let status = router
            .clone()
            .oneshot(
                request("/api/certificate-api")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = json_body(status).await;
        assert_eq!(status["configured"], true);
        assert_eq!(status["credentials"].as_array().unwrap().len(), 2);
        assert!(status.get("token").is_none());

        let external = |key_id: &'static str, value: String| {
            request("/api/certificates/reload")
                .method("POST")
                .header("authorization", format!("Bearer {value}"))
                .header("x-rustproxy-certificate-key", key_id)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap()
        };
        let response = router
            .clone()
            .oneshot(external("certbot-main", token.clone()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = router
            .clone()
            .oneshot(external("deploy-hook", token_two.clone()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let missing_key = router
            .clone()
            .oneshot(
                request("/api/certificates/reload")
                    .method("POST")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_key.status(), StatusCode::UNAUTHORIZED);

        let forbidden_scope = router
            .clone()
            .oneshot(
                request("/api/config")
                    .header("authorization", format!("Bearer {token}"))
                    .header("x-rustproxy-certificate-key", "certbot-main")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden_scope.status(), StatusCode::UNAUTHORIZED);

        let revoked = router
            .clone()
            .oneshot(
                request("/api/certificate-api/certbot-main")
                    .method("DELETE")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoked.status(), StatusCode::OK);
        let response = router
            .clone()
            .oneshot(external("certbot-main", token.clone()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = router
            .clone()
            .oneshot(external("deploy-hook", token_two.clone()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let revoked_all = router
            .clone()
            .oneshot(
                request("/api/certificate-api")
                    .method("DELETE")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoked_all.status(), StatusCode::OK);
        let response = router
            .oneshot(external("deploy-hook", token_two))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        store.close().await;
    }

    #[tokio::test]
    async fn admin_preferences_are_account_scoped_and_csrf_guarded() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);

        let response = router
            .clone()
            .oneshot(
                request("/api/preferences")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let initial = json_body(response).await;
        assert_eq!(
            initial["live_log_columns"].as_array().unwrap().len(),
            LIVE_LOG_COLUMNS.len()
        );
        assert_eq!(initial["theme"], "dark");

        assert!(store
            .save_admin_preferences("owner", r#"{"live_log_columns":["time","status"]}"#)
            .await
            .unwrap());
        let response = router
            .clone()
            .oneshot(
                request("/api/preferences")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let legacy = json_body(response).await;
        assert_eq!(legacy["live_log_columns"], json!(["time", "status"]));
        assert_eq!(legacy["theme"], "dark");

        let selected = json!({
            "live_log_columns":["time","request","status","upstream_error"],
            "theme":"light"
        });
        let response = router
            .clone()
            .oneshot(
                request("/api/preferences")
                    .method("PUT")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(selected.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await, selected);

        let saved: Value =
            serde_json::from_str(&store.admin_preferences("owner").await.unwrap().unwrap())
                .unwrap();
        assert_eq!(saved, selected);

        let response = router
            .clone()
            .oneshot(
                request("/api/preferences")
                    .method("PUT")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(selected.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let response = router
            .clone()
            .oneshot(
                request("/api/preferences")
                    .method("PUT")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"live_log_columns":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let response = router
            .oneshot(
                request("/api/preferences")
                    .method("PUT")
                    .header("cookie", &cookie)
                    .header("origin", "http://127.0.0.1:9090")
                    .header("x-rustproxy-request", "1")
                    .header("x-csrf-token", &csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"live_log_columns":["time"],"theme":"sepia"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        store.close().await;
    }

    #[tokio::test]
    async fn acme_and_cache_inspection_require_existing_admin_guards() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for path in ["/api/acme", "/api/cache?offset=0&limit=2"] {
            let req = request(path).body(Body::empty()).unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            let req = request(path)
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::OK
            );
        }
        for (authenticated, valid_csrf, expected) in
            [(false, false, 401), (true, false, 403), (true, true, 409)]
        {
            let mut req = request("/api/acme/issue")
                .method("POST")
                .header("content-type", "application/json")
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1");
            if authenticated {
                req = req.header("cookie", &cookie);
            }
            if valid_csrf {
                req = req.header("x-csrf-token", &csrf);
            }
            // This fixture has no certificate directory: valid auth reaches the
            // 409 precondition, never a child process, DNS update or CA request.
            let response = router
                .clone()
                .oneshot(req.body(Body::from("{}")).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), expected);
        }
        let req = request("/api/cache?vhost=missing")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(req).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        store.close().await;
    }

    async fn json_body(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    #[tokio::test]
    async fn external_certificate_deploy_creates_updates_and_noops() {
        let (router, store, dir, secret, csrf) =
            fixture_with_certificate_storage(Config::default()).await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let first = rcgen::generate_simple_self_signed(vec!["app.example.test".into()]).unwrap();
        let first_body = json!({
            "certificate_id": "opnsense-cert",
            "cert_pem": first.cert.pem(),
            "key_pem": first.key_pair.serialize_pem(),
        })
        .to_string();

        let deploy = |body: String| {
            request("/api/certificates/deploy")
                .method("POST")
                .header("content-type", "application/json")
                .header("origin", "http://127.0.0.1:9090")
                .header("x-rustproxy-request", "1")
                .header("cookie", &cookie)
                .header("x-csrf-token", &csrf)
                .body(Body::from(body))
                .unwrap()
        };

        let response = router.clone().oneshot(deploy(first_body.clone())).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let created = json_body(response).await;
        assert_eq!(created["operation"], "created");
        assert_eq!(created["created"], true);
        assert_eq!(created["changed"], true);
        let first_revision = created["revision"].as_u64().unwrap();
        let first_cert_file = created["cert_file"].as_str().unwrap().to_owned();
        let first_key_file = created["key_file"].as_str().unwrap().to_owned();
        assert!(dir.path().join("certs").join(&first_cert_file).is_file());
        assert!(dir.path().join("certs").join(&first_key_file).is_file());

        let response = router.clone().oneshot(deploy(first_body)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let unchanged = json_body(response).await;
        assert_eq!(unchanged["operation"], "unchanged");
        assert_eq!(unchanged["created"], false);
        assert_eq!(unchanged["changed"], false);
        assert_eq!(unchanged["revision"].as_u64(), Some(first_revision));
        assert_eq!(unchanged["cert_file"].as_str(), Some(first_cert_file.as_str()));
        assert_eq!(unchanged["key_file"].as_str(), Some(first_key_file.as_str()));

        let second = rcgen::generate_simple_self_signed(vec!["app.example.test".into()]).unwrap();
        let second_body = json!({
            "certificate_id": "opnsense-cert",
            "cert_pem": second.cert.pem(),
            "key_pem": second.key_pair.serialize_pem(),
        })
        .to_string();
        let response = router.oneshot(deploy(second_body)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let updated = json_body(response).await;
        assert_eq!(updated["operation"], "updated");
        assert_eq!(updated["created"], false);
        assert_eq!(updated["changed"], true);
        assert!(updated["revision"].as_u64().unwrap() > first_revision);
        assert_ne!(updated["cert_file"].as_str(), Some(first_cert_file.as_str()));
        assert_ne!(updated["key_file"].as_str(), Some(first_key_file.as_str()));
        assert!(!dir.path().join("certs").join(&first_cert_file).exists());
        assert!(!dir.path().join("certs").join(&first_key_file).exists());
        store.close().await;
    }
    #[tokio::test]
    async fn anonymous_operational_paths_fail_closed_before_extractors() {
        let (router, store, _dir, _, _) = fixture().await;
        for path in [
            "/api/status",
            "/api/config",
            "/api/backends",
            "/api/docker",
            "/api/traffic",
            "/api/cache?limit=invalid",
            "/api/logs?limit=invalid",
            "/api/live-logs",
            "/api/certificate-api",
            "/api/preferences",
            "/api/audit",
            "/api/events",
            "/api/certificates",
            "/api/acme",
            "/api/auth/session",
            "/api/metrics",
            "/metrics",
            "/docs/openapi.json",
            "/docs/content.json",
            "/docs/init.js",
            "/docs/style.css",
            "/docs/swagger-ui-bundle.js",
            "/docs/swagger-ui.css",
            "/docs/licenses.txt",
            "/assets/langs.json",
            "/assets/app.js",
            "/assets/management.js",
            "/assets/integrations.js",
            "/assets/traffic-panel.js",
            "/assets/cache-panel.js",
            "/assets/transform-panel.js",
            "/assets/vhosts.js",
            "/assets/docker.js",
            "/assets/streams.js",
            "/assets/redirects.js",
            "/assets/host404.js",
            "/assets/settings.js",
            "/assets/acme.js",
            "/api/not-a-route",
            "/not-a-route",
        ] {
            let response = router
                .clone()
                .oneshot(request(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert!(!response
                .headers()
                .contains_key("access-control-allow-origin"));
            assert!(!response.headers().contains_key("server"));
            assert_eq!(
                json_body(response).await,
                json!({"error":"auth.required"}),
                "{path}"
            );
        }
        for (path, method) in [
            ("/api/config", "PUT"),
            ("/api/config/cache", "PUT"),
            ("/api/acme/issue", "POST"),
            ("/api/acme/renew", "POST"),
            ("/api/docker/refresh", "POST"),
            ("/api/cache/purge", "POST"),
            ("/api/cache/invalidate", "POST"),
            ("/api/cache/bans", "GET"),
            ("/api/cache/bans/1", "DELETE"),
            ("/api/tunnels", "GET"),
            ("/api/tunnels/1/kill", "POST"),
            ("/api/cache/cold/cleanup", "POST"),
            ("/api/cache/cold/cleanup/1", "GET"),
            ("/api/certificates/upload", "POST"),
            ("/api/certificates/deploy", "POST"),
            ("/api/certificates/reload", "POST"),
            ("/api/certificates/manual-file/reload", "POST"),
            ("/api/certificate-api", "PUT"),
            ("/api/certificate-api/certbot-main", "DELETE"),
            ("/api/certificate-api", "DELETE"),
            ("/api/basic-auth/hash", "POST"),
            ("/api/auth/password", "POST"),
            ("/api/auth/logout", "POST"),
            ("/api/auth/logout-all", "POST"),
            ("/api/config", "OPTIONS"),
            ("/api/config", "DELETE"),
            ("/api/auth/login", "GET"),
            ("/api/auth/setup", "GET"),
            ("/healthz", "POST"),
            ("/docs/openapi.json", "HEAD"),
            ("/docs/content.json", "HEAD"),
        ] {
            let response = router
                .clone()
                .oneshot(
                    request(path)
                        .method(method)
                        .header("content-type", "application/json")
                        .body(Body::from("malformed secret payload"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path}"
            );
            if method != "HEAD" {
                assert_eq!(json_body(response).await, json!({"error":"auth.required"}));
            }
        }
        store.close().await;
    }
    #[tokio::test]
    async fn public_document_and_discovery_contain_only_login_information() {
        let (router, store, _dir, _, _) = fixture().await;
        for (path, expected) in [
            ("/healthz", json!({"status":"ok"})),
            ("/api/auth/status", json!({"setup_required":false})),
        ] {
            let response = router
                .clone()
                .oneshot(request(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(json_body(response).await, expected);
        }
        let response = router
            .clone()
            .oneshot(request("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 100_000)
            .await
            .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("/assets/login.js"));
        for absent in [
            "/assets/app.js",
            "id=\"workspace\"",
            "loginLead",
            "config-editor",
            "version",
        ] {
            assert!(!text.contains(absent), "unexpected public content {absent}");
        }
        let response = router
            .clone()
            .oneshot(
                request("/assets/login-langs.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bundle = json_body(response).await;
        let keys: Vec<String> = serde_json::from_str(include_str!("web/login-keys.json")).unwrap();
        for language in bundle["languages"].as_array().unwrap() {
            assert!(language["translations"]
                .as_object()
                .unwrap()
                .keys()
                .all(|key| keys.contains(key)));
            assert!(language["translations"].get("cacheTitle").is_none());
        }
        store.close().await;
    }
    #[tokio::test]
    async fn docs_require_the_same_session_and_do_not_redirect_schema_fetches() {
        let (router, store, _dir, secret, _) = fixture().await;
        for path in ["/docs", "/docs/"] {
            let response = router
                .clone()
                .oneshot(request(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::SEE_OTHER);
            assert_eq!(response.headers()["location"], "/?next=docs");
        }
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for path in [
            "/",
            "/docs",
            "/docs/",
            "/docs/init.js",
            "/docs/style.css",
            "/docs/swagger-ui-bundle.js",
            "/docs/swagger-ui.css",
            "/docs/licenses.txt",
            "/docs/content.json",
            "/assets/app.js",
        ] {
            let response = router
                .clone()
                .oneshot(
                    request(path)
                        .header("cookie", &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(response.headers()["x-frame-options"], "DENY");
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
        let response = router
            .clone()
            .oneshot(
                request("/docs/openapi.json")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let spec = json_body(response).await;
        assert_eq!(spec["openapi"], "3.0.3");
        assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            spec["components"]["securitySchemes"]["AdminSession"]["in"],
            "cookie"
        );
        assert!(spec["paths"].get("/api/config").is_some());
        let response = router
            .clone()
            .oneshot(
                request("/docs/content.json")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let docs = json_body(response).await;
        let documents = docs["documents"].as_array().expect("documentation bundle");
        assert!(documents.iter().any(|document| document["path"] == "docs/README.md"));
        assert!(documents.iter().any(|document| document["path"] == "docs/WEB_SERVER.md"));
        assert!(documents.iter().any(|document| document["path"] == "docs/PHP_FPM.md"));
        assert!(documents.iter().any(|document| document["path"] == "docs/V0.25.0_AUDIT.md"));
        assert!(documents.iter().any(|document| document["path"] == "docs/V0.25.0_SECURITY_PREPROD_AUDIT.md"));
        store.close().await;
    }
    #[tokio::test]
    async fn credentials_in_query_or_duplicate_cookies_cannot_authorize() {
        let (router, store, _dir, secret, _) = fixture().await;
        for cookie in [
            String::new(),
            format!("{}=invalid", auth::COOKIE_NAME),
            format!(
                "{}={secret}; {}={secret}",
                auth::COOKIE_NAME,
                auth::COOKIE_NAME
            ),
        ] {
            let path = format!("/api/config?token={secret}&session={secret}");
            let response = router
                .clone()
                .oneshot(
                    request(&path)
                        .header("cookie", cookie)
                        .header("authorization", format!("Bearer {secret}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        store.close().await;
    }
    #[tokio::test]
    async fn duplicate_csrf_or_marker_is_rejected_and_session_survives() {
        let (router, store, _dir, secret, csrf) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        for duplicate in ["x-csrf-token", "x-rustproxy-request"] {
            let response = router
                .clone()
                .oneshot(
                    request("/api/auth/logout")
                        .method("POST")
                        .header("cookie", &cookie)
                        .header("origin", "http://127.0.0.1:9090")
                        .header("x-rustproxy-request", "1")
                        .header("x-csrf-token", &csrf)
                        .header(
                            duplicate,
                            if duplicate == "x-csrf-token" {
                                csrf.as_str()
                            } else {
                                "1"
                            },
                        )
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        let response = router
            .oneshot(
                request("/api/auth/session")
                    .header("cookie", cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        store.close().await;
    }
    #[tokio::test]
    async fn malformed_anonymous_json_never_reflects_submitted_values() {
        let (router, store, _dir, _, _) = fixture().await;
        for path in ["/api/auth/login", "/api/auth/setup"] {
            let response = router
                .clone()
                .oneshot(
                    request(path)
                        .method("POST")
                        .header("origin", "http://127.0.0.1:9090")
                        .header("x-rustproxy-request", "1")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            r#"{"username":{"untrusted":"DO_NOT_REFLECT_ME"}}"#,
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(
                json_body(response).await,
                json!({"error":"auth.invalid_request"})
            );
        }
        store.close().await;
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TrafficQuery {
    vhost: Option<String>,
}
async fn traffic_status(
    State(state): State<Arc<App>>,
    Query(query): Query<TrafficQuery>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.config.load_full();
    if query.vhost.as_ref().is_some_and(|id| {
        id != "*" && !snapshot.envelope.config.vhosts.iter().any(|vhost| &vhost.id == id)
    }) {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown vhost traffic scope".into(),
        ));
    }
    let scope = query.vhost.as_deref().unwrap_or("*");
    let vhosts = snapshot
        .envelope
        .config
        .vhosts
        .iter()
        .map(|vhost| json!({"id": vhost.id, "hosts": vhost.frontend.hosts}))
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "scope": scope,
        "since": "process_start",
        "settings": {
            "capture_user_agent": snapshot.envelope.config.logging.capture_user_agent,
            "capture_country": snapshot.envelope.config.logging.capture_country
        },
        "geoip": state.geoip.view(),
        "analytics": state.traffic.view(Some(scope)),
        "vhosts": vhosts
    })))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CacheQuery {
    vhost: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}
async fn cache_status(
    State(state): State<Arc<App>>,
    Query(query): Query<CacheQuery>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.config.load_full();
    if query
        .vhost
        .as_ref()
        .is_some_and(|id| !snapshot.envelope.config.vhosts.iter().any(|v| &v.id == id))
    {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown vhost cache scope".into(),
        ));
    }
    let scopes: Vec<_> = snapshot.envelope.config.vhosts.iter().map(|vhost| {
        json!({"id":vhost.id, "hosts":vhost.frontend.hosts, "metrics":state.cache.scope_view(&vhost.id),
            "settings":vhost.cache.resolve(&snapshot.envelope.config.cache).ok()})
    }).collect();
    let dashboard = state.cache.dashboard(
        query.vhost.as_deref(),
        query.offset.unwrap_or(0).min(16384),
        query.limit.unwrap_or(50),
    );
    Ok(Json(
        json!({"settings":snapshot.envelope.config.cache, "metrics":state.cache.view(), "vhosts":scopes, "dashboard":dashboard, "bans":state.cache.bans()}),
    ))
}

async fn transform_status(State(state): State<Arc<App>>) -> Json<Value> {
    let snapshot = state.config.load_full();
    let global = &snapshot.envelope.config.transform;
    let vhosts: Vec<_> = snapshot
        .envelope
        .config
        .vhosts
        .iter()
        .map(|vhost| {
            json!({
                "id": vhost.id,
                "hosts": vhost.frontend.hosts,
                "settings": vhost.transform.resolve(global).ok()
            })
        })
        .collect();
    Json(json!({
        "settings": global,
        "resources": crate::transform::resource_usage(global),
        "metrics": state.transform_metrics.view(),
        "vhosts": vhosts
    }))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PurgeScope {
    vhost: Option<String>,
}
async fn cache_purge(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Query(scope): Query<PurgeScope>,
) -> Result<Json<Value>, ApiError> {
    if let Some(id) = &scope.vhost {
        if !state
            .config
            .load()
            .envelope
            .config
            .vhosts
            .iter()
            .any(|host| &host.id == id)
        {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "unknown vhost cache scope".into(),
            ));
        }
    }
    let detail = format!(
        "scope={}; in-flight fills invalidated",
        scope.vhost.as_deref().unwrap_or("all")
    );
    state
        .store
        .audit(&session.username, "cache.purge", &detail)
        .await
        .map_err(auth::internal)?;
    let purged = match &scope.vhost {
        Some(id) => state.cache.purge_scope(id),
        None => state.cache.purge(None),
    };
    Ok(Json(
        json!({"purged_entries":purged, "vhost":scope.vhost, "metrics":state.cache.view()}),
    ))
}


async fn cache_invalidate(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    input: Result<Json<crate::cache::InvalidationRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = input.map_err(public::invalid_json)?;
    if let Some(id) = &request.vhost {
        if !state
            .config
            .load()
            .envelope
            .config
            .vhosts
            .iter()
            .any(|host| &host.id == id)
        {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "unknown vhost cache scope".into(),
            ));
        }
    }
    let detail = format!(
        "operation={:?}; selector={:?}; vhost={}; host={}; value={:?}",
        request.operation,
        request.selector,
        request.vhost.as_deref().unwrap_or("all"),
        request.host.as_deref().unwrap_or("any"),
        request.value
    );
    state
        .store
        .audit(&session.username, "cache.invalidate", &detail)
        .await
        .map_err(auth::internal)?;
    let result = state
        .cache
        .invalidate(request)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    Ok(Json(json!({
        "result": result,
        "metrics": state.cache.view(),
        "bans": state.cache.bans()
    })))
}

async fn cache_bans(State(state): State<Arc<App>>) -> Json<Value> {
    Json(json!({"bans": state.cache.bans()}))
}

async fn cache_ban_delete(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, ApiError> {
    if !state.cache.remove_ban(id) {
        return Err(ApiError(StatusCode::NOT_FOUND, "unknown cache BAN rule".into()));
    }
    state
        .store
        .audit(&session.username, "cache.ban.remove", &format!("ban_id={id}"))
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({"removed": id, "bans": state.cache.bans()})))
}

async fn active_tunnels(State(state): State<Arc<App>>) -> Json<Value> {
    Json(json!({"tunnels": state.tunnel_registry.list()}))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KillTunnelRequest {
    #[serde(default)]
    reason: Option<String>,
}

async fn kill_tunnel(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<u64>,
    input: Result<Json<KillTunnelRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(input) = input.map_err(public::invalid_json)?;
    let reason = input
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("administrator request");
    if reason.len() > 256 || reason.chars().any(char::is_control) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid tunnel close reason".into(),
        ));
    }
    let Some(tunnel) = state.tunnel_registry.kill(id) else {
        return Err(ApiError(StatusCode::NOT_FOUND, "unknown active tunnel".into()));
    };
    state
        .store
        .audit(
            &session.username,
            "tunnel.kill",
            &format!(
                "tunnel_id={}; client={}; host={}; upstream={}; protocol={}; reason={}",
                tunnel.id, tunnel.client, tunnel.host, tunnel.upstream, tunnel.protocol, reason
            ),
        )
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({"closed": tunnel, "reason": reason})))
}

async fn cache_cold_cleanup(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    input: Result<Json<crate::cache::ColdCleanupRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(request) = input.map_err(public::invalid_json)?;
    let detail = format!(
        "unused_for_seconds={:?}; oldest={:?}; hits_zero={}",
        request.unused_for_seconds, request.oldest, request.hits_zero
    );
    let job = state
        .cache
        .start_cold_cleanup(request)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    state
        .store
        .audit(&session.username, "cache.cold_cleanup", &detail)
        .await
        .map_err(auth::internal)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"job": job}))))
}

async fn cache_cold_cleanup_job(
    State(state): State<Arc<App>>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, ApiError> {
    let job = state
        .cache
        .cold_cleanup_job(id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "unknown cold-cache cleanup job".into()))?;
    Ok(Json(json!({"job": job})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateUpload {
    cert_pem: String,
    key_pem: String,
    hosts: Vec<String>,
}
async fn certificate_upload(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<CertificateUpload>,
) -> Result<Json<Value>, ApiError> {
    let key = zeroize::Zeroizing::new(input.key_pem);
    let directory = state.policy.cert_dir.clone().ok_or_else(|| {
        ApiError(
            StatusCode::CONFLICT,
            "certificate storage is unavailable; configure the certificate directory".into(),
        )
    })?;
    let permit = state
        .certificate_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "certificate upload queue is full".into(),
            )
        })?;
    let certificate = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::tls::upload(
            &directory,
            input.cert_pem.as_bytes(),
            key.as_bytes(),
            input.hosts,
        )
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "certificate upload task failed".into(),
        )
    })?
    .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
    state
        .store
        .audit(&session.username, "certificate.upload", &certificate.id)
        .await
        .map_err(auth::internal)?;
    // Never serialize the PEM request or any key material, including on success.
    Ok(Json(json!({"certificate":certificate, "staged":true})))
}


#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateApiRotate {
    #[serde(default)]
    key_id: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    comment: Option<String>,
}

fn valid_certificate_api_comment(value: &str) -> bool {
    value.len() <= 256 && !value.chars().any(char::is_control)
}

fn certificate_api_status_value(values: Vec<crate::db::CertificateApiCredential>) -> Value {
    let legacy = values.first();
    json!({
        "configured": !values.is_empty(),
        "key_id": legacy.map(|value| value.key_id.clone()),
        "created_at": legacy.map(|value| value.created_at),
        "last_used_at": legacy.and_then(|value| value.last_used_at),
        "credentials": values,
        "max_credentials": crate::db::CERTIFICATE_API_CREDENTIAL_CAPACITY,
        "scopes": ["certificates:deploy", "certificates:reload"],
    })
}

async fn certificate_api_status(State(state): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    let values = state
        .store
        .certificate_api_credentials()
        .await
        .map_err(auth::internal)?;
    Ok(Json(certificate_api_status_value(values)))
}

async fn certificate_api_rotate(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<CertificateApiRotate>,
) -> Result<Json<Value>, ApiError> {
    let generated = input.token.is_none();
    let token = input.token.unwrap_or_else(auth::random_secret);
    if !valid_certificate_api_token(&token) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "certificate_api.invalid_token_format".into(),
        ));
    }
    let key_id = input.key_id.unwrap_or_else(|| {
        let random = auth::random_secret();
        format!("certapi-{}", &random[..12])
    });
    if !valid_certificate_api_key_id(&key_id) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "certificate_api.invalid_key_id".into(),
        ));
    }
    let comment = input.comment.unwrap_or_default().trim().to_owned();
    if !valid_certificate_api_comment(&comment) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "certificate_api.invalid_comment".into(),
        ));
    }
    let token_hash = auth::secret_hash(&token);
    let credential = state
        .store
        .upsert_certificate_api_credential(
            &key_id,
            &token_hash,
            &comment,
            &session.username,
        )
        .await
        .map_err(|error| {
            if error.to_string().contains("credential limit reached") {
                ApiError(StatusCode::CONFLICT, "certificate_api.limit_reached".into())
            } else {
                auth::internal(error)
            }
        })?;
    let values = state
        .store
        .certificate_api_credentials()
        .await
        .map_err(auth::internal)?;
    let mut value = certificate_api_status_value(values);
    value["credential"] = serde_json::to_value(&credential).map_err(auth::internal)?;
    value["token"] = Value::String(token);
    value["generated"] = Value::Bool(generated);
    Ok(Json(value))
}

async fn certificate_api_revoke(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(key_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !valid_certificate_api_key_id(&key_id) {
        return Err(ApiError(StatusCode::NOT_FOUND, "certificate_api.not_found".into()));
    }
    let revoked = state
        .store
        .revoke_certificate_api_credential(&key_id, &session.username)
        .await
        .map_err(auth::internal)?;
    if !revoked {
        return Err(ApiError(StatusCode::NOT_FOUND, "certificate_api.not_found".into()));
    }
    Ok(Json(json!({"revoked": true, "key_id": key_id})))
}

async fn certificate_api_revoke_all(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Result<Json<Value>, ApiError> {
    let revoked = state
        .store
        .revoke_all_certificate_api_credentials(&session.username)
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({"configured": false, "revoked": revoked})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateDeploy {
    certificate_id: String,
    cert_pem: String,
    key_pem: String,
}

async fn certificate_deploy(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<CertificateDeploy>,
) -> Result<Json<Value>, ApiError> {
    let directory = state.policy.cert_dir.clone().ok_or_else(|| {
        ApiError(
            StatusCode::CONFLICT,
            "certificate storage is unavailable; configure the certificate directory".into(),
        )
    })?;
    let CertificateDeploy {
        certificate_id,
        cert_pem,
        key_pem,
    } = input;
    let certificate_id = certificate_id.trim().to_owned();
    if !crate::config::valid_id(&certificate_id) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid certificate id".into(),
        ));
    }

    let snapshot = state.config.load_full();
    let expected_revision = snapshot.envelope.revision;
    let mut config = snapshot.envelope.config.clone();
    let existing_index = config
        .tls
        .certificates
        .iter()
        .position(|certificate| certificate.id == certificate_id);
    let previous_pair = if let Some(index) = existing_index {
        let selected = &config.tls.certificates[index];
        if selected.issuer.is_some() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "certificate {certificate_id} is managed by RustProxy ACME; use a separate manual certificate id for an external issuer"
                ),
            ));
        }
        Some((selected.cert_file.clone(), selected.key_file.clone()))
    } else {
        None
    };

    let key = zeroize::Zeroizing::new(key_pem);
    let permit = state
        .certificate_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "certificate deployment queue is full".into(),
            )
        })?;
    let id_for_stage = certificate_id.clone();
    let current_pair = previous_pair.clone();
    let deployment = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::tls::reconcile_external_pair(
            &directory,
            &id_for_stage,
            current_pair
                .as_ref()
                .map(|(cert_file, key_file)| (cert_file.as_str(), key_file.as_str())),
            cert_pem.as_bytes(),
            key.as_bytes(),
        )
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "certificate deployment task failed".into(),
        )
    })?
    .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}")))?;

    match deployment {
        crate::tls::ExternalPairDeployment::Unchanged { covered_hosts } => {
            let index = existing_index.expect("unchanged deployment requires an existing pair");
            let cert_file = config.tls.certificates[index].cert_file.clone();
            let key_file = config.tls.certificates[index].key_file.clone();

            if config.tls.certificates[index].covered_hosts == covered_hosts {
                // A no-op does not pass through update_as(), so explicitly retain
                // the same optimistic-concurrency guarantee as a real publish.
                if state.config.load().envelope.revision != expected_revision {
                    return Err(ApiError(
                        StatusCode::CONFLICT,
                        "configuration changed during certificate deployment; retry".into(),
                    ));
                }
                return Ok(Json(json!({
                    "deployed": true,
                    "operation": "unchanged",
                    "created": false,
                    "changed": false,
                    "certificate_id": certificate_id,
                    "revision": expected_revision,
                    "cert_file": cert_file,
                    "key_file": key_file,
                    "covered_hosts": covered_hosts,
                    "public_tls": true,
                    "http3_new_handshakes": state.config.load().quic_tls.is_some(),
                    "administration_restart_required": false
                })));
            }

            config.tls.certificates[index].covered_hosts = covered_hosts.clone();
            let updated = state
                .update_as(
                    Update {
                        expected_revision,
                        config,
                    },
                    session.username.clone(),
                )
                .await?;
            state
                .store
                .audit(
                    &session.username,
                    "certificate.deploy",
                    &format!(
                        "certificate_id={certificate_id}; operation=metadata-updated; cert_file={cert_file}"
                    ),
                )
                .await
                .map_err(auth::internal)?;
            return Ok(Json(json!({
                "deployed": true,
                "operation": "metadata-updated",
                "created": false,
                "changed": true,
                "certificate_id": certificate_id,
                "revision": updated.revision,
                "cert_file": cert_file,
                "key_file": key_file,
                "covered_hosts": covered_hosts,
                "public_tls": true,
                "http3_new_handshakes": state.config.load().quic_tls.is_some(),
                "administration_restart_required": false
            })));
        }
        crate::tls::ExternalPairDeployment::Staged {
            cert_file,
            key_file,
            covered_hosts,
        } => {
            let created = existing_index.is_none();
            if let Some(index) = existing_index {
                let selected = &mut config.tls.certificates[index];
                selected.cert_file = cert_file.clone();
                selected.key_file = key_file.clone();
                selected.covered_hosts = covered_hosts.clone();
            } else {
                config.tls.certificates.push(crate::tls::Certificate {
                    issuer: None,
                    id: certificate_id.clone(),
                    covered_hosts: covered_hosts.clone(),
                    hosts: Vec::new(),
                    cert_file: cert_file.clone(),
                    key_file: key_file.clone(),
                });
            }

            let administration_restart_required = config.administration.tls
                && config.administration.certificate_id.as_deref()
                    == Some(certificate_id.as_str());
            let result = state
                .update_as(
                    Update {
                        expected_revision,
                        config,
                    },
                    session.username.clone(),
                )
                .await;
            let updated = match result {
                Ok(updated) => updated,
                Err(error) => {
                    let rollback_directory = state.policy.cert_dir.clone();
                    let rollback_cert = cert_file.clone();
                    let rollback_key = key_file.clone();
                    if let Some(rollback_directory) = rollback_directory {
                        match tokio::task::spawn_blocking(move || {
                            crate::tls::remove_external_pair(
                                &rollback_directory,
                                &rollback_cert,
                                &rollback_key,
                            )
                        })
                        .await
                        {
                            Err(join_error) => tracing::warn!(%join_error, "external certificate rollback task failed"),
                            Ok(Err(rollback_error)) => tracing::warn!(%rollback_error, "external certificate rollback failed"),
                            Ok(Ok(())) => {}
                        }
                    }
                    return Err(error);
                }
            };

            if let Some(previous_pair) = previous_pair {
                let previous_still_referenced =
                    updated.config.tls.certificates.iter().any(|certificate| {
                        certificate.cert_file == previous_pair.0
                            || certificate.key_file == previous_pair.1
                    });
                if !previous_still_referenced
                    && previous_pair.0.starts_with("external-")
                    && previous_pair.1.starts_with("external-")
                {
                    if let Some(cleanup_directory) = state.policy.cert_dir.clone() {
                        let cleanup_cert = previous_pair.0.clone();
                        let cleanup_key = previous_pair.1.clone();
                        match tokio::task::spawn_blocking(move || {
                            crate::tls::remove_external_pair(
                                &cleanup_directory,
                                &cleanup_cert,
                                &cleanup_key,
                            )
                        })
                        .await
                        {
                            Err(join_error) => tracing::warn!(%join_error, "previous external certificate cleanup task failed"),
                            Ok(Err(cleanup_error)) => tracing::warn!(%cleanup_error, "previous external certificate cleanup failed"),
                            Ok(Ok(())) => {}
                        }
                    }
                }
            }

            let operation = if created { "created" } else { "updated" };
            state
                .store
                .audit(
                    &session.username,
                    "certificate.deploy",
                    &format!(
                        "certificate_id={certificate_id}; operation={operation}; cert_file={cert_file}"
                    ),
                )
                .await
                .map_err(auth::internal)?;
            Ok(Json(json!({
                "deployed": true,
                "operation": operation,
                "created": created,
                "changed": true,
                "certificate_id": certificate_id,
                "revision": updated.revision,
                "cert_file": cert_file,
                "key_file": key_file,
                "covered_hosts": covered_hosts,
                "public_tls": true,
                "http3_new_handshakes": state.config.load().quic_tls.is_some(),
                "administration_restart_required": administration_restart_required
            })))
        }
    }
}

async fn certificate_reload(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> Result<Json<Value>, ApiError> {
    let revision = state.reload_certificates().await?;
    let snapshot = state.config.load_full();
    let admin_certificate_restart_required = snapshot
        .envelope
        .config
        .administration
        .tls
        && snapshot.envelope.config.administration.certificate_id.is_some();
    state
        .store
        .audit(
            &session.username,
            "certificate.reload",
            "re-read configured certificate files",
        )
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({
        "reloaded": true,
        "revision": revision,
        "public_tls": true,
        "http3_new_handshakes": snapshot.quic_tls.is_some(),
        "administration_restart_required": admin_certificate_restart_required
    })))
}


async fn certificate_reload_one(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(certificate_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !crate::config::valid_id(&certificate_id) {
        return Err(ApiError(StatusCode::NOT_FOUND, "certificate not found".into()));
    }
    let revision = state.reload_certificate(&certificate_id).await?;
    let snapshot = state.config.load_full();
    let admin_certificate_restart_required = snapshot
        .envelope
        .config
        .administration
        .tls
        && snapshot.envelope.config.administration.certificate_id.as_deref()
            == Some(certificate_id.as_str());
    state
        .store
        .audit(
            &session.username,
            "certificate.reload_one",
            &format!("certificate_id={certificate_id}"),
        )
        .await
        .map_err(auth::internal)?;
    Ok(Json(json!({
        "reloaded": true,
        "certificate_id": certificate_id,
        "revision": revision,
        "public_tls": true,
        "http3_new_handshakes": snapshot.quic_tls.is_some(),
        "administration_restart_required": admin_certificate_restart_required
    })))
}

async fn acme_status(State(state): State<Arc<App>>) -> Json<Value> {
    let snapshot = state.config.load();
    let log_directories: std::collections::BTreeMap<String, String> = state
        .policy
        .cert_dir
        .as_deref()
        .map(|directory| {
            snapshot
                .envelope
                .config
                .tls
                .certificates
                .iter()
                .filter_map(|certificate| {
                    certificate.issuer.as_ref().map(|issuer| {
                        (
                            certificate.id.clone(),
                            crate::acme::certbot_log_directory(
                                directory,
                                &issuer.provider,
                                &issuer.environment,
                                &certificate.id,
                            ),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Json(json!({
        "job":state.acme.view(),
        "providers":["http01","cloudflare","ovh","rfc2136"],
        "automatic_renewal":true,
        "interval_seconds":43200,
        "renewals":state.acme.renewal_view(),
        "log_directories":log_directories
    }))
}
async fn acme_issue(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<Value>,
) -> Result<Response, ApiError> {
    let job = crate::acme::Manager::start(state, input, session.username).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({"job":job}))).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BasicHash {
    username: String,
    password: String,
}
async fn basic_hash(
    State(state): State<Arc<App>>,
    Json(input): Json<BasicHash>,
) -> Result<Json<Value>, ApiError> {
    crate::basic_auth::validate_username(&input.username)
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "basic.invalid_username".into()))?;
    // The semaphore is held by the blocking worker even if the HTTP client disconnects.
    let permit = state
        .basic_workers
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "basic.busy".into()))?;
    let password = zeroize::Zeroizing::new(input.password);
    auth::validate_password(&password)
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "auth.password_policy".into()))?;
    if password.chars().any(char::is_control) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "auth.password_policy".into(),
        ));
    }
    let hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::auth::hash_sync(&password)
    })
    .await
    .map_err(auth::internal)?
    .map_err(auth::internal)?;
    Ok(Json(
        json!({"username":input.username,"password_hash":hash}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenewRequest {
    certificate_id: String,
    #[serde(default)]
    dry_run: bool,
}
async fn acme_renew(
    State(state): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Json(input): Json<RenewRequest>,
) -> Result<Response, ApiError> {
    let job = crate::acme::Manager::renew(
        state,
        &input.certificate_id,
        session.username,
        input.dry_run,
        false,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(json!({"job":job}))).into_response())
}
