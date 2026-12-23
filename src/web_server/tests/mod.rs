use super::fastcgi::{
    fastcgi_body_stream, fastcgi_params, parse_cgi_headers, read_fcgi_record, write_fcgi_record,
    FCGI_END_REQUEST, FCGI_PARAMS, FCGI_STDIN, FCGI_STDOUT,
};
use super::*;
use axum::{body::Body, response::Response};
use bytes::Bytes;
use futures_util::StreamExt;
use http::{
    header::{
        ACCEPT_RANGES, ALLOW, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_LENGTH,
        CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, IF_RANGE,
        LAST_MODIFIED, LOCATION, RANGE, VARY,
    },
    HeaderMap, HeaderValue, Method, StatusCode, Uri, Version,
};
use http_body_util::BodyExt;
use std::{collections::BTreeMap, path::Path, time::Duration};
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, sync::mpsc, time::Instant};

mod hardening_metrics;
mod htaccess_rules;
mod php_fastcgi;
mod static_files;
mod accel_redirect;

fn service(root: &Path, listing: bool) -> CompiledService {
    Service {
        id: "site".into(),
        name: "Site".into(),
        document_root: root.to_path_buf(),
        index: vec!["index.html".into(), "index.htm".into()],
        directory_listing: listing,
        ..Default::default()
    }
    .compile()
    .unwrap()
}

fn request(method: Method, uri: &str) -> http::Request<()> {
    http::Request::builder()
        .method(method)
        .uri(uri)
        .body(())
        .unwrap()
}

async fn serve_request(
    service: &CompiledService,
    request: &http::Request<()>,
    path: &str,
) -> Response {
    serve_body_request(service, request, path, Body::empty()).await
}

async fn serve_body_request(
    service: &CompiledService,
    request: &http::Request<()>,
    path: &str,
    body: Body,
) -> Response {
    serve(
        service,
        request.method().clone(),
        request.headers().clone(),
        request.uri().clone(),
        path,
        body,
        RequestContext {
            client_ip: "127.0.0.1".parse().unwrap(),
            client_port: Some(12345),
            server_name: "example.test".into(),
            server_port: 80,
            tls: false,
            version: Version::HTTP_11,
            authenticated_user: None,
            hide_server: false,
        },
    )
    .await
}

async fn fastcgi_fixture(response_body: &'static [u8]) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (kind, content) = read_fcgi_record(&mut stream, deadline).await.unwrap();
            if kind == FCGI_STDIN && content.is_empty() {
                break;
            }
        }
        let mut stdout = b"Status: 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nX-PHP-FPM: fixture\r\n\r\n".to_vec();
        stdout.extend_from_slice(response_body);
        write_fcgi_record(&mut stream, FCGI_STDOUT, &stdout)
            .await
            .unwrap();
        write_fcgi_record(&mut stream, FCGI_STDOUT, &[])
            .await
            .unwrap();
        write_fcgi_record(&mut stream, FCGI_END_REQUEST, &[0u8; 8])
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });
    address
}

fn decode_fastcgi_params(mut bytes: &[u8]) -> BTreeMap<String, String> {
    fn read_len(bytes: &mut &[u8]) -> usize {
        let prefix = bytes[0];
        if prefix & 0x80 == 0 {
            *bytes = &bytes[1..];
            prefix as usize
        } else {
            let value = u32::from_be_bytes(bytes[..4].try_into().unwrap()) & 0x7fff_ffff;
            *bytes = &bytes[4..];
            value as usize
        }
    }
    let mut result = BTreeMap::new();
    while !bytes.is_empty() {
        let name_len = read_len(&mut bytes);
        let value_len = read_len(&mut bytes);
        let name = std::str::from_utf8(&bytes[..name_len]).unwrap().to_owned();
        let value = std::str::from_utf8(&bytes[name_len..name_len + value_len])
            .unwrap()
            .to_owned();
        bytes = &bytes[name_len + value_len..];
        result.insert(name, value);
    }
    result
}

async fn fastcgi_fixture_record_params() -> (
    std::net::SocketAddr,
    tokio::sync::oneshot::Receiver<BTreeMap<String, String>>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut params = Vec::new();
        loop {
            let (kind, content) = read_fcgi_record(&mut stream, deadline).await.unwrap();
            if kind == FCGI_PARAMS {
                params.extend_from_slice(&content);
            }
            if kind == FCGI_STDIN && content.is_empty() {
                break;
            }
        }
        let _ = tx.send(decode_fastcgi_params(&params));
        write_fcgi_record(
            &mut stream,
            FCGI_STDOUT,
            b"Status: 200 OK\r\nContent-Type: text/css\r\n\r\nPHP-STATIC-OK",
        )
        .await
        .unwrap();
        write_fcgi_record(&mut stream, FCGI_STDOUT, &[])
            .await
            .unwrap();
        write_fcgi_record(&mut stream, FCGI_END_REQUEST, &[0u8; 8])
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });
    (address, rx)
}

#[cfg(target_os = "linux")]
fn open_descriptors_for(path: &Path) -> usize {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .filter(|target| target == path)
        .count()
}

#[cfg(target_os = "linux")]
async fn wait_for_file_descriptors_to_close(path: &Path) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while open_descriptors_for(path) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled static response retained its file descriptor");
}

fn fcgi_record_bytes(kind: u8, content: &[u8]) -> Vec<u8> {
    let padding = (8 - content.len() % 8) % 8;
    let mut record = vec![1, kind, 0, 1];
    record.extend_from_slice(&(content.len() as u16).to_be_bytes());
    record.extend_from_slice(&[padding as u8, 0]);
    record.extend_from_slice(content);
    record.resize(record.len() + padding, 0);
    record
}

fn php_fixture_service(root: &Path, address: std::net::SocketAddr) -> CompiledService {
    std::fs::write(root.join("index.php"), b"<?php echo 'SOURCE';").unwrap();
    let mut configured = Service {
        id: "php-buffered".into(),
        name: "PHP buffered".into(),
        document_root: root.to_path_buf(),
        index: vec!["index.php".into()],
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{address}"),
            connect_timeout_ms: 500,
            request_timeout_ms: 5_000,
            max_concurrent_requests: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    configured.compile().unwrap()
}

async fn read_fastcgi_request(stream: &mut tokio::net::TcpStream) -> (Vec<u8>, Vec<u8>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut params, mut stdin) = (Vec::new(), Vec::new());
    loop {
        let (kind, content) = read_fcgi_record(stream, deadline).await.unwrap();
        match kind {
            FCGI_PARAMS => params.extend_from_slice(&content),
            FCGI_STDIN if content.is_empty() => return (params, stdin),
            FCGI_STDIN => stdin.extend_from_slice(&content),
            _ => {}
        }
    }
}

#[test]
fn allocation_free_component_checks_match_the_vector_based_ones() {
    use super::filesystem::{any_component_matches, path_components};
    let protected = |name: &str| htaccess::protected_component(None, name);
    for path in [
        "/", "/a", "/a/b.txt", "/.htaccess", "/a/.htpasswd", "/a/.HTAccess", "/.ht", "/a/.hX/b",
        "/a/./b", "/a/../b", "/a\\b", "/a\0b", "a/b", "", "//a//b//", "/.h", "/.html", "/x/.ht/..",
    ] {
        let expected = path_components(path)
            .ok()
            .is_some_and(|parts| parts.iter().any(|part| protected(part)));
        assert_eq!(any_component_matches(path, protected), expected, "path {path:?}");
    }
    assert!(htaccess::protected_component(None, ".HtAccess"));
    assert!(htaccess::protected_component(None, ".htpasswd"));
    assert!(htaccess::protected_component(None, ".htanything"));
    assert!(!htaccess::protected_component(None, ".h"));
    assert!(!htaccess::protected_component(None, "ht"));
    assert!(!htaccess::protected_component(None, "index.html"));
}
