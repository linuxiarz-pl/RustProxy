use crate::{metrics::Metrics, runtime::App, settings::Http2Connections};
use anyhow::{Context, Result};
use axum::{body::Body, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use bytes::{Buf, Bytes, BytesMut};
use http_body::Body as HttpBody;
use hyper::{
    body::Incoming,
    server::conn::{http1, http2},
    service::service_fn,
    Request, Response,
};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use std::{
    convert::Infallible,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpListener,
    sync::{Notify, OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::CancellationToken;
use tower::{Service, ServiceExt};

const HTTP2_PRIOR_KNOWLEDGE_PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const H2_FRAME_HEADER_LEN: usize = 9;

fn header_has_token(headers: &http::HeaderMap, name: &str, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case(token))
}

fn single_header<'a>(
    headers: &'a http::HeaderMap,
    name: &str,
) -> std::result::Result<&'a str, &'static str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next().ok_or("missing required h2c header")?;
    if values.next().is_some() {
        return Err("duplicate h2c header");
    }
    value.to_str().map_err(|_| "invalid h2c header encoding")
}

fn h2c_attempt<B>(request: &Request<B>) -> bool {
    request
        .headers()
        .get_all(http::header::UPGRADE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case("h2c"))
        || request
            .headers()
            .contains_key(::http::HeaderName::from_static("http2-settings"))
}

fn hpack_integer(out: &mut Vec<u8>, value: usize, prefix_bits: u8, first: u8) {
    let limit = (1usize << prefix_bits) - 1;
    if value < limit {
        out.push(first | value as u8);
        return;
    }
    out.push(first | limit as u8);
    let mut rest = value - limit;
    while rest >= 128 {
        out.push((rest as u8 & 0x7f) | 0x80);
        rest >>= 7;
    }
    out.push(rest as u8);
}

fn hpack_string(out: &mut Vec<u8>, value: &[u8]) {
    hpack_integer(out, value.len(), 7, 0);
    out.extend_from_slice(value);
}

fn hpack_literal(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(0);
    hpack_string(out, name.as_bytes());
    hpack_string(out, value.as_bytes());
}

fn h2_headers_frame<B>(request: &Request<B>) -> std::result::Result<Bytes, &'static str> {
    if request.version() != http::Version::HTTP_11 {
        return Err("h2c upgrade requires HTTP/1.1");
    }
    if !header_has_token(
        request.headers(),
        http::header::CONNECTION.as_str(),
        "upgrade",
    ) || !header_has_token(
        request.headers(),
        http::header::CONNECTION.as_str(),
        "http2-settings",
    ) {
        return Err("Connection must nominate Upgrade and HTTP2-Settings");
    }
    if !single_header(request.headers(), http::header::UPGRADE.as_str())?
        .eq_ignore_ascii_case("h2c")
    {
        return Err("Upgrade must be exactly h2c");
    }
    let settings = single_header(request.headers(), "http2-settings")?;
    let settings = URL_SAFE_NO_PAD
        .decode(settings.as_bytes())
        .map_err(|_| "invalid HTTP2-Settings base64url")?;
    if settings.len() > 36 || settings.len() % 6 != 0 {
        return Err("invalid HTTP2-Settings payload");
    }
    if request
        .headers()
        .contains_key(http::header::TRANSFER_ENCODING)
    {
        return Err("h2c upgrade request body is not supported");
    }
    if request
        .headers()
        .get_all(http::header::CONTENT_LENGTH)
        .iter()
        .count()
        > 1
    {
        return Err("duplicate Content-Length on h2c upgrade");
    }
    if request
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .is_some_and(|value| value.as_bytes() != b"0")
    {
        return Err("h2c upgrade request body is not supported");
    }

    let authority = request
        .uri()
        .authority()
        .map(|value| value.as_str())
        .or_else(|| {
            request
                .headers()
                .get(http::header::HOST)
                .and_then(|value| value.to_str().ok())
        })
        .ok_or("h2c upgrade requires Host/:authority")?;
    let path = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");
    let method = request.method().as_str();
    if method.len() > 32 || authority.len() > 1024 || path.len() > 8192 {
        return Err("h2c bootstrap request fields exceed limits");
    }

    let mut block = Vec::with_capacity(1024);
    hpack_literal(&mut block, ":method", method);
    hpack_literal(&mut block, ":scheme", "http");
    hpack_literal(&mut block, ":authority", authority);
    hpack_literal(&mut block, ":path", path);
    for (name, value) in request.headers() {
        let name = name.as_str();
        if matches!(
            name,
            "connection"
                | "upgrade"
                | "http2-settings"
                | "host"
                | "keep-alive"
                | "proxy-connection"
                | "transfer-encoding"
        ) || header_has_token(request.headers(), http::header::CONNECTION.as_str(), name)
        {
            continue;
        }
        if name == "te" && !value.as_bytes().eq_ignore_ascii_case(b"trailers") {
            continue;
        }
        let value = value
            .to_str()
            .map_err(|_| "non-text header in h2c bootstrap")?;
        hpack_literal(&mut block, name, value);
    }
    if block.len() > 32_768 {
        return Err("h2c bootstrap header block exceeds limit");
    }
    let length = block.len();
    let mut frame = Vec::with_capacity(H2_FRAME_HEADER_LEN + length);
    frame.extend_from_slice(&[
        ((length >> 16) & 0xff) as u8,
        ((length >> 8) & 0xff) as u8,
        (length & 0xff) as u8,
        0x1,
        0x5,
        0,
        0,
        0,
        1,
    ]);
    frame.extend_from_slice(&block);
    Ok(Bytes::from(frame))
}

struct H2cUpgradeIo<I> {
    inner: I,
    injected_headers: Bytes,
    bootstrap: BytesMut,
    ready: Bytes,
    bootstrap_done: bool,
}

impl<I> H2cUpgradeIo<I> {
    fn new(inner: I, injected_headers: Bytes) -> Self {
        Self {
            inner,
            injected_headers,
            bootstrap: BytesMut::with_capacity(4096),
            ready: Bytes::new(),
            bootstrap_done: false,
        }
    }

    fn try_finish_bootstrap(&mut self) -> io::Result<()> {
        if self.bootstrap_done
            || self.bootstrap.len() < HTTP2_PRIOR_KNOWLEDGE_PREFACE.len() + H2_FRAME_HEADER_LEN
        {
            return Ok(());
        }
        if &self.bootstrap[..HTTP2_PRIOR_KNOWLEDGE_PREFACE.len()] != HTTP2_PRIOR_KNOWLEDGE_PREFACE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid HTTP/2 client preface after h2c upgrade",
            ));
        }
        let offset = HTTP2_PRIOR_KNOWLEDGE_PREFACE.len();
        let header = &self.bootstrap[offset..offset + H2_FRAME_HEADER_LEN];
        let length =
            ((header[0] as usize) << 16) | ((header[1] as usize) << 8) | header[2] as usize;
        if length > 16_384
            || header[3] != 0x4
            || header[4] != 0
            || header[5] != 0
            || header[6] != 0
            || header[7] != 0
            || header[8] != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "h2c client preface must begin with a non-ACK SETTINGS frame",
            ));
        }
        let end = offset + H2_FRAME_HEADER_LEN + length;
        if self.bootstrap.len() < end {
            return Ok(());
        }
        let mut ready = BytesMut::with_capacity(self.bootstrap.len() + self.injected_headers.len());
        ready.extend_from_slice(&self.bootstrap[..end]);
        ready.extend_from_slice(&self.injected_headers);
        ready.extend_from_slice(&self.bootstrap[end..]);
        self.ready = ready.freeze();
        self.bootstrap.clear();
        self.bootstrap_done = true;
        Ok(())
    }
}

impl<I: AsyncRead + Unpin> AsyncRead for H2cUpgradeIo<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            if !self.ready.is_empty() {
                let take = self.ready.len().min(buf.remaining());
                buf.put_slice(&self.ready[..take]);
                self.ready.advance(take);
                return Poll::Ready(Ok(()));
            }
            if self.bootstrap_done {
                return Pin::new(&mut self.inner).poll_read(cx, buf);
            }

            let mut temp = [0u8; 8192];
            let mut temp_buf = ReadBuf::new(&mut temp);
            match Pin::new(&mut self.inner).poll_read(cx, &mut temp_buf) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Ready(Ok(())) => {
                    let bytes = temp_buf.filled();
                    if bytes.is_empty() {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "connection closed during h2c client preface",
                        )));
                    }
                    self.bootstrap.extend_from_slice(bytes);
                    if self.bootstrap.len() > 128 * 1024 {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "h2c bootstrap exceeds limit",
                        )));
                    }
                    if let Err(error) = self.try_finish_bootstrap() {
                        return Poll::Ready(Err(error));
                    }
                }
            }
        }
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for H2cUpgradeIo<I> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct H2ConnectionState {
    started: std::time::Instant,
    last_activity_ms: AtomicU64,
    active_streams: AtomicUsize,
    /// Set while the idle timer waits for the last stream to end.
    waiting: AtomicBool,
    last_stream: Notify,
}
impl H2ConnectionState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: std::time::Instant::now(),
            last_activity_ms: AtomicU64::new(0),
            active_streams: AtomicUsize::new(0),
            waiting: AtomicBool::new(false),
            last_stream: Notify::new(),
        })
    }
    fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
    }
    fn mark_activity(&self) {
        self.last_activity_ms
            .fetch_max(self.elapsed_ms(), Ordering::Relaxed);
    }
    fn idle_for(&self) -> Duration {
        Duration::from_millis(
            self.elapsed_ms()
                .saturating_sub(self.last_activity_ms.load(Ordering::Relaxed)),
        )
    }
    fn is_idle(&self, idle: Duration) -> bool {
        self.active_streams.load(Ordering::Acquire) == 0 && self.idle_for() >= idle
    }
}

struct H2ActivityIo<I> {
    inner: I,
    state: Arc<H2ConnectionState>,
}
impl<I> H2ActivityIo<I> {
    fn new(inner: I, state: Arc<H2ConnectionState>) -> Self {
        Self { inner, state }
    }
}
impl<I: Unpin> Unpin for H2ActivityIo<I> {}
impl<I: AsyncRead + Unpin> AsyncRead for H2ActivityIo<I> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                if buf.filled().len() > before {
                    this.state.mark_activity();
                }
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}
impl<I: AsyncWrite + Unpin> AsyncWrite for H2ActivityIo<I> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_write(cx, buf) {
            Poll::Ready(Ok(written)) => {
                if written > 0 {
                    this.state.mark_activity();
                }
                Poll::Ready(Ok(written))
            }
            other => other,
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Collects the frames of one round of the connection. Streams that become ready together leave
/// in one write, which saves a system call, a TLS record and a wake-up of the client for each.
struct H2BatchedIo<I> {
    inner: I,
    /// Accepted bytes; those before `sent` are written.
    pending: Vec<u8>,
    sent: usize,
    /// The flush waited for the other tasks that are ready.
    waited: bool,
}
/// Larger amounts are written directly.
const H2_BATCH: usize = 16 * 1024;
impl<I> H2BatchedIo<I> {
    fn new(inner: I) -> Self {
        Self {
            inner,
            pending: Vec::new(),
            sent: 0,
            waited: false,
        }
    }
}
impl<I: AsyncWrite + Unpin> H2BatchedIo<I> {
    fn poll_pending(&mut self, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        while self.sent < self.pending.len() {
            let written = std::task::ready!(
                Pin::new(&mut self.inner).poll_write(cx, &self.pending[self.sent..])
            )?;
            if written == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sent += written;
        }
        self.pending.clear();
        self.sent = 0;
        self.waited = false;
        Poll::Ready(Ok(()))
    }
}
impl<I: AsyncRead + Unpin> AsyncRead for H2BatchedIo<I> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}
impl<I: AsyncWrite + Unpin> AsyncWrite for H2BatchedIo<I> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.pending.len() + buf.len() > H2_BATCH {
            std::task::ready!(this.poll_pending(cx))?;
            if buf.len() >= H2_BATCH {
                return Pin::new(&mut this.inner).poll_write(cx, buf);
            }
        }
        this.pending.extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if !this.pending.is_empty() {
            if this.sent == 0 && !std::mem::replace(&mut this.waited, true) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            std::task::ready!(this.poll_pending(cx))?;
        }
        Pin::new(&mut this.inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        std::task::ready!(this.poll_pending(cx))?;
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

pub(crate) struct H2StreamLease {
    state: Arc<H2ConnectionState>,
}
impl H2StreamLease {
    fn begin(state: Arc<H2ConnectionState>) -> Self {
        state.active_streams.fetch_add(1, Ordering::AcqRel);
        state.mark_activity();
        Self { state }
    }
}
impl Drop for H2StreamLease {
    fn drop(&mut self) {
        self.state.mark_activity();
        if self.state.active_streams.fetch_sub(1, Ordering::SeqCst) == 1
            && self.state.waiting.load(Ordering::SeqCst)
        {
            self.state.last_stream.notify_waiters();
        }
    }
}

pub(crate) struct H2TrackedBody<B> {
    inner: B,
    stream: Option<H2StreamLease>,
}
impl<B> H2TrackedBody<B> {
    pub(crate) fn new(inner: B, stream: H2StreamLease) -> Self {
        Self {
            inner,
            stream: Some(stream),
        }
    }
}
