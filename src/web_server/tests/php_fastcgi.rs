use super::*;

#[tokio::test]
async fn fastcgi_stream_can_be_polled_repeatedly_after_eof() {
    let (tx, rx) = mpsc::channel(1);
    tx.send(Ok(Bytes::from_static(b"data"))).await.unwrap();
    drop(tx);
    let mut body = Box::pin(fastcgi_body_stream(rx));
    assert_eq!(
        body.next().await.unwrap().unwrap(),
        Bytes::from_static(b"data")
    );
    assert!(body.next().await.is_none());
    assert!(body.next().await.is_none());
}

#[tokio::test]
async fn php_fpm_gzip_response_finishes_after_fastcgi_eof() {
    use std::io::Read;

    let expected = b"FastCGI compressed response regression: 0123456789 0123456789 0123456789";
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'placeholder';").unwrap();
    let address = fastcgi_fixture(expected).await;
    let mut configured = Service {
        id: "php-compression-regression".into(),
        name: "PHP compression regression".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec!["index.php".into()],
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{address}"),
            connect_timeout_ms: 500,
            request_timeout_ms: 5_000,
            max_concurrent_requests: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);

    let mut accept = HeaderMap::new();
    accept.insert("accept-encoding", "gzip".parse().unwrap());
    let settings = crate::compression::Settings {
        gzip: true,
        br: false,
        zstd: false,
        deflate: false,
        min_bytes: 32,
    };
    let response = crate::compression::encode(response, &accept, &Method::GET, &settings).await;
    assert_eq!(response.headers()[CONTENT_ENCODING], "gzip");

    let compressed = response.into_body().collect().await.unwrap().to_bytes();
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(compressed.as_ref())
        .read_to_end(&mut decoded)
        .unwrap();
    assert_eq!(decoded.as_slice(), expected);
}

#[tokio::test]
async fn php_fpm_executes_index_and_try_files_front_controller_without_source_disclosure() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'SOURCE';").unwrap();
    let address = fastcgi_fixture(b"PHP-OK").await;
    let mut configured = Service {
        id: "php".into(),
        name: "PHP".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec!["index.php".into()],
        try_files: vec!["$uri".into(), "/index.php?$query_string".into()],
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
    let service = configured.compile().unwrap();
    let response = serve_body_request(
        &service,
        &request(Method::POST, "/missing?name=test"),
        "/missing",
        Body::from("payload"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-php-fpm"], "fixture");
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body, "PHP-OK");
    assert!(!std::str::from_utf8(&body).unwrap().contains("SOURCE"));
}

#[tokio::test]
async fn php_fpm_executes_configured_directory_index() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'INDEX-SOURCE';").unwrap();
    let address = fastcgi_fixture(b"PHP-INDEX").await;
    let mut configured = Service {
        id: "php-index".into(),
        name: "PHP index".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec!["index.php".into()],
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
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body, "PHP-INDEX");
    assert!(!String::from_utf8_lossy(&body).contains("INDEX-SOURCE"));
}

#[tokio::test]
async fn php_request_body_limit_returns_413_before_fastcgi_connect() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'secret';").unwrap();
    let mut configured = Service {
        id: "php-body-limit".into(),
        name: "PHP body limit".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9".into(),
            max_request_body_bytes: 5,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let mut req = request(Method::POST, "/index.php");
    req.headers_mut()
        .insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
    let response = serve_body_request(&service, &req, "/index.php", Body::from("0123456789")).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn php_fpm_failure_returns_gateway_error_instead_of_php_source() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"SECRET-PHP-SOURCE").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut configured = Service {
        id: "php-fail".into(),
        name: "PHP fail".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{address}"),
            connect_timeout_ms: 100,
            request_timeout_ms: 500,
            max_concurrent_requests: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert!(matches!(
        response.status(),
        StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT
    ));
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(!String::from_utf8_lossy(&body).contains("SECRET-PHP-SOURCE"));
}

#[tokio::test]
async fn php_source_extensions_are_not_served_without_php_fpm() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php echo 'secret';").unwrap();
    let service = service(tmp.path(), false);
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(!String::from_utf8_lossy(&body).contains("secret"));
}

#[test]
fn fastcgi_never_forwards_proxy_header_as_http_proxy() {
    let tmp = TempDir::new().unwrap();
    let mut configured = Service {
        id: "fastcgi-params".into(),
        name: "FastCGI params".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let php = service.php.as_ref().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        "proxy",
        HeaderValue::from_static("http://attacker.invalid:8080"),
    );
    headers.insert("user-agent", HeaderValue::from_static("security-test"));
    let uri: Uri = "/index.php?q=1".parse().unwrap();
    let encoded = fastcgi_params(
        &service,
        php,
        &Method::GET,
        &headers,
        &uri,
        "/index.php",
        None,
        Some("q=1"),
        &RequestContext {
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
    .unwrap();
    assert!(!encoded
        .windows(b"HTTP_PROXY".len())
        .any(|window| window == b"HTTP_PROXY"));
    assert!(encoded
        .windows(b"HTTP_USER_AGENT".len())
        .any(|window| window == b"HTTP_USER_AGENT"));
}

#[test]
fn php_custom_fastcgi_params_and_php_values_are_validated() {
    let tmp = TempDir::new().unwrap();
    let mut configured = Service {
        id: "php-custom".into(),
        name: "PHP custom".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            pass_authorization: false,
            custom_params: BTreeMap::from([("app_env".into(), "production".into())]),
            php_values: BTreeMap::from([("memory_limit".into(), "256M".into())]),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    assert!(configured.php.custom_params.contains_key("APP_ENV"));
    let service = configured.compile().unwrap();
    let php = service.php.as_ref().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("authorization", HeaderValue::from_static("Bearer secret"));
    let uri: Uri = "/index.php".parse().unwrap();
    let encoded = fastcgi_params(
        &service,
        php,
        &Method::GET,
        &headers,
        &uri,
        "/index.php",
        None,
        None,
        &RequestContext {
            client_ip: "127.0.0.1".parse().unwrap(),
            client_port: None,
            server_name: "example.test".into(),
            server_port: 443,
            tls: true,
            version: Version::HTTP_2,
            authenticated_user: None,
            hide_server: false,
        },
    )
    .unwrap();
    assert!(encoded
        .windows(b"APP_ENV".len())
        .any(|window| window == b"APP_ENV"));
    assert!(encoded
        .windows(b"production".len())
        .any(|window| window == b"production"));
    assert!(encoded
        .windows(b"PHP_VALUE".len())
        .any(|window| window == b"PHP_VALUE"));
    assert!(encoded
        .windows(b"memory_limit=256M".len())
        .any(|window| window == b"memory_limit=256M"));
    assert!(!encoded
        .windows(b"HTTP_AUTHORIZATION".len())
        .any(|window| window == b"HTTP_AUTHORIZATION"));
}

#[test]
fn fastcgi_path_info_keeps_script_filename_separate() {
    let tmp = TempDir::new().unwrap();
    let mut configured = Service {
        id: "php-path-info".into(),
        name: "PHP PATH_INFO".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            path_info: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    assert!(service.php.as_ref().unwrap().path_info);
    let uri: Uri = "/index.php/foo/bar?q=1".parse().unwrap();
    let encoded = fastcgi_params(
        &service,
        service.php.as_ref().unwrap(),
        &Method::GET,
        &HeaderMap::new(),
        &uri,
        "/index.php",
        Some("/foo/bar"),
        Some("q=1"),
        &RequestContext {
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
    .unwrap();
    assert!(encoded
        .windows(b"PATH_INFO".len())
        .any(|window| window == b"PATH_INFO"));
    assert!(encoded
        .windows(b"/foo/bar".len())
        .any(|window| window == b"/foo/bar"));
    assert!(encoded
        .windows(b"SCRIPT_FILENAME".len())
        .any(|window| window == b"SCRIPT_FILENAME"));
}

#[test]
fn php_custom_fastcgi_params_cannot_override_core_or_php_admin_values() {
    let tmp = TempDir::new().unwrap();
    for name in [
        "SCRIPT_FILENAME",
        "HTTP_HOST",
        "PHP_VALUE",
        "PHP_ADMIN_VALUE",
    ] {
        let mut configured = Service {
            id: "php-reserved".into(),
            name: "PHP reserved".into(),
            document_root: tmp.path().to_path_buf(),
            php: Php {
                custom_params: BTreeMap::from([(name.into(), "bad".into())]),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(configured
            .validate()
            .unwrap_err()
            .to_string()
            .contains("reserved name"));
    }
}

#[test]
fn php_custom_fastcgi_data_has_a_combined_bound() {
    let tmp = TempDir::new().unwrap();
    let custom_params = (0..17)
        .map(|index| (format!("APP_{index}"), "x".repeat(8192)))
        .collect();
    let mut configured = Service {
        id: "php-custom-bound".into(),
        name: "PHP custom bound".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            custom_params,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(configured
        .validate()
        .unwrap_err()
        .to_string()
        .contains("at most 128 KiB"));
}

#[test]
fn fastcgi_response_cannot_control_downstream_framing_or_hop_headers() {
    let (_, headers) = parse_cgi_headers(
        b"Content-Type: text/plain\r\nContent-Length: 999999\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\nTE: trailers\r\nTrailer: X-Test\r\nProxy-Authenticate: Basic realm=x\r\nProxy-Authorization: secret\r\nX-App: ok\r\n",
    )
    .unwrap();
    assert_eq!(headers.get("x-app").unwrap(), "ok");
    for name in [
        "content-length",
        "transfer-encoding",
        "connection",
        "te",
        "trailer",
        "proxy-authenticate",
        "proxy-authorization",
    ] {
        assert!(
            !headers.contains_key(name),
            "unexpected FastCGI framing header: {name}"
        );
    }
}

#[test]
fn fastcgi_response_rejects_informational_status_codes() {
    let error =
        parse_cgi_headers(b"Status: 101 Switching Protocols\r\nContent-Type: text/plain\r\n")
            .unwrap_err()
            .to_string();
    assert!(error.contains("unsupported informational/invalid status"));
}

#[test]
fn php_admin_values_are_operator_only_and_serialized() {
    let tmp = TempDir::new().unwrap();
    let mut configured = Service {
        id: "php-admin".into(),
        name: "PHP admin".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            php_admin_values: BTreeMap::from([(
                "open_basedir".into(),
                "/var/www/webmail/:/tmp/".into(),
            )]),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let encoded = fastcgi_params(
        &service,
        service.php.as_ref().unwrap(),
        &Method::GET,
        &HeaderMap::new(),
        &"/index.php".parse().unwrap(),
        "/index.php",
        None,
        None,
        &RequestContext {
            client_ip: "127.0.0.1".parse().unwrap(),
            client_port: None,
            server_name: "webmail.example.test".into(),
            server_port: 8589,
            tls: false,
            version: Version::HTTP_11,
            authenticated_user: None,
            hide_server: false,
        },
    )
    .unwrap();
    assert!(encoded
        .windows(b"PHP_ADMIN_VALUE".len())
        .any(|w| w == b"PHP_ADMIN_VALUE"));
    assert!(encoded
        .windows(b"open_basedir=/var/www/webmail/:/tmp/".len())
        .any(|w| w == b"open_basedir=/var/www/webmail/:/tmp/"));
    configured
        .php
        .php_values
        .insert("open_basedir".into(), "/".into());
    assert!(configured.validate().is_err());
    configured.php.php_values.clear();
    configured
        .php
        .php_admin_values
        .insert("unsafe".into(), "value\nother=1".into());
    assert!(configured.validate().is_err());
}

#[test]
fn fastcgi_always_sets_http_host_for_http2_http3_wordpress_requests() {
    let tmp = TempDir::new().unwrap();
    let mut configured = Service {
        id: "host-fallback".into(),
        name: "Host fallback".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let php = service.php.as_ref().unwrap();
    let uri: Uri = "/wp-admin/index.php".parse().unwrap();
    for version in [Version::HTTP_2, Version::HTTP_3] {
        let encoded = fastcgi_params(
            &service,
            php,
            &Method::GET,
            &HeaderMap::new(),
            &uri,
            "/wp-admin/index.php",
            None,
            None,
            &RequestContext {
                client_ip: "127.0.0.1".parse().unwrap(),
                client_port: Some(12345),
                server_name: "example.test".into(),
                server_port: 443,
                tls: true,
                version,
                authenticated_user: None,
                hide_server: false,
            },
        )
        .unwrap();
        assert!(encoded
            .windows(b"HTTP_HOST".len())
            .any(|w| w == b"HTTP_HOST"));
        assert!(encoded
            .windows(b"example.test".len())
            .any(|w| w == b"example.test"));
    }
}

#[test]
fn fastcgi_http_host_keeps_explicit_host_and_port() {
    let tmp = TempDir::new().unwrap();
    let mut configured = Service {
        id: "host-port".into(),
        name: "Host port".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            endpoint: "tcp:127.0.0.1:9000".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::HOST,
        HeaderValue::from_static("example.test:8443"),
    );
    let encoded = fastcgi_params(
        &service,
        service.php.as_ref().unwrap(),
        &Method::GET,
        &headers,
        &"/index.php".parse().unwrap(),
        "/index.php",
        None,
        None,
        &RequestContext {
            client_ip: "127.0.0.1".parse().unwrap(),
            client_port: None,
            server_name: "example.test".into(),
            server_port: 443,
            tls: true,
            version: Version::HTTP_11,
            authenticated_user: None,
            hide_server: false,
        },
    )
    .unwrap();
    assert!(encoded
        .windows(b"HTTP_HOST".len())
        .any(|w| w == b"HTTP_HOST"));
    assert!(encoded
        .windows(b"example.test:8443".len())
        .any(|w| w == b"example.test:8443"));
}

#[tokio::test]
async fn roundcube_static_php_path_info_runs_before_front_controller_try_files() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("static.php"),
        b"<?php // static asset handler",
    )
    .unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php // front controller").unwrap();
    let uri = "/static.php/skins/elastic/images/favicon.ico?s=1783249197";
    let (address, received) = fastcgi_fixture_record_params().await;
    let mut configured = Service {
        id: "roundcube".into(),
        name: "Roundcube".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec!["index.php".into()],
        try_files: vec![
            "$uri".into(),
            "$uri/".into(),
            "/index.php?$query_string".into(),
        ],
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
    let response = serve_request(
        &service,
        &request(Method::GET, uri),
        "/static.php/skins/elastic/images/favicon.ico",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/css");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "PHP-STATIC-OK"
    );
    let params = received.await.unwrap();
    assert_eq!(
        params["SCRIPT_FILENAME"].as_str(),
        tmp.path().join("static.php").to_string_lossy().as_ref()
    );
    assert_eq!(params["SCRIPT_NAME"], "/static.php");
    assert_eq!(params["PATH_INFO"], "/skins/elastic/images/favicon.ico");
    assert_eq!(params["QUERY_STRING"], "s=1783249197");
    assert_eq!(params["REQUEST_URI"], uri);
}

#[tokio::test]
async fn without_php_path_info_try_files_keeps_legacy_front_controller_fallback() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("static.php"),
        b"<?php // static asset handler",
    )
    .unwrap();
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
    let response = serve_request(
        &service,
        &request(Method::GET, uri),
        "/static.php/plugins/zipdownload/zipdownload.min.js",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let _ = response.into_body().collect().await.unwrap().to_bytes();
    let params = received.await.unwrap();
    assert_eq!(
        params["SCRIPT_FILENAME"].as_str(),
        tmp.path().join("index.php").to_string_lossy().as_ref()
    );
    assert_eq!(params["SCRIPT_NAME"], "/index.php");
    assert!(!params.contains_key("PATH_INFO"));
}

#[test]
fn fastcgi_handler_is_backward_compatible_and_prevents_php_as_cgi() {
    let legacy: Php = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
    assert_eq!(legacy.handler, FastCgiHandler::PhpFpm);
    assert_eq!(legacy.script_name_prefix, "");
    assert_eq!(
        serde_json::from_str::<FastCgiHandler>(r#""fcgiwrap""#).unwrap(),
        FastCgiHandler::Fcgiwrap
    );
    assert_eq!(
        serde_json::from_str::<FastCgiHandler>(r#""fastcgi""#).unwrap(),
        FastCgiHandler::Fastcgi
    );
    for handler in [FastCgiHandler::Fcgiwrap, FastCgiHandler::Fastcgi] {
        let mut unsafe_php = Php {
            enabled: true,
            handler,
            extensions: vec!["php".into()],
            ..Default::default()
        };
        assert!(unsafe_php.validate().is_err());
        let mut unsafe_ini = Php {
            enabled: true,
            handler,
            extensions: vec!["cgi".into()],
            php_values: BTreeMap::from([("memory_limit".into(), "128M".into())]),
            ..Default::default()
        };
        assert!(unsafe_ini.validate().is_err());
    }
    let mut bad_prefix = Php {
        enabled: true,
        handler: FastCgiHandler::Fcgiwrap,
        extensions: vec!["cgi".into()],
        script_name_prefix: "/app/../admin".into(),
        ..Default::default()
    };
    assert!(bad_prefix.validate().is_err());
}

#[tokio::test]
async fn generic_fcgiwrap_mount_passes_public_script_name_without_exposing_other_files() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("health.cgi"), b"#!/bin/sh\necho ok\n").unwrap();
    std::fs::write(
        tmp.path().join("configuration.txt"),
        b"private CGI settings",
    )
    .unwrap();
    let (address, received) = fastcgi_fixture_record_params().await;
    let mut config = Service {
        id: "cgi-app".into(),
        name: "CGI app".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            handler: FastCgiHandler::Fcgiwrap,
            extensions: vec!["cgi".into()],
            endpoint: format!("tcp:{address}"),
            path_info: true,
            script_name_prefix: "/app/cgi-bin".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    config.validate().unwrap();
    let service = config.compile().unwrap();
    let uri = "/app/cgi-bin/health.cgi/more?query=1";
    let response = serve_request(&service, &request(Method::GET, uri), "/health.cgi/more").await;
    assert_eq!(response.status(), StatusCode::OK);
    let params = received.await.unwrap();
    assert_eq!(
        params["SCRIPT_FILENAME"].as_str(),
        tmp.path().join("health.cgi").to_string_lossy().as_ref()
    );
    assert_eq!(params["SCRIPT_NAME"], "/app/cgi-bin/health.cgi");
    assert_eq!(params["PATH_INFO"], "/more");
    assert_eq!(params["REQUEST_URI"], uri);
    assert_eq!(params["QUERY_STRING"], "query=1");
    let forbidden = serve_request(
        &service,
        &request(Method::GET, "/app/cgi-bin/configuration.txt"),
        "/configuration.txt",
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn generic_fastcgi_responder_executes_only_configured_script_extensions() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("handler.fcgi"), b"script").unwrap();
    std::fs::write(tmp.path().join("public.txt"), b"public").unwrap();
    let (address, received) = fastcgi_fixture_record_params().await;
    let mut config = Service {
        id: "responder".into(),
        name: "FastCGI responder".into(),
        document_root: tmp.path().to_path_buf(),
        php: Php {
            enabled: true,
            handler: FastCgiHandler::Fastcgi,
            extensions: vec!["fcgi".into()],
            endpoint: format!("tcp:{address}"),
            ..Default::default()
        },
        ..Default::default()
    };
    config.validate().unwrap();
    let service = config.compile().unwrap();
    let executed = serve_request(
        &service,
        &request(Method::GET, "/handler.fcgi"),
        "/handler.fcgi",
    )
    .await;
    assert_eq!(executed.status(), StatusCode::OK);
    assert_eq!(received.await.unwrap()["SCRIPT_NAME"], "/handler.fcgi");
    let static_file = serve_request(
        &service,
        &request(Method::GET, "/public.txt"),
        "/public.txt",
    )
    .await;
    assert_eq!(static_file.status(), StatusCode::OK);
    assert_eq!(
        static_file.into_body().collect().await.unwrap().to_bytes(),
        "public"
    );
    let web = service.web_metrics.view();
    assert_eq!(web["fastcgi_requests"], 1);
    assert_eq!(web["php_requests"], 0);
    assert_eq!(web["static_requests"], 1);
    assert_eq!(service.php.as_ref().unwrap().metrics.view()["requests"], 1);
}

#[tokio::test]
async fn fastcgi_buffered_exchange_keeps_many_records_stderr_and_body_intact() {
    const FCGI_STDERR: u8 = 7;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upload: Vec<u8> = (0..200_000u32).map(|value| (value % 251) as u8).collect();
    let expected_upload = upload.clone();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (params, stdin) = read_fastcgi_request(&mut stream).await;
        let _ = seen_tx.send((decode_fastcgi_params(&params), stdin));
        let mut burst = Vec::new();
        for record in [
            &b"Status: 200 OK\r\nContent-"[..],
            &b"Type: text/plain\r\n\r\nA"[..],
        ] {
            burst.extend_from_slice(&fcgi_record_bytes(FCGI_STDOUT, record));
        }
        burst.extend_from_slice(&fcgi_record_bytes(FCGI_STDERR, b"notice"));
        for index in 0..3000u32 {
            burst.extend_from_slice(&fcgi_record_bytes(
                FCGI_STDOUT,
                format!("{index:05}|").as_bytes(),
            ));
        }
        burst.extend_from_slice(&fcgi_record_bytes(FCGI_STDOUT, &[]));
        burst.extend_from_slice(&fcgi_record_bytes(FCGI_END_REQUEST, &[0u8; 8]));
        stream.write_all(&burst).await.unwrap();
        stream.flush().await.unwrap();
    });
    let tmp = TempDir::new().unwrap();
    let service = php_fixture_service(tmp.path(), address);
    let mut post = request(Method::POST, "/index.php?x=1");
    post.headers_mut()
        .insert(CONTENT_LENGTH, upload.len().to_string().parse().unwrap());
    let response = serve_body_request(&service, &post, "/index.php", Body::from(upload)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/plain");
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let mut expected = b"A".to_vec();
    for index in 0..3000u32 {
        expected.extend_from_slice(format!("{index:05}|").as_bytes());
    }
    assert_eq!(body.as_ref(), expected.as_slice());
    let (params, stdin) = seen_rx.await.unwrap();
    assert_eq!(params["REQUEST_METHOD"], "POST");
    assert_eq!(params["QUERY_STRING"], "x=1");
    assert_eq!(stdin, expected_upload);
}

#[tokio::test]
async fn fastcgi_streamed_output_is_not_held_back_for_coalescing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_fastcgi_request(&mut stream).await;
        write_fcgi_record(
            &mut stream,
            FCGI_STDOUT,
            b"Content-Type: text/plain\r\n\r\nfirst",
        )
        .await
        .unwrap();
        stream.flush().await.unwrap();
        release_rx.await.unwrap();
        write_fcgi_record(&mut stream, FCGI_STDOUT, b"-second")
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
    let tmp = TempDir::new().unwrap();
    let service = php_fixture_service(tmp.path(), address);
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let first = tokio::time::timeout(Duration::from_secs(2), body.frame())
        .await
        .expect("first chunk must be delivered before more output exists")
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    assert_eq!(first.as_ref(), b"first");
    release_tx.send(()).unwrap();
    let rest = body.collect().await.unwrap().to_bytes();
    assert_eq!(rest.as_ref(), b"-second");
}

#[tokio::test]
async fn fastcgi_truncated_stream_delivers_received_bytes_then_errors() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_fastcgi_request(&mut stream).await;
        let mut burst = fcgi_record_bytes(FCGI_STDOUT, b"Content-Type: text/plain\r\n\r\nkept");
        burst.extend_from_slice(&fcgi_record_bytes(FCGI_STDOUT, b"-also"));
        stream.write_all(&burst).await.unwrap();
        stream.write_all(&[1, FCGI_STDOUT, 0]).await.unwrap();
        stream.flush().await.unwrap();
    });
    let tmp = TempDir::new().unwrap();
    let service = php_fixture_service(tmp.path(), address);
    let response = serve_request(&service, &request(Method::GET, "/index.php"), "/index.php").await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let mut received = Vec::new();
    let mut failed = false;
    while let Some(frame) = body.frame().await {
        match frame {
            Ok(frame) => received.extend_from_slice(&frame.into_data().unwrap()),
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    assert_eq!(received, b"kept-also");
    assert!(
        failed,
        "a truncated FastCGI stream must not look like a complete body"
    );
}
