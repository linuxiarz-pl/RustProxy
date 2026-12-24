//! Short HTTP/1.1 path for simple reverse-proxy requests.
//!
//! The general path (Hyper, axum, `observe`, `forward`) supports every feature and pays for it
//! on each request. This module serves only GET and HEAD requests without a body whose route
//! needs nothing but routing, access rules, static header rules, balancing, statistics and logs.
//! It uses the same functions for each of those steps.
//!
//! Everything else is handed over, never reimplemented:
//! - a request that does not qualify goes to the general path together with the bytes already
//!   read, and the connection stays there;
//! - a backend failure, or a response that needs more than header rules, is handed over as a
//!   [`Handover`]: the general path then treats it as the result of its own first attempt, so
//!   retries, error pages, logs and health accounting have one implementation.
//!
//! No request byte is interpreted differently: heads are parsed by `httparse`, as in Hyper, and
//! anything unusual (bodies, `Transfer-Encoding`, `Upgrade`, HTTP/1.0, malformed heads) is not
//! answered here.
use super::*;
use crate::{
    balance::Selection,
    config::{CompiledFrontend, CompiledRoute, CompiledSource, Snapshot},
    forwarding::PeerFormatting,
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

pub(crate) struct Connection {
    pub state: Arc<App>,
    pub peer: SocketAddr,
    pub local: SocketAddr,
    pub tls: bool,
    pub formatted_peer: Arc<PeerFormatting>,
    pub lease: Arc<ConnectionLease>,
    pub stop: CancellationToken,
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
}
#[allow(clippy::large_enum_variant)]
enum Parsed {
    Head(Head),
    Partial,
    /// Not for this path; `buf` still holds the request.
    Other,
}

fn parse_request(buf: &mut BytesMut) -> Parsed {
    let mut lines = [const { MaybeUninit::uninit() }; MAX_HEADERS];
    let mut spans = [[0u32; 4]; MAX_HEADERS];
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
        _ => return Parsed::Other,
    };
    let (Some(1), Some(target)) = (parsed.version, parsed.path) else {
        return Parsed::Other;
    };
    if !target.starts_with('/') {
        return Parsed::Other;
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
        *span = [name, name_end, value, value + line.value.len()].map(|at| at as u32);
    }
    // From here on the bytes are owned by `raw`; `restore` puts them back.
    let raw = buf.split_to(used).freeze();
    let Ok(uri) = Uri::from_maybe_shared(raw.slice(target)) else {
        restore(buf, raw);
        return Parsed::Other;
    };
    let mut headers = crate::upstream::spare_headers();
    headers.reserve(count + 12);
    let mut keep_alive = true;
    let mut hosts = 0;
    for span in &spans[..count] {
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
            http::header::CONTENT_LENGTH
            | http::header::TRANSFER_ENCODING
            | http::header::UPGRADE
            | http::header::EXPECT
            | http::header::TE
            | http::header::TRAILER => false,
            _ => name.as_str() != "http2-settings",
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
        raw,
        method,
        uri,
        headers,
        keep_alive,
    })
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
            && !frontend.transform.enabled
            && frontend.cache.compiled_rules.is_none()
            && !global.country_access.needs_geoip()
            && !global.rate_limit.needs_geoip()
            && !global.rate_limit.is_active()
            && !frontend.rate_limit.needs_geoip()
            && !frontend.rate_limit.is_active()
            && !frontend
                .profile_policies
                .iter()
                .any(|profile| profile.countries.needs_geoip())
            && snapshot
                .not_found_host_on(&host, conn.local, conn.tls)
                .is_none();
        simple.then(|| Self {
            host_header: header.clone(),
            host,
            frontend,
            snapshot,
        })
    }
}

/// A request that passed every check, before any side effect.
struct Admitted {
    route: Arc<CompiledRoute>,
    context: crate::forwarding::Context,
    cache_reason: &'static str,
    /// Rewritten origin path with query; `None` keeps the request target.
    target: Option<String>,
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
        || !matches!(route.source, CompiledSource::ReverseProxy)
        || route.pool.is_none()
        || !route
            .frontend
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, frontend))
        || !route.policy.is_empty()
        || route.headers.has_templates()
        || route.headers.has_wire_rules()
        || route.rate_limit.is_active()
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
    let cache_reason = crate::cache::request_gate(
        crate::cache::GateInput {
            sticky_cookie: route
                .pool
                .as_ref()
                .is_some_and(|pool| pool.cookie_affinity()),
            cache_enabled: frontend.cache.enabled,
            route_disabled: route.cache == Some(false),
            ..Default::default()
        },
        crate::cache::RuleGate::None,
    )?;
    let target = match route.rewritten_path(&path).ok()? {
        None => None,
        Some(rewritten) => {
            let mut target = encoded_origin_path(&rewritten)?;
            if let Some(query) = head.uri.query() {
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
                    keep_alive = false;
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
    if !keep_alive && !close_written {
        out.extend_from_slice(b"connection: close\r\n");
    }
    if !date_written {
        write_date(out, now);
    }
    out.extend_from_slice(b"\r\n");
    keep_alive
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
    I: AsyncRead + AsyncWrite + Unpin,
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
}

pub(crate) async fn serve<I>(mut io: I, conn: &Connection) -> Outcome<I>
where
    I: AsyncRead + AsyncWrite + Unpin,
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
                    Parsed::Partial if reads < MAX_HEAD_READS && buf.len() < MAX_HEAD => {}
                    _ => return general(io, buf, None),
                }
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
                    let _ = io.shutdown().await;
                    return Outcome::Closed;
                }
                Some(Err(_)) if buf.is_empty() && served => return Outcome::Closed,
                Some(Ok(0)) => return general(io, buf, None),
                Some(Ok(_)) => {}
                Some(Err(error)) => return Outcome::Failed(format!("connection error: {error}")),
                None if conn.stop.is_cancelled() && buf.is_empty() => {
                    let _ = io.shutdown().await;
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
                let _ = io.shutdown().await;
                return Outcome::Closed;
            }
            Next::Failed(text) => return Outcome::Failed(text),
            Next::General(handover) => {
                restore(&mut buf, raw);
                return general(io, buf, handover);
            }
        }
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
    site: &mut Option<Site>,
    conn: &Connection,
    mut head: Head,
) -> Next
where
    I: AsyncRead + AsyncWrite + Unpin,
{
    let state = &conn.state;
    if conn.lease.early_data_pending() {
        return Next::General(None);
    }
    {
        let current = state.config.load();
        let Some(header) = head.headers.get(HOST) else {
            return Next::General(None);
        };
        if !site.as_ref().is_some_and(|site| {
            Arc::ptr_eq(&site.snapshot, &current) && site.host_header == *header
        }) {
            *site = Site::resolve(conn, Arc::clone(&current), header);
        }
    }
    let Some(site) = site.as_ref() else {
        return Next::General(None);
    };
    let Some(admitted) = admit(conn, site, &head) else {
        return Next::General(None);
    };
    let (snapshot, frontend) = (&site.snapshot, &site.frontend);
    let Admitted {
        route,
        context,
        cache_reason,
        target,
    } = admitted;
    let Some(pool) = route.pool.as_ref() else {
        return Next::General(None);
    };
    let Ok(permit) = state.inflight.clone().try_acquire_owned() else {
        return Next::General(None);
    };
    let Some(selection) = pool.select_uri(
        context.client_ip,
        &head.headers,
        pool.hashes_request_uri().then_some(&head.uri),
        conn.tls,
    ) else {
        return Next::General(None);
    };
    let backend = selection.lease.member.backend.clone();
    if !backend.client.has_inline_transport() {
        return Next::General(None);
    }

    // The request is accepted: account for it like `observe`.
    #[cfg(test)]
    SERVED.with(|served| served.set(served.get() + 1));
    let started = Instant::now();
    state.metrics.http1_requests.fetch_add(1, Ordering::Relaxed);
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
        source: AtomicU8::new(ExchangeSource::ReverseProxy as u8),
        cache_effective_enabled: AtomicU8::new(0),
        transform_effective_enabled: AtomicU8::new(0),
        backend: Mutex::new(None),
        id,
        request_id: request_id_hash(id),
        method: head.method.to_string(),
        host: log_prefix(site.host_header.to_str().unwrap_or(""), 253),
        path: log_prefix(head.uri.path(), 256),
        http_version: "1.1",
        transport: "h1",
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
    selection.lease.started();
    exchange.attach_backend(&selection.lease);

    // Upstream request, in the order of `forward_request`.
    let head_request = head.method == Method::HEAD;
    let compression = &snapshot.envelope.config.compression;
    let compression_headers = (compression.enabled()
        && !head_request
        && head.headers.contains_key(http::header::ACCEPT_ENCODING))
    .then(|| crate::compression::request_headers(&head.headers));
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

    // One clock read serves both: preparing the request takes microseconds.
    let sent = started;
    let limit = frontend
        .proxy_timeouts
        .response_header_timeout()
        .unwrap_or(state.header_timeout);
    let result = match wait_backend(
        io,
        buf,
        timer,
        sent.checked_add(limit),
        backend.client.exchange_head(out, head_request),
    )
    .await
    {
        Wait::Done(Some(result)) => Ok(result),
        // The transport changed with a configuration reload: nothing was sent.
        Wait::Done(None) => {
            exchange.abandon();
            return Next::General(None);
        }
        Wait::TimedOut => Err(elapsed().await),
        Wait::ClientGone => return Next::Failed(CLIENT_GONE.into()),
    };
    out.clear();
    let retry = &pool.settings.retry;
    let upstream = match result {
        Ok(Ok(response))
            if response.version() == Version::HTTP_11
                && response.status() != StatusCode::SWITCHING_PROTOCOLS
                && !(pool.members.len() > 1
                    && retry.retries_status(response.status().as_u16()))
                && !frontend
                    .pages
                    .intercept_statuses
                    .contains(&response.status().as_u16()) =>
        {
            response
        }
        result => {
            exchange.abandon();
            return Next::General(Some(Handover::new(Attempt {
                snapshot: snapshot.clone(),
                request_id: exchange.request_id.clone(),
                started,
                sent,
                selection,
                result,
            })));
        }
    };

    // Response rules, in the order of `success_prepare`, `success_finish` and `observe`.
    let received = Instant::now();
    let backend_elapsed = received - sent;
    let status = upstream.status();
    exchange
        .upstream_status
        .store(status.as_u16(), Ordering::Relaxed);
    selection
        .lease
        .response(status.as_u16(), backend_elapsed, true);
    let skip_compression = crate::compression::no_transform(upstream.headers());
    let (parts, mut body) = upstream.into_parts();
    let mut response = Response::from_parts(parts, Body::empty());
    let headers = response.headers_mut();
    headers::strip_hop_by_hop(headers);
    apply_response_rules(headers, snapshot, Some(frontend), Some(&route), false);
    pool.strip_affinity_response(headers);
    if let Some(cookie) = selection.cookie {
        headers.append(http::header::SET_COOKIE, cookie);
    }
    state.cache.bypass();
    exchange.set_cache_outcome(&frontend.id, &site.host, 3, cache_reason);
    frontend
        .cache
        .annotate_reason_transformed(headers, "BYPASS", 0, 0, cache_reason, false);
    if frontend.timing_headers || frontend.backend_timing_header {
        response
            .extensions_mut()
            .insert(OriginTiming(backend_elapsed));
    }
    if frontend.backend_header {
        response
            .extensions_mut()
            .insert(OriginBackend(backend.id.clone()));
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
    let idle = frontend
        .proxy_timeouts
        .read_timeout()
        .unwrap_or(state.body_idle_timeout);
    let keep_alive = head.keep_alive && !conn.stop.is_cancelled();

    let encodes = compression_headers
        .as_ref()
        .filter(|_| !skip_compression && !body.is_end_stream())
        .is_some_and(|headers| {
            crate::compression::preferred_encoding(headers, compression).is_some()
        });
    if let (true, Some(accepted)) = (encodes, &compression_headers) {
        *response.body_mut() = Body::new(body);
        let settings = frontend.compression.resolve(compression, compression);
        let mut response =
            crate::compression::encode(response, accepted, &head.method, &settings).await;
        if let Some(encoding) = response
            .extensions()
            .get::<crate::compression::AppliedEncoding>()
        {
            state.metrics.record_compression(*encoding);
        }
        finish_status(state, &exchange, &response);
        let body = std::mem::replace(response.body_mut(), Body::empty());
        let encoding = encoding_of(&body);
        let keep_alive = write_head(out, &response, encoding, false, keep_alive, received);
        // `MeteredBody` counts, times out and reports failures as on the general path.
        let body = MeteredBody::new(body, exchange, Direction::Response, idle);
        let sent = send_body(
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
        return match sent {
            Ok(()) if keep_alive => Next::Continue,
            Ok(()) => Next::Close,
            Err(BodyFailure::Client(error)) => Next::Failed(error.to_string()),
            Err(BodyFailure::Backend(error)) => {
                Next::Failed(format!("error from user's Body stream: {error}"))
            }
            Err(BodyFailure::TimedOut) => Next::Failed("body idle timeout".into()),
        };
    }

    finish_status(state, &exchange, &response);
    let encoding = encoding_of(&body);
    let keep_alive = write_head(out, &response, encoding, head_request, keep_alive, received);
    crate::upstream::recycle_headers(std::mem::take(response.headers_mut()));
    // Let the other ready connections read first. Responses then leave in groups, which wakes
    // their receivers less often: that costs more than the short path itself under load.
    tokio::task::yield_now().await;
    let lease = &selection.lease;
    let sent = send_body(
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
    match sent {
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

fn finish_status(state: &App, exchange: &Exchange, response: &Response) {
    exchange
        .status
        .store(response.status().as_u16(), Ordering::Relaxed);
    exchange.finish_cache_outcome(&state.cache);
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
