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
        type RecvStream = h3::quinn::RecvStream;
        type OpenStreams = SplitOpenStreams;

        fn poll_accept_recv(
            &mut self,
            cx: &mut Context<'_>,
        ) -> Poll<Result<Self::RecvStream, ConnectionErrorIncoming>> {
            quic::Connection::<B>::poll_accept_recv(&mut self.0, cx)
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
        type SendStream = h3::quinn::SendStream<B>;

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
            quic::OpenStreams::<B>::poll_open_send(&mut self.0, cx)
        }

        fn close(&mut self, code: h3::error::Code, reason: &[u8]) {
            quic::OpenStreams::<B>::close(&mut self.0, code, reason)
        }
    }

    impl<B: Buf> quic::OpenStreams<B> for SplitOpenStreams {
        type BidiStream = SplitBidi<B>;
        type SendStream = h3::quinn::SendStream<B>;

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
            quic::OpenStreams::<B>::poll_open_send(&mut self.0, cx)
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
}
