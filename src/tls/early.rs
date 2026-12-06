use rustls::ServerConnection;
use std::{
    io::{self, Read, Write},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{ready, Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub const MAX_EARLY_DATA: u32 = 16_384;

#[derive(Clone, Debug, Default)]
pub struct EarlyData(Arc<AtomicBool>);

impl EarlyData {
    pub fn pending(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn set_pending(&self, pending: bool) {
        self.0.store(pending, Ordering::Release);
    }
}

pub fn safe_request(method: &http::Method, headers: &http::HeaderMap) -> bool {
    matches!(
        *method,
        http::Method::GET | http::Method::HEAD | http::Method::OPTIONS
    ) && !headers.contains_key(http::header::UPGRADE)
}

pub struct EarlyStream<IO> {
    io: IO,
    conn: ServerConnection,
    early: Vec<u8>,
    offset: usize,
    state: EarlyData,
    eof: bool,
    closed: bool,
}

struct SyncIo<'a, 'b, IO> {
    io: &'a mut IO,
    cx: &'a mut Context<'b>,
}

impl<IO: AsyncRead + Unpin> Read for SyncIo<'_, '_, IO> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut buf = ReadBuf::new(buf);
        match Pin::new(&mut *self.io).poll_read(self.cx, &mut buf) {
            Poll::Ready(Ok(())) => Ok(buf.filled().len()),
            Poll::Ready(Err(error)) => Err(error),
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl<IO: AsyncWrite + Unpin> Write for SyncIo<'_, '_, IO> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match Pin::new(&mut *self.io).poll_write(self.cx, buf) {
            Poll::Ready(result) => result,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn write_vectored(&mut self, bufs: &[io::IoSlice<'_>]) -> io::Result<usize> {
        match Pin::new(&mut *self.io).poll_write_vectored(self.cx, bufs) {
            Poll::Ready(result) => result,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match Pin::new(&mut *self.io).poll_flush(self.cx) {
            Poll::Ready(result) => result,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl<IO: AsyncRead + AsyncWrite + Unpin> EarlyStream<IO> {
    pub async fn accept(io: IO, conn: ServerConnection, state: EarlyData) -> io::Result<Self> {
        let mut stream = Self {
            io,
            conn,
            early: Vec::new(),
            offset: 0,
            state,
            eof: false,
            closed: false,
        };
        std::future::poll_fn(|cx| {
            stream.process(cx)?;
            stream.poll_start(cx)
        })
        .await?;
        Ok(stream)
    }

    pub fn connection(&self) -> &ServerConnection {
        &self.conn
    }

    fn poll_start(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            ready!(self.poll_flush_tls(cx))?;
            if !self.conn.is_handshaking() {
                self.take_early()?;
                self.state.set_pending(false);
                return Poll::Ready(Ok(()));
            }
            if self.conn.early_data().is_some() {
                self.take_early()?;
                self.state.set_pending(true);
                return Poll::Ready(Ok(()));
            }
            if self.eof {
                return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
            }
            ready!(self.poll_read_tls(cx))?;
        }
    }

    fn take_early(&mut self) -> io::Result<()> {
        if self.offset == self.early.len() {
            self.early.clear();
            self.offset = 0;
        }
        if let Some(mut reader) = self.conn.early_data() {
            reader.read_to_end(&mut self.early)?;
        }
        Ok(())
    }

    fn poll_read_tls(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let read = self.conn.read_tls(&mut SyncIo {
            io: &mut self.io,
            cx,
        });
        match read {
            Ok(0) => self.eof = true,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Poll::Pending,
            Err(error) => return Poll::Ready(Err(error)),
        }
        Poll::Ready(self.process(cx))
    }

    fn process(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if let Err(error) = self.conn.process_new_packets() {
            let _ = self.poll_flush_tls(cx);
            return Err(io::Error::new(io::ErrorKind::InvalidData, error));
        }
        Ok(())
    }

    fn poll_flush_tls(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.conn.wants_write() {
            match self.conn.write_tls(&mut SyncIo {
                io: &mut self.io,
                cx,
            }) {
                Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Poll::Pending,
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
        Pin::new(&mut self.io).poll_flush(cx)
    }
}

impl<IO: AsyncRead + AsyncWrite + Unpin> AsyncRead for EarlyStream<IO> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            this.take_early()?;
            if this.offset < this.early.len() {
                let len = buf.remaining().min(this.early.len() - this.offset);
                buf.put_slice(&this.early[this.offset..this.offset + len]);
                this.offset += len;
                return Poll::Ready(Ok(()));
            }
            if !this.conn.is_handshaking() {
                this.state.set_pending(false);
            }
            match this.conn.reader().read(buf.initialize_unfilled()) {
                Ok(read) => {
                    buf.advance(read);
                    return Poll::Ready(Ok(()));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
            if let Poll::Ready(Err(error)) = this.poll_flush_tls(cx) {
                return Poll::Ready(Err(error));
            }
            if this.eof {
                return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
            }
            ready!(this.poll_read_tls(cx))?;
        }
    }
}

impl<IO: AsyncRead + AsyncWrite + Unpin> AsyncWrite for EarlyStream<IO> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let written = this.conn.writer().write(buf)?;
        if written > 0 || buf.is_empty() {
            if let Poll::Ready(Err(error)) = this.poll_flush_tls(cx) {
                return Poll::Ready(Err(error));
            }
            return Poll::Ready(Ok(written));
        }
        ready!(this.poll_flush_tls(cx))?;
        match this.conn.writer().write(buf)? {
            0 => Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
            written => {
                let _ = this.poll_flush_tls(cx);
                Poll::Ready(Ok(written))
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.conn.writer().flush()?;
        this.poll_flush_tls(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if !this.closed {
            this.conn.send_close_notify();
            this.closed = true;
        }
        ready!(this.poll_flush_tls(cx))?;
        Pin::new(&mut this.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    fn configs() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
        let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
        let provider = Arc::new(crate::tls::ring_provider());
        let mut server = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![pair.cert.der().clone()], key.into())
            .unwrap();
        server.max_early_data_size = MAX_EARLY_DATA;
        server.send_half_rtt_data = true;
        let mut roots = RootCertStore::empty();
        roots.add(pair.cert.der().clone()).unwrap();
        let mut client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client.enable_early_data = true;
        (Arc::new(server), Arc::new(client))
    }

    async fn flush(client: &mut ClientConnection, io: &mut DuplexStream) {
        let mut out = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut out).unwrap();
        }
        io.write_all(&out).await.unwrap();
    }

    async fn receive(client: &mut ClientConnection, io: &mut DuplexStream) {
        let mut buf = [0u8; 16_384];
        let read = io.read(&mut buf).await.unwrap();
        assert!(read > 0);
        let mut slice = &buf[..read];
        while !slice.is_empty() {
            client.read_tls(&mut slice).unwrap();
            client.process_new_packets().unwrap();
        }
    }

    #[tokio::test]
    async fn resumed_connection_reads_early_data_before_handshake_completes() {
        let (server_config, client_config) = configs();
        for round in 0..2 {
            let (mut client_io, server_io) = tokio::io::duplex(65_536);
            let state = EarlyData::default();
            let server_state = state.clone();
            let server_config = server_config.clone();
            let server = tokio::spawn(async move {
                let start = tokio_rustls::LazyConfigAcceptor::new(
                    rustls::server::Acceptor::default(),
                    server_io,
                )
                .await
                .unwrap();
                let tokio_rustls::StartHandshake { accepted, io, .. } = start;
                let conn = accepted.into_connection(server_config).unwrap();
                let mut stream = EarlyStream::accept(io, conn, server_state.clone())
                    .await
                    .unwrap();
                let mut request = [0u8; 5];
                stream.read_exact(&mut request).await.unwrap();
                let early = server_state.pending();
                stream.write_all(b"pong!").await.unwrap();
                stream.flush().await.unwrap();
                let mut rest = Vec::new();
                stream.read_to_end(&mut rest).await.unwrap();
                (request, early, server_state.pending())
            });
            let mut client =
                ClientConnection::new(client_config.clone(), "localhost".try_into().unwrap())
                    .unwrap();
            let mut wrote = match client.early_data() {
                Some(mut early) => {
                    early.write_all(b"ping!").unwrap();
                    true
                }
                None => false,
            };
            assert_eq!(wrote, round == 1);
            let mut response = Vec::new();
            while response.len() < 5 {
                if !client.is_handshaking() && !wrote {
                    client.writer().write_all(b"ping!").unwrap();
                    wrote = true;
                }
                flush(&mut client, &mut client_io).await;
                receive(&mut client, &mut client_io).await;
                let mut buf = [0u8; 16];
                match client.reader().read(&mut buf) {
                    Ok(read) => response.extend_from_slice(&buf[..read]),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => panic!("{error}"),
                }
            }
            assert_eq!(response, b"pong!");
            assert_eq!(client.is_early_data_accepted(), round == 1);
            client.send_close_notify();
            flush(&mut client, &mut client_io).await;
            drop(client_io);
            let (request, early, pending_after) = server.await.unwrap();
            assert_eq!(&request, b"ping!");
            assert_eq!(early, round == 1);
            assert!(!pending_after);
        }
    }

    #[test]
    fn only_safe_methods_run_early() {
        let headers = http::HeaderMap::new();
        assert!(safe_request(&http::Method::GET, &headers));
        assert!(safe_request(&http::Method::HEAD, &headers));
        assert!(!safe_request(&http::Method::POST, &headers));
        let mut upgrade = http::HeaderMap::new();
        upgrade.insert(http::header::UPGRADE, "websocket".parse().unwrap());
        assert!(!safe_request(&http::Method::GET, &upgrade));
    }
}
