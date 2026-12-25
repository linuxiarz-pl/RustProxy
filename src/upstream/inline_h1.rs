//! HTTP/1.1 upstream transport driven by the request task.
//!
//! `hyper_util`'s pooled client runs every upstream connection as a separate Tokio task: a
//! proxied request then crosses several channels and task switches. Here the request task
//! writes the request and reads the response itself. Heads are parsed with `httparse`, the
//! parser `hyper` uses, and message framing follows RFC 9112 section 6.3.
//!
//! Used for GET and HEAD without a body to backends that speak HTTP/1; everything else
//! (uploads, upgrades, HTTP/2) stays on the pooled client (see `ProxyClient::request`).
use super::{BoxError, TimedConnector};
use bytes::{Buf, Bytes, BytesMut};
use http::{
    header::{HeaderName, HeaderValue, CONNECTION, CONTENT_LENGTH, TRANSFER_ENCODING},
    HeaderMap, Method, Request, Response, StatusCode, Uri, Version,
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use std::{
    io,
    mem::MaybeUninit,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, Weak,
    },
    task::{ready, Context, Poll, Waker},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, ReadBuf};
use tower::Service;

type Io = TokioIo<<TimedConnector as Service<Uri>>::Response>;

const REAPER_INTERVAL: Duration = Duration::from_secs(1);
const MAX_HEADERS: usize = 100;
const MIN_READ: usize = 8 * 1024;
const MAX_READ: usize = 64 * 1024;
/// Limit for one chunk-size line (with extensions) and for the trailer section.
const MAX_CHUNK_META: usize = 16 * 1024;

/// Appends header lines with the capitalized names this transport has always sent.
pub(crate) fn write_title_case_headers(out: &mut Vec<u8>, headers: &HeaderMap) {
    for (name, value) in headers {
        let start = out.len();
        out.extend_from_slice(name.as_str().as_bytes());
        let mut upper = true;
        for byte in &mut out[start..] {
            if upper {
                byte.make_ascii_uppercase();
            }
            upper = *byte == b'-';
        }
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
}

thread_local! {
    static SPARE_HEADERS: std::cell::RefCell<Vec<HeaderMap>> = const { std::cell::RefCell::new(Vec::new()) };
}
/// An empty map, with the capacity of an earlier one when available.
pub(crate) fn spare_headers() -> HeaderMap {
    SPARE_HEADERS
        .with_borrow_mut(Vec::pop)
        .unwrap_or_else(|| HeaderMap::with_capacity(24))
}
/// A copy with room for `more` headers, in a map that was used before when available.
pub(crate) fn copy_headers(from: &HeaderMap, more: usize) -> HeaderMap {
    let mut headers = spare_headers();
    headers.reserve(from.len() + more);
    for (name, value) in from {
        headers.append(name.clone(), value.clone());
    }
    headers
}
pub(crate) fn recycle_headers(mut headers: HeaderMap) {
    // Small ones would only have to grow again.
    if (16..=96).contains(&headers.capacity()) {
        headers.clear();
        // Fails only while the thread ends.
        let _ = SPARE_HEADERS.try_with(|spare| {
            let mut spare = spare.borrow_mut();
            if spare.len() < 64 {
                spare.push(headers);
            }
        });
    }
}

/// Failure before a complete response head. The texts match `hyper::Error`.
#[derive(Debug)]
pub enum HeadError {
    Closed,
    Io(io::Error),
    Parse(&'static str),
}
impl std::fmt::Display for HeadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Closed => "connection closed before message completed",
            Self::Io(_) => "connection error",
            Self::Parse(text) => text,
        })
    }
}
impl std::error::Error for HeadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chunk {
    Size,
    Data(u64),
    DataEnd,
    Trailers,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    Length(u64),
    Chunked(Chunk),
    /// Delimited by the end of the connection.
    Close,
    Done,
}

fn invalid(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// Returns the line up to CRLF and removes it from `buf`. Bare CR or LF is an error.
fn take_line(buf: &mut BytesMut) -> io::Result<Option<Bytes>> {
    match buf.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
        Some(at) if buf[at] == b'\n' => Err(invalid("bare LF in chunked body")),
        Some(at) => match buf.get(at + 1) {
            Some(b'\n') => {
                let line = buf.split_to(at).freeze();
                buf.advance(2);
                Ok(Some(line))
            }
            Some(_) => Err(invalid("bare CR in chunked body")),
            None => Ok(None),
        },
        None if buf.len() > MAX_CHUNK_META => Err(invalid("chunk size line is too long")),
        None => Ok(None),
    }
}

fn chunk_size(line: &[u8]) -> io::Result<u64> {
    let end = line
        .iter()
        .position(|byte| *byte == b';')
        .unwrap_or(line.len());
    let digits = line[..end].trim_ascii_end();
    if line.len() > MAX_CHUNK_META || digits.is_empty() || digits.len() > 16 {
        return Err(invalid("invalid chunk size"));
    }
    digits.iter().try_fold(0u64, |size, byte| {
        (*byte as char)
            .to_digit(16)
            .map(|digit| (size << 4) | u64::from(digit))
            .ok_or_else(|| invalid("invalid chunk size"))
    })
}

impl Framing {
    /// Next frame already present in `buf`; `None` when more bytes are needed or the body is
    /// complete (`Done`).
    fn decode(&mut self, buf: &mut BytesMut) -> io::Result<Option<Frame<Bytes>>> {
        loop {
            match *self {
                Self::Done => return Ok(None),
                Self::Close => {
                    return Ok((!buf.is_empty()).then(|| Frame::data(buf.split().freeze())))
                }
                Self::Length(0) => *self = Self::Done,
                Self::Length(left) => {
                    if buf.is_empty() {
                        return Ok(None);
                    }
                    let take = left.min(buf.len() as u64);
                    *self = match left - take {
                        0 => Self::Done,
                        left => Self::Length(left),
                    };
                    return Ok(Some(Frame::data(buf.split_to(take as usize).freeze())));
                }
                Self::Chunked(Chunk::Size) => {
                    let Some(line) = take_line(buf)? else {
                        return Ok(None);
                    };
                    *self = Self::Chunked(match chunk_size(&line)? {
                        0 => Chunk::Trailers,
                        size => Chunk::Data(size),
                    });
                }
                Self::Chunked(Chunk::Data(left)) => {
                    if buf.is_empty() {
                        return Ok(None);
                    }
                    let take = left.min(buf.len() as u64);
                    *self = Self::Chunked(match left - take {
                        0 => Chunk::DataEnd,
                        left => Chunk::Data(left),
                    });
                    return Ok(Some(Frame::data(buf.split_to(take as usize).freeze())));
                }
                Self::Chunked(Chunk::DataEnd) => {
                    if buf.len() < 2 {
                        if buf.first().is_some_and(|byte| *byte != b'\r') {
                            return Err(invalid("chunk data is longer than its size"));
                        }
                        return Ok(None);
                    }
                    if &buf[..2] != b"\r\n" {
                        return Err(invalid("chunk data is longer than its size"));
                    }
                    buf.advance(2);
                    *self = Self::Chunked(Chunk::Size);
                }
                Self::Chunked(Chunk::Trailers) => {
                    if buf.starts_with(b"\r\n") {
                        buf.advance(2);
                        *self = Self::Done;
                        return Ok(None);
                    }
                    let Some(end) = buf.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
                        if buf.len() > MAX_CHUNK_META {
                            return Err(invalid("trailer section is too large"));
                        }
                        return Ok(None);
                    };
                    let block = buf.split_to(end + 4).freeze();
                    *self = Self::Done;
                    return Ok(Some(Frame::trailers(parse_trailers(&block)?)));
                }
            }
        }
    }
}

fn parse_trailers(block: &[u8]) -> io::Result<HeaderMap> {
    let mut parsed = [httparse::EMPTY_HEADER; MAX_HEADERS];
    match httparse::parse_headers(block, &mut parsed) {
        Ok(httparse::Status::Complete((used, lines))) if used == block.len() => {
            let mut trailers = HeaderMap::with_capacity(lines.len());
            for line in lines {
                trailers.append(
                    HeaderName::from_bytes(line.name.as_bytes())
                        .map_err(|_| invalid("invalid trailer name"))?,
                    HeaderValue::from_bytes(line.value)
                        .map_err(|_| invalid("invalid trailer value"))?,
                );
            }
            Ok(trailers)
        }
        _ => Err(invalid("invalid trailer section")),
    }
}

fn has_token(value: &HeaderValue, token: &str) -> bool {
    value.to_str().is_ok_and(|text| {
        text.split(',')
            .any(|item| item.trim().eq_ignore_ascii_case(token))
    })
}

/// Single value of all Content-Length fields, `None` when they are malformed or differ.
fn content_length(headers: &HeaderMap) -> Option<u64> {
    let mut length = None;
    for value in headers.get_all(CONTENT_LENGTH) {
        for item in value.to_str().ok()?.split(',') {
            let item = item.trim();
            if item.is_empty() || !item.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let item: u64 = item.parse().ok()?;
            if length.is_some_and(|length| length != item) {
                return None;
            }
            length = Some(item);
        }
    }
    length
}

struct Head {
    response: Response<()>,
    framing: Framing,
    keep_alive: bool,
}

/// Parses the final response head at the start of `buf`, skipping informational ones.
fn parse_head(buf: &mut BytesMut, head_request: bool) -> Result<Option<Head>, HeadError> {
    loop {
        if buf.is_empty() {
            return Ok(None);
        }
        let mut lines = [const { MaybeUninit::uninit() }; MAX_HEADERS];
        let mut spans = [const { MaybeUninit::<[u32; 4]>::uninit() }; MAX_HEADERS];
        let mut parsed = httparse::Response::new(&mut []);
        let base = buf.as_ptr() as usize;
        let used = match httparse::ParserConfig::default().parse_response_with_uninit_headers(
            &mut parsed,
            buf,
            &mut lines,
        ) {
            Ok(httparse::Status::Complete(used)) => used,
            Ok(httparse::Status::Partial) => return Ok(None),
            Err(httparse::Error::Status) => {
                return Err(HeadError::Parse("invalid HTTP status-code parsed"))
            }
            Err(httparse::Error::Version) => {
                return Err(HeadError::Parse("invalid HTTP version parsed"))
            }
            Err(httparse::Error::TooManyHeaders) => {
                return Err(HeadError::Parse("message head is too large"))
            }
            Err(_) => return Err(HeadError::Parse("invalid HTTP header parsed")),
        };
        let status = StatusCode::from_u16(parsed.code.unwrap_or(0))
            .map_err(|_| HeadError::Parse("invalid HTTP status-code parsed"))?;
        let version = match parsed.version {
            Some(1) => Version::HTTP_11,
            _ => Version::HTTP_10,
        };
        let reason = parsed
            .reason
            .filter(|reason| Some(*reason) != status.canonical_reason())
            .map(|reason| reason.as_bytes().to_vec());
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
        let block = buf.split_to(used).freeze();
        if status.is_informational() && status != StatusCode::SWITCHING_PROTOCOLS {
            continue;
        }

        let mut response = Response::new(());
        *response.status_mut() = status;
        *response.version_mut() = version;
        if let Some(reason) = reason {
            if let Ok(reason) = hyper::ext::ReasonPhrase::try_from(reason) {
                response.extensions_mut().insert(reason);
            }
        }
        *response.headers_mut() = spare_headers();
        let headers = response.headers_mut();
        headers.reserve(count + 4);
        for span in &spans[..count] {
            // SAFETY: the loop above wrote the first `count` spans.
            let span = unsafe { span.assume_init() };
            let [name, name_end, value, value_end] = span.map(|at| at as usize);
            headers.append(
                HeaderName::from_bytes(&block[name..name_end])
                    .map_err(|_| HeadError::Parse("invalid HTTP header parsed"))?,
                HeaderValue::from_maybe_shared(block.slice(value..value_end))
                    .map_err(|_| HeadError::Parse("invalid HTTP header parsed"))?,
            );
        }

        let mut keep_alive = version == Version::HTTP_11;
        let mut close = false;
        for value in headers.get_all(CONNECTION) {
            close |= has_token(value, "close");
            keep_alive |= has_token(value, "keep-alive");
        }
        keep_alive &= !close;
        let chunked = headers
            .get_all(TRANSFER_ENCODING)
            .iter()
            .next_back()
            .map(|value| {
                value.to_str().is_ok_and(|text| {
                    text.rsplit(',')
                        .next()
                        .is_some_and(|last| last.trim().eq_ignore_ascii_case("chunked"))
                })
            });
        if chunked.is_some() {
            headers.remove(CONTENT_LENGTH);
        }
        let framing = if status == StatusCode::SWITCHING_PROTOCOLS {
            keep_alive = false;
            Framing::Done
        } else if head_request
            || status == StatusCode::NO_CONTENT
            || status == StatusCode::NOT_MODIFIED
        {
            Framing::Done
        } else if let Some(chunked) = chunked {
            if version == Version::HTTP_10 {
                return Err(HeadError::Parse("unexpected transfer-encoding parsed"));
            }
            if chunked {
                Framing::Chunked(Chunk::Size)
            } else {
                Framing::Close
            }
        } else if headers.contains_key(CONTENT_LENGTH) {
            match content_length(headers) {
                Some(0) => Framing::Done,
                Some(length) => Framing::Length(length),
                None => return Err(HeadError::Parse("invalid content-length parsed")),
            }
        } else {
            Framing::Close
        };
        keep_alive &= framing != Framing::Close;
        return Ok(Some(Head {
            response,
            framing,
            keep_alive,
        }));
    }
}

struct RawConnection {
    /// Place whose event loop the socket is registered with.
    home: usize,
    io: Io,
    buf: BytesMut,
    read_size: usize,
}
impl RawConnection {
    /// Reads once into the buffer; `0` is the end of the stream.
    fn poll_fill(&mut self, cx: &mut Context<'_>, wanted: u64) -> Poll<io::Result<usize>> {
        let size = (wanted.min(MAX_READ as u64) as usize).max(self.read_size);
        // Back to the start of the buffer, which is still in the processor cache. The buffer gets
        // the stated room even if it has more, so a large response needs its full read size.
        if self.buf.is_empty() {
            let _ = self.buf.try_reclaim(size);
        }
        if self.buf.capacity() - self.buf.len() < size.min(MIN_READ / 2) {
            self.buf.reserve(size);
        }
        let room = self.buf.capacity() - self.buf.len();
        let read = ready!(tokio_util::io::poll_read_buf(
            Pin::new(&mut self.io),
            cx,
            &mut self.buf
        ))?;
        if read == room {
            self.read_size = (self.read_size * 2).min(MAX_READ);
        }
        Poll::Ready(Ok(read))
    }

    /// Whether an idle connection can take another request: open, and without unsolicited
    /// bytes. Costs no system call while the socket has no pending readiness event.
    fn reusable(&mut self) -> bool {
        let mut byte = [0u8; 1];
        self.buf.is_empty()
            && Pin::new(&mut self.io)
                .poll_read(
                    &mut Context::from_waker(Waker::noop()),
                    &mut ReadBuf::new(&mut byte),
                )
                .is_pending()
    }

    async fn round_trip(
        &mut self,
        request: &[u8],
        head_request: bool,
        max_head: usize,
    ) -> Result<Head, HeadError> {
        use tokio::io::AsyncWriteExt;
        self.io.write_all(request).await.map_err(HeadError::Io)?;
        self.io.flush().await.map_err(HeadError::Io)?;
        loop {
            let read = std::future::poll_fn(|cx| self.poll_fill(cx, 0))
                .await
                .map_err(HeadError::Io)?;
            if read == 0 {
                return Err(HeadError::Closed);
            }
            if let Some(head) = parse_head(&mut self.buf, head_request)? {
                return Ok(head);
            }
            if self.buf.len() >= max_head {
                return Err(HeadError::Parse("message head is too large"));
            }
        }
    }
}

struct IdleConnection {
    connection: Box<RawConnection>,
    since: Instant,
}
/// With this limit, the largest one the configuration allows, connections above it stay open
/// while they are in use and are closed once they were idle for `UNUSED`. Closing them at once
/// would open new ones all the time when more requests than that run in parallel.
const LARGEST_LIMIT: usize = 64;
const MAX_KEPT: usize = 4096;
/// An idle connection of another place is taken over only after this time: under load every
/// place soon has its own.
const UNUSED: Duration = Duration::from_secs(1);

pub(crate) struct InlinePool {
    connector: TimedConnector,
    destination: Uri,
    max_buffer_bytes: usize,
    idle_timeout: Duration,
    max_idle: usize,
    /// Idle connections by place, see `server::workers`.
    idle: Box<[Mutex<Vec<IdleConnection>>]>,
    idle_total: AtomicUsize,
    reaper: AtomicBool,
}
impl InlinePool {
    pub(super) fn new(
        connector: TimedConnector,
        max_buffer_bytes: usize,
        idle_timeout: Duration,
        max_idle: usize,
    ) -> Arc<Self> {
        let places = crate::server::workers::places();
        Self::with_places(connector, max_buffer_bytes, idle_timeout, max_idle, places)
    }

    fn with_places(
        connector: TimedConnector,
        max_buffer_bytes: usize,
        idle_timeout: Duration,
        max_idle: usize,
        places: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            destination: connector.destination.clone(),
            connector,
            max_buffer_bytes,
            idle_timeout,
            max_idle,
            idle: (0..places)
                .map(|_| Mutex::default())
                .collect(),
            idle_total: AtomicUsize::new(0),
            reaper: AtomicBool::new(false),
        })
    }

    fn place(&self, place: usize) -> std::sync::MutexGuard<'_, Vec<IdleConnection>> {
        self.idle[place.min(self.idle.len() - 1)]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn checkout(&self) -> Option<Box<RawConnection>> {
        let now = Instant::now();
        let here = crate::server::workers::current();
        self.take(here, now, Duration::ZERO).or_else(|| {
            if self.idle_total.load(Ordering::Relaxed) == 0 {
                return None;
            }
            (0..self.idle.len())
                .filter(|place| *place != here)
                .find_map(|place| self.take(place, now, UNUSED))
        })
    }

    /// The connection of `place` that was used last, if it is idle for at least `unused`.
    fn take(&self, place: usize, now: Instant, unused: Duration) -> Option<Box<RawConnection>> {
        loop {
            let mut idle = {
                let mut connections = self.place(place);
                let last = connections.last()?;
                if now.saturating_duration_since(last.since) < unused {
                    return None;
                }
                connections.pop()?
            };
            self.idle_total.fetch_sub(1, Ordering::Relaxed);
            if now.saturating_duration_since(idle.since) <= self.idle_timeout
                && idle.connection.reusable()
            {
                return Some(idle.connection);
            }
        }
    }

    fn checkin(self: &Arc<Self>, mut connection: Box<RawConnection>) {
        if !connection.reusable() {
            return;
        }
        connection.read_size = MIN_READ;
        if connection.buf.capacity() > 2 * MIN_READ {
            connection.buf = BytesMut::new();
        }
        let limit = if self.max_idle >= LARGEST_LIMIT {
            MAX_KEPT
        } else {
            self.max_idle
        };
        if self.idle_total.fetch_add(1, Ordering::Relaxed) >= limit {
            self.idle_total.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        let home = connection.home;
        self.place(home).push(IdleConnection {
            connection,
            since: Instant::now(),
        });
        if !self.reaper.load(Ordering::Relaxed) && !self.reaper.swap(true, Ordering::AcqRel) {
            tokio::spawn(reap_idle(Arc::downgrade(self)));
        }
    }

    /// Closes expired and surplus connections and those already closed by the backend. Returns
    /// `false` when nothing is left to watch.
    fn reap(&self) -> bool {
        let mut surplus = self
            .idle_total
            .load(Ordering::Relaxed)
            .saturating_sub(self.max_idle);
        for place in 0..self.idle.len() {
            let mut closed = Vec::new();
            let mut connections = self.place(place);
            let mut index = 0;
            // The oldest come first.
            while index < connections.len() {
                let item = &mut connections[index];
                let idle = item.since.elapsed();
                let unneeded = surplus > 0 && idle >= UNUSED;
                if !unneeded && idle <= self.idle_timeout && item.connection.reusable() {
                    index += 1;
                } else {
                    surplus = surplus.saturating_sub(1);
                    closed.push(connections.remove(index));
                }
            }
            drop(connections);
            self.idle_total.fetch_sub(closed.len(), Ordering::Relaxed);
        }
        if self.idle_total.load(Ordering::Acquire) > 0 {
            return true;
        }
        self.reaper.store(false, Ordering::Release);
        // A connection may have come back in the meantime and seen the old state.
        self.idle_total.load(Ordering::Acquire) > 0 && !self.reaper.swap(true, Ordering::AcqRel)
    }

    async fn connect(&self) -> Result<Box<RawConnection>, InlineError> {
        let mut connector = self.connector.clone();
        std::future::poll_fn(|cx| connector.poll_ready(cx))
            .await
            .map_err(InlineError::Connect)?;
        let io = connector
            .call(self.destination.clone())
            .await
            .map_err(InlineError::Connect)?;
        Ok(Box::new(RawConnection {
            home: crate::server::workers::current(),
            io: TokioIo::new(io),
            buf: BytesMut::new(),
            read_size: MIN_READ,
        }))
    }

    /// Sends a complete request and waits for the response head. Only a request that is safe to
    /// repeat may set `replay`.
    pub(crate) async fn exchange(
        self: &Arc<Self>,
        request: &[u8],
        head_request: bool,
        replay: bool,
    ) -> Result<Response<UpstreamBody>, InlineError> {
        let mut pooled = true;
        let (connection, head) = loop {
            let (mut connection, reused) = match if pooled { self.checkout() } else { None } {
                Some(connection) => (connection, true),
                None => (Box::pin(self.connect()).await?, false),
            };
            match connection
                .round_trip(request, head_request, self.max_buffer_bytes)
                .await
            {
                Ok(head) => break (connection, head),
                // The backend closed a kept-alive connection while the request was on its way.
                // GET and HEAD are safe to repeat, once, on a new connection (RFC 9112 9.3.1).
                Err(HeadError::Closed | HeadError::Io(_))
                    if replay && reused && connection.buf.is_empty() =>
                {
                    pooled = false;
                }
                Err(error) => return Err(InlineError::Request(error)),
            }
        };
        let mut body = RawBody {
            connection: Some(connection),
            framing: head.framing,
            reusable: head.keep_alive,
            pool: Arc::downgrade(self),
        };
        body.finish_if_done();
        Ok(head.response.map(|()| UpstreamBody::Raw(body)))
    }

    pub(super) async fn request<B>(
        self: &Arc<Self>,
        request: Request<B>,
    ) -> Result<Response<UpstreamBody>, InlineError> {
        let target = request.uri().path_and_query().map_or("/", |v| v.as_str());
        let mut head = Vec::with_capacity(1024);
        head.extend_from_slice(request.method().as_str().as_bytes());
        head.push(b' ');
        head.extend_from_slice(target.as_bytes());
        head.extend_from_slice(match request.version() {
            Version::HTTP_10 => b" HTTP/1.0\r\n",
            _ => b" HTTP/1.1\r\n",
        });
        write_title_case_headers(&mut head, request.headers());
        head.extend_from_slice(b"\r\n");
        self.exchange(&head, request.method() == Method::HEAD, true)
            .await
    }

    #[cfg(test)]
    pub(super) fn idle_count(&self) -> usize {
        self.idle_total.load(Ordering::Relaxed)
    }
}

async fn reap_idle(pool: Weak<InlinePool>) {
    loop {
        tokio::time::sleep(REAPER_INTERVAL).await;
        if !pool.upgrade().is_some_and(|pool| pool.reap()) {
            return;
        }
    }
}

/// Response body that owns its upstream connection and returns it to the pool after the last
/// frame. Dropping it earlier closes the connection.
pub struct RawBody {
    connection: Option<Box<RawConnection>>,
    framing: Framing,
    reusable: bool,
    pool: Weak<InlinePool>,
}
impl RawBody {
    fn finish_if_done(&mut self) {
        if self.framing != Framing::Done {
            return;
        }
        if let Some(connection) = self.connection.take().filter(|_| self.reusable) {
            if let Some(pool) = self.pool.upgrade() {
                pool.checkin(connection);
            }
        }
    }

    /// Next frame that needs no further read. `Ok(None)`: see `is_done`.
    fn buffered(&mut self) -> Result<Option<Frame<Bytes>>, UpstreamBodyError> {
        let Some(connection) = &mut self.connection else {
            return Ok(None);
        };
        match self.framing.decode(&mut connection.buf) {
            Ok(frame) => {
                self.finish_if_done();
                Ok(frame)
            }
            Err(error) => {
                self.framing = Framing::Done;
                self.connection = None;
                Err(UpstreamBodyError::Raw(error))
            }
        }
    }

    fn poll_raw(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, UpstreamBodyError>>> {
        loop {
            match self.buffered() {
                Ok(Some(frame)) => return Poll::Ready(Some(Ok(frame))),
                Ok(None) if self.framing == Framing::Done => return Poll::Ready(None),
                Ok(None) => {}
                Err(error) => return Poll::Ready(Some(Err(error))),
            }
            let Some(connection) = &mut self.connection else {
                return Poll::Ready(None);
            };
            let wanted = match self.framing {
                Framing::Length(left) | Framing::Chunked(Chunk::Data(left)) => left,
                _ => 0,
            };
            let error = match ready!(connection.poll_fill(cx, wanted)) {
                Ok(0) if self.framing == Framing::Close => {
                    self.framing = Framing::Done;
                    self.connection = None;
                    return Poll::Ready(None);
                }
                Ok(0) => io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "end of file before message length reached",
                ),
                Ok(_) => continue,
                Err(error) => error,
            };
            self.framing = Framing::Done;
            self.connection = None;
            return Poll::Ready(Some(Err(UpstreamBodyError::Raw(error))));
        }
    }
}

#[derive(Debug)]
pub enum UpstreamBodyError {
    Raw(io::Error),
    Pooled(hyper::Error),
}
impl std::fmt::Display for UpstreamBodyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Raw(_) => f.write_str("error reading a body from connection"),
            Self::Pooled(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for UpstreamBodyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Raw(error) => Some(error),
            Self::Pooled(error) => error.source(),
        }
    }
}

/// Body of an upstream response, independent of the transport that produced it.
pub enum UpstreamBody {
    /// Read by the request task from its own connection.
    Raw(RawBody),
    /// Streamed by the pooled `hyper_util` client.
    Pooled(Incoming),
}
impl UpstreamBody {
    /// Next frame that is already received. Used to send a short body together with its head.
    pub(crate) fn next_buffered(&mut self) -> Result<Option<Frame<Bytes>>, UpstreamBodyError> {
        match self {
            Self::Raw(body) => body.buffered(),
            Self::Pooled(_) => Ok(None),
        }
    }
}
impl std::fmt::Debug for UpstreamBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Raw(_) => "UpstreamBody::Raw",
            Self::Pooled(_) => "UpstreamBody::Pooled",
        })
    }
}
impl HttpBody for UpstreamBody {
    type Data = Bytes;
    type Error = UpstreamBodyError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, UpstreamBodyError>>> {
        match self.get_mut() {
            Self::Raw(body) => body.poll_raw(cx),
            Self::Pooled(body) => Pin::new(body)
                .poll_frame(cx)
                .map_err(UpstreamBodyError::Pooled),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Raw(body) => body.framing == Framing::Done,
            Self::Pooled(body) => body.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Raw(body) => match body.framing {
                Framing::Done => SizeHint::with_exact(0),
                Framing::Length(left) => SizeHint::with_exact(left),
                Framing::Chunked(_) | Framing::Close => SizeHint::default(),
            },
            Self::Pooled(body) => body.size_hint(),
        }
    }
}

/// Failure of the inline transport. Its texts match `hyper_util::client::legacy::Error`, which
/// the backend log and the error classification already show.
pub enum InlineError {
    Connect(BoxError),
    Request(HeadError),
}
impl std::fmt::Debug for InlineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut tuple = f.debug_tuple("hyper_util::client::legacy::Error");
        match self {
            Self::Connect(source) => tuple.field(&"Connect").field(source),
            Self::Request(source) => tuple.field(&"SendRequest").field(source),
        }
        .finish()
    }
}
impl std::fmt::Display for InlineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Connect(_) => "client error (Connect)",
            Self::Request(_) => "client error (SendRequest)",
        })
    }
}
impl std::error::Error for InlineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Connect(source) => &**source,
            Self::Request(source) => source,
        })
    }
}

#[cfg(test)]
include!("inline_h1_tests.rs");
