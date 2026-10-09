// Decode the actual FastCGI PARAMS records received by a mock PHP-FPM peer.
// This tests the Web Service dispatch and parameter generation together.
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
        let value = std::str::from_utf8(&bytes[name_len..name_len + value_len]).unwrap().to_owned();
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
        write_fcgi_record(&mut stream, FCGI_STDOUT,
            b"Status: 200 OK\r\nContent-Type: text/css\r\n\r\nPHP-STATIC-OK").await.unwrap();
        write_fcgi_record(&mut stream, FCGI_STDOUT, &[]).await.unwrap();
        write_fcgi_record(&mut stream, FCGI_END_REQUEST, &[0u8; 8]).await.unwrap();
        stream.flush().await.unwrap();
    });
    (address, rx)
}

#[tokio::test]
async fn roundcube_static_php_path_info_runs_before_front_controller_try_files() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("static.php"), b"<?php // static asset handler").unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php // front controller").unwrap();
    // This is the Roundcube v1.7 URL layout; /static.php/skins/... is
    // virtual PATH_INFO, not a readable directory on disk.
    let uri = "/static.php/skins/elastic/images/favicon.ico?s=1783249197";
    let (address, received) = fastcgi_fixture_record_params().await;
    let mut configured = Service {
        id: "roundcube".into(),
        name: "Roundcube".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec!["index.php".into()],
        try_files: vec!["$uri".into(), "$uri/".into(), "/index.php?$query_string".into()],
        php: Php {
            enabled: true,
            path_info: true,
            endpoint: format!("tcp:{address}"),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, uri),
        "/static.php/skins/elastic/images/favicon.ico").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/css");
    assert_eq!(response.into_body().collect().await.unwrap().to_bytes(), "PHP-STATIC-OK");
    let params = received.await.unwrap();
    assert_eq!(params["SCRIPT_FILENAME"].as_str(), tmp.path().join("static.php").to_string_lossy().as_ref());
    assert_eq!(params["SCRIPT_NAME"], "/static.php");
    assert_eq!(params["PATH_INFO"], "/skins/elastic/images/favicon.ico");
    assert_eq!(params["QUERY_STRING"], "s=1783249197");
    assert_eq!(params["REQUEST_URI"], uri);
}

#[tokio::test]
async fn without_php_path_info_try_files_keeps_legacy_front_controller_fallback() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("static.php"), b"<?php // static asset handler").unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php // front controller").unwrap();
    let (address, received) = fastcgi_fixture_record_params().await;
    let mut configured = Service {
        id: "roundcube-no-path-info".into(),
        name: "Roundcube without PATH_INFO".into(),
        document_root: tmp.path().to_path_buf(),
        try_files: vec!["$uri".into(), "/index.php?$query_string".into()],
        php: Php {
            enabled: true,
            path_info: false,
            endpoint: format!("tcp:{address}"),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let uri = "/static.php/plugins/zipdownload/zipdownload.min.js?s=1783249197";
    let response = serve_request(&service, &request(Method::GET, uri),
        "/static.php/plugins/zipdownload/zipdownload.min.js").await;
    assert_eq!(response.status(), StatusCode::OK);
    let _ = response.into_body().collect().await.unwrap().to_bytes();
    let params = received.await.unwrap();
    assert_eq!(params["SCRIPT_FILENAME"].as_str(), tmp.path().join("index.php").to_string_lossy().as_ref());
    assert_eq!(params["SCRIPT_NAME"], "/index.php");
    assert!(!params.contains_key("PATH_INFO"));
}

