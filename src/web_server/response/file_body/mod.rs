use bytes::Bytes;
use futures_util::Stream;
use http_body::{Body, Frame, SizeHint};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

pub(super) struct FileBody<S> {
    stream: Option<S>,
    remaining: u64,
}

impl<S> FileBody<S> {
    pub(super) fn new(stream: S, length: u64) -> Self {
        Self {
            stream: (length != 0).then_some(stream),
            remaining: length,
        }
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
        let Some(stream) = this.stream.as_mut() else {
            return Poll::Ready(None);
        };
        match Pin::new(stream).poll_next(cx) {
            Poll::Ready(Some(Ok(data))) => {
                if data.len() as u64 > this.remaining {
                    this.stream = None;
                    this.remaining = 0;
                    return Poll::Ready(Some(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "local file body exceeded its declared length",
                    ))));
                }
                this.remaining -= data.len() as u64;
                if this.remaining == 0 {
                    this.stream = None;
                }
                Poll::Ready(Some(Ok(Frame::data(data))))
            }
            Poll::Ready(None) => {
                this.stream = None;
                this.remaining = 0;
                Poll::Ready(Some(Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "local file body ended before its declared length",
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

    fn is_end_stream(&self) -> bool {
        self.stream.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

#[cfg(test)]
mod tests;

/// Reads a regular file in bounded chunks on the calling task.
#[cfg(unix)]
pub(super) struct InlineFileStream {
    file: std::fs::File,
    offset: u64,
    remaining: u64,
    chunk: usize,
}

#[cfg(unix)]
impl InlineFileStream {
    pub(super) fn new(file: std::fs::File, offset: u64, length: u64, chunk: usize) -> Self {
        Self {
            file,
            offset,
            remaining: length,
            chunk: chunk.max(1),
        }
    }
}

#[cfg(unix)]
impl Stream for InlineFileStream {
    type Item = Result<Bytes, io::Error>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        use std::os::unix::fs::FileExt;
        let this = self.get_mut();
        if this.remaining == 0 {
            return Poll::Ready(None);
        }
        let want = this.remaining.min(this.chunk as u64) as usize;
        let mut buffer = bytes::BytesMut::zeroed(want);
        let mut filled = 0;
        while filled < want {
            match this
                .file
                .read_at(&mut buffer[filled..], this.offset + filled as u64)
            {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    this.remaining = 0;
                    return Poll::Ready(Some(Err(error)));
                }
            }
        }
        if filled == 0 {
            this.remaining = 0;
            return Poll::Ready(None);
        }
        buffer.truncate(filled);
        this.offset += filled as u64;
        this.remaining -= filled as u64;
        Poll::Ready(Some(Ok(buffer.freeze())))
    }
}
