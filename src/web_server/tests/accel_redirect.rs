use super::*;

/// FastCGI responder answering every request with the given CGI header block and body.
async fn accel_fixture(head: &'static str) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let Ok((kind, content)) = read_fcgi_record(&mut stream, deadline).await else {
                        return;
                    };
                    if kind == FCGI_STDIN && content.is_empty() {
                        break;
                    }
                }
                let mut stdout = head.as_bytes().to_vec();
                stdout.extend_from_slice(b"\r\n\r\nPHP BODY MUST NOT LEAK");
                write_fcgi_record(&mut stream, FCGI_STDOUT, &stdout).await.unwrap();
                write_fcgi_record(&mut stream, FCGI_STDOUT, &[]).await.unwrap();
                write_fcgi_record(&mut stream, FCGI_END_REQUEST, &[0u8; 8]).await.unwrap();
                stream.flush().await.unwrap();
            });
        }
    });
    address
}

fn accel_service(
    root: &Path,
    address: std::net::SocketAddr,
    accel: bool,
    locations: Vec<InternalLocation>,
) -> CompiledService {
    let mut configured = Service {
        id: "accel".into(),
        name: "Accel".into(),
        document_root: root.to_path_buf(),
        index: vec!["index.php".into()],
        accel_redirect: accel,
        internal_locations: locations,
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{address}"),
            connect_timeout_ms: 500,
            request_timeout_ms: 5_000,
            max_concurrent_requests: 4,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    configured.compile().unwrap()
}

async fn body_of(response: Response) -> Bytes {
    response.into_body().collect().await.unwrap().to_bytes()
}

#[tokio::test]
async fn accel_redirect_serves_alias_file_with_range_and_kept_headers() {
    let root = TempDir::new().unwrap();
    let files = TempDir::new().unwrap();
    std::fs::write(root.path().join("download.php"), b"<?php").unwrap();
    std::fs::create_dir_all(files.path().join("2026")).unwrap();
    std::fs::write(files.path().join("2026/manual.pdf"), b"0123456789").unwrap();
    let address = accel_fixture(
        "Status: 200 OK\r\nContent-Type: text/html; charset=UTF-8\r\nX-Accel-Redirect: /_files/2026/manual%2Epdf?ignored=1\r\nContent-Disposition: attachment; filename=\"manual.pdf\"\r\nCache-Control: private, max-age=60\r\nSet-Cookie: seen=1",
    )
    .await;
    let service = accel_service(
        root.path(),
        address,
        true,
        vec![InternalLocation {
            prefix: "/_files/".into(),
            alias: Some(files.path().to_path_buf()),
        }],
    );
    let response = serve_request(&service, &request(Method::GET, "/download.php"), "/download.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert!(!headers.contains_key("x-accel-redirect"));
    assert_eq!(headers[CONTENT_TYPE], "application/pdf");
    assert_eq!(headers["content-disposition"], "attachment; filename=\"manual.pdf\"");
    assert_eq!(headers["cache-control"], "private, max-age=60");
    assert_eq!(headers["set-cookie"], "seen=1");
    assert_eq!(body_of(response).await, Bytes::from_static(b"0123456789"));

    let ranged = http::Request::builder()
        .method(Method::GET)
        .uri("/download.php")
        .header("range", "bytes=2-4")
        .body(())
        .unwrap();
    let response = serve_request(&service, &ranged, "/download.php").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(body_of(response).await, Bytes::from_static(b"234"));

    // POST to the script still gets the file (internal redirect is a GET)
    let response = serve_request(&service, &request(Method::POST, "/download.php"), "/download.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_of(response).await, Bytes::from_static(b"0123456789"));
}

#[tokio::test]
async fn internal_locations_are_not_reachable_directly() {
    let root = TempDir::new().unwrap();
    std::fs::create_dir_all(root.path().join("private")).unwrap();
    std::fs::write(root.path().join("private/secret.txt"), b"secret").unwrap();
    std::fs::write(root.path().join("index.php"), b"<?php").unwrap();
    let address = accel_fixture("Status: 200 OK\r\nX-Accel-Redirect: /private/secret.txt").await;
    let service = accel_service(
        root.path(),
        address,
        true,
        vec![InternalLocation {
            prefix: "/private/".into(),
            alias: None,
        }],
    );
    for path in ["/private/secret.txt", "/private/", "/private"] {
        let response = serve_request(&service, &request(Method::GET, path), path).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()[CONTENT_TYPE].to_str().unwrap().starts_with("text/plain"));
    assert_eq!(body_of(response).await, Bytes::from_static(b"secret"));
}

#[tokio::test]
async fn accel_targets_outside_internal_locations_or_traversal_are_rejected() {
    let root = TempDir::new().unwrap();
    std::fs::write(root.path().join("index.php"), b"<?php").unwrap();
    std::fs::write(root.path().join("public.txt"), b"public").unwrap();
    let files = TempDir::new().unwrap();
    for (target, status) in [
        ("/public.txt", StatusCode::INTERNAL_SERVER_ERROR),
        ("/_files/../index.php", StatusCode::INTERNAL_SERVER_ERROR),
        ("/_files/%2e%2e/index.php", StatusCode::INTERNAL_SERVER_ERROR),
        ("/_files/missing.bin", StatusCode::NOT_FOUND),
        ("/_files/", StatusCode::NOT_FOUND),
    ] {
        let head: &'static str =
            Box::leak(format!("Status: 200 OK\r\nX-Accel-Redirect: {target}").into_boxed_str());
        let address = accel_fixture(head).await;
        let service = accel_service(
            root.path(),
            address,
            true,
            vec![InternalLocation {
                prefix: "/_files/".into(),
                alias: Some(files.path().to_path_buf()),
            }],
        );
        let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
        assert_eq!(response.status(), status, "{target}");
        assert!(!response.headers().contains_key("x-accel-redirect"));
        assert_ne!(body_of(response).await, Bytes::from_static(b"public"));
    }
}

#[tokio::test]
async fn accel_redirect_off_strips_the_header_and_keeps_the_php_answer() {
    let root = TempDir::new().unwrap();
    std::fs::write(root.path().join("index.php"), b"<?php").unwrap();
    let address = accel_fixture("Status: 200 OK\r\nX-Accel-Redirect: /private/x").await;
    let service = accel_service(
        root.path(),
        address,
        false,
        vec![InternalLocation {
            prefix: "/private/".into(),
            alias: None,
        }],
    );
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("x-accel-redirect"));
    assert_eq!(body_of(response).await, Bytes::from_static(b"PHP BODY MUST NOT LEAK"));
}

#[test]
fn internal_location_validation() {
    let root = TempDir::new().unwrap();
    let mut service = Service {
        id: "v".into(),
        name: "V".into(),
        document_root: root.path().to_path_buf(),
        accel_redirect: true,
        ..Default::default()
    };
    let error = service.validate().unwrap_err().to_string();
    assert!(error.contains("internal location"), "{error}");
    for bad in ["/", "files/", "/files", "/a/../b/", "/a b/", "/a%2f/", "//a/"] {
        service.internal_locations = vec![InternalLocation {
            prefix: bad.into(),
            alias: None,
        }];
        let error = service.validate().unwrap_err().to_string();
        assert!(error.contains("internal location prefix"), "{bad}: {error}");
    }
    service.internal_locations = vec![InternalLocation {
        prefix: "/files/".into(),
        alias: Some("relative/dir".into()),
    }];
    let error = service.validate().unwrap_err().to_string();
    assert!(error.contains("alias"), "{error}");
    service.internal_locations = vec![
        InternalLocation {
            prefix: "/files/".into(),
            alias: None,
        },
        InternalLocation {
            prefix: "/files/".into(),
            alias: None,
        },
    ];
    let error = service.validate().unwrap_err().to_string();
    assert!(error.contains("duplicate"), "{error}");
    service.internal_locations.pop();
    service.validate().unwrap();
}
