//! Failures of the request body are failures of the client, never of the backend.
use super::Exchange;
use std::{error::Error, io, sync::atomic::Ordering, sync::Arc};

/// State of the request body, stored in [`Exchange::client_body`].
pub(super) const COMPLETE: u8 = 0;
/// Data from the client is still expected.
pub(super) const OPEN: u8 = 1;
/// Reading failed: the client cancelled the request, disconnected or sent an invalid body.
pub(super) const BROKEN: u8 = 2;

/// Whether the client cancelled the request or disconnected, as opposed to sending an invalid
/// body. Decided by error types and codes; message texts are not used.
fn is_client_abort(error: &(dyn Error + 'static)) -> bool {
    let mut next = Some(error);
    for _ in 0..16 {
        let Some(error) = next else { return false };
        if let Some(error) = error.downcast_ref::<h2::Error>() {
            return match error.get_io() {
                Some(error) => is_disconnect(error),
                None => {
                    error.is_remote()
                        && matches!(
                            error.reason(),
                            Some(h2::Reason::CANCEL | h2::Reason::NO_ERROR)
                        )
                }
            };
        }
        if let Some(error) = error.downcast_ref::<h3::error::StreamError>() {
            return crate::http3::client_aborted_upload(error);
        }
        next = match error.downcast_ref::<io::Error>() {
            Some(error) if is_disconnect(error) => return true,
            // `io::Error::source` skips the wrapped error itself.
            Some(error) => error.get_ref().map(|inner| inner as &(dyn Error + 'static)),
            None => error.source(),
        };
    }
    false
}

fn is_disconnect(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

impl Exchange {
    /// Records a failure to read the request body. It does not reach the backend log, the error
    /// count or the passive health of the backend.
    pub(super) fn client_body_error(&self, error: &axum::Error) {
        self.client_body.store(BROKEN, Ordering::Release);
        let cancelled = is_client_abort(error);
        if cancelled {
            &self.aborted
        } else {
            &self.failed
        }
        .store(true, Ordering::Relaxed);
        tracing::debug!(
            request_id = %self.request_id,
            method = %self.method,
            host = %self.host,
            http_version = self.http_version,
            request_bytes = self.request_bytes.load(Ordering::Relaxed),
            cancelled,
            error = %crate::logging::error_chain(error),
            "client request body failed"
        );
    }
    /// Whether the client broke off the request body. A failure of the upstream request that
    /// follows is its consequence, not a backend error.
    pub(in crate::proxy) fn client_body_broken(&self) -> bool {
        self.client_body.load(Ordering::Acquire) == BROKEN
    }
}

/// Lives as long as the handling of a request. Hyper drops that future when the client resets
/// the stream, possibly before anything reads the error from the request body.
pub(in crate::proxy) struct UploadGuard(Option<Arc<Exchange>>);
impl UploadGuard {
    pub fn new(exchange: &Arc<Exchange>) -> Self {
        let open = exchange.client_body.load(Ordering::Acquire) == OPEN;
        Self(open.then(|| exchange.clone()))
    }
    /// A response exists; the request was not cancelled.
    pub fn responded(mut self) {
        self.0 = None;
    }
}
impl Drop for UploadGuard {
    fn drop(&mut self) {
        if let Some(exchange) = self.0.take() {
            if exchange.client_body.load(Ordering::Acquire) == OPEN {
                exchange.aborted.store(true, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use hyper_util::rt::{TokioExecutor, TokioIo};

    /// Error that Hyper reports for a request body after the client reset its stream.
    async fn body_error_after_reset(reason: h2::Reason) -> axum::Error {
        let (client, server) = tokio::io::duplex(65_536);
        let (sender, mut errors) = tokio::sync::mpsc::unbounded_channel();
        let service =
            hyper::service::service_fn(move |request: http::Request<hyper::body::Incoming>| {
                let sender = sender.clone();
                // Read in its own task: Hyper drops this future on a reset.
                tokio::spawn(async move {
                    let mut body = Body::new(request.into_body());
                    while let Some(frame) = body.frame().await {
                        if let Err(error) = frame {
                            let _ = sender.send(error);
                            break;
                        }
                    }
                });
                std::future::pending::<Result<http::Response<Body>, std::convert::Infallible>>()
            });
        tokio::spawn(
            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(server), service),
        );
        let (client, connection) = h2::client::handshake(client).await.unwrap();
        tokio::spawn(connection);
        let request = http::Request::post("http://app.test/").body(()).unwrap();
        let mut client = client.ready().await.unwrap();
        let (_response, mut body) = client.send_request(request, false).unwrap();
        body.send_data(bytes::Bytes::from_static(b"part"), false)
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        body.send_reset(reason);
        tokio::time::timeout(std::time::Duration::from_secs(5), errors.recv())
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn http2_reset_codes_decide_the_classification() {
        for (reason, abort) in [
            (h2::Reason::CANCEL, true),
            (h2::Reason::NO_ERROR, true),
            (h2::Reason::PROTOCOL_ERROR, false),
            (h2::Reason::INTERNAL_ERROR, false),
        ] {
            let error = body_error_after_reset(reason).await;
            assert_eq!(is_client_abort(&error), abort, "{reason:?}: {error:?}");
        }
    }
}
