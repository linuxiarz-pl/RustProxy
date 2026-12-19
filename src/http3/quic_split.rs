// QUIC transport adapter for hpx-h3 3.x.
//
// hpx-h3 3.x only exposes `send_response`/`send_data`/`send_trailers`/`finish`/`stop_stream`
// on a server `RequestStream<S, _>` whose stream type is both `SendStream` and `RecvStream`
// (the bound was widened together with the dynamic QPACK encoder). The send path itself only
// writes to the QUIC send stream and the connection-wide QPACK encoder, so a split send half is
// still fully usable for sending. RustProxy relies on that split: request bodies (uploads,
// WebSocket client frames) are read in one task while the response is written in another.
//
// `SplitConnection` wraps `h3::quinn::Connection` and hands out bidirectional streams whose send
// half (`SplitSend`) additionally implements `RecvStream` as an always-finished receiver. The
// receive half stays the original `h3::quinn::RecvStream`, so reading behaves exactly as before.
//
// Since hpx-h3 3.x the response encoder also uses the dynamic QPACK table whenever the peer's
// SETTINGS allow it. That changed what browsers receive compared with 2.6.1 and has been linked to
// iOS clients closing HTTP/3 connections. `SplitRecv` therefore rewrites the peer's
// SETTINGS_QPACK_MAX_TABLE_CAPACITY on its control stream to 0 (same varint width), so responses
// are encoded with the static table and literals only, exactly as before the upgrade.
//
// hpx-h3 3.0.2 also writes a QPACK Section Acknowledgment to the decoder stream after every
// decoded request header block, even when the block referenced no dynamic table entry. RFC 9204
// section 4.4.1 forbids that; Chrome (QUICHE) and curl (nghttp3) close the whole connection with
// QPACK_DECODER_STREAM_ERROR (seen as ERR_CONNECTION_CLOSED on iOS). RustProxy advertises a
// dynamic table capacity of 0, so no decoder instruction is ever required (Section Acknowledgment
// needs a dynamic reference, Insert Count Increment needs an insert, and Stream Cancellation may be
// omitted at capacity 0, section 4.4.2). `UniSend` keeps the decoder stream open but drops every
// instruction written after its stream type.
mod quic_split {
    use bytes::{Buf, Bytes};
    use h3::quic::{self, ConnectionErrorIncoming, StreamErrorIncoming, StreamId, WriteBuf};
    use std::task::{Context, Poll};

    pub struct SplitConnection(h3::quinn::Connection);

    impl SplitConnection {
        pub(crate) fn new(connection: quinn::Connection) -> Self {
            Self(h3::quinn::Connection::new(connection))
        }
    }

    pub struct SplitOpenStreams(h3::quinn::OpenStreams);

    impl Clone for SplitOpenStreams {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    /// Bidirectional request stream; splitting yields a sendable [`SplitSend`] half.
    pub struct SplitBidi<B: Buf>(h3::quinn::BidiStream<B>);

    /// Send half of a request stream. Its `RecvStream` side reports end of stream at once; the
    /// real receive half is the `h3::quinn::RecvStream` returned next to it by `split()`.
    pub struct SplitSend<B: Buf>(h3::quinn::SendStream<B>);

    pub type ServerSend = h3::server::RequestStream<SplitSend<Bytes>, Bytes>;
    pub type ServerRecv = h3::server::RequestStream<h3::quinn::RecvStream, Bytes>;

    impl<B: Buf> quic::Connection<B> for SplitConnection {
        type RecvStream = SplitRecv;
        type OpenStreams = SplitOpenStreams;

        fn poll_accept_recv(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::RecvStream, ConnectionErrorIncoming>> {
            quic::Connection::<B>::poll_accept_recv(&mut self.0, cx).map_ok(SplitRecv::new)
        }

        fn poll_accept_bidi(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::BidiStream, ConnectionErrorIncoming>> {
            quic::Connection::<B>::poll_accept_bidi(&mut self.0, cx).map_ok(SplitBidi)
        }

        fn opener(&self) -> Self::OpenStreams {
            SplitOpenStreams(quic::Connection::<B>::opener(&self.0))
        }
    }

    impl<B: Buf> quic::OpenStreams<B> for SplitConnection {
        type BidiStream = SplitBidi<B>;
        type SendStream = UniSend<h3::quinn::SendStream<B>>;

        fn poll_open_bidi(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
            quic::OpenStreams::<B>::poll_open_bidi(&mut self.0, cx).map_ok(SplitBidi)
        }

        fn poll_open_send(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
            quic::OpenStreams::<B>::poll_open_send(&mut self.0, cx).map_ok(UniSend::new)
        }

        fn close(&mut self, code: h3::error::Code, reason: &[u8]) {
            quic::OpenStreams::<B>::close(&mut self.0, code, reason)
        }
    }

    impl<B: Buf> quic::OpenStreams<B> for SplitOpenStreams {
        type BidiStream = SplitBidi<B>;
        type SendStream = UniSend<h3::quinn::SendStream<B>>;

        fn poll_open_bidi(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
            quic::OpenStreams::<B>::poll_open_bidi(&mut self.0, cx).map_ok(SplitBidi)
        }

        fn poll_open_send(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
            quic::OpenStreams::<B>::poll_open_send(&mut self.0, cx).map_ok(UniSend::new)
        }

        fn close(&mut self, code: h3::error::Code, reason: &[u8]) {
            quic::OpenStreams::<B>::close(&mut self.0, code, reason)
        }
    }

    impl<B: Buf> quic::BidiStream<B> for SplitBidi<B> {
        type SendStream = SplitSend<B>;
        type RecvStream = h3::quinn::RecvStream;

        fn split(self) -> (Self::SendStream, Self::RecvStream) {
            let (send, recv) = quic::BidiStream::split(self.0);
            (SplitSend(send), recv)
        }
    }

    impl<B: Buf> quic::RecvStream for SplitBidi<B> {
        type Buf = Bytes;

        fn poll_data(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Option<Self::Buf>, StreamErrorIncoming>> {
            quic::RecvStream::poll_data(&mut self.0, cx)
        }

        fn stop_sending(&mut self, error_code: u64) {
            quic::RecvStream::stop_sending(&mut self.0, error_code)
        }

        fn recv_id(&self) -> StreamId {
            quic::RecvStream::recv_id(&self.0)
        }
    }

    impl<B: Buf> quic::SendStream<B> for SplitBidi<B> {
        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            quic::SendStream::poll_ready(&mut self.0, cx)
        }

        fn send_data<T: Into<WriteBuf<B>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
            quic::SendStream::send_data(&mut self.0, data)
        }

        fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            quic::SendStream::poll_finish(&mut self.0, cx)
        }

        fn reset(&mut self, reset_code: u64) {
            quic::SendStream::reset(&mut self.0, reset_code)
        }

        fn send_id(&self) -> StreamId {
            quic::SendStream::send_id(&self.0)
        }
    }

    impl<B: Buf> quic::Is0rtt for SplitBidi<B> {
        fn is_0rtt(&self) -> bool {
            quic::Is0rtt::is_0rtt(&self.0)
        }
    }

    impl<B: Buf> quic::SendStream<B> for SplitSend<B> {
        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            quic::SendStream::poll_ready(&mut self.0, cx)
        }

        fn send_data<T: Into<WriteBuf<B>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
            quic::SendStream::send_data(&mut self.0, data)
        }

        fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            quic::SendStream::poll_finish(&mut self.0, cx)
        }

        fn reset(&mut self, reset_code: u64) {
            quic::SendStream::reset(&mut self.0, reset_code)
        }

        fn send_id(&self) -> StreamId {
            quic::SendStream::send_id(&self.0)
        }
    }

    impl<B: Buf> quic::RecvStream for SplitSend<B> {
        type Buf = Bytes;

        fn poll_data(
            &mut self,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<Option<Self::Buf>, StreamErrorIncoming>> {
            Poll::Ready(Ok(None))
        }

        fn stop_sending(&mut self, _error_code: u64) {}

        fn recv_id(&self) -> StreamId {
            quic::SendStream::send_id(&self.0)
        }
    }

    const STREAM_TYPE_CONTROL: u64 = 0x00;
    const FRAME_SETTINGS: u64 = 0x04;
    const SETTING_QPACK_MAX_TABLE_CAPACITY: u64 = 0x01;
    /// Larger first frames are passed through untouched (a SETTINGS frame is a few dozen bytes).
    const MAX_SETTINGS_PREFIX: usize = 16 * 1024;

    /// Peer-initiated unidirectional stream. On the peer's control stream the first SETTINGS frame
    /// is rewritten so that our response encoder sees a dynamic table capacity of 0.
    pub struct SplitRecv {
        inner: h3::quinn::RecvStream,
        pending: Option<bytes::BytesMut>,
    }

    impl SplitRecv {
        fn new(inner: h3::quinn::RecvStream) -> Self {
            Self {
                inner,
                pending: Some(bytes::BytesMut::new()),
            }
        }
    }

    fn read_varint(buffer: &[u8], at: usize) -> Option<(u64, usize)> {
        let first = *buffer.get(at)?;
        let width = 1usize << (first >> 6);
        let bytes = buffer.get(at..at + width)?;
        let mut value = u64::from(first & 0x3f);
        for byte in &bytes[1..] {
            value = (value << 8) | u64::from(*byte);
        }
        Some((value, width))
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum Prefix {
        /// More bytes are needed before a decision can be made.
        Incomplete,
        /// Not a control stream or not a SETTINGS frame: forward unchanged.
        PassThrough,
        /// The first SETTINGS frame is complete and was rewritten in place.
        Rewritten,
    }

    /// Rewrites SETTINGS_QPACK_MAX_TABLE_CAPACITY in the first frame of a control stream to 0,
    /// keeping the varint width so no length field changes.
    pub(super) fn rewrite_control_prefix(buffer: &mut [u8]) -> Prefix {
        let Some((stream_type, type_width)) = read_varint(buffer, 0) else {
            return Prefix::Incomplete;
        };
        if stream_type != STREAM_TYPE_CONTROL {
            return Prefix::PassThrough;
        }
        let Some((frame_type, frame_width)) = read_varint(buffer, type_width) else {
            return Prefix::Incomplete;
        };
        if frame_type != FRAME_SETTINGS {
            return Prefix::PassThrough;
        }
        let Some((length, length_width)) = read_varint(buffer, type_width + frame_width) else {
            return Prefix::Incomplete;
        };
        let start = type_width + frame_width + length_width;
        let Some(end) = usize::try_from(length).ok().and_then(|length| start.checked_add(length))
        else {
            return Prefix::PassThrough;
        };
        if end > MAX_SETTINGS_PREFIX {
            return Prefix::PassThrough;
        }
        if buffer.len() < end {
            return Prefix::Incomplete;
        }
        let mut at = start;
        while at < end {
            let Some((id, id_width)) = read_varint(&buffer[..end], at) else {
                break;
            };
            let Some((_, value_width)) = read_varint(&buffer[..end], at + id_width) else {
                break;
            };
            let value_at = at + id_width;
            if id == SETTING_QPACK_MAX_TABLE_CAPACITY {
                // Zero in the same width: the two length bits stay, all value bits clear.
                buffer[value_at] &= 0xc0;
                for byte in &mut buffer[value_at + 1..value_at + value_width] {
                    *byte = 0;
                }
            }
            at = value_at + value_width;
        }
        Prefix::Rewritten
    }

    impl quic::RecvStream for SplitRecv {
        type Buf = Bytes;

        fn poll_data(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Option<Self::Buf>, StreamErrorIncoming>> {
            loop {
                let Some(pending) = self.pending.as_mut() else {
                    return quic::RecvStream::poll_data(&mut self.inner, cx);
                };
                match quic::RecvStream::poll_data(&mut self.inner, cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(error)) => {
                        self.pending = None;
                        return Poll::Ready(Err(error));
                    }
                    Poll::Ready(Ok(None)) => {
                        let rest = self.pending.take().unwrap_or_default();
                        if rest.is_empty() {
                            return Poll::Ready(Ok(None));
                        }
                        return Poll::Ready(Ok(Some(rest.freeze())));
                    }
                    Poll::Ready(Ok(Some(chunk))) => {
                        pending.extend_from_slice(&chunk);
                        if rewrite_control_prefix(pending) == Prefix::Incomplete {
                            continue;
                        }
                        let ready = self.pending.take().unwrap_or_default();
                        return Poll::Ready(Ok(Some(ready.freeze())));
                    }
                }
            }
        }

        fn stop_sending(&mut self, error_code: u64) {
            quic::RecvStream::stop_sending(&mut self.inner, error_code)
        }

        fn recv_id(&self) -> StreamId {
            quic::RecvStream::recv_id(&self.inner)
        }
    }

    /// Unidirectional stream type of the QPACK decoder stream (RFC 9204 section 4.2).
    const STREAM_TYPE_QPACK_DECODER: u8 = 0x03;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum UniKind {
        Unknown,
        Decoder,
        Other,
    }

    /// Locally opened unidirectional stream (control, QPACK encoder, QPACK decoder). Writes after
    /// the QPACK decoder stream type are dropped; see the module comment.
    pub struct UniSend<S> {
        inner: S,
        kind: UniKind,
    }

    impl<S> UniSend<S> {
        pub(super) fn new(inner: S) -> Self {
            Self {
                inner,
                kind: UniKind::Unknown,
            }
        }
    }

    impl<B: Buf, S: quic::SendStream<B>> quic::SendStream<B> for UniSend<S> {
        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            self.inner.poll_ready(cx)
        }

        fn send_data<T: Into<WriteBuf<B>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
            let data: WriteBuf<B> = data.into();
            match self.kind {
                UniKind::Decoder => return Ok(()),
                UniKind::Other => {}
                UniKind::Unknown => {
                    // The stream type is always the first write on a new unidirectional stream.
                    self.kind = if data.chunk().first() == Some(&STREAM_TYPE_QPACK_DECODER) {
                        UniKind::Decoder
                    } else {
                        UniKind::Other
                    };
                }
            }
            self.inner.send_data(data)
        }

        fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            self.inner.poll_finish(cx)
        }

        fn reset(&mut self, reset_code: u64) {
            self.inner.reset(reset_code)
        }

        fn send_id(&self) -> StreamId {
            self.inner.send_id()
        }
    }
}
