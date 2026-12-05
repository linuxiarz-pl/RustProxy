fn render_web_php(snapshot: &crate::config::Snapshot, f: &mut Families) {
    use crate::web_server::metrics::PHP_FAILURE_NAMES;
    let config = &snapshot.envelope.config;
    for service in &config.web_services {
        let Some(compiled) = snapshot.web_php_services.get(&service.id) else {
            continue;
        };
        let web = &compiled.web_metrics;
        let wl = labels(&[("web_service", service.id.as_str())]);
        f.add(
            "rust_proxy_web_server_requests_total",
            "counter",
            "Web Server responses through headers, including FastCGI (PHP, CGI).",
            &wl,
            web.requests.load(Ordering::Relaxed),
        );
        for (class, count) in [
            ("2xx", &web.status_2xx),
            ("3xx", &web.status_3xx),
            ("4xx", &web.status_4xx),
            ("5xx", &web.status_5xx),
        ] {
            f.add(
                "rust_proxy_web_server_responses_total",
                "counter",
                "Web Server response status classes.",
                &format!("{wl},class=\"{class}\""),
                count.load(Ordering::Relaxed),
            );
        }
        f.add(
            "rust_proxy_web_server_response_header_duration_microseconds_total",
            "counter",
            "Cumulative response-header latency, not full streamed response latency.",
            &wl,
            web.response_headers_us.load(Ordering::Relaxed),
        );
        f.add("rust_proxy_web_server_response_body_bytes_total", "counter", "Web Server body frame bytes observed before downstream compression, not network traffic.", &wl, web.response_bytes.load(Ordering::Relaxed));
        f.add(
            "rust_proxy_web_server_requests_active",
            "gauge",
            "Web Server requests still waiting for response headers.",
            &wl,
            web.in_flight_headers.load(Ordering::Relaxed),
        );
        for (kind, count) in [
            ("static", &web.static_requests),
            ("php", &web.php_requests),
            ("fastcgi", &web.fastcgi_requests),
            ("other", &web.other_requests),
        ] {
            f.add(
                "rust_proxy_web_server_request_kind_total",
                "counter",
                "Web Server responses by resolved handler (other includes early rejects).",
                &format!("{wl},kind=\"{kind}\""),
                count.load(Ordering::Relaxed),
            );
        }
        for (method, count) in ["GET", "POST", "PUT", "DELETE", "other"]
            .iter()
            .zip(&web.methods)
        {
            f.add(
                "rust_proxy_web_server_methods_total",
                "counter",
                "Web Server requests grouped by HTTP method.",
                &format!("{wl},method=\"{method}\""),
                count.load(Ordering::Relaxed),
            );
        }
        for (status, count) in ["200", "206", "304", "403", "404", "500", "502", "503"]
            .iter()
            .zip(&web.selected_status)
        {
            f.add(
                "rust_proxy_web_server_status_code_total",
                "counter",
                "Selected exact HTTP status codes (other codes are in class totals).",
                &format!("{wl},status=\"{status}\""),
                count.load(Ordering::Relaxed),
            );
        }
        for (encoding, count) in ["gzip", "br", "zstd", "deflate"]
            .iter()
            .zip(&web.compression)
        {
            f.add("rust_proxy_web_server_compression_total", "counter", "Web Server routed responses compressed by RustProxy's downstream encoder (excludes precompressed source files).", &format!("{wl},encoding=\"{encoding}\""), count.load(Ordering::Relaxed));
        }
        let Some(php) = &compiled.php else { continue };
        let m = &php.metrics;
        f.add(
            "rust_proxy_php_requests_total",
            "counter",
            "FastCGI requests (PHP-FPM, fcgiwrap, generic FastCGI) completed through response headers.",
            &wl,
            m.requests.load(Ordering::Relaxed),
        );
        for (class, count) in [
            ("2xx", &m.status_2xx),
            ("3xx", &m.status_3xx),
            ("4xx", &m.status_4xx),
            ("5xx", &m.status_5xx),
        ] {
            f.add(
                "rust_proxy_php_responses_total",
                "counter",
                "FastCGI response headers by status class.",
                &format!("{wl},class=\"{class}\""),
                count.load(Ordering::Relaxed),
            );
        }
        f.add(
            "rust_proxy_php_response_header_duration_microseconds_total",
            "counter",
            "Cumulative FastCGI response-header latency, excludes streamed body.",
            &wl,
            m.response_headers_us.load(Ordering::Relaxed),
        );
        f.add(
            "rust_proxy_php_response_body_bytes_total",
            "counter",
            "FastCGI response body bytes emitted before downstream compression, not network traffic.",
            &wl,
            m.response_bytes.load(Ordering::Relaxed),
        );
        let available = php.permits.available_permits();
        f.add(
            "rust_proxy_php_concurrency_available",
            "gauge",
            "Available FastCGI request permits in RustProxy for this service.",
            &wl,
            available,
        );
        f.add("rust_proxy_php_concurrency_limit", "gauge", "Configured FastCGI request concurrency limit within RustProxy (not backend process capacity).", &wl, php.max_concurrent);
        f.add(
            "rust_proxy_php_concurrency_in_use",
            "gauge",
            "Permits acquired for FastCGI requests (includes body streaming).",
            &wl,
            php.max_concurrent.saturating_sub(available),
        );
        for (reason, count) in PHP_FAILURE_NAMES.iter().zip(&m.failures) {
            f.add(
                "rust_proxy_php_failures_total",
                "counter",
                "FastCGI connection, request and response failures by fixed reason.",
                &format!("{wl},reason=\"{reason}\""),
                count.load(Ordering::Relaxed),
            );
        }
    }
}
