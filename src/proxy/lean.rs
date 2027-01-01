//! Short HTTP/1.1 path for simple reverse-proxy requests and small files of a Web Service.
//!
//! The general path (Hyper, axum, `observe`, `forward`) supports every feature and pays for it
//! on each request. This module serves only GET and HEAD requests without a body, and uploads
//! with a small body, whose route needs nothing but routing, access rules, static header rules,
//! balancing, statistics and logs. It uses the same functions for each of those steps.
//!
//! HTTP/1.1 connections are served here from the first byte ([`serve`]). HTTP/2 stays with
//! Hyper, which asks [`Streams::respond`] first for every request without a body.
//!
//! Everything else is handed over, never reimplemented:
//! - a request that does not qualify goes to the general path together with the bytes already
//!   read, and the connection stays there;
//! - a backend failure, or a response that needs more than header rules, is handed over as a
//!   [`Handover`]: the general path then treats it as the result of its own first attempt, so
//!   retries, error pages, logs and health accounting have one implementation.
//!
//! No request byte is interpreted differently: heads are parsed by `httparse`, as in Hyper, and
//! anything unusual (large bodies, `Transfer-Encoding`, `Upgrade`, HTTP/1.0, malformed heads) is not
//! answered here.
use super::*;
use crate::{
    balance::Selection,
    config::{CompiledFrontend, CompiledRoute, CompiledSource, Snapshot},
    forwarding::PeerFormatting,
    server::{H2StreamLease, H2TrackedBody},
    upstream::{UpstreamBody, UpstreamError},
};
use bytes::BytesMut;
use std::{
    future::Future,
    io::{self, IoSlice},
    mem::MaybeUninit,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf},
    time::Sleep,
};
use tokio_util::sync::CancellationToken;

/// Same limits as the Hyper server on this listener.
const MAX_HEADERS: usize = 64;
const MAX_HEAD: usize = 65_536;
pub(crate) const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// A head that needs more reads than this is left to Hyper.
const MAX_HEAD_READS: usize = 8;
const READ_SIZE: usize = 8 * 1024;
/// Body data up to this size is copied behind the head and sent with one write.
const COALESCE: usize = 16 * 1024;
/// Larger uploads are streamed by the general path.
const MAX_UPLOAD: usize = 64 * 1024;
/// How long the rest of a small upload may take before the general path streams it.
const UPLOAD_WAIT: Duration = Duration::from_millis(50);

pub(crate) struct Connection {
    pub state: Arc<App>,
    pub peer: SocketAddr,
    pub local: SocketAddr,
    pub tls: bool,
    pub http2: bool,
    pub formatted_peer: Arc<PeerFormatting>,
    pub lease: Arc<ConnectionLease>,
    pub stop: CancellationToken,
    /// Answers single requests that need the general path; `None` moves the connection there.
    pub router: Option<axum::Router>,
}

pub(crate) enum Outcome<I> {
    Closed,
    /// The connection failed; the text goes to the protocol error log.
    Failed(String),
    /// Continue on the general path with the unprocessed bytes.
    General {
        stream: I,
        read: Bytes,
        handover: Option<Handover>,
    },
}

/// Result of an upstream attempt that the general path continues with.
#[derive(Clone)]
pub(crate) struct Handover(Arc<Mutex<Option<Attempt>>>);
pub(super) struct Attempt {
    pub snapshot: Arc<Snapshot>,
    pub request_id: String,
    pub started: Instant,
    pub sent: Instant,
    pub selection: Selection,
    /// Bytes of the request body that went to the backend.
    pub request_bytes: u64,
    pub result: AttemptResult,
}
pub(super) type AttemptResult =
    Result<Result<http::Response<UpstreamBody>, UpstreamError>, tokio::time::error::Elapsed>;
impl Handover {
    fn new(attempt: Attempt) -> Self {
        Self(Arc::new(Mutex::new(Some(attempt))))
    }
    pub(super) fn take(&self) -> Option<Attempt> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// One timer per connection. Moving the deadline later does not touch the runtime's timer.
#[derive(Default)]
struct Timer(Option<Pin<Box<Sleep>>>);
impl Timer {
    fn poll(&mut self, cx: &mut Context<'_>, deadline: Instant) -> bool {
        let deadline = tokio::time::Instant::from_std(deadline);
        let sleep = self
            .0
            .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(deadline)));
        if sleep.deadline() > deadline {
            sleep.as_mut().reset(deadline);
        }
        while sleep.as_mut().poll(cx).is_ready() {
            if tokio::time::Instant::now() >= deadline {
                return true;
            }
            sleep.as_mut().reset(deadline);
        }
        false
    }
}

struct Head {
    raw: Bytes,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    keep_alive: bool,
    /// Complete body of a small upload.
    body: Bytes,
}
#[allow(clippy::large_enum_variant)]
enum Parsed {
    Head(Head),
    Partial,
    /// The head is complete, but this many bytes of the small body are still missing.
    Upload(usize),
    /// Not for this path; `buf` still holds the request.
    Other,
}

fn parse_request(buf: &mut BytesMut) -> Parsed {
    let mut lines = [const { MaybeUninit::uninit() }; MAX_HEADERS];
    let mut spans = [const { MaybeUninit::<[u32; 4]>::uninit() }; MAX_HEADERS];
    let mut parsed = httparse::Request::new(&mut []);
    let base = buf.as_ptr() as usize;
    let used = match httparse::ParserConfig::default().parse_request_with_uninit_headers(
        &mut parsed,
        buf,
        &mut lines,
    ) {
        Ok(httparse::Status::Complete(used)) => used,
        Ok(httparse::Status::Partial) => return Parsed::Partial,
        Err(_) => return Parsed::Other,
    };
    let method = match parsed.method {
        Some("GET") => Method::GET,
        Some("HEAD") => Method::HEAD,
        Some("POST") => Method::POST,
        Some("PUT") => Method::PUT,
        Some("PATCH") => Method::PATCH,
        Some("DELETE") => Method::DELETE,
        _ => return Parsed::Other,
    };
    let upload = method != Method::GET && method != Method::HEAD;
    let (Some(1), Some(target)) = (parsed.version, parsed.path) else {
        return Parsed::Other;
    };
    if !target.starts_with('/') {
        return Parsed::Other;
    }
    let mut body = 0;
    if upload {
        body = match upload_length(parsed.headers) {
            Ok(Some(length)) => length,
            Ok(None) if method == Method::DELETE => 0,
            _ => return Parsed::Other,
        };
        if buf.len() - used < body {
            return Parsed::Upload(body - (buf.len() - used));
        }
    }
    let target = target.as_ptr() as usize - base..target.as_ptr() as usize - base + target.len();
    let count = parsed.headers.len();
    for (span, line) in spans.iter_mut().zip(parsed.headers.iter()) {
        let name = line.name.as_ptr() as usize - base;
        let name_end = name + line.name.len();
        let value = match line.value {
            [] => name_end,
            value => value.as_ptr() as usize - base,
        };
        span.write([name, name_end, value, value + line.value.len()].map(|at| at as u32));
    }
    // From here on the bytes are owned by `raw`; `restore` puts them back.
    let raw = buf.split_to(used + body).freeze();
    let Ok(uri) = Uri::from_maybe_shared(raw.slice(target)) else {
        restore(buf, raw);
        return Parsed::Other;
    };
    let mut headers = crate::upstream::spare_headers();
    headers.reserve(count + 12);
    let mut keep_alive = true;
    let mut hosts = 0;
    for span in &spans[..count] {
        // SAFETY: the loop above wrote the first `count` spans.
        let span = unsafe { span.assume_init() };
        let [name, name_end, value, value_end] = span.map(|at| at as usize);
        let (Ok(name), Ok(value)) = (
            http::HeaderName::from_bytes(&raw[name..name_end]),
            HeaderValue::from_maybe_shared(raw.slice(value..value_end)),
        ) else {
            restore(buf, raw);
            return Parsed::Other;
        };
        let simple = match name {
            HOST => {
                hosts += 1;
                hosts == 1
            }
            http::header::CONNECTION => {
                if value.as_bytes().eq_ignore_ascii_case(b"close") {
                    keep_alive = false;
                    true
                } else {
                    value.as_bytes().eq_ignore_ascii_case(b"keep-alive")
                }
            }
            http::header::CONTENT_LENGTH => upload,
            http::header::TRANSFER_ENCODING
            | http::header::UPGRADE
            | http::header::EXPECT
            | http::header::TE
            | http::header::TRAILER => false,
            _ => name.as_str() != "http2-settings" && !headers::ambiguous_name(name.as_str()),
        };
        if !simple {
            restore(buf, raw);
            return Parsed::Other;
        }
        headers.append(name, value);
    }
    if hosts != 1 {
        restore(buf, raw);
        return Parsed::Other;
    }
    Parsed::Head(Head {
        body: raw.slice(used..),
        raw,
        method,
        uri,
        headers,
        keep_alive,
    })
}

/// Length of the request body, `Ok(None)` when none is stated. `Err` for every body that is not
/// small and stated exactly once, and for a client that waits for `100 Continue`.
fn upload_length(headers: &[httparse::Header<'_>]) -> Result<Option<usize>, ()> {
    let mut length = None;
    for header in headers {
        if header.name.eq_ignore_ascii_case("content-length") {
            let digits = !header.value.is_empty() && header.value.iter().all(u8::is_ascii_digit);
            if length.is_some() || !digits {
                return Err(());
            }
            length = std::str::from_utf8(header.value)
                .ok()
                .and_then(|text| text.parse().ok())
                .filter(|length| *length <= MAX_UPLOAD);
            if length.is_none() {
                return Err(());
            }
        } else if header.name.eq_ignore_ascii_case("expect")
            || header.name.eq_ignore_ascii_case("transfer-encoding")
        {
            return Err(());
        }
    }
    Ok(length)
}

fn restore(buf: &mut BytesMut, raw: Bytes) {
    let mut all = BytesMut::with_capacity(raw.len() + buf.len());
    all.extend_from_slice(&raw);
    all.extend_from_slice(buf);
    *buf = all;
}

/// Host-level decisions, kept while the configuration and the `Host` value stay the same.
struct Site {
    snapshot: Arc<Snapshot>,
    host_header: HeaderValue,
    host: String,
    frontend: Arc<CompiledFrontend>,
}
impl Site {
    /// `None` when the virtual host uses a feature of the general path.
    fn resolve(conn: &Connection, snapshot: Arc<Snapshot>, header: &HeaderValue) -> Option<Self> {
        let text = header.to_str().ok()?;
        let host = request_host(text).ok()?;
        let frontend = snapshot.frontend(&host, conn.local, conn.tls)?.clone();
        let global = &snapshot.global_security;
        let config = &snapshot.envelope.config;
        let simple = snapshot.policy.is_empty()
            && !frontend.has_policies
            && !snapshot.headers.has_templates()
            && !snapshot.headers.has_wire_rules()
            && !frontend.headers.has_templates()
            && !frontend.headers.has_wire_rules()
            && frontend.auth_provider.is_none()
            && frontend.basic_auth.is_none()
            && frontend.pages.response.is_none()
            && (config.pages.direct_ip.is_none() || !crate::pages::literal_ip_authority(text))
            && !frontend.conditional_routes
            && !frontend.route_conditions_country
            && !frontend.cloudflare_client_ip
            && (conn.tls || !frontend.force_ssl)
            && (!conn.http2 || frontend.http2_enabled)
            && !frontend.transform.enabled
            && (frontend.cache.compiled_rules.as_ref()).is_none_or(|rules| rules.fits_short_path())
            && !global.country_access.needs_geoip()
            && !global.rate_limit.needs_geoip()
            && !frontend.rate_limit.needs_geoip()
            && !frontend
                .profile_policies
                .iter()
                .any(|profile| profile.countries.needs_geoip())
            && snapshot
                .not_found_host_on(&host, conn.local, conn.tls)
                .is_none();
        // A clone would keep the whole read buffer of the first request for as long as the
        // connection lives.
        let host_header = HeaderValue::from_bytes(header.as_bytes()).ok()?;
        simple.then(|| Self {
            host_header,
            host,
            frontend,
            snapshot,
        })
    }
}

/// The host-level decisions for this request; those of the previous one are used again when
/// nothing changed.
fn current_site<'a>(
    kept: &'a mut Option<Arc<Site>>,
    conn: &Connection,
    header: &HeaderValue,
) -> Option<&'a Arc<Site>> {
    let current = conn.state.config.load();
    if !kept
        .as_ref()
        .is_some_and(|site| Arc::ptr_eq(&site.snapshot, &current) && site.host_header == *header)
    {
        *kept = Site::resolve(conn, Arc::clone(&current), header).map(Arc::new);
    }
    kept.as_ref()
}

/// A request that passed every check, before any side effect.
struct Admitted {
    route: Arc<CompiledRoute>,
    context: crate::forwarding::Context,
    /// Why the cache is not used; `None` when it may have the answer.
    cache_reason: Option<&'static str>,
    /// Rewritten origin path with query; `None` keeps the request target.
    target: Option<String>,
    /// Path inside the Web Service, for a route that serves files.
    file: Option<String>,
    /// How the cache is used, when that is decided already.
    plan: Option<(cache_plan::CachePlan, crate::cache::RequestPolicy)>,
    ruled: Option<Box<Ruled>>,
}
impl Admitted {
    fn ruled(&self) -> &Ruled {
        self.ruled.as_deref().unwrap_or(Ruled::NONE)
    }
}

/// Result of the request rules of the cache, in the terms of `route_cache`.
struct Ruled {
    /// Request headers after the rules; `None` when they stay as the client sent them.
    headers: Option<HeaderMap>,
    /// New query, when a rule changed it.
    query: Option<Option<String>>,
    /// Addition to the cache key.
    variant: String,
    lookup: bool,
    /// Rules to count once this path answers.
    matched: Vec<u32>,
}
impl Ruled {
    /// No rules.
    const NONE: &Self = &Self {
        headers: None,
        query: None,
        variant: String::new(),
        lookup: false,
        matched: Vec::new(),
    };
    fn query<'a>(&'a self, uri: &'a Uri) -> Option<&'a str> {
        match &self.query {
            Some(query) => query.as_deref(),
            None => uri.query(),
        }
    }
    /// Path and query as the client named them, with the query edits.
    fn suffix<'a>(&'a self, uri: &'a Uri) -> std::borrow::Cow<'a, str> {
        match &self.query {
            Some(Some(query)) => format!("{}?{query}", uri.path()).into(),
            Some(None) => uri.path().into(),
            None => uri
                .path_and_query()
                .map_or("/", |target| target.as_str())
                .into(),
        }
    }
}

/// Whether `strip_admin_cookie` would leave the header as it is.
fn cookie_is_plain(headers: &HeaderMap) -> bool {
    let mut lines = headers.get_all(http::header::COOKIE).iter();
    let Some(line) = lines.next() else {
        return true;
    };
    lines.next().is_none()
        && line.to_str().is_ok_and(|line| {
            line.split(';').enumerate().all(|(index, part)| {
                let part = match index {
                    0 => Some(part),
                    _ => part.strip_prefix(' '),
                };
                part.is_some_and(|part| {
                    part.trim() == part
                        && part
                            .split_once('=')
                            .is_some_and(|(name, _)| name != crate::auth::COOKIE_NAME)
                })
            })
        })
}

/// Evaluates the request rules of the cache without counting them, like `route_cache`.
fn run_rules(
    rules: &crate::cache::CompiledRules,
    site: &Site,
    head: &Head,
    path: &str,
    client: std::net::IpAddr,
    input: crate::cache::GateInput,
) -> (Ruled, crate::cache::RuleGate) {
    use crate::cache::RuleGate;
    let copy = || crate::upstream::copy_headers(&head.headers, 12);
    let mut headers = (!cookie_is_plain(&head.headers)).then(|| {
        let mut headers = copy();
        headers::strip_admin_cookie(&mut headers);
        headers
    });
    let view = rule_view(
        site,
        head,
        path,
        head.uri.query(),
        headers.as_ref().unwrap_or(&head.headers),
        client,
    );
    let mut decision = rules.decide(view.clone(), false);
    let mut gate = RuleGate::from_decision(&decision);
    let mut matched = Vec::new();
    if gate == RuleGate::CookieGuard && crate::cache::request_gate(input, RuleGate::None).is_none()
    {
        if let Some(relaxed) =
            crate::cache::cookie_guard_relaxes(rules, &view, &site.frontend.cache)
        {
            matched = decision.into_matched();
            decision = relaxed;
            gate = RuleGate::CookieGuardRelaxed;
        }
    }
    if decision.edits_headers(headers.as_ref().unwrap_or(&head.headers)) {
        decision.edit_headers(headers.get_or_insert_with(copy));
    }
    let ruled = Ruled {
        headers,
        query: decision.rewrite_query(head.uri.query()),
        variant: decision.hash_variant(),
        lookup: decision.looks_up(),
        matched: match gate {
            RuleGate::CookieGuardRelaxed => matched,
            _ => decision.into_matched(),
        },
    };
    (ruled, gate)
}

fn rule_view<'a>(
    site: &'a Site,
    head: &'a Head,
    path: &'a str,
    query: Option<&'a str>,
    headers: &'a HeaderMap,
    client: std::net::IpAddr,
) -> crate::cache::RuleView<'a> {
    crate::cache::RuleView {
        host: &site.host,
        path,
        query: query.map(Into::into),
        method: &head.method,
        headers: std::borrow::Cow::Borrowed(headers),
        client_ip: Some(client),
    }
}

/// How the cache may be used for this request, as in `route_cache`.
fn plan_cache(
    site: &Site,
    head: &Head,
    path: &str,
    ruled: &Ruled,
) -> (cache_plan::CachePlan, crate::cache::RequestPolicy) {
    let (frontend, settings) = (&site.frontend, &site.frontend.cache);
    let headers = ruled.headers.as_ref().unwrap_or(&head.headers);
    let plan = cache_plan::CachePlan::new(None, settings, path, || {
        frontend.force_cache.matches(path, &ruled.suffix(&head.uri))
    })
    .with_vcl_cookie_lookup(cache_plan::vcl_cookie_lookup_allowed(
        ruled.lookup,
        settings,
        path,
        headers,
    ));
    let policy = plan.request_policy(
        &head.method,
        headers,
        true,
        path,
        ruled.query(&head.uri).is_some(),
        settings,
    );
    (plan, policy)
}

/// Evaluates the access and routing rules of `forward_request` for the features allowed by
/// `Site`. `None` leaves the decision, including every rejection, to the general path.
fn admit(conn: &Connection, site: &Site, head: &Head) -> Option<Admitted> {
    let (snapshot, frontend, host) = (&site.snapshot, &site.frontend, site.host.as_str());
    let (method, headers) = (&head.method, &head.headers);
    let global = &snapshot.global_security;
    if conn.state.logs.capture_country()
        || crate::acme::is_challenge_path(head.uri.path())
        || global.content_type_policy.blocks(headers)
        || global.user_agent_blocking.blocks(headers)
        || !global.method_policy.allows(method)
        || frontend.content_type_policy.blocks(headers)
        || frontend.user_agent_blocking.blocks(headers)
        || !frontend.method_policy.allows(method)
        || canonical_host_redirect(frontend, host, conn.tls, conn.local.port(), &head.uri).is_some()
    {
        return None;
    }
    let path = crate::acl::routing_path_view(head.uri.path()).ok()?;
    if snapshot
        .redirect_on(host, &path, conn.local, conn.tls)
        .is_some()
    {
        return None;
    }
    let context = snapshot
        .forwarding
        .context_with_peer(
            headers,
            conn.peer,
            conn.local,
            conn.tls,
            &site.host_header,
            &head.uri,
            false,
            Some(&conn.formatted_peer),
            true,
        )
        .ok()?;
    let client = context.client_ip;
    if global.acl.as_ref().is_some_and(|acl| !acl.allows(client))
        || !crate::acl::allows_profiles_with_country(&frontend.profile_policies, client, None)
        || !crate::acl::allows_with_country(
            frontend.acl.as_ref(),
            &frontend.rate_limit.country_access,
            client,
            None,
        )
        || !snapshot.host_allowed(host, client)
    {
        return None;
    }
    let route = snapshot.select_on_arc(host, &path, conn.local, conn.tls)?;
    if route.response.is_some()
        || route.redirect.is_some()
        || route.unavailable
        || route.internal
        || route.error_fallback.is_some()
        || route.conditions.is_some()
        || !route
            .frontend
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, frontend))
        || !route.policy.is_empty()
        || route.headers.has_templates()
        || route.headers.has_wire_rules()
        || route.rate_limit.needs_geoip()
        || route.profile_country_access.needs_geoip()
        || route.country_access.needs_geoip()
        || !route.method_policy.allows(method)
        || policy_control_plane(Some(route))
        || !crate::acl::allows_with_country(
            route.profile_acl.as_ref(),
            &route.profile_country_access,
            client,
            None,
        )
        || !crate::acl::allows_with_country(route.acl.as_ref(), &route.country_access, client, None)
    {
        return None;
    }
    if frontend.cache.active_for(route.cache) && crate::cache::only_if_cached(headers) {
        return None;
    }
    if let CompiledSource::WebServer(_) = &route.source {
        if method != Method::GET && method != Method::HEAD {
            return None;
        }
        return Some(Admitted {
            route: route.clone(),
            context,
            cache_reason: (!frontend.cache.active_for(route.cache)).then_some("cache_disabled"),
            target: None,
            file: Some(
                route
                    .rewritten_path(&path)
                    .ok()?
                    .unwrap_or_else(|| path.into_owned()),
            ),
            plan: None,
            ruled: None,
        });
    }
    route.pool.as_ref()?;
    let input = crate::cache::GateInput {
        sticky_cookie: route
            .pool
            .as_ref()
            .is_some_and(|pool| pool.cookie_affinity()),
        cache_enabled: frontend.cache.enabled,
        route_disabled: route.cache == Some(false),
        ..Default::default()
    };
    let (ruled, gate) = match &frontend.cache.compiled_rules {
        Some(rules) => {
            let (ruled, gate) = run_rules(rules, site, head, &path, client, input);
            (Some(Box::new(ruled)), gate)
        }
        None => (None, crate::cache::RuleGate::None),
    };
    let result = ruled.as_deref().unwrap_or(Ruled::NONE);
    let mut cache_reason = crate::cache::request_gate(input, gate);
    let plan = cache_reason
        .is_none()
        .then(|| plan_cache(site, head, &path, result));
    if let Some((plan, policy)) = &plan {
        let method = (method != Method::GET && method != Method::HEAD).then_some("request_method");
        cache_reason = method.or(policy.bypass_reason());
        // The general path adjusts `Vary` of these responses, although they are not stored.
        let adjusted = plan.ignore_cookie() || plan.vary_cookie();
        if cache_reason.is_some() && (adjusted || headers.contains_key(http::header::RANGE)) {
            return None;
        }
    }
    let target = match route.rewritten_path(&path).ok()? {
        None => result
            .query
            .is_some()
            .then(|| result.suffix(&head.uri).into_owned()),
        Some(rewritten) => {
            let mut target = encoded_origin_path(&rewritten)?;
            if let Some(query) = result.query(&head.uri) {
                target.push('?');
                target.push_str(query);
            }
            target.parse::<http::uri::PathAndQuery>().ok()?;
            Some(target)
        }
    };
    Some(Admitted {
        route: route.clone(),
        context,
        cache_reason,
        target,
        file: None,
        plan,
        ruled,
    })
}

enum Wait<T> {
    Done(T),
    TimedOut,
    ClientGone,
}

/// Waits for the backend while watching the client: a closed client connection cancels the
/// request, as it does on the general path.
async fn wait_backend<I: AsyncRead + Unpin, T>(
    io: &mut I,
    buf: &mut BytesMut,
    timer: &mut Timer,
    deadline: Option<Instant>,
    work: impl Future<Output = T>,
) -> Wait<T> {
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = work.as_mut().poll(cx) {
            return Poll::Ready(Wait::Done(value));
        }
        if deadline.is_some_and(|deadline| timer.poll(cx, deadline)) {
            return Poll::Ready(Wait::TimedOut);
        }
        if buf.is_empty() {
            let mut byte = [0u8; 1];
            let mut read = ReadBuf::new(&mut byte);
            if let Poll::Ready(result) = Pin::new(&mut *io).poll_read(cx, &mut read) {
                if result.is_err() || read.filled().is_empty() {
                    return Poll::Ready(Wait::ClientGone);
                }
                // Start of a pipelined request; the rest is read after this response.
                buf.extend_from_slice(read.filled());
            }
        }
        Poll::Pending
    })
    .await
}

async fn write_vectored_all<I: AsyncWrite + Unpin>(
    io: &mut I,
    mut slices: &mut [IoSlice<'_>],
) -> io::Result<()> {
    IoSlice::advance_slices(&mut slices, 0);
    while !slices.is_empty() {
        match io.write_vectored(slices).await? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            written => IoSlice::advance_slices(&mut slices, written),
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Requests accepted by this path on the current (test) thread.
    static SERVED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
thread_local! {
    /// Formatted date and when it has to be formatted again.
    static DATE: std::cell::RefCell<(Option<Instant>, String)> = const { std::cell::RefCell::new((None, String::new())) };
}
fn write_date(out: &mut Vec<u8>, now: Instant) {
    DATE.with_borrow_mut(|(valid_until, text)| {
        if valid_until.is_none_or(|until| now >= until) {
            let wall = std::time::SystemTime::now();
            let left = wall
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| 1_000_000_000 - elapsed.subsec_nanos());
            *valid_until = Some(now + Duration::from_nanos(left.into()));
            *text = httpdate::fmt_http_date(wall);
        }
        out.extend_from_slice(b"date: ");
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\r\n");
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Empty,
    Length(u64),
    Chunked,
}

/// Writes the response head with the framing rules of the Hyper server. Returns whether the
/// connection stays open.
fn write_head(
    out: &mut Vec<u8>,
    response: &Response,
    encoding: Encoding,
    head_request: bool,
    mut keep_alive: bool,
    now: Instant,
) -> bool {
    let written = write_fields(out, response, encoding, head_request);
    keep_alive &= !written.close;
    if !keep_alive && !written.close {
        out.extend_from_slice(b"connection: close\r\n");
    }
    if !written.date {
        write_date(out, now);
    }
    out.extend_from_slice(b"\r\n");
    keep_alive
}

/// Fields that were part of the response itself.
struct Written {
    date: bool,
    close: bool,
}

fn write_fields(
    out: &mut Vec<u8>,
    response: &Response,
    encoding: Encoding,
    head_request: bool,
) -> Written {
    use std::io::Write;
    let status = response.status();
    if status == StatusCode::OK && response.extensions().is_empty() {
        out.extend_from_slice(b"HTTP/1.1 200 OK\r\n");
    } else {
        out.extend_from_slice(b"HTTP/1.1 ");
        out.extend_from_slice(status.as_str().as_bytes());
        out.push(b' ');
        out.extend_from_slice(
            match response.extensions().get::<hyper::ext::ReasonPhrase>() {
                Some(reason) => reason.as_bytes(),
                None => status.canonical_reason().unwrap_or("<none>").as_bytes(),
            },
        );
        out.extend_from_slice(b"\r\n");
    }
    let mut length_written = false;
    let mut date_written = false;
    let mut close_written = false;
    for (name, value) in response.headers() {
        match *name {
            http::header::CONTENT_LENGTH => {
                if length_written || !(head_request || matches!(encoding, Encoding::Length(_))) {
                    continue;
                }
                length_written = true;
            }
            http::header::TRANSFER_ENCODING => continue,
            http::header::CONNECTION => {
                if value.to_str().is_ok_and(|text| {
                    text.split(',')
                        .any(|item| item.trim().eq_ignore_ascii_case("close"))
                }) {
                    close_written = true;
                }
            }
            http::header::DATE => date_written = true,
            _ => {}
        }
        out.extend_from_slice(name.as_str().as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    match encoding {
        Encoding::Length(length) if !length_written => {
            let _ = write!(out, "content-length: {length}\r\n");
        }
        Encoding::Chunked if !head_request => {
            out.extend_from_slice(b"transfer-encoding: chunked\r\n");
        }
        Encoding::Empty
            if !head_request
                && status != StatusCode::NO_CONTENT
                && status != StatusCode::NOT_MODIFIED =>
        {
            out.extend_from_slice(b"content-length: 0\r\n");
        }
        _ => {}
    }
    Written {
        date: date_written,
        close: close_written,
    }
}

const CLIENT_GONE: &str = "connection closed before message completed";

/// Streams `body` behind the head in `out`. `Err` ends the connection.
#[allow(clippy::too_many_arguments)]
async fn send_body<I, B>(
    io: &mut I,
    buf: &mut BytesMut,
    timer: &mut Timer,
    out: &mut Vec<u8>,
    mut body: B,
    mut buffered: impl FnMut(&mut B) -> Result<Option<http_body::Frame<Bytes>>, B::Error>,
    chunked: bool,
    idle: Option<Duration>,
    mut count: impl FnMut(u64),
) -> Result<(), BodyFailure<B::Error>>
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
    B: HttpBody<Data = Bytes> + Unpin,
{
    use std::io::Write;
    loop {
        // Collect what is already received, so that a short body leaves with its head.
        let mut large = None;
        while !body.is_end_stream() && large.is_none() && out.len() < COALESCE {
            let Some(frame) = buffered(&mut body).map_err(BodyFailure::Backend)? else {
                break;
            };
            let Ok(data) = frame.into_data() else {
                continue;
            };
            if data.is_empty() {
                continue;
            }
            count(data.len() as u64);
            if chunked {
                let _ = write!(out, "{:x}\r\n", data.len());
            }
            if data.len() <= COALESCE {
                out.extend_from_slice(&data);
                if chunked {
                    out.extend_from_slice(b"\r\n");
                }
            } else {
                large = Some(data);
            }
        }
        let done = body.is_end_stream();
        if let Some(data) = large {
            let tail: &[u8] = match (chunked, done) {
                (true, true) => b"\r\n0\r\n\r\n",
                (true, false) => b"\r\n",
                _ => b"",
            };
            write_vectored_all(
                io,
                &mut [IoSlice::new(out), IoSlice::new(&data), IoSlice::new(tail)],
            )
            .await
            .map_err(BodyFailure::Client)?;
            out.clear();
        } else {
            if done && chunked {
                out.extend_from_slice(b"0\r\n\r\n");
            }
            if !out.is_empty() {
                io.write_all(out).await.map_err(BodyFailure::Client)?;
                out.clear();
            }
        }
        io.flush().await.map_err(BodyFailure::Client)?;
        if done {
            return Ok(());
        }
        let deadline = idle.map(|idle| Instant::now() + idle);
        let next = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx));
        match wait_backend(io, buf, timer, deadline, next).await {
            Wait::Done(Some(Ok(frame))) => {
                if let Ok(data) = frame.into_data() {
                    if data.is_empty() {
                        continue;
                    }
                    count(data.len() as u64);
                    // `out` is empty: send this frame, then collect the following ones.
                    let mut size = [0u8; 20];
                    let mut prefix: &[u8] = b"";
                    if chunked {
                        let mut left = &mut size[..];
                        let _ = write!(left, "{:x}\r\n", data.len());
                        let used = 20 - left.len();
                        prefix = &size[..used];
                    }
                    let tail: &[u8] = match (chunked, body.is_end_stream()) {
                        (true, true) => b"\r\n0\r\n\r\n",
                        (true, false) => b"\r\n",
                        _ => b"",
                    };
                    write_vectored_all(
                        io,
                        &mut [
                            IoSlice::new(prefix),
                            IoSlice::new(&data),
                            IoSlice::new(tail),
                        ],
                    )
                    .await
                    .map_err(BodyFailure::Client)?;
                    if body.is_end_stream() {
                        io.flush().await.map_err(BodyFailure::Client)?;
                        return Ok(());
                    }
                }
            }
            Wait::Done(Some(Err(error))) => return Err(BodyFailure::Backend(error)),
            Wait::Done(None) => {
                if chunked {
                    io.write_all(b"0\r\n\r\n")
                        .await
                        .map_err(BodyFailure::Client)?;
                }
                io.flush().await.map_err(BodyFailure::Client)?;
                return Ok(());
            }
            Wait::TimedOut => return Err(BodyFailure::TimedOut),
            Wait::ClientGone => return Err(BodyFailure::Client(io::Error::other(CLIENT_GONE))),
        }
    }
}
enum BodyFailure<E> {
    Client(io::Error),
    Backend(E),
    TimedOut,
}

enum Next {
    Continue,
    Close,
    Failed(String),
    General(Option<Handover>),
    /// The general path answers, without counting the rate limits again.
    Limited(CheckedLimits),
}

pub(crate) async fn serve<I>(mut io: I, conn: &Connection) -> Outcome<I>
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let mut buf = BytesMut::with_capacity(READ_SIZE);
    let mut out = Vec::with_capacity(2048);
    let mut timer = Timer::default();
    let mut site = None;
    let mut stopped = std::pin::pin!(conn.stop.cancelled());
    let mut served = false;
    loop {
        let started = Instant::now();
        let deadline = started + HEAD_TIMEOUT;
        let mut reads = 0;
        let head = loop {
            if !buf.is_empty() {
                match parse_request(&mut buf) {
                    Parsed::Head(head) => break head,
                    Parsed::Upload(missing) => {
                        if !read_upload(&mut io, &mut buf, missing).await {
                            return general(io, buf, None);
                        }
                        continue;
                    }
                    Parsed::Partial if reads < MAX_HEAD_READS && buf.len() < MAX_HEAD => {}
                    _ => return general(io, buf, None),
                }
            }
            // Back to the start of the buffer, which is still in the processor cache.
            if buf.is_empty() {
                let _ = buf.try_reclaim(READ_SIZE);
            }
            if buf.capacity() - buf.len() < READ_SIZE / 2 {
                buf.reserve(READ_SIZE);
            }
            let read = std::future::poll_fn(|cx| {
                if let Poll::Ready(read) =
                    tokio_util::io::poll_read_buf(Pin::new(&mut io), cx, &mut buf)
                {
                    return Poll::Ready(Some(read));
                }
                // An idle connection closes on shutdown; a started request is finished first.
                if (buf.is_empty() && stopped.as_mut().poll(cx).is_ready())
                    || timer.poll(cx, deadline)
                {
                    return Poll::Ready(None);
                }
                Poll::Pending
            })
            .await;
            reads += 1;
            match read {
                // The end of an idle connection is not an error. Without any request it is
                // reported by the general path.
                Some(Ok(0)) if buf.is_empty() && served => {
                    close(&mut io).await;
                    return Outcome::Closed;
                }
                Some(Err(_)) if buf.is_empty() && served => return Outcome::Closed,
                Some(Ok(0)) => return general(io, buf, None),
                Some(Ok(_)) => {}
                Some(Err(error)) => return Outcome::Failed(format!("connection error: {error}")),
                None if conn.stop.is_cancelled() && buf.is_empty() => {
                    close(&mut io).await;
                    return Outcome::Closed;
                }
                None => return Outcome::Failed("read header from client timeout".into()),
            }
        };
        let raw = head.raw.clone();
        match request(
            &mut io, &mut buf, &mut out, &mut timer, &mut site, conn, head,
        )
        .await
        {
            Next::Continue => {
                served = true;
                if out.capacity() > 4 * COALESCE {
                    out = Vec::with_capacity(2048);
                }
            }
            Next::Close => {
                close(&mut io).await;
                return Outcome::Closed;
            }
            Next::Failed(text) => return Outcome::Failed(text),
            next @ (Next::General(_) | Next::Limited(_)) => {
                restore(&mut buf, raw);
                let (handover, limits) = match next {
                    Next::General(handover) => (handover, None),
                    Next::Limited(limits) => (None, Some(limits)),
                    _ => unreachable!("matched above"),
                };
                let Some(router) = conn
                    .router
                    .as_ref()
                    .filter(|_| !conn.lease.early_data_pending())
                else {
                    return general(io, buf, handover);
                };
                let Parsed::Head(head) = parse_request(&mut buf) else {
                    return general(io, buf, handover);
                };
                let single = general_request(
                    &mut io, &mut buf, &mut out, &mut timer, conn, router, head, handover, limits,
                );
                match Box::pin(single).await {
                    Next::Continue => served = true,
                    Next::Close => {
                        close(&mut io).await;
                        return Outcome::Closed;
                    }
                    Next::Failed(text) => return Outcome::Failed(text),
                    Next::General(_) | Next::Limited(_) => unreachable!("answered here"),
                }
            }
        }
    }
}

/// Lets the other ready connections read first. Responses then leave in groups, which wakes their
/// receivers less often: that costs more than the short path itself under load.
async fn pause() {
    tokio::task::yield_now().await;
}

/// Announces the end of the connection. For plain TCP, closing the socket does the same with one
/// system call less.
async fn close<I: AsyncWrite + Unpin + 'static>(io: &mut I) {
    if plain_tcp(io).is_none() {
        let _ = io.shutdown().await;
    }
}

/// Reads the rest of a small upload. `false` when the client is slower than usual or stopped
/// sending: the general path continues with the bytes that are there.
async fn read_upload<I: AsyncRead + Unpin>(io: &mut I, buf: &mut BytesMut, missing: usize) -> bool {
    use tokio::io::AsyncReadExt;
    let complete = buf.len() + missing;
    buf.reserve(missing);
    let read = async {
        while buf.len() < complete {
            if !matches!(io.read_buf(buf).await, Ok(1..)) {
                return false;
            }
        }
        true
    };
    tokio::time::timeout(UPLOAD_WAIT, read)
        .await
        .unwrap_or(false)
}

/// Answers one request, whose body is complete, on the general path and keeps the connection here, so that
/// the requests after it can use the short path again.
#[allow(clippy::too_many_arguments)]
async fn general_request<I>(
    io: &mut I,
    buf: &mut BytesMut,
    out: &mut Vec<u8>,
    timer: &mut Timer,
    conn: &Connection,
    router: &axum::Router,
    head: Head,
    handover: Option<Handover>,
    limits: Option<CheckedLimits>,
) -> Next
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
{
    use tower::Service;
    let head_request = head.method == Method::HEAD;
    let mut request = Request::new(match head.body.is_empty() {
        true => Body::empty(),
        false => Body::from(head.body),
    });
    *request.method_mut() = head.method;
    *request.uri_mut() = head.uri;
    *request.version_mut() = Version::HTTP_11;
    *request.headers_mut() = head.headers;
    let extensions = request.extensions_mut();
    extensions.insert(crate::server::ConnectionExt {
        peer: PeerAddr(conn.peer),
        local: LocalAddr(conn.local),
        transport: crate::server::Transport { tls: conn.tls },
        formatted_peer: Some(conn.formatted_peer.clone()),
        lease: conn.lease.clone(),
        stop: crate::server::ServerShutdown(conn.stop.clone()),
    });
    if let Some(handover) = handover {
        extensions.insert(handover);
    }
    if let Some(limits) = limits {
        extensions.insert(limits);
    }
    let mut router = router.clone();
    let response = match wait_backend(io, buf, timer, None, router.call(request)).await {
        Wait::Done(Ok(response)) => response,
        Wait::Done(Err(never)) => match never {},
        Wait::TimedOut => unreachable!("no deadline"),
        Wait::ClientGone => return Next::Failed(CLIENT_GONE.into()),
    };
    let (parts, mut body) = response.into_parts();
    let response = Response::from_parts(parts, Body::empty());
    let bodiless = head_request
        || matches!(
            response.status(),
            StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
        );
    let encoding = if bodiless {
        Encoding::Empty
    } else {
        // As in Hyper, a stated length wins over an unknown one.
        match (encoding_of(&body), stated_length(response.headers())) {
            (Encoding::Chunked, Some(length)) => Encoding::Length(length),
            (encoding, _) => encoding,
        }
    };
    let keep_alive = head.keep_alive && !conn.stop.is_cancelled();
    out.clear();
    let keep_alive = write_head(
        out,
        &response,
        encoding,
        head_request,
        keep_alive,
        Instant::now(),
    );
    if bodiless {
        body = Body::empty();
    }
    let mut written = 0u64;
    let sent = send_body(
        io,
        buf,
        timer,
        out,
        body,
        |_| Ok(None),
        encoding == Encoding::Chunked,
        None,
        |bytes| written += bytes,
    )
    .await;
    match sent {
        // The next answer would be read as the rest of this one.
        Ok(()) if matches!(encoding, Encoding::Length(length) if length != written) => {
            Next::Failed("response body length differs from its Content-Length".into())
        }
        Ok(()) if keep_alive => Next::Continue,
        Ok(()) => Next::Close,
        Err(BodyFailure::Client(error)) => Next::Failed(error.to_string()),
        Err(BodyFailure::Backend(error)) => {
            Next::Failed(format!("error from user's Body stream: {error}"))
        }
        Err(BodyFailure::TimedOut) => Next::Failed("body idle timeout".into()),
    }
}

fn general<I>(stream: I, buf: BytesMut, handover: Option<Handover>) -> Outcome<I> {
    Outcome::General {
        stream,
        read: buf.freeze(),
        handover,
    }
}

async fn request<I>(
    io: &mut I,
    buf: &mut BytesMut,
    out: &mut Vec<u8>,
    timer: &mut Timer,
    site: &mut Option<Arc<Site>>,
    conn: &Connection,
    mut head: Head,
) -> Next
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let state = &conn.state;
    if conn.lease.early_data_pending() {
        return Next::General(None);
    }
    let Some(site) = head
        .headers
        .get(HOST)
        .and_then(|header| current_site(site, conn, header))
    else {
        return Next::General(None);
    };
    let Some(admitted) = admit(conn, site, &head) else {
        return Next::General(None);
    };
    if admitted.file.is_some() || admitted.cache_reason.is_none() {
        return match stored(conn, site, &head, &admitted, true).await {
            Ok(Stored::File(answer)) => send_stored_file(io, out, conn, &head, answer).await,
            Ok(Stored::Object(response, exchange)) => {
                send_object(io, buf, out, timer, conn, &head, response, exchange).await
            }
            Err(next) => next,
        };
    }
    let mut sent = match start_exchange(conn, site, &mut head, admitted, out) {
        Ok(sent) => sent,
        Err(next) => return next,
    };
    let result = match wait_backend(
        io,
        buf,
        timer,
        sent.started.checked_add(sent.limit),
        sent.backend
            .client
            .exchange_head(out, sent.head_request, !sent.upload),
    )
    .await
    {
        Wait::Done(Some(result)) => Ok(result),
        // The transport changed with a configuration reload: nothing was sent.
        Wait::Done(None) => {
            sent.abandon();
            return Next::General(None);
        }
        Wait::TimedOut => Err(elapsed().await),
        Wait::ClientGone => return Next::Failed(CLIENT_GONE.into()),
    };
    out.clear();
    let upstream = match sent.accept(site, result) {
        Ok(upstream) => upstream,
        Err(result) => return Next::General(Some(sent.hand_over(site, result))),
    };
    let received = Instant::now();
    let (mut response, mut body, compression) = sent.finish(conn, site, &head, upstream, received);
    let exchange = &sent.exchange;
    let keep_alive = head.keep_alive && !conn.stop.is_cancelled();
    let idle = site
        .frontend
        .proxy_timeouts
        .read_timeout()
        .unwrap_or(state.body_idle_timeout);
    if let Some(accepted) = &compression {
        *response.body_mut() = Body::new(body);
        let global = &site.snapshot.envelope.config.compression;
        let settings = site.frontend.compression.resolve(global, global);
        let mut response =
            crate::compression::encode(response, accepted, &head.method, &settings).await;
        if let Some(encoding) = response
            .extensions()
            .get::<crate::compression::AppliedEncoding>()
        {
            state.metrics.record_compression(*encoding);
        }
        finish_status(state, exchange, &response);
        let body = std::mem::replace(response.body_mut(), Body::empty());
        let encoding = encoding_of(&body);
        let keep_alive = write_head(out, &response, encoding, false, keep_alive, received);
        // `MeteredBody` counts, times out and reports failures as on the general path.
        let body = MeteredBody::new(body, exchange.clone(), Direction::Response, idle);
        drop(sent);
        let written = send_body(
            io,
            buf,
            timer,
            out,
            body,
            |_| Ok(None),
            encoding == Encoding::Chunked,
            None,
            |_| {},
        )
        .await;
        return match written {
            Ok(()) if keep_alive => Next::Continue,
            Ok(()) => Next::Close,
            Err(BodyFailure::Client(error)) => Next::Failed(error.to_string()),
            Err(BodyFailure::Backend(error)) => {
                Next::Failed(format!("error from user's Body stream: {error}"))
            }
            Err(BodyFailure::TimedOut) => Next::Failed("body idle timeout".into()),
        };
    }

    finish_status(state, exchange, &response);
    let encoding = encoding_of(&body);
    let keep_alive = write_head(
        out,
        &response,
        encoding,
        sent.head_request,
        keep_alive,
        received,
    );
    crate::upstream::recycle_headers(std::mem::take(response.headers_mut()));
    pause().await;
    let lease = &sent.selection.lease;
    let written = send_body(
        io,
        buf,
        timer,
        out,
        &mut body,
        |body| body.next_buffered(),
        encoding == Encoding::Chunked,
        Some(idle),
        |bytes| {
            lease.bytes(bytes, false);
            exchange.response_bytes.fetch_add(bytes, Ordering::Relaxed);
            exchange
                .metrics
                .bytes_out
                .fetch_add(bytes, Ordering::Relaxed);
        },
    )
    .await;
    match written {
        Ok(()) if keep_alive => Next::Continue,
        Ok(()) => Next::Close,
        Err(BodyFailure::Client(error)) => {
            if !body.is_end_stream() {
                exchange.aborted.store(true, Ordering::Relaxed);
            }
            Next::Failed(error.to_string())
        }
        Err(BodyFailure::Backend(error)) => {
            let error = axum::Error::new(error);
            exchange.failed.store(true, Ordering::Relaxed);
            exchange.backend_error_detail("read_error", &error);
            Next::Failed(format!("error from user's Body stream: {error}"))
        }
        Err(BodyFailure::TimedOut) => {
            exchange.failed.store(true, Ordering::Relaxed);
            exchange.backend_error("read_timeout");
            Next::Failed("error from user's Body stream: body idle timeout".into())
        }
    }
}

/// A proxied request whose backend is chosen and whose bytes are ready.
struct Sent {
    route: Arc<CompiledRoute>,
    selection: Selection,
    backend: Arc<crate::config::CompiledBackend>,
    exchange: Arc<Exchange>,
    started: Instant,
    limit: Duration,
    cache_reason: &'static str,
    compression_headers: Option<HeaderMap>,
    head_request: bool,
    upload: bool,
    request_bytes: u64,
    rules: Option<Box<PendingRules>>,
}

/// Cache rules of a proxied request that has no response yet.
struct PendingRules {
    frontend: Arc<CompiledFrontend>,
    matched: Vec<u32>,
    client: std::net::IpAddr,
    query: Option<Option<String>>,
    /// Request headers, when a later rule tests them.
    headers: HeaderMap,
}
impl PendingRules {
    fn rules(&self) -> Option<&crate::cache::CompiledRules> {
        self.frontend.cache.compiled_rules.as_deref()
    }
}
/// A request that ends here counts its rules, also when the client leaves. One that continues on
/// the general path is counted there.
impl Drop for PendingRules {
    fn drop(&mut self) {
        if let Some(rules) = self.rules() {
            rules.count(&self.matched);
        }
    }
}

/// Selects the backend, opens the accounting and writes the upstream request to `out`. The
/// headers of `head` are used up.
fn start_exchange(
    conn: &Connection,
    site: &Site,
    head: &mut Head,
    admitted: Admitted,
    out: &mut Vec<u8>,
) -> Result<Sent, Next> {
    let state = &conn.state;
    let (snapshot, frontend) = (&site.snapshot, &site.frontend);
    let Admitted {
        route,
        context,
        cache_reason,
        target,
        file: _,
        plan: _,
        ruled,
    } = admitted;
    let (Some(cache_reason), Some(pool)) = (cache_reason, route.pool.as_ref()) else {
        return Err(Next::General(None));
    };
    let Some(permit) = state.inflight.take() else {
        return Err(Next::General(None));
    };
    let Some(selection) = pool.select_uri(
        context.client_ip,
        &head.headers,
        pool.hashes_request_uri().then_some(&head.uri),
        conn.tls,
    ) else {
        return Err(Next::General(None));
    };
    let backend = selection.lease.member.backend.clone();
    if !backend.client.has_inline_transport() {
        return Err(Next::General(None));
    }
    if let Some(limits) = check_limits(conn, site, head, &route, context.client_ip) {
        return Err(Next::Limited(limits));
    }

    let exchange = open_exchange(
        conn,
        site,
        head,
        &route,
        &context,
        permit,
        ExchangeSource::ReverseProxy,
    );
    let started = exchange.started;
    selection.lease.started();
    exchange.attach_backend(&selection.lease);

    // Upstream request, in the order of `forward_request`.
    let head_request = head.method == Method::HEAD;
    let compression = &snapshot.envelope.config.compression;
    let compression_headers = (compression.enabled()
        && !head_request
        && head.headers.contains_key(http::header::ACCEPT_ENCODING))
    .then(|| crate::compression::request_headers(&head.headers));
    let rules = (frontend.cache.compiled_rules.as_ref().zip(ruled)).map(|(rules, ruled)| {
        if let Some(edited) = ruled.headers {
            crate::upstream::recycle_headers(std::mem::replace(&mut head.headers, edited));
        }
        Box::new(PendingRules {
            frontend: frontend.clone(),
            matched: ruled.matched,
            client: context.client_ip,
            query: ruled.query,
            headers: match rules.late_rules_read_request_headers() {
                true => crate::upstream::copy_headers(&head.headers, 0),
                false => HeaderMap::new(),
            },
        })
    });
    let headers = &mut head.headers;
    if let Ok(value) = crate::headers::header_value(&exchange.request_id) {
        headers.insert("x-request-id", value);
    }
    headers::strip_admin_cookie(headers);
    headers::strip_hop_by_hop(headers);
    headers.insert(
        HOST,
        if backend.preserve_host {
            site.host_header.clone()
        } else {
            backend.host_header.clone()
        },
    );
    crate::headers::apply(headers, &snapshot.headers.request);
    crate::headers::apply(headers, &frontend.headers.request);
    crate::headers::apply(headers, &route.headers.request);
    context.into_upstream(headers, frontend.forward_client_ip);
    pool.strip_affinity(headers);
    out.clear();
    out.extend_from_slice(head.method.as_str().as_bytes());
    out.push(b' ');
    out.extend_from_slice(match &target {
        Some(target) => target.as_bytes(),
        None => head
            .uri
            .path_and_query()
            .map_or("/", |target| target.as_str())
            .as_bytes(),
    });
    out.extend_from_slice(b" HTTP/1.1\r\n");
    crate::upstream::write_title_case_headers(out, headers);
    out.extend_from_slice(b"\r\n");
    crate::upstream::recycle_headers(std::mem::take(headers));

    out.extend_from_slice(&head.body);
    Ok(Sent {
        // One clock read serves both: preparing the request takes microseconds.
        started,
        limit: frontend
            .proxy_timeouts
            .response_header_timeout()
            .unwrap_or(state.header_timeout),
        route,
        selection,
        backend,
        exchange,
        cache_reason,
        compression_headers,
        head_request,
        upload: head.method != Method::GET && !head_request,
        request_bytes: head.body.len() as u64,
        rules,
    })
}
impl Sent {
    /// The response, when this path can answer with it.
    fn accept(
        &self,
        site: &Site,
        result: AttemptResult,
    ) -> Result<http::Response<UpstreamBody>, AttemptResult> {
        if self.request_bytes > 0 && !matches!(&result, Ok(Err(error)) if error.is_connect()) {
            self.selection.lease.bytes(self.request_bytes, true);
            self.exchange
                .request_bytes
                .fetch_add(self.request_bytes, Ordering::Relaxed);
            self.exchange
                .metrics
                .bytes_in
                .fetch_add(self.request_bytes, Ordering::Relaxed);
        }
        match result {
            Ok(Ok(response))
                if response.version() == Version::HTTP_11
                    && response.status() != StatusCode::SWITCHING_PROTOCOLS
                    && !self.route.pool.as_ref().is_some_and(|pool| {
                        pool.members.len() > 1
                            && pool
                                .settings
                                .retry
                                .retries_status(response.status().as_u16())
                    })
                    && !site
                        .frontend
                        .pages
                        .intercept_statuses
                        .contains(&response.status().as_u16()) =>
            {
                Ok(response)
            }
            result => Err(result),
        }
    }

    /// The general path answers this request.
    fn abandon(&mut self) {
        self.exchange.abandon();
        if let Some(rules) = &mut self.rules {
            rules.matched.clear();
        }
    }

    /// The general path continues with `result` as its own first attempt.
    fn hand_over(mut self, site: &Site, result: AttemptResult) -> Handover {
        self.abandon();
        Handover::new(Attempt {
            snapshot: site.snapshot.clone(),
            request_id: self.exchange.request_id.clone(),
            started: self.started,
            sent: self.started,
            request_bytes: self.exchange.request_bytes.load(Ordering::Relaxed),
            selection: self.selection,
            result,
        })
    }

    /// Response rules, in the order of `success_prepare`, `success_finish` and `observe`. The
    /// headers are `Some` when the response is to be compressed for them.
    fn finish(
        &mut self,
        conn: &Connection,
        site: &Site,
        head: &Head,
        mut upstream: http::Response<UpstreamBody>,
        received: Instant,
    ) -> (Response, UpstreamBody, Option<HeaderMap>) {
        let state = &conn.state;
        let (snapshot, frontend) = (&site.snapshot, &site.frontend);
        let backend_elapsed = received - self.started;
        let status = upstream.status();
        self.exchange
            .upstream_status
            .store(status.as_u16(), Ordering::Relaxed);
        self.selection
            .lease
            .response(status.as_u16(), backend_elapsed, true);
        let rules = self.rules.take();
        let late = rules.as_ref().and_then(|pending| {
            let rules = pending.rules().filter(|rules| rules.has_late_rules())?;
            Some((
                rules,
                pending,
                crate::acl::routing_path_view(head.uri.path()).ok()?,
            ))
        });
        let late = late.as_ref().map(|(rules, pending, path)| {
            let query = match &pending.query {
                Some(query) => query.as_deref(),
                None => head.uri.query(),
            };
            let headers = &pending.headers;
            let view = rule_view(site, head, path, query, headers, pending.client);
            (*rules, view)
        });
        if let Some((rules, view)) = &late {
            rules
                .response_overrides(view, status, upstream.headers())
                .apply_headers(upstream.headers_mut());
        }
        let skip_compression = crate::compression::no_transform(upstream.headers());
        let (parts, body) = upstream.into_parts();
        let mut response = Response::from_parts(parts, Body::empty());
        let headers = response.headers_mut();
        headers::strip_hop_by_hop(headers);
        apply_response_rules(headers, snapshot, Some(frontend), Some(&self.route), false);
        if let Some(pool) = &self.route.pool {
            pool.strip_affinity_response(headers);
        }
        if let Some(cookie) = self.selection.cookie.take() {
            headers.append(http::header::SET_COOKIE, cookie);
        }
        state.cache.bypass();
        self.exchange.record_cache_outcome(
            &state.cache,
            &frontend.id,
            &site.host,
            3,
            self.cache_reason,
        );
        frontend.cache.annotate_reason_transformed(
            headers,
            "BYPASS",
            0,
            0,
            self.cache_reason,
            false,
        );
        if let Some((rules, view)) = &late {
            rules.deliver(view, status, headers);
        }
        if frontend.timing_headers || frontend.backend_timing_header {
            response
                .extensions_mut()
                .insert(OriginTiming(backend_elapsed));
        }
        if frontend.backend_header {
            response
                .extensions_mut()
                .insert(OriginBackend(self.backend.id.clone()));
        }
        apply_timing_headers(&mut response, Some(frontend), &self.exchange);
        apply_backend_diagnostic_headers(&mut response, Some(frontend));
        finish_headers(
            &mut response,
            snapshot,
            Some(frontend),
            Some(conn.local),
            conn.tls,
            &self.exchange.request_id,
            &state.active_listeners.load(),
        );
        let compression = self
            .compression_headers
            .take()
            .filter(|_| !skip_compression && !body.is_end_stream())
            .filter(|headers| {
                crate::compression::preferred_encoding(
                    headers,
                    &snapshot.envelope.config.compression,
                )
                .is_some()
            });
        (response, body, compression)
    }
}

/// Rate limits this path has counted already, in the order global, virtual host, location.
#[derive(Clone)]
pub(crate) struct CheckedLimits {
    refused_at: usize,
    limited: crate::rate_limit::Limited,
}
pub(super) const GLOBAL_LIMIT: usize = 0;
pub(super) const VHOST_LIMIT: usize = 1;
pub(super) const ROUTE_LIMIT: usize = 2;
/// Runs `check`, unless the short path did it for this request.
pub(super) fn limit(
    extensions: &http::Extensions,
    level: usize,
    check: impl FnOnce() -> Result<(), crate::rate_limit::Limited>,
) -> Result<(), crate::rate_limit::Limited> {
    match extensions.get::<CheckedLimits>() {
        Some(checked) if level < checked.refused_at => Ok(()),
        Some(checked) if level == checked.refused_at => Err(checked.limited),
        _ => check(),
    }
}
impl CheckedLimits {
    /// Every limit was counted and allows the request.
    fn passed() -> Self {
        Self {
            refused_at: usize::MAX,
            limited: crate::rate_limit::Limited {
                retry_after_seconds: 0,
            },
        }
    }
}

/// Counts the request, last of all checks. `Some` when a limit refuses it.
fn check_limits(
    conn: &Connection,
    site: &Site,
    head: &Head,
    route: &CompiledRoute,
    client: std::net::IpAddr,
) -> Option<CheckedLimits> {
    let global = &site.snapshot.global_security.rate_limit;
    let vhost = &site.frontend.rate_limit;
    if !global.is_active() && !vhost.is_active() && !route.rate_limit.is_active() {
        return None;
    }
    let bypass = site.frontend.security_bypassed(client);
    let agent = head
        .headers
        .get(USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let check = |bucket: &str, settings: &crate::rate_limit::Settings| {
        conn.state.rate_limiter.check_with_user_agent(
            site.snapshot.envelope.revision,
            bucket,
            client,
            None,
            agent,
            settings,
        )
    };
    let refused = |refused_at, limited| {
        Some(CheckedLimits {
            refused_at,
            limited,
        })
    };
    if let Err(limited) = check(GLOBAL_LIMIT_BUCKET, global) {
        return refused(GLOBAL_LIMIT, limited);
    }
    if bypass {
        return None;
    }
    if let Err(limited) = check(&site.frontend.id, vhost) {
        return refused(VHOST_LIMIT, limited);
    }
    if route.rate_limit.is_active() {
        if let Err(limited) = check(&route_limit_bucket(&route.id), &route.rate_limit) {
            return refused(ROUTE_LIMIT, limited);
        }
    }
    None
}
pub(super) const GLOBAL_LIMIT_BUCKET: &str = "\u{1f}rustproxy-global-security";
pub(super) fn route_limit_bucket(route: &str) -> String {
    format!("\u{1f}location\u{1f}{route}")
}

/// The request is accepted: account for it like `observe`.
fn open_exchange(
    conn: &Connection,
    site: &Site,
    head: &Head,
    route: &CompiledRoute,
    context: &crate::forwarding::Context,
    permit: crate::runtime::RequestSlot,
    source: ExchangeSource,
) -> Arc<Exchange> {
    let (state, frontend) = (&conn.state, &site.frontend);
    #[cfg(test)]
    SERVED.with(|served| served.set(served.get() + 1));
    let started = Instant::now();
    if conn.http2 {
        &state.metrics.http2_requests
    } else {
        &state.metrics.http1_requests
    }
    .fetch_add(1, Ordering::Relaxed);
    let id = state.metrics.requests.fetch_add(1, Ordering::Relaxed) + 1;
    frontend.metrics.requests.fetch_add(1, Ordering::Relaxed);
    state.metrics.active.fetch_add(1, Ordering::Relaxed);
    frontend.metrics.active.fetch_add(1, Ordering::Relaxed);
    let client_ip = match conn.formatted_peer.raw_peer_text() {
        Some(text) if context.client_ip == conn.peer.ip() => text.to_owned(),
        None if context.client_ip == conn.peer.ip() => conn.peer.ip().to_string(),
        _ => context.client_ip.to_string(),
    };
    let user_agent = state
        .logs
        .capture_user_agent()
        .then(|| {
            head.headers
                .get(USER_AGENT)
                .and_then(|value| value.to_str().ok())
                .map(|value| log_prefix(value, 512))
        })
        .flatten();
    let exchange = Arc::new(Exchange {
        vhost_metrics: Some(frontend.metrics.clone()),
        vhost: Some(frontend.id.clone()),
        route: Mutex::new(Some(route.id.clone())),
        routed: Mutex::new(None),
        header_vars: Mutex::new(None),
        log_site: Mutex::new(None),
        source: AtomicU8::new(source as u8),
        cache_effective_enabled: AtomicU8::new(0),
        transform_effective_enabled: AtomicU8::new(0),
        backend: Mutex::new(None),
        id,
        request_id: request_id_hash(id),
        method: method_text(&head.method),
        host: log_prefix(site.host_header.to_str().unwrap_or(""), 253),
        path: log_prefix(head.uri.path(), 256),
        http_version: if conn.http2 { "2" } else { "1.1" },
        transport: if conn.http2 { "h2" } else { "h1" },
        websocket_bootstrap: None,
        websocket_phase: Mutex::new(None),
        websocket_error: Mutex::new(None),
        h3_reset_code: Mutex::new(None),
        upstream_status: AtomicU16::new(0),
        upstream_error: Mutex::new(None),
        client_ip: Mutex::new(Some(client_ip)),
        user_agent,
        country: Mutex::new(None),
        started,
        status: AtomicU16::new(500),
        cache_status: AtomicU16::new(0),
        cache_reason: Mutex::new("not_proxy_response"),
        cache_scope: Mutex::new(None),
        cache_outcome_recorded: AtomicBool::new(false),
        failed: AtomicBool::new(false),
        aborted: AtomicBool::new(false),
        client_body: AtomicU8::new(0),
        abandoned: AtomicBool::new(false),
        request_bytes: AtomicU64::new(0),
        response_bytes: AtomicU64::new(0),
        metrics: state.metrics.clone(),
        logs: state.logs.clone(),
        traffic: state.traffic.clone(),
        _permit: permit,
    });
    exchange.set_cache_enabled(frontend.cache.active_for(route.cache));
    exchange.set_transform_enabled(false);
    exchange
}

/// An answer from memory: a file of a Web Service or an object of the cache.
#[allow(clippy::large_enum_variant)]
enum Stored {
    File(FileAnswer),
    Object(Response, Arc<Exchange>),
}

/// Looks for a stored answer. `stream` allows files that are read from disk while they are sent.
async fn stored(
    conn: &Connection,
    site: &Site,
    head: &Head,
    admitted: &Admitted,
    stream: bool,
) -> Result<Stored, Next> {
    let route = &admitted.route;
    let mut file = None;
    if let (Some(path), CompiledSource::WebServer(service)) = (&admitted.file, &route.source) {
        if !site.frontend.timing_headers && !crate::compression::no_transform(&head.headers) {
            file = Some((path.as_str(), service.as_ref()));
        }
    }
    if admitted.cache_reason.is_none() {
        return cached(conn, site, head, admitted, file, stream).await;
    }
    let Some((path, service)) = file else {
        return Err(Next::General(None));
    };
    file_answer(
        conn,
        site,
        head,
        route,
        &admitted.context,
        service,
        path,
        None,
        stream,
    )
    .await
    .map(Stored::File)
}

/// Answers from the memory of the cache. A miss, a stale copy and every request that can change
/// the lookup (conditions, ranges, freshness, credentials) belong to the general path.
///
/// A file whose headers do not allow storing it is answered as in a Vhost without cache.
async fn cached(
    conn: &Connection,
    site: &Site,
    head: &Head,
    admitted: &Admitted,
    file: Option<(&str, &crate::web_server::CompiledService)>,
    stream: bool,
) -> Result<Stored, Next> {
    use http::header;
    let Admitted { route, context, .. } = admitted;
    let ruled = admitted.ruled();
    let (state, snapshot, frontend) = (&conn.state, &site.snapshot, &site.frontend);
    let settings = &frontend.cache;
    let special = head.headers.keys().any(|name| {
        matches!(
            *name,
            header::RANGE
                | header::IF_RANGE
                | header::IF_MATCH
                | header::IF_NONE_MATCH
                | header::IF_MODIFIED_SINCE
                | header::IF_UNMODIFIED_SINCE
                | header::CACHE_CONTROL
                | header::PRAGMA
                | header::AUTHORIZATION
                // Replaced on the way to the backend, and possibly part of the key.
                | header::FORWARDED
        ) || name.as_str().starts_with("x-")
            && (name.as_str().starts_with("x-forwarded-")
                || name == "x-real-ip"
                || name == "x-request-id")
    });
    if special
        || settings.proactive_refresh_enabled
        || [&snapshot.headers, &frontend.headers, &route.headers]
            .iter()
            .any(|rules| !rules.request.is_empty())
    {
        return Err(Next::General(None));
    }
    let Ok(path) = crate::acl::routing_path_view(head.uri.path()) else {
        return Err(Next::General(None));
    };
    let (plan, policy) = match &admitted.plan {
        Some((plan, policy)) => (*plan, policy),
        None => {
            let (plan, policy) = plan_cache(site, head, &path, ruled);
            (plan, &{ policy })
        }
    };
    if plan.force_cache()
        || policy.bypass_reason().is_some()
        || policy.revalidation_reason().is_some()
    {
        return Err(Next::General(None));
    }
    if let Some((path, service)) = file.filter(|(path, service)| {
        !crate::web_server::file_cache::peek(service, path, &head.headers).is_some_and(|entry| {
            let rendered = entry.rendered.read().unwrap_or_else(|e| e.into_inner());
            rendered.iter().any(|item| {
                item.cacheable
                    && std::ptr::eq(item.route.as_ptr(), Arc::as_ptr(route))
                    && std::ptr::eq(item.snapshot.as_ptr(), Arc::as_ptr(&site.snapshot))
            })
        })
    }) {
        let ignore_cookie = Some(plan.ignore_cookie());
        match file_answer(
            conn,
            site,
            head,
            route,
            context,
            service,
            path,
            ignore_cookie,
            stream,
        )
        .await
        {
            Ok(answer) => return Ok(Stored::File(answer)),
            Err(Next::General(_)) => {}
            Err(refused) => return Err(refused),
        }
    }
    let headers = ruled.headers.as_ref().unwrap_or(&head.headers);
    let without_cookie =
        (plan.ignore_cookie() && !plan.vcl_cookie_lookup() && headers.contains_key(header::COOKIE))
            .then(|| {
                let mut headers = headers.clone();
                headers.remove(header::COOKIE);
                headers
            });
    let mut variant = std::borrow::Cow::Borrowed(ruled.variant.as_str());
    if plan.vary_cookie() {
        plan.partition_credentials(headers, variant.to_mut());
    }
    let Some(ticket) = state.cache.ticket_scoped_for_config_variant(
        snapshot.envelope.revision,
        state.cache.revision(),
        &frontend.id,
        context.scheme,
        site.host_header.to_str().unwrap_or(""),
        &route.id,
        &ruled.suffix(&head.uri),
        without_cookie.as_ref().unwrap_or(headers),
        &variant,
    ) else {
        return Err(Next::General(None));
    };
    let ticket = ticket.with_varnish_compatible(settings.varnish_compatible);
    let Some(permit) = state.inflight.take() else {
        return Err(Next::General(None));
    };
    if let Some(limits) = check_limits(conn, site, head, route, context.client_ip) {
        return Err(Next::Limited(limits));
    }
    let Some(hit) = state.cache.get_fresh(&ticket) else {
        return Err(Next::Limited(CheckedLimits::passed()));
    };

    // In the order of `cache_lookup`, `web_source` and `observe`.
    let source = match &route.source {
        CompiledSource::WebServer(_) => ExchangeSource::WebServer,
        CompiledSource::ReverseProxy => ExchangeSource::ReverseProxy,
    };
    let exchange = open_exchange(conn, site, head, route, context, permit, source);
    exchange.record_cache_outcome(&state.cache, &frontend.id, &site.host, 1, "cache_hit");
    let head_request = head.method == Method::HEAD;
    let mut response = hit.response;
    settings.annotate_reason_transformed_freshness(
        response.headers_mut(),
        "HIT",
        hit.hits,
        hit.cache_status_ttl,
        "cache_hit",
        hit.transformed,
    );
    if hit.transformed {
        state.transform_metrics.record_cache_hit(&frontend.id);
    }
    settings.annotate_resident_age(response.headers_mut(), hit.resident_age_seconds);
    if head_request {
        *response.body_mut() = Body::empty();
    }
    if let (Some(rules), CompiledSource::ReverseProxy) = (&settings.compiled_rules, &route.source) {
        rules.count(&ruled.matched);
        let status = response.status();
        let query = ruled.query(&head.uri);
        let view = rule_view(site, head, &path, query, headers, context.client_ip);
        rules.deliver(&view, status, response.headers_mut());
    }
    apply_timing_headers(&mut response, Some(frontend), &exchange);
    apply_backend_diagnostic_headers(&mut response, Some(frontend));
    finish_headers(
        &mut response,
        snapshot,
        Some(frontend),
        Some(conn.local),
        conn.tls,
        &exchange.request_id,
        &state.active_listeners.load(),
    );
    let (negotiated, decoded) = crate::compression::negotiate_cached(
        response,
        &head.headers,
        snapshot.envelope.config.cache.max_object_bytes,
    )
    .await;
    response = negotiated;
    if let Some(decoded) = decoded {
        state
            .cache
            .record_hit_encoding(Some((frontend.id.as_str(), site.host.as_str())), decoded);
    }
    let global = &snapshot.envelope.config.compression;
    if global.enabled()
        && !head_request
        && head.headers.contains_key(header::ACCEPT_ENCODING)
        && crate::compression::preferred_encoding(&head.headers, global).is_some()
    {
        let mut compression = frontend.compression.resolve(global, global);
        if let CompiledSource::WebServer(service) = &route.source {
            compression = service.compression.resolve(global, &compression);
        }
        response = Box::pin(crate::compression::encode(
            response,
            &head.headers,
            &head.method,
            &compression,
        ))
        .await;
    }
    if let Some(encoding) = response
        .extensions()
        .get::<crate::compression::AppliedEncoding>()
        .copied()
    {
        state.metrics.record_compression(encoding);
        if let CompiledSource::WebServer(service) = &route.source {
            service.web_metrics.record_encoding(encoding);
        }
    }
    finish_status(state, &exchange, &response);
    Ok(Stored::Object(response, exchange))
}

/// Sends an object of the cache.
#[allow(clippy::too_many_arguments)]
async fn send_object<I>(
    io: &mut I,
    buf: &mut BytesMut,
    out: &mut Vec<u8>,
    timer: &mut Timer,
    conn: &Connection,
    head: &Head,
    mut response: Response,
    exchange: Arc<Exchange>,
) -> Next
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let head_request = head.method == Method::HEAD;
    let mut body = std::mem::replace(response.body_mut(), Body::empty());
    let encoding = encoding_of(&body);
    let keep_alive = head.keep_alive && !conn.stop.is_cancelled();
    out.clear();
    let keep_alive = write_head(
        out,
        &response,
        encoding,
        head_request,
        keep_alive,
        Instant::now(),
    );
    crate::upstream::recycle_headers(std::mem::take(response.headers_mut()));
    pause().await;
    let sent = send_body(
        io,
        buf,
        timer,
        out,
        &mut body,
        // The body is in memory: whatever is ready can leave with the head.
        |body| {
            let mut context = Context::from_waker(std::task::Waker::noop());
            match Pin::new(&mut **body).poll_frame(&mut context) {
                Poll::Ready(Some(frame)) => frame.map(Some),
                Poll::Ready(None) | Poll::Pending => Ok(None),
            }
        },
        encoding == Encoding::Chunked,
        None,
        |bytes| {
            exchange.response_bytes.fetch_add(bytes, Ordering::Relaxed);
            exchange
                .metrics
                .bytes_out
                .fetch_add(bytes, Ordering::Relaxed);
        },
    )
    .await;
    match sent {
        Ok(()) if keep_alive => Next::Continue,
        Ok(()) => Next::Close,
        Err(BodyFailure::Client(error)) => {
            exchange.aborted.store(true, Ordering::Relaxed);
            Next::Failed(error.to_string())
        }
        Err(BodyFailure::Backend(error)) => {
            exchange.failed.store(true, Ordering::Relaxed);
            Next::Failed(format!("error from user's Body stream: {error}"))
        }
        Err(BodyFailure::TimedOut) => Next::Failed("body idle timeout".into()),
    }
}

/// Wire form of a stored file answer, valid for one configuration, route and listener.
pub(crate) struct RenderedFile {
    snapshot: std::sync::Weak<Snapshot>,
    route: std::sync::Weak<CompiledRoute>,
    listeners: Arc<Vec<crate::vhost::Listener>>,
    local: SocketAddr,
    tls: bool,
    /// Encoding the client prefers, and the one that was applied.
    preferred: Option<crate::compression::AppliedEncoding>,
    applied: Option<crate::compression::AppliedEncoding>,
    /// Vhost with a cache: whether it ignores cookies for this path.
    cache: Option<bool>,
    /// The cache of the Vhost may store this file, so it answers. Nothing else is filled in.
    cacheable: bool,
    /// Fields for HTTP/2, and the one with the request id.
    headers: HeaderMap,
    id_field: Option<http::HeaderName>,
    /// Status line and fields without `Connection`, `Date` and the final empty line.
    head: Vec<u8>,
    /// Position of the request id in `head`.
    request_id: Option<usize>,
    body: Bytes,
}
/// Kept forms of one file: encodings, routes and addresses.
const MAX_RENDERED: usize = 8;

/// A file that is accounted for and ready to be sent.
struct FileAnswer {
    entry: Arc<crate::web_server::file_cache::Entry>,
    rendered: Arc<RenderedFile>,
    file: Option<std::fs::File>,
    exchange: Arc<Exchange>,
    route: Arc<CompiledRoute>,
    now: Instant,
}
impl FileAnswer {
    fn service(&self) -> &crate::web_server::CompiledService {
        match &self.route.source {
            CompiledSource::WebServer(service) => service,
            CompiledSource::ReverseProxy => unreachable!("files come from a Web Service"),
        }
    }
}

/// `cache` is set in a Vhost with a cache, see [`RenderedFile::cache`].
#[allow(clippy::too_many_arguments)]
async fn file_answer(
    conn: &Connection,
    site: &Site,
    head: &Head,
    route: &Arc<CompiledRoute>,
    context: &crate::forwarding::Context,
    service: &crate::web_server::CompiledService,
    path: &str,
    cache: Option<bool>,
    stream: bool,
) -> Result<FileAnswer, Next> {
    let (state, frontend) = (&conn.state, &site.frontend);
    let now = Instant::now();
    let hide_server = frontend.server_header.hidden();
    let request_context = || crate::web_server::RequestContext {
        client_ip: context.client_ip,
        client_port: Some(conn.peer.port()),
        server_name: site.host.clone(),
        server_port: conn.local.port(),
        tls: conn.tls,
        version: Version::HTTP_11,
        authenticated_user: None,
        hide_server,
    };
    let Some(entry) = crate::web_server::file_cache::answer(
        service,
        &head.method,
        &head.headers,
        &head.uri,
        path,
        now,
        request_context,
    )
    .await
    else {
        return Err(Next::General(None));
    };
    let head_request = head.method == Method::HEAD;
    if entry.on_disk.is_some() && !head_request && !stream {
        return Err(Next::General(None));
    }
    let global = &site.snapshot.envelope.config.compression;
    let mut preferred = None;
    let mut settings = None;
    if global.enabled() && !head_request && head.headers.contains_key(http::header::ACCEPT_ENCODING)
    {
        let resolved = service
            .compression
            .resolve(global, &frontend.compression.resolve(global, global));
        if resolved.enabled()
            && crate::compression::preferred_encoding(&head.headers, global).is_some()
        {
            preferred = crate::compression::preferred_encoding(&head.headers, &resolved);
        }
        settings = Some(resolved);
    }
    let rendered = {
        let listeners = state.active_listeners.load();
        entry
            .rendered
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|item| {
                item.preferred == preferred
                    && item.cache == cache
                    && std::ptr::eq(item.route.as_ptr(), Arc::as_ptr(route))
                    && std::ptr::eq(item.snapshot.as_ptr(), Arc::as_ptr(&site.snapshot))
                    && item.local == conn.local
                    && item.tls == conn.tls
                    && Arc::ptr_eq(&item.listeners, &listeners)
            })
            .cloned()
    };
    let rendered = match rendered {
        Some(rendered) => rendered,
        None => {
            let render = render_file(conn, site, head, route, &entry, preferred, settings, cache);
            let Some(rendered) = Box::pin(render).await else {
                return Err(Next::General(None));
            };
            rendered
        }
    };
    if rendered.cacheable {
        return Err(Next::General(None));
    }
    let file = match entry.on_disk {
        Some(_) if !head_request => match entry.open(service) {
            Some(file) => Some(file),
            None => return Err(Next::General(None)),
        },
        _ => None,
    };
    let Some(permit) = state.inflight.take() else {
        return Err(Next::General(None));
    };
    if let Some(limits) = check_limits(conn, site, head, route, context.client_ip) {
        return Err(Next::Limited(limits));
    }
    let exchange = open_exchange(
        conn,
        site,
        head,
        route,
        context,
        permit,
        ExchangeSource::WebServer,
    );
    match cache {
        Some(_) => {
            state.cache.count_miss();
            exchange.record_cache_outcome(
                &state.cache,
                &frontend.id,
                &site.host,
                2,
                UNCACHEABLE_FILE,
            );
        }
        None => exchange.record_cache_outcome(
            &state.cache,
            &frontend.id,
            &site.host,
            3,
            "cache_disabled",
        ),
    }
    exchange
        .status
        .store(entry.status.as_u16(), Ordering::Relaxed);
    exchange.finish_cache_outcome(&state.cache);
    service
        .web_metrics
        .record_file(entry.status, now.elapsed(), &head.method);
    if let Some(encoding) = rendered.applied {
        state.metrics.record_compression(encoding);
        service.web_metrics.record_encoding(encoding);
    }
    Ok(FileAnswer {
        entry,
        rendered,
        file,
        exchange,
        route: route.clone(),
        now,
    })
}
/// The reason the general path gives for a file that the cache of its Vhost may not store.
const UNCACHEABLE_FILE: &str = "response_headers_policy";

async fn send_stored_file<I>(
    io: &mut I,
    out: &mut Vec<u8>,
    conn: &Connection,
    head: &Head,
    mut answer: FileAnswer,
) -> Next
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let file = answer.file.take();
    let service = answer.service();
    let FileAnswer {
        entry,
        rendered,
        exchange,
        now,
        ..
    } = &answer;
    let head_request = head.method == Method::HEAD;
    let keep_alive = head.keep_alive && !conn.stop.is_cancelled();
    out.clear();
    out.extend_from_slice(&rendered.head);
    if let Some(at) = rendered.request_id {
        out[at..at + exchange.request_id.len()].copy_from_slice(exchange.request_id.as_bytes());
    }
    if !keep_alive {
        out.extend_from_slice(b"connection: close\r\n");
    }
    write_date(out, *now);
    out.extend_from_slice(b"\r\n");
    if let (Some(length), Some(file)) = (entry.on_disk, file) {
        let sendfile = service.sendfile == crate::web_server::SendfileMode::Auto;
        let sent = send_file(io, out, file, length, sendfile, |bytes| {
            exchange.response_bytes.fetch_add(bytes, Ordering::Relaxed);
            exchange
                .metrics
                .bytes_out
                .fetch_add(bytes, Ordering::Relaxed);
            service
                .web_metrics
                .response_bytes
                .fetch_add(bytes, Ordering::Relaxed);
        })
        .await;
        out.clear();
        return match sent {
            Ok(()) if keep_alive => Next::Continue,
            Ok(()) => Next::Close,
            Err(error) => {
                exchange.aborted.store(true, Ordering::Relaxed);
                Next::Failed(error.to_string())
            }
        };
    }
    let body: &[u8] = if head_request { b"" } else { &rendered.body };
    pause().await;
    let sent = if body.len() <= COALESCE {
        out.extend_from_slice(body);
        io.write_all(out).await
    } else {
        write_vectored_all(io, &mut [IoSlice::new(out), IoSlice::new(body)]).await
    };
    let sent = match sent {
        Ok(()) => io.flush().await,
        error => error,
    };
    out.clear();
    if let Err(error) = sent {
        exchange.aborted.store(true, Ordering::Relaxed);
        return Next::Failed(error.to_string());
    }
    let bytes = body.len() as u64;
    exchange.response_bytes.fetch_add(bytes, Ordering::Relaxed);
    exchange
        .metrics
        .bytes_out
        .fetch_add(bytes, Ordering::Relaxed);
    service
        .web_metrics
        .response_bytes
        .fetch_add(bytes, Ordering::Relaxed);
    if keep_alive {
        Next::Continue
    } else {
        Next::Close
    }
}

/// Applies the response rules in the order of `web_source` and `observe`. `None` when the
/// result cannot be reused, for example because a rule sets its own `Date`.
#[allow(clippy::too_many_arguments)]
async fn render_file(
    conn: &Connection,
    site: &Site,
    head: &Head,
    route: &Arc<CompiledRoute>,
    entry: &crate::web_server::file_cache::Entry,
    preferred: Option<crate::compression::AppliedEncoding>,
    settings: Option<crate::compression::Settings>,
    cache: Option<bool>,
) -> Option<Arc<RenderedFile>> {
    let (snapshot, frontend) = (&site.snapshot, &site.frontend);
    let mut response = Response::new(Body::empty());
    *response.status_mut() = entry.status;
    *response.headers_mut() = entry.headers.clone();
    if crate::compression::no_transform(response.headers()) {
        response.extensions_mut().insert(crate::compression::Skip);
    }
    apply_response_rules(
        response.headers_mut(),
        snapshot,
        Some(frontend),
        Some(route),
        false,
    );
    let mut cacheable = false;
    if let Some(ignore_cookie) = cache {
        // The decisions of `web_source`.
        let settings = &frontend.cache;
        let plan = |headers: &HeaderMap| {
            crate::cache::plan(entry.status, headers, settings, Duration::ZERO).is_some()
        };
        let stated = [
            http::header::CACHE_CONTROL,
            http::header::EXPIRES,
            http::header::SET_COOKIE,
            http::header::VARY,
        ]
        .iter()
        .any(|name| entry.headers.contains_key(name));
        crate::cache::normalize_static_cookie_vary(
            entry.status,
            response.headers_mut(),
            settings,
            Duration::ZERO,
            ignore_cookie,
            &crate::cache::ResponseOverrides::NONE,
        );
        cacheable = (!stated || plan(&entry.headers))
            && !(ignore_cookie && crate::cache::varies_on(response.headers(), "cookie"))
            && plan(response.headers());
    }
    let (outcome, reason) = match cache {
        Some(_) => ("MISS", UNCACHEABLE_FILE),
        None => ("BYPASS", "cache_disabled"),
    };
    frontend.cache.annotate_reason_transformed(
        response.headers_mut(),
        outcome,
        0,
        0,
        reason,
        false,
    );
    apply_backend_diagnostic_headers(&mut response, Some(frontend));
    let listeners = conn.state.active_listeners.load_full();
    let request_id = request_id_hash(0);
    finish_headers(
        &mut response,
        snapshot,
        Some(frontend),
        Some(conn.local),
        conn.tls,
        &request_id,
        &listeners,
    );
    let mut body = entry.body.clone();
    if cacheable {
        body = Bytes::new();
    } else if let (Some(_), Some(settings), Some(length)) = (preferred, &settings, entry.on_disk) {
        // Only the decision is needed: large files are compressed on the general path.
        let probe = http_body_util::Full::new(Bytes::from_static(b"-"));
        *response.body_mut() = Body::new(OfLength {
            body: probe,
            length,
        });
        response =
            crate::compression::encode(response, &head.headers, &Method::GET, settings).await;
        if response
            .extensions()
            .get::<crate::compression::AppliedEncoding>()
            .is_some()
        {
            return None;
        }
        *response.body_mut() = Body::empty();
    } else if let (Some(_), Some(settings)) = (preferred, &settings) {
        *response.body_mut() = Body::from(body);
        response =
            crate::compression::encode(response, &head.headers, &Method::GET, settings).await;
        let encoded = std::mem::replace(response.body_mut(), Body::empty());
        body = http_body_util::BodyExt::collect(encoded)
            .await
            .ok()?
            .to_bytes();
    }
    let applied = response
        .extensions()
        .get::<crate::compression::AppliedEncoding>()
        .copied();
    let encoding = match entry.on_disk.unwrap_or(body.len() as u64) {
        0 => Encoding::Empty,
        length => Encoding::Length(length),
    };
    let mut bytes = Vec::with_capacity(1024);
    let written = write_fields(&mut bytes, &response, encoding, false);
    if written.date || written.close {
        return None;
    }
    let position = bytes
        .windows(request_id.len())
        .position(|part| part == request_id.as_bytes());
    let mut headers = std::mem::take(response.headers_mut());
    if let (Encoding::Length(length), false) =
        (encoding, headers.contains_key(http::header::CONTENT_LENGTH))
    {
        headers.insert(http::header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    let id_field = headers
        .iter()
        .find(|(_, value)| value.as_bytes() == request_id.as_bytes())
        .map(|(name, _)| name.clone());
    let rendered = Arc::new(RenderedFile {
        cache,
        cacheable,
        headers,
        id_field,
        snapshot: Arc::downgrade(snapshot),
        route: Arc::downgrade(route),
        listeners,
        local: conn.local,
        tls: conn.tls,
        preferred,
        applied,
        head: bytes,
        request_id: position,
        body,
    });
    let extra = applied.map_or(0, |_| rendered.body.len()) + 2 * rendered.head.len() + 512;
    let mut kept = entry.rendered.write().unwrap_or_else(|e| e.into_inner());
    if kept.len() < MAX_RENDERED && entry.charge(extra) {
        kept.push(rendered.clone());
    }
    Some(rendered)
}

/// Body with a stated length that is never sent.
struct OfLength {
    body: http_body_util::Full<Bytes>,
    length: u64,
}
impl HttpBody for OfLength {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, Self::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }
    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact(self.length)
    }
}

/// Sends `length` bytes of `file` behind the head in `out`. `sent` counts the file bytes.
async fn send_file<I>(
    io: &mut I,
    out: &[u8],
    file: std::fs::File,
    length: u64,
    sendfile: bool,
    mut sent: impl FnMut(u64),
) -> io::Result<()>
where
    I: AsyncRead + AsyncWrite + Unpin + 'static,
{
    use std::os::unix::fs::FileExt;
    let truncated = || io::Error::new(io::ErrorKind::UnexpectedEof, "file became shorter");
    let mut offset = 0u64;
    let mut head = out;
    #[cfg(target_os = "linux")]
    if let Some(tcp) = plain_tcp(io).filter(|_| sendfile) {
        use std::os::fd::AsRawFd;
        use tokio::io::Interest;
        let (socket, source) = (tcp.as_raw_fd(), file.as_raw_fd());
        // Full segments only until the end of the file. Without it the head and each part of the
        // file end in a small one, which costs about a tenth of the speed.
        let cork = |on: libc::c_int| unsafe {
            libc::setsockopt(
                socket,
                libc::IPPROTO_TCP,
                libc::TCP_CORK,
                (&raw const on).cast(),
                std::mem::size_of_val(&on) as libc::socklen_t,
            );
        };
        cork(1);
        while !head.is_empty() {
            let flags = libc::MSG_NOSIGNAL;
            let written = tcp
                .async_io(Interest::WRITABLE, || {
                    match unsafe { libc::send(socket, head.as_ptr().cast(), head.len(), flags) } {
                        written @ 0.. => Ok(written as usize),
                        _ => Err(io::Error::last_os_error()),
                    }
                })
                .await?;
            head = &head[written..];
        }
        while offset < length {
            let count = (length - offset).min(1 << 20) as usize;
            let result = tcp
                .async_io(Interest::WRITABLE, || {
                    let mut at = offset as libc::off_t;
                    match unsafe { libc::sendfile(socket, source, &mut at, count) } {
                        written @ 0.. => Ok(written as u64),
                        _ => Err(io::Error::last_os_error()),
                    }
                })
                .await;
            match result {
                Ok(0) => return Err(truncated()),
                Ok(written) => {
                    offset += written;
                    sent(written);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                // Not every filesystem supports it.
                Err(error)
                    if offset == 0
                        && matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) =>
                {
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        cork(0);
        if offset == length {
            return Ok(());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = sendfile;
    let mut buffer = vec![0u8; length.min(FILE_CHUNK as u64) as usize];
    while offset < length {
        let want = (length - offset).min(buffer.len() as u64) as usize;
        let read = match file.read_at(&mut buffer[..want], offset) {
            Ok(0) => return Err(truncated()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        write_vectored_all(io, &mut [IoSlice::new(head), IoSlice::new(&buffer[..read])]).await?;
        head = b"";
        offset += read as u64;
        sent(read as u64);
    }
    io.flush().await
}
const FILE_CHUNK: usize = 128 * 1024;

/// The socket itself, when nothing (TLS) stands between it and the response.
fn plain_tcp<I: 'static>(io: &I) -> Option<&tokio::net::TcpStream> {
    let io = io as &dyn std::any::Any;
    #[cfg(target_os = "linux")]
    if let Some(io) = io.downcast_ref::<crate::server::sendfile::SendfileIo>() {
        return Some(io.tcp());
    }
    io.downcast_ref()
}

/// Short path for the streams of one HTTP/2 connection.
pub(crate) struct Streams {
    conn: Connection,
    site: Mutex<Option<Arc<Site>>>,
}
impl Streams {
    pub(crate) fn new(conn: Connection) -> Self {
        Self {
            conn,
            site: Mutex::default(),
        }
    }

    /// Answers `request`, or returns it for the general path. `stream` ends with the response.
    pub(crate) async fn respond(
        &self,
        request: http::Request<hyper::body::Incoming>,
        stream: H2StreamLease,
    ) -> Result<Response, Box<(http::Request<hyper::body::Incoming>, H2StreamLease)>> {
        let Some(authority) = simple_stream(&request, self.conn.tls) else {
            return Err(Box::new((request, stream)));
        };
        let site = {
            let mut kept = self.site.lock().unwrap_or_else(|e| e.into_inner());
            match &*kept {
                Some(site)
                    if site.host_header.as_bytes() == authority.as_str().as_bytes()
                        && Arc::ptr_eq(&site.snapshot, &self.conn.state.config.load()) =>
                {
                    Some(site.clone())
                }
                _ => crate::headers::header_value(authority.as_str())
                    .ok()
                    .and_then(|header| current_site(&mut kept, &self.conn, &header).cloned()),
            }
        };
        let Some(site) = site else {
            return Err(Box::new((request, stream)));
        };
        let (mut parts, body) = request.into_parts();
        let mut head = Head {
            raw: Bytes::new(),
            method: parts.method.clone(),
            uri: parts.uri.clone(),
            headers: std::mem::take(&mut parts.headers),
            keep_alive: true,
            body: Bytes::new(),
        };
        let mut original = None;
        match self.answer(&site, &mut head, &mut original).await {
            Ok(answer) => {
                if let Some(original) = original {
                    crate::upstream::recycle_headers(original);
                }
                Ok(answer.into_response(&self.conn.state, &head, stream))
            }
            Err(next) => {
                parts.headers = original.unwrap_or(head.headers);
                match next {
                    Next::General(Some(handover)) => {
                        parts.extensions.insert(handover);
                    }
                    Next::Limited(limits) => {
                        parts.extensions.insert(limits);
                    }
                    _ => {}
                }
                Err(Box::new((http::Request::from_parts(parts, body), stream)))
            }
        }
    }

    /// `original` keeps the request headers once `head` is used up.
    async fn answer(
        &self,
        site: &Arc<Site>,
        head: &mut Head,
        original: &mut Option<HeaderMap>,
    ) -> Result<StreamAnswer, Next> {
        let conn = &self.conn;
        let state = &conn.state;
        let Some(admitted) = admit(conn, site, head) else {
            return Err(Next::General(None));
        };
        if admitted.file.is_some() || admitted.cache_reason.is_none() {
            return Ok(match stored(conn, site, head, &admitted, false).await? {
                Stored::File(answer) => StreamAnswer::File(answer),
                Stored::Object(response, exchange) => {
                    StreamAnswer::General(response, exchange, state.body_idle_timeout)
                }
            });
        }
        let working = crate::upstream::copy_headers(&head.headers, 12);
        *original = Some(std::mem::replace(&mut head.headers, working));
        let mut out = Vec::with_capacity(1024);
        let mut sent = start_exchange(conn, site, head, admitted, &mut out)?;
        let result = match tokio::time::timeout(
            sent.limit,
            sent.backend
                .client
                .exchange_head(&out, sent.head_request, true),
        )
        .await
        {
            Ok(Some(result)) => Ok(result),
            Ok(None) => {
                sent.abandon();
                return Err(Next::General(None));
            }
            Err(elapsed) => Err(elapsed),
        };
        let upstream = match sent.accept(site, result) {
            Ok(upstream) => upstream,
            Err(result) => return Err(Next::General(Some(sent.hand_over(site, result)))),
        };
        let (mut response, body, compression) =
            sent.finish(conn, site, head, upstream, Instant::now());
        let idle = site
            .frontend
            .proxy_timeouts
            .read_timeout()
            .unwrap_or(state.body_idle_timeout);
        let Some(accepted) = &compression else {
            finish_status(state, &sent.exchange, &response);
            return Ok(StreamAnswer::Backend(response, body, sent.exchange, idle));
        };
        *response.body_mut() = Body::new(body);
        {
            let global = &site.snapshot.envelope.config.compression;
            let settings = site.frontend.compression.resolve(global, global);
            response = Box::pin(crate::compression::encode(
                response,
                accepted,
                &head.method,
                &settings,
            ))
            .await;
            if let Some(encoding) = response
                .extensions()
                .get::<crate::compression::AppliedEncoding>()
            {
                state.metrics.record_compression(*encoding);
            }
        }
        finish_status(state, &sent.exchange, &response);
        Ok(StreamAnswer::General(response, sent.exchange, idle))
    }
}

/// Answer to one HTTP/2 stream. The layers of its body get one allocation together.
#[allow(clippy::large_enum_variant)]
enum StreamAnswer {
    File(FileAnswer),
    Backend(Response, UpstreamBody, Arc<Exchange>, Duration),
    General(Response, Arc<Exchange>, Duration),
}
impl StreamAnswer {
    fn into_response(self, state: &App, head: &Head, stream: H2StreamLease) -> Response {
        fn body<B>(inner: B, exchange: Arc<Exchange>, idle: Duration, stream: H2StreamLease) -> Body
        where
            B: HttpBody<Data = Bytes> + Send + Unpin + 'static,
            B::Error: super::body::BodyError,
        {
            let metered = MeteredBody::new(inner, exchange, Direction::Response, idle);
            Body::new(H2TrackedBody::new(metered, stream))
        }
        match self {
            Self::File(answer) => {
                let (response, content) = file_response(answer, head);
                response.map(|empty| match content {
                    Some((bytes, exchange)) => {
                        let content = http_body_util::Full::new(bytes);
                        body(content, exchange, state.body_idle_timeout, stream)
                    }
                    None => Body::new(H2TrackedBody::new(empty, stream)),
                })
            }
            Self::Backend(response, content, exchange, idle) => {
                response.map(|_| body(content, exchange, idle, stream))
            }
            Self::General(response, exchange, idle) => {
                response.map(|content| body(content, exchange, idle, stream))
            }
        }
    }
}

/// The authority of an HTTP/2 request that can use this path, with the checks of
/// `effective_host`.
fn simple_stream(
    request: &http::Request<hyper::body::Incoming>,
    tls: bool,
) -> Option<&http::uri::Authority> {
    let headers = request.headers();
    let simple = matches!(*request.method(), Method::GET | Method::HEAD)
        && request.version() == Version::HTTP_2
        && request.body().is_end_stream()
        && request.uri().scheme_str() == Some(if tls { "https" } else { "http" })
        && headers.keys().all(|name| {
            !matches!(
                *name,
                HOST | http::header::CONTENT_LENGTH
                    | http::header::TRANSFER_ENCODING
                    | http::header::CONNECTION
                    | http::header::UPGRADE
                    | http::header::EXPECT
                    | http::header::TE
                    | http::header::TRAILER
            ) && !headers::ambiguous_name(name.as_str())
        });
    request.uri().authority().filter(|_| simple)
}

/// The response without its content, which comes separately when there is any.
fn file_response(answer: FileAnswer, head: &Head) -> (Response, Option<(Bytes, Arc<Exchange>)>) {
    let rendered = &answer.rendered;
    let mut response = Response::new(Body::empty());
    *response.status_mut() = answer.entry.status;
    *response.headers_mut() = rendered.headers.clone();
    if let Some(name) = &rendered.id_field {
        if let Ok(value) = crate::headers::header_value(&answer.exchange.request_id) {
            response.headers_mut().insert(name.clone(), value);
        }
    }
    if head.method != Method::HEAD && !rendered.body.is_empty() {
        answer
            .service()
            .web_metrics
            .response_bytes
            .fetch_add(rendered.body.len() as u64, Ordering::Relaxed);
        let content = rendered.body.clone();
        return (response, Some((content, answer.exchange)));
    }
    (response, None)
}

fn finish_status(state: &App, exchange: &Exchange, response: &Response) {
    exchange
        .status
        .store(response.status().as_u16(), Ordering::Relaxed);
    exchange.finish_cache_outcome(&state.cache);
}

fn stated_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(http::header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

fn encoding_of(body: &impl HttpBody) -> Encoding {
    if body.is_end_stream() {
        return Encoding::Empty;
    }
    match body.size_hint().exact() {
        Some(0) => Encoding::Empty,
        Some(length) => Encoding::Length(length),
        None => Encoding::Chunked,
    }
}

/// `Elapsed` has no public constructor.
async fn elapsed() -> tokio::time::error::Elapsed {
    loop {
        if let Err(error) = tokio::time::timeout(Duration::ZERO, std::future::pending::<()>()).await
        {
            return error;
        }
    }
}

/// Stream whose first bytes were already read.
pub(crate) struct Replayed<I> {
    read: Bytes,
    inner: I,
}
impl<I> Replayed<I> {
    pub(crate) fn new(read: Bytes, inner: I) -> Self {
        Self { read, inner }
    }
}
impl<I: AsyncRead + Unpin> AsyncRead for Replayed<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if !self.read.is_empty() {
            let take = self.read.len().min(buf.remaining());
            buf.put_slice(&self.read.split_to(take));
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl<I: AsyncWrite + Unpin> AsyncWrite for Replayed<I> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        slices: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, slices)
    }
    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
include!("lean_tests.rs");
