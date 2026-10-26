use super::*;
use crate::cache::{self, Cache, Settings};
use axum::{body::Body as AxumBody, response::Response};
use futures_util::stream;
use http::{HeaderMap, HeaderValue, StatusCode};
use http_body_util::BodyExt;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

#[tokio::test]
async fn final_file_frame_is_terminal_without_an_extra_eof_poll() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload");
    tokio::fs::write(&path, b"abcdef").await.unwrap();
    let file = tokio::fs::File::open(path).await.unwrap();
    let mut body = FileBody::new(ReaderStream::with_capacity(file.take(6), 3), 6);
    assert_eq!(body.size_hint().exact(), Some(6));
    assert!(!body.is_end_stream());
    assert_eq!(
        body.frame().await.unwrap().unwrap().into_data().unwrap(),
        "abc"
    );
    assert_eq!(body.size_hint().exact(), Some(3));
    assert!(!body.is_end_stream());
    assert_eq!(
        body.frame().await.unwrap().unwrap().into_data().unwrap(),
        "def"
    );
    assert!(
        body.is_end_stream(),
        "the final data frame must end the body before another poll"
    );
    assert_eq!(body.size_hint().exact(), Some(0));
    assert!(
        body.stream.is_none(),
        "the reader/file is released at the length boundary"
    );
    assert!(body.frame().await.is_none());
}

#[tokio::test]
async fn short_file_and_local_stream_errors_never_become_successful_eof() {
    let mut short = FileBody::new(stream::iter([Ok(Bytes::from_static(b"abc"))]), 6);
    assert_eq!(
        short.frame().await.unwrap().unwrap().into_data().unwrap(),
        "abc"
    );
    assert_eq!(
        short.frame().await.unwrap().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert!(short.is_end_stream());
    assert!(short.frame().await.is_none());

    let mut failed = FileBody::new(stream::iter([Err(io::Error::other("read failed"))]), 6);
    assert_eq!(
        failed.frame().await.unwrap().unwrap_err().to_string(),
        "read failed"
    );
    assert!(failed.is_end_stream());

    let mut oversized = FileBody::new(stream::iter([Ok(Bytes::from_static(b"abcdef"))]), 3);
    assert_eq!(
        oversized.frame().await.unwrap().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(oversized.is_end_stream());
}

#[tokio::test]
async fn file_shrunk_after_open_returns_unexpected_eof() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload");
    tokio::fs::write(&path, b"abcdef").await.unwrap();
    let file = tokio::fs::File::open(&path).await.unwrap();
    let expected = file.metadata().await.unwrap().len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(3)
        .unwrap();
    let mut body = FileBody::new(
        ReaderStream::with_capacity(file.take(expected), 3),
        expected,
    );
    assert_eq!(
        body.frame().await.unwrap().unwrap().into_data().unwrap(),
        "abc"
    );
    assert_eq!(
        body.frame().await.unwrap().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert!(body.is_end_stream());
    assert!(body.stream.is_none());
}

#[tokio::test]
async fn zero_length_file_is_terminal_without_polling_the_reader() {
    let mut body = FileBody::new(stream::pending::<Result<Bytes, io::Error>>(), 0);
    assert!(body.is_end_stream());
    assert_eq!(body.size_hint().exact(), Some(0));
    assert!(body.frame().await.is_none());
}

fn settings() -> Settings {
    Settings {
        enabled: true,
        ..Default::default()
    }
}

fn cacheable(body: AxumBody, length: u64) -> Response {
    let mut response = Response::new(body);
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static("public, max-age=600"),
    );
    response
        .headers_mut()
        .insert("content-length", length.to_string().parse().unwrap());
    response
}

#[tokio::test]
async fn fully_delivered_file_fills_cache_before_consumer_drops_without_polling_none() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload");
    tokio::fs::write(&path, b"abcdef").await.unwrap();
    let file = tokio::fs::File::open(path).await.unwrap();
    let body = FileBody::new(ReaderStream::with_capacity(file.take(6), 6), 6);
    let cache = Cache::new(1);
    let settings = settings();
    let ticket = cache
        .ticket(1, "http", "localhost", "site", "/file", &HeaderMap::new())
        .unwrap();
    let response = cacheable(AxumBody::new(body), 6);
    let plan = cache::plan(
        StatusCode::OK,
        response.headers(),
        &settings,
        Duration::ZERO,
    )
    .unwrap();
    let mut body = cache
        .wrap(response, ticket.clone(), plan, &settings)
        .into_body();
    assert_eq!(
        body.frame().await.unwrap().unwrap().into_data().unwrap(),
        "abcdef"
    );
    drop(body);
    assert_eq!(cache.view().entries, 1);
    assert_eq!(cache.view().rejected_fills, 0);
    assert_eq!(cache.view().fills_active, 0);
    let hit = cache.get(&ticket).unwrap();
    assert_eq!(
        hit.response.into_body().collect().await.unwrap().to_bytes(),
        "abcdef"
    );
}

#[tokio::test]
async fn incomplete_or_cancelled_file_cannot_fill_cache() {
    for short in [false, true] {
        let cache = Cache::new(1);
        let settings = settings();
        let ticket = cache
            .ticket(1, "http", "localhost", "site", "/file", &HeaderMap::new())
            .unwrap();
        let chunks = if short {
            vec![Ok(Bytes::from_static(b"abc"))]
        } else {
            vec![
                Ok(Bytes::from_static(b"abc")),
                Ok(Bytes::from_static(b"def")),
            ]
        };
        let response = cacheable(AxumBody::new(FileBody::new(stream::iter(chunks), 6)), 6);
        let plan = cache::plan(
            StatusCode::OK,
            response.headers(),
            &settings,
            Duration::ZERO,
        )
        .unwrap();
        let mut body = cache
            .wrap(response, ticket.clone(), plan, &settings)
            .into_body();
        assert_eq!(
            body.frame().await.unwrap().unwrap().into_data().unwrap(),
            "abc"
        );
        if short {
            assert!(body.frame().await.unwrap().is_err());
        }
        drop(body);
        assert!(cache.get(&ticket).is_none());
        assert_eq!(cache.view().rejected_fills, 1);
        assert_eq!(cache.view().fills_active, 0);
    }
}
