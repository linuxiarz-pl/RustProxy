use super::*;

#[tokio::test]
async fn htaccess_wordpress_style_front_controller_and_protected_files_work() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.html"), b"front-controller").unwrap();
    std::fs::write(tmp.path().join("existing.txt"), b"existing").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        br#"<IfModule mod_rewrite.c>
RewriteEngine On
RewriteCond %{REQUEST_FILENAME} !-f
RewriteCond %{REQUEST_FILENAME} !-d
RewriteRule . /index.html [L]
</IfModule>
"#,
    )
    .unwrap();
    let mut configured = Service {
        id: "htaccess-rewrite".into(),
        name: "htaccess rewrite".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();

    let rewritten = serve_request(&service, &request(Method::GET, "/missing"), "/missing").await;
    assert_eq!(rewritten.status(), StatusCode::OK);
    assert_eq!(
        rewritten.into_body().collect().await.unwrap().to_bytes(),
        "front-controller"
    );

    let existing = serve_request(
        &service,
        &request(Method::GET, "/existing.txt"),
        "/existing.txt",
    )
    .await;
    assert_eq!(existing.status(), StatusCode::OK);
    assert_eq!(
        existing.into_body().collect().await.unwrap().to_bytes(),
        "existing"
    );

    let protected =
        serve_request(&service, &request(Method::GET, "/.htaccess"), "/.htaccess").await;
    assert_eq!(protected.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn htaccess_directory_index_mime_headers_expires_and_nested_scope_work() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("docs")).unwrap();
    std::fs::write(tmp.path().join("docs/home.foo"), b"nested").unwrap();
    std::fs::write(
        tmp.path().join("docs/.htaccess"),
        br#"DirectoryIndex home.foo
Options -Indexes
AddType text/x-foo .foo
Header always set X-Htaccess yes
ExpiresActive On
ExpiresByType text/x-foo "access plus 1 hour"
"#,
    )
    .unwrap();
    let mut configured = Service {
        id: "htaccess-nested".into(),
        name: "htaccess nested".into(),
        document_root: tmp.path().to_path_buf(),
        index: vec!["index.html".into()],
        directory_listing: true,
        htaccess: htaccess::Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/docs/"), "/docs/").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/x-foo");
    assert_eq!(response.headers()["x-htaccess"], "yes");
    assert_eq!(response.headers()[CACHE_CONTROL], "public, max-age=3600");
    assert!(response.headers().contains_key(http::header::EXPIRES));
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "nested"
    );
}

#[test]
fn htaccess_php_addhandler_requires_php_fpm() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.phtml"), b"secret").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        b"AddHandler application/x-httpd-php .phtml\n",
    )
    .unwrap();
    let mut configured = Service {
        id: "htaccess-handler".into(),
        name: "htaccess handler".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    assert!(configured
        .compile()
        .unwrap_err()
        .to_string()
        .contains("requires PHP-FPM"));
}

#[test]
fn htaccess_security_sensitive_unsupported_directives_fail_closed() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"secret").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        br#"<FilesMatch "\.php$">
SetHandler application/x-httpd-php
</FilesMatch>
"#,
    )
    .unwrap();
    let mut configured = Service {
        id: "htaccess-filesmatch".into(),
        name: "htaccess filesmatch".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: false,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let error = configured.compile().unwrap_err().to_string();
    assert!(error.contains("Files/FilesMatch"));
}

#[tokio::test]
async fn htaccess_legacy_deny_from_all_is_enforced_even_in_non_strict_mode() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("private")).unwrap();
    std::fs::write(tmp.path().join("index.html"), b"public").unwrap();
    std::fs::write(tmp.path().join("private/secret.txt"), b"secret").unwrap();
    std::fs::write(
        tmp.path().join("private/.htaccess"),
        b"Order allow,deny\nDeny from all\nErrorDocument 403 /denied.html\nOptions +FollowSymLinks\n",
    ).unwrap();
    let mut configured = Service {
        id: "htaccess-deny-all".into(),
        name: "htaccess deny all".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: false,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    assert_eq!(service.htaccess.as_ref().unwrap().warnings.len(), 1);
    assert_eq!(
        serve_request(
            &service,
            &request(Method::GET, "/index.html"),
            "/index.html"
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        serve_request(
            &service,
            &request(Method::GET, "/private/secret.txt"),
            "/private/secret.txt"
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn htaccess_legacy_order_and_ip_rules_follow_apache_22_precedence() {
    let tmp = TempDir::new().unwrap();
    let ht = tmp.path().join(".htaccess");
    let config = htaccess::Config {
        enabled: true,
        strict: true,
        ..Default::default()
    };

    std::fs::write(
        &ht,
        b"Order deny,allow\nDeny from all\nAllow from 192.0.2.0/24\n",
    )
    .unwrap();
    let compiled = htaccess::compile(tmp.path(), &config).unwrap().unwrap();
    assert!(htaccess::denied(
        Some(&compiled),
        "/index.html",
        "198.51.100.1".parse().unwrap()
    ));
    assert!(!htaccess::denied(
        Some(&compiled),
        "/index.html",
        "192.0.2.42".parse().unwrap()
    ));

    std::fs::write(
        &ht,
        b"Order allow,deny\nAllow from 192.0.2.0/24\nDeny from 192.0.2.42\n",
    )
    .unwrap();
    let compiled = htaccess::compile(tmp.path(), &config).unwrap().unwrap();
    assert!(!htaccess::denied(
        Some(&compiled),
        "/index.html",
        "192.0.2.41".parse().unwrap()
    ));
    assert!(htaccess::denied(
        Some(&compiled),
        "/index.html",
        "192.0.2.42".parse().unwrap()
    ));
    assert!(htaccess::denied(
        Some(&compiled),
        "/index.html",
        "198.51.100.1".parse().unwrap()
    ));

    std::fs::write(
        &ht,
        b"Order allow,deny\nAllow from 2001:db8::/32\nDeny from 2001:db8::bad\n",
    )
    .unwrap();
    let compiled = htaccess::compile(tmp.path(), &config).unwrap().unwrap();
    assert!(!htaccess::denied(
        Some(&compiled),
        "/index.html",
        "2001:db8::1".parse().unwrap()
    ));
    assert!(htaccess::denied(
        Some(&compiled),
        "/index.html",
        "2001:db8::bad".parse().unwrap()
    ));
}

#[test]
fn htaccess_legacy_unsupported_hostnames_fail_closed_with_strict_disabled() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        b"Deny from protected.example\n",
    )
    .unwrap();
    let config = htaccess::Config {
        enabled: true,
        strict: false,
        ..Default::default()
    };
    let error = htaccess::compile(tmp.path(), &config)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("only all, IP and CIDR are supported"),
        "{error}"
    );
}

#[test]
fn htaccess_strict_mode_rejects_unsupported_directives() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.html"), b"ok").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        b"SetEnvIf Request_URI ^/legacy legacy=1\n",
    )
    .unwrap();
    let mut configured = Service {
        id: "htaccess-strict".into(),
        name: "htaccess strict".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    assert!(configured
        .compile()
        .unwrap_err()
        .to_string()
        .contains("SetEnvIf"));
}

#[cfg(unix)]
#[test]
fn htaccess_configuration_file_cannot_be_a_symlink() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("outside.conf"), b"RewriteEngine On\n").unwrap();
    symlink(
        outside.path().join("outside.conf"),
        tmp.path().join(".htaccess"),
    )
    .unwrap();
    let mut configured = Service {
        id: "htaccess-symlink".into(),
        name: "htaccess symlink".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let error = configured.compile().unwrap_err().to_string();
    assert!(error.contains("must not be a symlink"));
}

#[tokio::test]
async fn htaccess_filesmatch_enforces_denial_including_directory_index() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.html"), b"index").unwrap();
    std::fs::write(tmp.path().join("secret.env"), b"secret").unwrap();
    std::fs::write(tmp.path().join("public.txt"), b"public").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        r#"
<FilesMatch "^secret\.env$">
Require all denied
</FilesMatch>
<Files "index.html">
Deny from all
</Files>
"#,
    )
    .unwrap();
    let mut config = Service {
        id: "files-rule".into(),
        name: "Files rule".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    config.validate().unwrap();
    let service = config.compile().unwrap();
    for path in ["/secret.env", "/", "/index.html"] {
        let response = serve_request(&service, &request(Method::GET, path), path).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
    }
    let good = serve_request(
        &service,
        &request(Method::GET, "/public.txt"),
        "/public.txt",
    )
    .await;
    assert_eq!(good.status(), StatusCode::OK);
}

#[tokio::test]
async fn htaccess_redirect_and_redirectmatch_are_applied_without_rewriteengine() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        r#"
Redirect permanent /old /new
RedirectMatch 302 ^/old-files/(.*)$ /archive/$1
ErrorDocument 404 /error.html
"#,
    )
    .unwrap();
    let mut config = Service {
        id: "redirects".into(),
        name: "Redirects".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: false,
            ..Default::default()
        },
        ..Default::default()
    };
    config.validate().unwrap();
    let service = config.compile().unwrap();
    let (_, warnings) = service.htaccess_diagnostics().unwrap();
    assert!(
        warnings.is_empty(),
        "local ErrorDocument is supported: {warnings:?}"
    );
    let redirect = serve_request(
        &service,
        &request(Method::GET, "/old/docs?a=1"),
        "/old/docs",
    )
    .await;
    assert_eq!(redirect.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(redirect.headers()[LOCATION], "/new/docs?a=1");
    let regex = serve_request(
        &service,
        &request(Method::GET, "/old-files/file.txt"),
        "/old-files/file.txt",
    )
    .await;
    assert_eq!(regex.status(), StatusCode::FOUND);
    assert_eq!(regex.headers()[LOCATION], "/archive/file.txt");
}

#[tokio::test]
async fn htaccess_status_only_redirects_do_not_require_location_headers() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        r#"
RedirectMatch 404 ^/missing/
Redirect gone /removed
Redirect 302 /old /new
"#,
    )
    .unwrap();
    let config = Service {
        id: "status-only".into(),
        name: "Status only".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let service = config.compile().unwrap();
    let not_found = serve_request(
        &service,
        &request(Method::GET, "/missing/secret"),
        "/missing/secret",
    )
    .await;
    assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
    assert!(!not_found.headers().contains_key(LOCATION));
    let gone = serve_request(
        &service,
        &request(Method::GET, "/removed/file"),
        "/removed/file",
    )
    .await;
    assert_eq!(gone.status(), StatusCode::GONE);
    assert!(!gone.headers().contains_key(LOCATION));
    let redirect = serve_request(&service, &request(Method::GET, "/old"), "/old").await;
    assert_eq!(redirect.status(), StatusCode::FOUND);
    assert_eq!(redirect.headers()[LOCATION], "/new");
}

#[test]
fn htaccess_popular_php_front_controller_file_compiles_without_strict_compatibility() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        r#"
# Typical monitoring/PHP installation, without application-specific rules in RustProxy.
Options FollowSymlinks Multiviews
ErrorDocument 404 /error.php?404
RedirectMatch 404 /\.
RewriteEngine On
RewriteBase /
RewriteRule ^\..*$ - [F,L]
RewriteCond %{REQUEST_FILENAME} !^favicon\.ico
RewriteCond %{REQUEST_FILENAME} !-f
RewriteCond %{REQUEST_FILENAME} !-d
RewriteCond %{REQUEST_URI} !\.(js|ico|txt|gif|jpg|png|css|php)
RewriteCond %{REQUEST_URI} !^api/
RewriteCond %{REQUEST_URI} !^rrd/
RewriteCond %{REQUEST_URI} !=/server-status
RewriteRule ^(.*)$ index.php/$1/
AcceptPathInfo On
"#,
    )
    .unwrap();
    let config = Service {
        id: "monitoring-app".into(),
        name: "Monitoring app".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let service = config.compile().unwrap();
    let (_, warnings) = service.htaccess_diagnostics().unwrap();
    assert_eq!(
        warnings.len(),
        3,
        "expected unsupported Options and missing PHP handler: {warnings:?}"
    );
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| warning.contains("Options"))
            .count(),
        2
    );
    assert!(warnings
        .iter()
        .any(|warning| warning.contains("FastCGI handling for .php is disabled")));
    assert!(!warnings
        .iter()
        .any(|warning| warning.contains("RedirectMatch")));
}

#[tokio::test]
async fn htaccess_observium_style_front_controller_executes_php_path_info_without_global_switch() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php // index").unwrap();
    std::fs::write(tmp.path().join("error.php"), b"<?php // errors").unwrap();
    std::fs::write(tmp.path().join("site.css"), b"static-css").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        br#"# Original, representative application .htaccess
Options FollowSymlinks Multiviews
ErrorDocument 404 /error.php?404
RedirectMatch 404 /\.
RewriteEngine On
RewriteBase /
RewriteRule ^\..*$ - [F,L]
RewriteCond %{REQUEST_FILENAME} !^favicon\.ico
RewriteCond %{REQUEST_FILENAME} !-f
RewriteCond %{REQUEST_FILENAME} !-d
RewriteCond %{REQUEST_URI} !\.(js|ico|txt|gif|jpg|png|css|php)
RewriteCond %{REQUEST_URI} !^api/
RewriteCond %{REQUEST_URI} !^rrd/
RewriteCond %{REQUEST_URI} !=/server-status
RewriteRule ^(.*)$ index.php/$1/
AcceptPathInfo On
"#,
    )
    .unwrap();

    let (endpoint, received) = fastcgi_fixture_record_params().await;
    let mut configured = Service {
        id: "front-controller-php-pathinfo".into(),
        name: "Generic PHP application".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: false,
            ..Default::default()
        },
        php: Php {
            enabled: true,
            path_info: false,
            endpoint: format!("tcp:{endpoint}"),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let warnings = &service.htaccess.as_ref().unwrap().warnings;
    assert_eq!(
        warnings.len(),
        2,
        "expected only FollowSymlinks and MultiViews warnings: {warnings:?}"
    );
    assert!(
        warnings.iter().all(|warning| warning.contains("Options")),
        "{warnings:?}"
    );

    let static_response =
        serve_request(&service, &request(Method::GET, "/site.css"), "/site.css").await;
    assert_eq!(static_response.status(), StatusCode::OK);
    assert_eq!(
        static_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
        "static-css"
    );

    let response = serve_request(
        &service,
        &request(Method::GET, "/devices/42?debug=1"),
        "/devices/42",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let params = received.await.unwrap();
    assert_eq!(
        params["SCRIPT_FILENAME"],
        tmp.path().join("index.php").to_string_lossy()
    );
    assert_eq!(params["SCRIPT_NAME"], "/index.php");
    assert_eq!(params["PATH_INFO"], "/devices/42/");
    assert_eq!(params["REQUEST_URI"], "/devices/42?debug=1");
    assert_eq!(params["QUERY_STRING"], "debug=1");
}

#[tokio::test]
async fn htaccess_php_root_defaults_to_index_php_when_no_html_index_exists() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php // app").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        b"RewriteEngine On\nAcceptPathInfo On\n",
    )
    .unwrap();
    let (endpoint, received) = fastcgi_fixture_record_params().await;
    let mut configured = Service {
        id: "php-root-default-index".into(),
        name: "PHP root".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{endpoint}"),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/"), "/").await;
    assert_eq!(response.status(), StatusCode::OK);
    let params = received.await.unwrap();
    assert_eq!(params["SCRIPT_NAME"], "/index.php");
    assert!(!params.contains_key("PATH_INFO"));
}

#[tokio::test]
async fn htaccess_accept_path_info_off_overrides_enabled_php_path_info() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("index.php"), b"<?php // app").unwrap();
    std::fs::write(tmp.path().join(".htaccess"), b"AcceptPathInfo Off\n").unwrap();
    let mut configured = Service {
        id: "pathinfo-overridden".into(),
        name: "Reject path info".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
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
    assert!(!htaccess::accept_path_info(
        service.htaccess.as_ref(),
        "/index.php",
        true
    ));
    let response = serve_request(
        &service,
        &request(Method::GET, "/index.php/abc"),
        "/index.php/abc",
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn htaccess_local_error_document_renders_but_preserves_original_error_status() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("error.html"), b"custom-not-found").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        b"ErrorDocument 404 /error.html?404\n",
    )
    .unwrap();
    let mut configured = Service {
        id: "local-error-document".into(),
        name: "Local errors".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/missing"), "/missing").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "custom-not-found"
    );
}

#[tokio::test]
async fn htaccess_rewrite_base_maps_relative_target_to_configured_url_prefix() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("app")).unwrap();
    std::fs::create_dir(tmp.path().join("mounted")).unwrap();
    std::fs::write(tmp.path().join("mounted/landing.html"), b"mounted-ok").unwrap();
    std::fs::write(
        tmp.path().join("app/.htaccess"),
        b"RewriteEngine On\nRewriteBase /mounted/\nRewriteRule ^old$ landing.html [L]\n",
    )
    .unwrap();
    let mut configured = Service {
        id: "nested-rewrite-base".into(),
        name: "RewriteBase".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/app/old"), "/app/old").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "mounted-ok"
    );
}

#[test]
fn htaccess_nested_accept_path_info_default_resets_parent_override() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("nested")).unwrap();
    std::fs::write(tmp.path().join(".htaccess"), b"AcceptPathInfo On\n").unwrap();
    std::fs::write(
        tmp.path().join("nested/.htaccess"),
        b"AcceptPathInfo Default\n",
    )
    .unwrap();
    let ht = htaccess::compile(
        tmp.path(),
        &htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
    )
    .unwrap()
    .unwrap();
    assert!(htaccess::accept_path_info(Some(&ht), "/index.php", false));
    assert!(!htaccess::accept_path_info(
        Some(&ht),
        "/nested/index.php",
        false
    ));
    assert!(htaccess::accept_path_info(
        Some(&ht),
        "/nested/index.php",
        true
    ));
}

#[test]
fn htaccess_error_document_rejects_external_and_escaping_urls_even_non_strict() {
    let tmp = TempDir::new().unwrap();
    for bad in [
        "ErrorDocument 404 https://example.test/hidden\n",
        "ErrorDocument 404 //external.test/\n",
        "ErrorDocument 404 /../private\n",
        "ErrorDocument 404 /secret%2f..%2fother\n",
        "ErrorDocument 404 /malformed?x#frag\n",
    ] {
        std::fs::write(tmp.path().join(".htaccess"), bad).unwrap();
        assert!(
            htaccess::compile(
                tmp.path(),
                &htaccess::Config {
                    enabled: true,
                    strict: false,
                    ..Default::default()
                }
            )
            .is_err(),
            "accepted {bad:?}"
        );
    }
}

#[tokio::test]
async fn htaccess_php_error_document_preserves_status_and_passes_its_own_query() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("error.php"), b"<?php // custom error").unwrap();
    std::fs::write(
        tmp.path().join(".htaccess"),
        b"ErrorDocument 404 /error.php?404\n",
    )
    .unwrap();
    let (endpoint, received) = fastcgi_fixture_record_params().await;
    let mut configured = Service {
        id: "php-local-error".into(),
        name: "PHP local error".into(),
        document_root: tmp.path().to_path_buf(),
        htaccess: htaccess::Config {
            enabled: true,
            strict: true,
            ..Default::default()
        },
        php: Php {
            enabled: true,
            endpoint: format!("tcp:{endpoint}"),
            ..Default::default()
        },
        ..Default::default()
    };
    configured.validate().unwrap();
    let service = configured.compile().unwrap();
    let response = serve_request(&service, &request(Method::GET, "/missing?x=1"), "/missing").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    let params = received.await.unwrap();
    assert_eq!(params["SCRIPT_NAME"], "/error.php");
    assert_eq!(
        params["SCRIPT_FILENAME"],
        tmp.path().join("error.php").to_string_lossy()
    );
    assert_eq!(params["QUERY_STRING"], "404");
    assert_eq!(params["REQUEST_URI"], "/error.php?404");
}
