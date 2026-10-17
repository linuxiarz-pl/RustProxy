//! Exact-length, data-only local file delivery.
//!
//! Hyper may stop polling after Content-Length bytes. ReaderStream alone only
//! learns EOF on the next read, leaving cache fills and body accounting open.
//! These streams come from a bounded local file read (or our multipart writer),
//! so their validated byte count is also a trustworthy end-of-stream boundary.
//! Never use this wrapper for arbitrary upstream HTTP bodies with trailers.

use bytes::Bytes;
use futures_util::Stream;
use http_body::{Body, Frame, SizeHint};
use std::{io, pin::Pin, task::{Context, Poll}};

pub(super) struct FileBody<S> {
    stream: Option<S>,
    remaining: u64,
}

impl<S> FileBody<S> {
    pub(super) fn new(stream: S, length: u64) -> Self {
        Self { stream: (length != 0).then_some(stream), remaining: length }
    }
}

impl<S> Body for FileBody<S>
where
    S: Stream<Item = Result<Bytes, io::Error>> + Unpin,
{
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = self.get_mut();
        let Some(stream) = this.stream.as_mut() else { return Poll::Ready(None) };
        match Pin::new(stream).poll_next(cx) {
            Poll::Ready(Some(Ok(data))) => {
                if data.len() as u64 > this.remaining {
                    this.stream = None;
                    this.remaining = 0;
                    return Poll::Ready(Some(Err(io::Error::new(
                        io::ErrorKind::InvalidData, "local file body exceeded its declared length",
                    ))));
                }
                this.remaining -= data.len() as u64;
                if this.remaining == 0 {
                    // Drop the file/duplex reader now. No additional EOF read
                    // or caller poll is needed to release it or finish a fill.
                    this.stream = None;
                }
                Poll::Ready(Some(Ok(Frame::data(data))))
            }
            Poll::Ready(None) => {
                this.stream = None;
                this.remaining = 0;
                Poll::Ready(Some(Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof, "local file body ended before its declared length",
                ))))
            }
            Poll::Ready(Some(Err(error))) => {
                this.stream = None;
                this.remaining = 0;
                Poll::Ready(Some(Err(error)))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool { self.stream.is_none() }

    fn size_hint(&self) -> SizeHint { SizeHint::with_exact(self.remaining) }
}

#[cfg(test)]
mod tests;
