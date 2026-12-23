use super::*;

#[tokio::test]
async fn get_head_index_and_directory_redirect_work() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("dir")).unwrap();
    std::fs::write(tmp.path().join("index.html"), b"root").unwrap();
    std::fs::write(tmp.path().join("dir/index.html"), b"nested").unwrap();
    let service = service(tmp.path(), false);

    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "root"
    );

    let response = serve_request(&service, &request(Method::HEAD, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_LENGTH], "4");
    assert!(response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());

    let response = serve_request(&service, &request(Method::GET, "/dir?x=1"), "/dir").await;
    assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(response.headers()[LOCATION], "/dir/?x=1");
}

#[tokio::test]
async fn missing_files_and_disabled_directory_listing_return_normal_errors() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("empty")).unwrap();
    let service = service(tmp.path(), false);

    let missing = serve_request(
        &service,
        &request(Method::GET, "/missing.txt"),
        "/missing.txt",
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert!(missing
        .extensions()
        .get::<crate::pages::OriginProvidedResponse>()
        .is_none());
    assert_eq!(missing.headers()[CACHE_CONTROL], "no-store");
    assert_eq!(missing.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(missing.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        missing
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        crate::pages::builtin_gateway_error(StatusCode::NOT_FOUND)
            .unwrap()
            .as_bytes()
    );

    let missing_head = serve_request(
        &service,
        &request(Method::HEAD, "/missing.txt"),
        "/missing.txt",
    )
    .await;
    assert_eq!(missing_head.status(), StatusCode::NOT_FOUND);
    let missing_length = crate::pages::builtin_gateway_error(StatusCode::NOT_FOUND)
        .unwrap()
        .len()
        .to_string();
    assert_eq!(
        missing_head.headers()[CONTENT_LENGTH],
        HeaderValue::from_str(&missing_length).unwrap()
    );
    assert!(missing_head
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());

    let directory = serve_request(&service, &request(Method::GET, "/empty/"), "/empty/").await;
    assert_eq!(directory.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        directory.headers()[CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    let directory_body = directory.into_body().collect().await.unwrap().to_bytes();
    let directory_body = std::str::from_utf8(&directory_body).unwrap();
    assert!(directory_body.contains("403"));
    assert!(!directory_body.contains("directory listing is disabled"));

    let directory_head =
        serve_request(&service, &request(Method::HEAD, "/empty/"), "/empty/").await;
    assert_eq!(directory_head.status(), StatusCode::FORBIDDEN);
    assert!(directory_head
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());

    let method = serve_request(
        &service,
        &request(Method::POST, "/missing.txt"),
        "/missing.txt",
    )
    .await;
    assert_eq!(method.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(method.headers()[ALLOW], "GET, HEAD");
    assert_eq!(method.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(method.headers()[CACHE_CONTROL], "no-store");
    let method_body = method.into_body().collect().await.unwrap().to_bytes();
    let method_html = std::str::from_utf8(&method_body).unwrap();
    assert!(method_html.contains("<h1>405 - Method Not Allowed</h1>"));
    assert!(method_html.contains("background: #131615"));
}

#[tokio::test]
async fn internal_filesystem_diagnostics_never_appear_in_public_error_responses() {
    use std::io::ErrorKind;
    for (kind, expected_status) in [
        (ErrorKind::NotFound, StatusCode::NOT_FOUND),
        (ErrorKind::PermissionDenied, StatusCode::FORBIDDEN),
        (ErrorKind::Other, StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        let error = std::io::Error::from(kind);
        let response = super::response::io_response(&error);
        assert_eq!(response.status(), expected_status);
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            body.as_ref(),
            crate::pages::builtin_gateway_error(expected_status)
                .unwrap()
                .as_bytes()
        );
        assert!(!body
            .windows(b"RustProxy:".len())
            .any(|w| w == b"RustProxy:"));
    }
}

#[tokio::test]
async fn web_server_validation_and_unmapped_error_statuses_are_styled() {
    let tmp = TempDir::new().unwrap();
    let service = service(tmp.path(), false);
    let invalid = serve_request(&service, &request(Method::GET, "/"), "/../secret").await;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(invalid.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(
        invalid
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        crate::pages::builtin_gateway_error(StatusCode::BAD_REQUEST)
            .unwrap()
            .as_bytes()
    );

    let method = serve_request(&service, &request(Method::PUT, "/"), "/").await;
    assert_eq!(method.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(method.headers()[ALLOW], "GET, HEAD");
    assert_eq!(method.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    let body = method.into_body().collect().await.unwrap().to_bytes();
    assert!(std::str::from_utf8(&body)
        .unwrap()
        .contains("405 - Method Not Allowed"));

    let fallback_service = Service {
        id: "teapot".into(),
        name: "Teapot".into(),
        document_root: tmp.path().to_path_buf(),
        try_files: vec!["=418".into()],
        ..Default::default()
    }
    .compile()
    .unwrap();
    let fallback = serve_request(
        &fallback_service,
        &request(Method::GET, "/missing"),
        "/missing",
    )
    .await;
    assert_eq!(fallback.status(), StatusCode::IM_A_TEAPOT);
    assert_eq!(fallback.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(fallback.headers()[CACHE_CONTROL], "no-store");
    assert!(fallback
        .extensions()
        .get::<crate::pages::PageServed>()
        .is_none());
    let fallback_html = fallback.into_body().collect().await.unwrap().to_bytes();
    let fallback_html = std::str::from_utf8(&fallback_html).unwrap();
    assert!(fallback_html.contains("<h1>418 -"));
    assert!(fallback_html.contains("background: #131615"));

    let head = serve_request(
        &fallback_service,
        &request(Method::HEAD, "/missing"),
        "/missing",
    )
    .await;
    assert_eq!(head.status(), StatusCode::IM_A_TEAPOT);
    assert_eq!(
        head.headers()[CONTENT_LENGTH],
        HeaderValue::from_str(&fallback_html.len().to_string()).unwrap()
    );
    assert!(head
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
}

#[tokio::test]
async fn last_modified_condition_returns_304() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("file.txt"), b"validator").unwrap();
    let service = service(tmp.path(), false);
    let first = serve_request(&service, &request(Method::GET, "/file.txt"), "/file.txt").await;
    let last_modified = first.headers()[LAST_MODIFIED].clone();
    assert_eq!(first.headers()[CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(first.headers()[CONTENT_LENGTH], "9");

    let mut conditional = request(Method::GET, "/file.txt");
    conditional
        .headers_mut()
        .insert(IF_MODIFIED_SINCE, last_modified);
    let response = serve_request(&service, &conditional, "/file.txt").await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(response.headers().contains_key(LAST_MODIFIED));
}

#[tokio::test]
async fn validators_and_single_ranges_work() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("file.txt"), b"0123456789").unwrap();
    let service = service(tmp.path(), false);
    let first = serve_request(&service, &request(Method::GET, "/file.txt"), "/file.txt").await;
    let etag = first.headers()[ETAG].clone();
    assert_eq!(first.headers()[ACCEPT_RANGES], "bytes");

    let mut conditional = request(Method::GET, "/file.txt");
    conditional.headers_mut().insert(IF_NONE_MATCH, etag);
    assert_eq!(
        serve_request(&service, &conditional, "/file.txt")
            .await
            .status(),
        StatusCode::NOT_MODIFIED
    );

    let mut ranged = request(Method::GET, "/file.txt");
    ranged
        .headers_mut()
        .insert(RANGE, "bytes=2-5".parse().unwrap());
    let response = serve_request(&service, &ranged, "/file.txt").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[CONTENT_RANGE], "bytes 2-5/10");
    assert_eq!(response.headers()[CONTENT_LENGTH], "4");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "2345"
    );

    let mut invalid = request(Method::GET, "/file.txt");
    invalid
        .headers_mut()
        .insert(RANGE, "bytes=99-100".parse().unwrap());
    let response = serve_request(&service, &invalid, "/file.txt").await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(response.headers()[CONTENT_RANGE], "bytes */10");

    let mut if_range_match = request(Method::GET, "/file.txt");
    if_range_match
        .headers_mut()
        .insert(RANGE, "bytes=0-1".parse().unwrap());
    if_range_match
        .headers_mut()
        .insert(IF_RANGE, first.headers()[ETAG].clone());
    assert_eq!(
        serve_request(&service, &if_range_match, "/file.txt")
            .await
            .status(),
        StatusCode::PARTIAL_CONTENT
    );

    let mut if_range_miss = request(Method::GET, "/file.txt");
    if_range_miss
        .headers_mut()
        .insert(RANGE, "bytes=0-1".parse().unwrap());
    if_range_miss
        .headers_mut()
        .insert(IF_RANGE, "\"different\"".parse().unwrap());
    let response = serve_request(&service, &if_range_miss, "/file.txt").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_LENGTH], "10");
}

#[tokio::test]
async fn multipart_byte_ranges_stream_each_requested_part() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("file.txt"), b"0123456789").unwrap();
    let service = service(tmp.path(), false);
    let mut ranged = request(Method::GET, "/file.txt");
    ranged
        .headers_mut()
        .insert(RANGE, "bytes=0-1,6-8".parse().unwrap());
    let response = serve_request(&service, &ranged, "/file.txt").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    let content_type = response.headers()[CONTENT_TYPE]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(content_type.starts_with("multipart/byteranges; boundary="));
    assert!(!response.headers().contains_key(CONTENT_RANGE));
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("Content-Range: bytes 0-1/10"));
    assert!(body.contains("Content-Range: bytes 6-8/10"));
    assert!(body.contains("\r\n01\r\n"));
    assert!(body.contains("\r\n678\r\n"));
}

#[tokio::test]
async fn too_many_byte_ranges_are_rejected() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("file.txt"), b"0123456789").unwrap();
    let service = service(tmp.path(), false);
    let ranges = std::iter::repeat_n("0-0", 17).collect::<Vec<_>>().join(",");
    let mut ranged = request(Method::GET, "/file.txt");
    ranged
        .headers_mut()
        .insert(RANGE, format!("bytes={ranges}").parse().unwrap());
    let response = serve_request(&service, &ranged, "/file.txt").await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(response.headers()[CONTENT_RANGE], "bytes */10");
}

#[tokio::test]
async fn listing_escapes_html_and_encodes_urls() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("a & b.txt"), b"x").unwrap();
    let service = service(tmp.path(), true);
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.contains("a &amp; b.txt"));
    assert!(body.contains("a%20%26%20b.txt"));
    assert!(!body.contains(tmp.path().to_string_lossy().as_ref()));
}

#[tokio::test]
async fn root_directory_listing_is_repeatable_across_refreshes() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("first.txt"), b"one").unwrap();
    std::fs::write(tmp.path().join("second.txt"), b"two").unwrap();
    let mut configured = Service {
        id: "repeat-listing".into(),
        name: "Repeat listing".into(),
        document_root: tmp.path().to_path_buf(),
        index: Vec::new(),
        directory_listing: true,
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();

    for _ in 0..2 {
        let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = std::str::from_utf8(&body).unwrap();
        assert!(body.contains("first.txt"));
        assert!(body.contains("second.txt"));
    }
}

#[tokio::test]
async fn index_precedes_listing_and_missing_index_falls_back_to_listing_per_directory() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("with-index")).unwrap();
    std::fs::create_dir(tmp.path().join("without-index")).unwrap();
    std::fs::write(tmp.path().join("with-index/index.html"), b"INDEX-WINS").unwrap();
    std::fs::write(tmp.path().join("with-index/other.txt"), b"hidden by index").unwrap();
    std::fs::write(tmp.path().join("without-index/listed.txt"), b"listed").unwrap();
    let service = service(tmp.path(), true);

    let indexed = serve_request(
        &service,
        &request(Method::GET, "/with-index/"),
        "/with-index/",
    )
    .await;
    assert_eq!(indexed.status(), StatusCode::OK);
    assert_eq!(
        indexed.into_body().collect().await.unwrap().to_bytes(),
        "INDEX-WINS"
    );

    let listed = serve_request(
        &service,
        &request(Method::GET, "/without-index/"),
        "/without-index/",
    )
    .await;
    assert_eq!(listed.status(), StatusCode::OK);
    let body = listed.into_body().collect().await.unwrap().to_bytes();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.contains("listed.txt"));
    assert!(body.contains("DIRECTORY LISTING"));
}

#[tokio::test]
async fn mime_overrides_default_mime_and_cache_control_are_applied_to_files() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("asset.foo"), b"foo").unwrap();
    std::fs::write(tmp.path().join("asset.unknown"), b"unknown").unwrap();
    let mut configured = Service {
        id: "mime".into(),
        name: "MIME".into(),
        document_root: tmp.path().to_path_buf(),
        mime_types: BTreeMap::from([(".FOO".into(), "application/x-foo".into())]),
        default_mime_type: "application/x-fallback".into(),
        cache_control: Some("public, max-age=3600".into()),
        ..Default::default()
    };
    configured.validate().unwrap();
    assert!(configured.mime_types.contains_key("foo"));
    let service = configured.compile().unwrap();

    let custom = serve_request(&service, &request(Method::GET, "/asset.foo"), "/asset.foo").await;
    assert_eq!(custom.headers()[CONTENT_TYPE], "application/x-foo");
    assert_eq!(custom.headers()[CACHE_CONTROL], "public, max-age=3600");

    let fallback = serve_request(
        &service,
        &request(Method::GET, "/asset.unknown"),
        "/asset.unknown",
    )
    .await;
    assert_eq!(fallback.headers()[CONTENT_TYPE], "application/x-fallback");
    assert_eq!(fallback.headers()[CACHE_CONTROL], "public, max-age=3600");
}

#[tokio::test]
async fn try_files_rewrites_cache_rules_headers_and_downloads_work() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.html"), b"SPA").unwrap();
    std::fs::write(tmp.path().join("style.css"), b"css").unwrap();
    std::fs::write(tmp.path().join("archive.zip"), b"zip").unwrap();
    let mut configured = Service {
        id: "routing".into(),
        name: "Routing".into(),
        document_root: tmp.path().to_path_buf(),
        try_files: vec!["$uri".into(), "/index.html?$query_string".into()],
        rewrites: vec![
            RewriteRule {
                pattern: "^/internal$".into(),
                replacement: "/style.css".into(),
                status: None,
            },
            RewriteRule {
                pattern: "^/old/(.*)$".into(),
                replacement: "/new/$1".into(),
                status: Some(301),
            },
        ],
        cache_control: Some("no-cache".into()),
        cache_rules: vec![CacheRule {
            matcher: "ext:css".into(),
            cache_control: "public, max-age=3600".into(),
        }],
        response_headers: BTreeMap::from([("x-static-service".into(), "yes".into())]),
        download_extensions: vec!["zip".into()],
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();

    let spa = serve_request(&service, &request(Method::GET, "/missing?x=1"), "/missing").await;
    assert_eq!(spa.status(), StatusCode::OK);
    assert_eq!(spa.headers()[CACHE_CONTROL], "no-cache");
    assert_eq!(spa.headers()["x-static-service"], "yes");
    assert_eq!(spa.into_body().collect().await.unwrap().to_bytes(), "SPA");

    let internal = serve_request(&service, &request(Method::GET, "/internal"), "/internal").await;
    assert_eq!(internal.status(), StatusCode::OK);
    assert_eq!(internal.headers()[CONTENT_TYPE], "text/css; charset=utf-8");
    assert_eq!(internal.headers()[CACHE_CONTROL], "public, max-age=3600");

    let redirect = serve_request(&service, &request(Method::GET, "/old/path"), "/old/path").await;
    assert_eq!(redirect.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(redirect.headers()[LOCATION], "/new/path");

    let download = serve_request(
        &service,
        &request(Method::GET, "/archive.zip"),
        "/archive.zip",
    )
    .await;
    assert!(download.headers()[CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .starts_with("attachment;"));
}

#[tokio::test]
async fn precompressed_sidecars_keep_mime_validators_and_range_semantics() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("app.js"), b"ORIGINAL").unwrap();
    std::fs::write(tmp.path().join("app.js.br"), b"BROTLI").unwrap();
    let mut configured = Service {
        id: "compressed".into(),
        name: "Compressed".into(),
        document_root: tmp.path().to_path_buf(),
        precompressed: Precompressed {
            enabled: true,
            brotli: true,
            gzip: false,
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();

    let mut accepted = request(Method::GET, "/app.js");
    accepted
        .headers_mut()
        .insert(http::header::ACCEPT_ENCODING, "br".parse().unwrap());
    let response = serve_request(&service, &accepted, "/app.js").await;
    assert_eq!(response.headers()[CONTENT_ENCODING], "br");
    assert_eq!(
        response.headers()[CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    assert_eq!(response.headers()[VARY], "Accept-Encoding");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "BROTLI"
    );

    let mut ranged = request(Method::GET, "/app.js");
    ranged
        .headers_mut()
        .insert(http::header::ACCEPT_ENCODING, "br".parse().unwrap());
    ranged
        .headers_mut()
        .insert(RANGE, "bytes=0-2".parse().unwrap());
    let response = serve_request(&service, &ranged, "/app.js").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[CONTENT_RANGE], "bytes 0-2/6");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "BRO"
    );

    let plain = serve_request(&service, &request(Method::GET, "/app.js"), "/app.js").await;
    assert!(!plain.headers().contains_key(CONTENT_ENCODING));
    assert_eq!(
        plain.into_body().collect().await.unwrap().to_bytes(),
        "ORIGINAL"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn inside_root_symlink_policy_allows_only_targets_beneath_root() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("inside.txt"), b"inside").unwrap();
    std::fs::write(outside.path().join("outside.txt"), b"outside").unwrap();
    symlink(
        tmp.path().join("inside.txt"),
        tmp.path().join("inside-link.txt"),
    )
    .unwrap();
    symlink(
        outside.path().join("outside.txt"),
        tmp.path().join("outside-link.txt"),
    )
    .unwrap();
    let mut configured = Service {
        id: "links".into(),
        name: "Links".into(),
        document_root: tmp.path().to_path_buf(),
        symlink_policy: SymlinkPolicy::InsideRoot,
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();

    let inside = serve_request(
        &service,
        &request(Method::GET, "/inside-link.txt"),
        "/inside-link.txt",
    )
    .await;
    assert_eq!(inside.status(), StatusCode::OK);
    assert_eq!(
        inside.into_body().collect().await.unwrap().to_bytes(),
        "inside"
    );

    let outside = serve_request(
        &service,
        &request(Method::GET, "/outside-link.txt"),
        "/outside-link.txt",
    )
    .await;
    assert_eq!(outside.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn empty_index_can_go_directly_to_directory_listing() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("file.txt"), b"x").unwrap();
    let mut configured = Service {
        id: "listing-only".into(),
        name: "Listing only".into(),
        document_root: tmp.path().to_path_buf(),
        index: Vec::new(),
        directory_listing: true,
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.contains("file.txt"));
    assert!(body.contains("DIRECTORY LISTING"));
    assert!(body.contains(&format!("RustProxy <b>{}</b>", env!("CARGO_PKG_VERSION"))));
}

#[tokio::test]
async fn listing_omits_software_name_and_version_when_server_header_is_hidden() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("file.txt"), b"x").unwrap();
    let service = Service {
        id: "hidden-listing".into(),
        name: "Hidden listing".into(),
        document_root: tmp.path().to_path_buf(),
        index: Vec::new(),
        directory_listing: true,
        ..Default::default()
    }
    .compile()
    .unwrap();
    let response = serve(
        &service,
        Method::GET,
        HeaderMap::new(),
        "/".parse().unwrap(),
        "/",
        Body::empty(),
        RequestContext {
            client_ip: "127.0.0.1".parse().unwrap(),
            client_port: None,
            server_name: "example.test".into(),
            server_port: 80,
            tls: false,
            version: Version::HTTP_11,
            authenticated_user: None,
            hide_server: true,
        },
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.contains("file.txt"));
    assert!(body.contains("<title>Index of /</title>"));
    assert!(!body.to_ascii_lowercase().contains("rustproxy"));
    assert!(!body.contains(env!("CARGO_PKG_VERSION")));
}

#[tokio::test]
async fn traversal_and_symlink_escape_are_not_served() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("ok.txt"), b"ok").unwrap();
    let service = service(tmp.path(), false);
    assert_eq!(
        serve_request(&service, &request(Method::GET, "/../secret"), "/../secret")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = TempDir::new().unwrap();
        std::fs::write(outside.path().join("secret.txt"), b"secret").unwrap();
        symlink(
            outside.path().join("secret.txt"),
            tmp.path().join("escape.txt"),
        )
        .unwrap();
        let response = serve_request(
            &service,
            &request(Method::GET, "/escape.txt"),
            "/escape.txt",
        )
        .await;
        assert_ne!(response.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn static_streaming_keeps_large_payloads_intact_in_bounded_frames() {
    let tmp = TempDir::new().unwrap();
    let service = service(tmp.path(), false);
    let mut accounted = 0u64;
    for length in [
        0usize,
        1,
        1040,
        16 * 1024 + 3,
        64 * 1024,
        64 * 1024 + 1,
        1024 * 1024,
    ] {
        let expected: Vec<u8> = (0..length).map(|index| (index % 251) as u8).collect();
        std::fs::write(tmp.path().join("asset.bin"), &expected).unwrap();
        let response =
            serve_request(&service, &request(Method::GET, "/asset.bin"), "/asset.bin").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_LENGTH], length.to_string());
        let mut body = response.into_body();
        let mut received = Vec::new();
        let mut frames = 0usize;
        while let Some(frame) = body.frame().await {
            let data = frame.unwrap().into_data().unwrap();
            assert!(
                data.len() <= 64 * 1024,
                "static frame exceeded the memory bound"
            );
            received.extend_from_slice(&data);
            frames += 1;
        }
        assert_eq!(received, expected);
        if length >= 64 * 1024 {
            assert!(frames < length.div_ceil(4 * 1024));
        }
        accounted += length as u64;
        assert_eq!(service.web_metrics.view()["response_bytes"], accounted);
    }
}

#[tokio::test]
async fn large_static_ranges_keep_offsets_validators_and_head_semantics() {
    let tmp = TempDir::new().unwrap();
    let expected: Vec<u8> = (0..256 * 1024 + 31)
        .map(|index| (index % 251) as u8)
        .collect();
    std::fs::write(tmp.path().join("asset.bin"), &expected).unwrap();
    let service = service(tmp.path(), false);
    let initial = serve_request(&service, &request(Method::HEAD, "/asset.bin"), "/asset.bin").await;
    let etag = initial.headers()[ETAG].clone();
    assert!(initial
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
    for (range, start, end) in [
        ("bytes=0-0", 0, 1),
        ("bytes=65530-131089", 65530, 131090),
        ("bytes=-65543", expected.len() - 65543, expected.len()),
        ("bytes=131065-", 131065, expected.len()),
    ] {
        for method in [Method::GET, Method::HEAD] {
            let mut requested = request(method.clone(), "/asset.bin");
            requested
                .headers_mut()
                .insert(RANGE, range.parse().unwrap());
            requested.headers_mut().insert(IF_RANGE, etag.clone());
            let response = serve_request(&service, &requested, "/asset.bin").await;
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(
                response.headers()[CONTENT_LENGTH],
                (end - start).to_string()
            );
            assert_eq!(
                response.headers()[CONTENT_RANGE],
                format!("bytes {start}-{}/{}", end - 1, expected.len())
            );
            assert_eq!(response.headers()[ETAG], etag);
            let data = response.into_body().collect().await.unwrap().to_bytes();
            if method == Method::HEAD {
                assert!(data.is_empty());
            } else {
                assert_eq!(&data[..], &expected[start..end]);
            }
        }
    }
    let mut changed = request(Method::GET, "/asset.bin");
    changed
        .headers_mut()
        .insert(RANGE, "bytes=65530-131089".parse().unwrap());
    changed
        .headers_mut()
        .insert(IF_RANGE, "\"changed\"".parse().unwrap());
    let response = serve_request(&service, &changed, "/asset.bin").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        expected
    );

    let mut conditional = request(Method::GET, "/asset.bin");
    conditional
        .headers_mut()
        .insert(RANGE, "bytes=65530-131089".parse().unwrap());
    conditional.headers_mut().insert(IF_NONE_MATCH, etag);
    let response = serve_request(&service, &conditional, "/asset.bin").await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());

    let mut invalid = request(Method::GET, "/asset.bin");
    invalid
        .headers_mut()
        .insert(RANGE, "bytes=999999-".parse().unwrap());
    let response = serve_request(&service, &invalid, "/asset.bin").await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        response.headers()[CONTENT_RANGE],
        format!("bytes */{}", expected.len())
    );
    assert!(response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
}

#[tokio::test]
async fn large_precompressed_and_multipart_representations_remain_exact() {
    use std::io::Write;

    let tmp = TempDir::new().unwrap();
    let plain: Vec<u8> = (0..512 * 1024)
        .map(|index| b'a' + (index % 26) as u8)
        .collect();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    encoder.write_all(&plain).unwrap();
    let compressed = encoder.finish().unwrap();
    std::fs::write(tmp.path().join("asset.css"), &plain).unwrap();
    std::fs::write(tmp.path().join("asset.css.gz"), &compressed).unwrap();
    let service = Service {
        id: "large-compressed".into(),
        name: "Large compressed".into(),
        document_root: tmp.path().to_path_buf(),
        precompressed: Precompressed {
            enabled: true,
            brotli: false,
            gzip: true,
        },
        ..Default::default()
    }
    .compile()
    .unwrap();

    let mut requested = request(Method::GET, "/asset.css");
    requested
        .headers_mut()
        .insert(http::header::ACCEPT_ENCODING, "gzip".parse().unwrap());
    let response = serve_request(&service, &requested, "/asset.css").await;
    assert_eq!(response.headers()[CONTENT_ENCODING], "gzip");
    assert_eq!(response.headers()[CONTENT_TYPE], "text/css; charset=utf-8");
    assert_eq!(response.headers()[VARY], "Accept-Encoding");
    assert_eq!(
        response.headers()[CONTENT_LENGTH],
        compressed.len().to_string()
    );
    let etag = response.headers()[ETAG].clone();
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        compressed
    );

    *requested.method_mut() = Method::HEAD;
    let response = serve_request(&service, &requested, "/asset.css").await;
    assert_eq!(response.headers()[CONTENT_ENCODING], "gzip");
    assert_eq!(
        response.headers()[CONTENT_LENGTH],
        compressed.len().to_string()
    );
    assert!(response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());

    *requested.method_mut() = Method::GET;
    requested.headers_mut().insert(IF_NONE_MATCH, etag);
    let response = serve_request(&service, &requested, "/asset.css").await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers()[CONTENT_ENCODING], "gzip");
    assert!(response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
    requested.headers_mut().remove(IF_NONE_MATCH);

    requested
        .headers_mut()
        .insert(RANGE, "bytes=65530-131089".parse().unwrap());
    let response = serve_request(&service, &requested, "/asset.css").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[CONTENT_ENCODING], "gzip");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        compressed[65530..131090]
    );

    requested
        .headers_mut()
        .insert(RANGE, "bytes=65520-131124,262100-458800".parse().unwrap());
    let response = serve_request(&service, &requested, "/asset.css").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert!(!response.headers().contains_key(CONTENT_ENCODING));
    let content_type = response.headers()[CONTENT_TYPE].to_str().unwrap();
    let boundary = content_type
        .strip_prefix("multipart/byteranges; boundary=")
        .unwrap();
    let mut expected = Vec::new();
    for (start, end) in [(65520, 131124), (262100, 458800)] {
        write!(&mut expected, "--{boundary}\r\nContent-Type: text/css; charset=utf-8\r\nContent-Range: bytes {start}-{end}/{}\r\n\r\n", plain.len()).unwrap();
        expected.extend_from_slice(&plain[start..=end]);
        expected.extend_from_slice(b"\r\n");
    }
    write!(&mut expected, "--{boundary}--\r\n").unwrap();
    assert_eq!(
        response.headers()[CONTENT_LENGTH],
        expected.len().to_string()
    );
    let multipart_length = expected.len();
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        expected
    );

    *requested.method_mut() = Method::HEAD;
    let response = serve_request(&service, &requested, "/asset.css").await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert!(!response.headers().contains_key(CONTENT_ENCODING));
    assert_eq!(
        response.headers()[CONTENT_LENGTH],
        multipart_length.to_string()
    );
    assert!(response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
}

#[cfg(unix)]
#[test]
fn filesystem_context_owns_root_and_preserves_independent_directory_offsets() {
    use std::io::Read;

    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("nested")).unwrap();
    std::fs::write(tmp.path().join("top.txt"), b"top").unwrap();
    std::fs::write(tmp.path().join("nested/file.txt"), b"nested").unwrap();
    let service = service(tmp.path(), true);
    let root = filesystem::FilesystemRoot::for_service(&service);
    drop(service);
    for _ in 0..3 {
        let components = filesystem::path_components("/nested/file.txt").unwrap();
        let mut opened = filesystem::secure_open_sync(&root, &components).unwrap();
        let mut contents = String::new();
        opened.file.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "nested");
        let entries = filesystem::list_directory_sync(&root, &[]).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["nested", "top.txt"]
        );
        let entries = filesystem::list_directory_sync(&root, &["nested".into()]).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "file.txt");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn filesystem_context_keeps_symlink_policy_on_intermediate_components() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("safe")).unwrap();
    std::fs::write(tmp.path().join("safe/asset.txt"), b"safe").unwrap();
    std::fs::write(outside.path().join("asset.txt"), b"secret").unwrap();
    symlink(tmp.path().join("safe"), tmp.path().join("inside-link")).unwrap();
    symlink(outside.path(), tmp.path().join("outside-link")).unwrap();
    for policy in [SymlinkPolicy::Deny, SymlinkPolicy::InsideRoot] {
        let service = Service {
            id: "links".into(),
            name: "Links".into(),
            document_root: tmp.path().to_path_buf(),
            directory_listing: true,
            symlink_policy: policy,
            ..Default::default()
        }
        .compile()
        .unwrap();
        let response = serve_request(
            &service,
            &request(Method::GET, "/inside-link/asset.txt"),
            "/inside-link/asset.txt",
        )
        .await;
        if policy == SymlinkPolicy::InsideRoot {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.into_body().collect().await.unwrap().to_bytes(),
                "safe"
            );
        } else {
            assert_ne!(response.status(), StatusCode::OK);
        }
        let response = serve_request(
            &service,
            &request(Method::GET, "/outside-link/asset.txt"),
            "/outside-link/asset.txt",
        )
        .await;
        assert_ne!(response.status(), StatusCode::OK);
        assert!(!response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .windows(6)
            .any(|part| part == b"secret"));
        for _ in 0..3 {
            let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let listing = std::str::from_utf8(&body).unwrap();
            assert!(listing.contains("safe/"));
            assert!(!listing.contains("outside-link"));
            assert_eq!(
                listing.contains("inside-link"),
                policy == SymlinkPolicy::InsideRoot
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn borrowed_root_descriptor_stays_anchored_after_root_path_replacement() {
    let tmp = TempDir::new().unwrap();
    let configured_root = tmp.path().join("site");
    std::fs::create_dir_all(configured_root.join("nested")).unwrap();
    std::fs::write(configured_root.join("nested/asset.txt"), b"original").unwrap();
    let service = service(&configured_root, false);
    std::fs::rename(&configured_root, tmp.path().join("moved-site")).unwrap();
    std::fs::create_dir_all(configured_root.join("nested")).unwrap();
    std::fs::write(
        configured_root.join("nested/asset.txt"),
        b"replacement-secret",
    )
    .unwrap();
    for _ in 0..3 {
        let response = serve_request(
            &service,
            &request(Method::GET, "/nested/asset.txt"),
            "/nested/asset.txt",
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            "original"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelled_static_and_multipart_bodies_release_files_and_count_only_emitted_bytes() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("asset.bin");
    std::fs::write(&path, vec![b'x'; 1024 * 1024]).unwrap();
    let service = service(tmp.path(), false);
    let unpolled = serve_request(&service, &request(Method::GET, "/asset.bin"), "/asset.bin").await;
    drop(unpolled);
    wait_for_file_descriptors_to_close(&path).await;
    assert_eq!(service.web_metrics.view()["response_bytes"], 0);

    let mut accounted = 0u64;
    for range in [None, Some("bytes=0-400000,600000-1000000")] {
        let mut requested = request(Method::GET, "/asset.bin");
        if let Some(range) = range {
            requested
                .headers_mut()
                .insert(RANGE, range.parse().unwrap());
        }
        let mut body = serve_request(&service, &requested, "/asset.bin")
            .await
            .into_body();
        let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(!first.is_empty());
        assert!(first.len() <= 64 * 1024);
        accounted += first.len() as u64;
        assert_eq!(service.web_metrics.view()["response_bytes"], accounted);
        tokio::task::yield_now().await;
        assert_eq!(service.web_metrics.view()["response_bytes"], accounted);
        drop(body);
        wait_for_file_descriptors_to_close(&path).await;
        assert_eq!(service.web_metrics.view()["response_bytes"], accounted);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn sendfile_auto_without_tcp_bridge_preserves_full_head_range_and_validators() {
    let tmp = TempDir::new().unwrap();
    let original = vec![0x5au8; 128 * 1024 + 3];
    std::fs::write(tmp.path().join("large.bin"), &original).unwrap();
    let service = Service {
        id: "sendfile-fallback".into(),
        name: "Sendfile fallback".into(),
        document_root: tmp.path().to_path_buf(),
        sendfile: SendfileMode::Auto,
        ..Default::default()
    }
    .compile()
    .unwrap();

    let get = serve_request(&service, &request(Method::GET, "/large.bin"), "/large.bin").await;
    assert_eq!(get.status(), StatusCode::OK);
    assert_eq!(
        get.headers()[CONTENT_LENGTH].to_str().unwrap(),
        original.len().to_string()
    );
    let etag = get.headers()[ETAG].clone();
    assert_eq!(
        get.into_body().collect().await.unwrap().to_bytes().to_vec(),
        original
    );

    let head = serve_request(&service, &request(Method::HEAD, "/large.bin"), "/large.bin").await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(
        head.headers()[CONTENT_LENGTH].to_str().unwrap(),
        original.len().to_string()
    );
    assert!(head
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());

    let mut range = request(Method::GET, "/large.bin");
    range
        .headers_mut()
        .insert(RANGE, HeaderValue::from_static("bytes=100-199"));
    let ranged = serve_request(&service, &range, "/large.bin").await;
    assert_eq!(ranged.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        ranged.headers()[CONTENT_RANGE].to_str().unwrap(),
        format!("bytes 100-199/{}", original.len())
    );
    assert_eq!(
        ranged
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
        original[100..200]
    );

    let mut conditional = request(Method::GET, "/large.bin");
    conditional.headers_mut().insert(IF_NONE_MATCH, etag);
    let unchanged = serve_request(&service, &conditional, "/large.bin").await;
    assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
    assert!(unchanged
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .is_empty());
}

#[test]
fn sendfile_mode_is_backward_compatible_and_rejects_unknown_values() {
    assert_eq!(SendfileMode::default(), SendfileMode::Off);
    assert_eq!(
        serde_json::from_str::<SendfileMode>("\"auto\"").unwrap(),
        SendfileMode::Auto
    );
    assert_eq!(
        serde_json::from_str::<SendfileMode>("\"off\"").unwrap(),
        SendfileMode::Off
    );
    assert!(serde_json::from_str::<SendfileMode>("\"unsafe\"").is_err());
    let legacy = serde_json::json!({"id":"legacy", "name":"Legacy", "document_root":"/tmp"});
    assert_eq!(
        serde_json::from_value::<Service>(legacy).unwrap().sendfile,
        SendfileMode::Off
    );
}

#[tokio::test]
async fn missing_document_root_serves_404_and_recovers_when_recreated() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("site");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("index.html"), b"ok").unwrap();
    let service = service(&root, false);

    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);

    std::fs::remove_dir_all(&root).unwrap();
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("index.html"), b"back").unwrap();
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "back"
    );
}

#[test]
fn service_compiles_when_document_root_is_missing() {
    let tmp = TempDir::new().unwrap();
    let service = service(&tmp.path().join("gone"), false);
    assert!(service.htaccess_diagnostics().is_none());
}
