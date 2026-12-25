use super::{
    config::FastCgiHandler,
    fastcgi::{
        method_not_allowed_response, php_for_path, php_response, protected_script_without_handler,
    },
    filesystem::{any_component_matches, list_directory_sync, path_components, secure_open_sync, FilesystemRoot},
    htaccess,
    response::{
        add_service_headers, builtin_error_response, directory_listing, directory_redirect,
        file_response, io_response, status_response,
    },
    routing::{
        apply_rewrites, open_components, resolve_try_files, select_precompressed, RewriteOutcome,
        TryFilesOutcome,
    },
    security::{hardening_denied_method, hardening_denied_path, strip_unnecessary_headers},
    CompiledService, RequestContext,
};
use axum::{body::Body, response::Response};
use http::{
    header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE},
    HeaderMap, HeaderValue, Method, StatusCode, Uri,
};
use std::{io, path::PathBuf};

async fn resolve_script_path_info(
    service: &CompiledService,
    components: &[String],
    requested_path: &str,
) -> Option<(String, String)> {
    let php = service.php.as_ref()?;
    for script_end in 0..components.len() {
        let script_path = format!("/{}", components[..=script_end].join("/"));
        let Some(path_info) = requested_path
            .strip_prefix(&script_path)
            .filter(|suffix| suffix.starts_with('/'))
        else {
            continue;
        };
        if !htaccess::accept_path_info(service.htaccess.as_ref(), &script_path, php.path_info) {
            continue;
        }
        if !php.extensions.iter().any(|extension| {
            PathBuf::from(&script_path)
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case(extension))
        }) {
            continue;
        }
        match open_components(service, &components[..=script_end]).await {
            Ok(opened) if opened.metadata.is_file() => {
                return Some((script_path, path_info.to_owned()));
            }
            _ => continue,
        }
    }
    None
}

pub(super) async fn serve_inner(
    service: &CompiledService,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    path: &str,
    body: Body,
    context: RequestContext,
) -> Response {
    let hide_server = context.hide_server;
    if crate::acl::validate_decoded_routing_path(path).is_err() {
        return status_response(
            StatusCode::BAD_REQUEST,
            "RustProxy: invalid Web Server path\n",
        );
    }
    if hardening_denied_method(service, &method) || hardening_denied_path(service, path) {
        return builtin_error_response(StatusCode::FORBIDDEN, &method);
    }
    if service.internal_location(path).is_some() {
        return builtin_error_response(StatusCode::NOT_FOUND, &method);
    }
    if method != Method::GET && method != Method::HEAD && service.php.is_none() {
        return method_not_allowed_response();
    }

    if any_component_matches(path, |component| {
        htaccess::protected_component(service.htaccess.as_ref(), component)
    }) || htaccess::denied(service.htaccess.as_ref(), path, context.client_ip)
    {
        return builtin_error_response(StatusCode::FORBIDDEN, &method);
    }

    let (rewritten_path, rewritten_query) = match apply_rewrites(service, path, uri.query()) {
        Ok(RewriteOutcome::Redirect(response)) => return response,
        Ok(RewriteOutcome::Internal { path, query }) => (path, query),
        Err(_) => {
            return status_response(
                StatusCode::BAD_REQUEST,
                "RustProxy: invalid Web Server rewrite target\n",
            )
        }
    };
    let (rewritten_path, rewritten_query) = match htaccess::apply_rewrites(
        service.htaccess.as_ref(),
        service,
        &method,
        &headers,
        &uri,
        &context,
        &rewritten_path,
        rewritten_query.as_deref(),
    )
    .await
    {
        Ok(htaccess::RewriteOutcome::Redirect(response)) => return response,
        Ok(htaccess::RewriteOutcome::Forbidden) => {
            return builtin_error_response(StatusCode::FORBIDDEN, &method)
        }
        Ok(htaccess::RewriteOutcome::Status(status)) => {
            return builtin_error_response(status, &method)
        }
        Ok(htaccess::RewriteOutcome::Internal { path, query }) => (path, query),
        Err(error) => {
            tracing::warn!(service = %service.id, path = %path, error = %error,
                ".htaccess rewrite rejected Web Service request");
            return status_response(
                StatusCode::BAD_REQUEST,
                "RustProxy: invalid .htaccess rewrite target\n",
            );
        }
    };
    if service.internal_location(&rewritten_path).is_some() {
        return builtin_error_response(StatusCode::NOT_FOUND, &method);
    }
    if crate::acl::validate_decoded_routing_path(&rewritten_path).is_err()
        || hardening_denied_path(service, &rewritten_path)
        || any_component_matches(&rewritten_path, |component| {
            htaccess::protected_component(service.htaccess.as_ref(), component)
        })
        || htaccess::denied(
            service.htaccess.as_ref(),
            &rewritten_path,
            context.client_ip,
        )
    {
        return builtin_error_response(StatusCode::FORBIDDEN, &method);
    }
    if let Ok(components) = path_components(&rewritten_path) {
        if let Some((script_path, path_info)) =
            resolve_script_path_info(service, &components, &rewritten_path).await
        {
            let script_components = path_components(&script_path).unwrap_or_default();
            if hardening_denied_path(service, &script_path)
                || script_components.iter().any(|component| {
                    htaccess::protected_component(service.htaccess.as_ref(), component)
                })
                || htaccess::denied(service.htaccess.as_ref(), &script_path, context.client_ip)
            {
                return builtin_error_response(StatusCode::FORBIDDEN, &method);
            }
            if let Some(php) = php_for_path(service, &PathBuf::from(&script_path)) {
                return php_response(
                    service,
                    php,
                    method,
                    headers,
                    uri,
                    script_path,
                    Some(path_info),
                    rewritten_query,
                    body,
                    context,
                )
                .await;
            }
        }
    }

    let (effective_path, effective_query) =
        match resolve_try_files(service, &rewritten_path, rewritten_query.as_deref()).await {
            Ok(TryFilesOutcome::Path { path, query }) => (path, query),
            Ok(TryFilesOutcome::Status(status)) => return builtin_error_response(status, &method),
            Err(_) => {
                return status_response(
                    StatusCode::BAD_REQUEST,
                    "RustProxy: invalid Web Server try_files target\n",
                )
            }
        };

    if service.internal_location(&effective_path).is_some() {
        return builtin_error_response(StatusCode::NOT_FOUND, &method);
    }
    let components = match path_components(&effective_path) {
        Ok(components) => components,
        Err(error) => return io_response(&error),
    };
    if hardening_denied_path(service, &effective_path)
        || components
            .iter()
            .any(|component| htaccess::protected_component(service.htaccess.as_ref(), component))
        || htaccess::denied(
            service.htaccess.as_ref(),
            &effective_path,
            context.client_ip,
        )
    {
        return builtin_error_response(StatusCode::FORBIDDEN, &method);
    }
    let mut request_body = Some(body);
    let opened = match open_components(service, &components).await {
        Ok(opened) => opened,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            if let Some((script_path, path_info)) =
                resolve_script_path_info(service, &components, &effective_path).await
            {
                let script_components = path_components(&script_path).unwrap_or_default();
                if hardening_denied_path(service, &script_path)
                    || script_components.iter().any(|component| {
                        htaccess::protected_component(service.htaccess.as_ref(), component)
                    })
                    || htaccess::denied(service.htaccess.as_ref(), &script_path, context.client_ip)
                {
                    return builtin_error_response(StatusCode::FORBIDDEN, &method);
                }
                let public_path = PathBuf::from(&script_path);
                if let Some(php) = php_for_path(service, &public_path) {
                    return php_response(
                        service,
                        php,
                        method,
                        headers,
                        uri,
                        script_path,
                        Some(path_info),
                        effective_query,
                        request_body.take().unwrap_or_else(Body::empty),
                        context,
                    )
                    .await;
                }
            }
            return io_response(&error);
        }
        Err(error) => return io_response(&error),
    };

    if opened.metadata.is_file() {
        let public_path = PathBuf::from(&effective_path);
        if let Some(php) = php_for_path(service, &public_path) {
            return php_response(
                service,
                php,
                method,
                headers,
                uri,
                effective_path,
                None,
                effective_query,
                request_body.take().unwrap_or_else(Body::empty),
                context,
            )
            .await;
        }
        if protected_script_without_handler(service, &public_path)
            || service
                .php
                .as_ref()
                .is_some_and(|php| php.handler == FastCgiHandler::Fcgiwrap)
        {
            return builtin_error_response(StatusCode::FORBIDDEN, &method);
        }
        if method != Method::GET && method != Method::HEAD {
            return method_not_allowed_response();
        }
        if let Some((compressed, encoding)) =
            select_precompressed(service, &components, &headers).await
        {
            return file_response(
                service,
                compressed,
                &public_path,
                &method,
                &headers,
                Some(encoding),
            )
            .await;
        }
        return file_response(service, opened, &public_path, &method, &headers, None).await;
    }

    if !uri.path().ends_with('/') {
        return directory_redirect(&uri, &method);
    }

    for index in htaccess::index_files(service.htaccess.as_ref(), &components, &service.index) {
        let mut candidate = components.clone();
        candidate.push(index.clone());
        match open_components(service, &candidate).await {
            Ok(index_opened) if index_opened.metadata.is_file() => {
                let mut script_path = effective_path.trim_end_matches('/').to_owned();
                script_path.push('/');
                script_path.push_str(index);
                if hardening_denied_path(service, &script_path)
                    || htaccess::denied(service.htaccess.as_ref(), &script_path, context.client_ip)
                {
                    return builtin_error_response(StatusCode::FORBIDDEN, &method);
                }
                let public_path = PathBuf::from(&script_path);
                if let Some(php) = php_for_path(service, &public_path) {
                    return php_response(
                        service,
                        php,
                        method,
                        headers,
                        uri,
                        script_path,
                        None,
                        effective_query,
                        request_body.take().unwrap_or_else(Body::empty),
                        context,
                    )
                    .await;
                }
                if protected_script_without_handler(service, &public_path)
                    || service
                        .php
                        .as_ref()
                        .is_some_and(|php| php.handler == FastCgiHandler::Fcgiwrap)
                {
                    return builtin_error_response(StatusCode::FORBIDDEN, &method);
                }
                if method != Method::GET && method != Method::HEAD {
                    return method_not_allowed_response();
                }
                if let Some((compressed, encoding)) =
                    select_precompressed(service, &candidate, &headers).await
                {
                    return file_response(
                        service,
                        compressed,
                        &public_path,
                        &method,
                        &headers,
                        Some(encoding),
                    )
                    .await;
                }
                return file_response(service, index_opened, &public_path, &method, &headers, None)
                    .await;
            }
            Ok(_) => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue
            }
            Err(error) => return io_response(&error),
        }
    }

    if method != Method::GET && method != Method::HEAD {
        return method_not_allowed_response();
    }
    if service
        .php
        .as_ref()
        .is_some_and(|php| php.handler == FastCgiHandler::Fcgiwrap)
        || !htaccess::directory_listing(
            service.htaccess.as_ref(),
            &components,
            service.directory_listing,
        )
    {
        return builtin_error_response(StatusCode::FORBIDDEN, &method);
    }
    let root = FilesystemRoot::for_service(service);
    let components_for_list = components.clone();
    let mut entries =
        match tokio::task::spawn_blocking(move || list_directory_sync(&root, &components_for_list))
            .await
        {
            Ok(Ok(entries)) => entries,
            Ok(Err(error)) => return io_response(&error),
            Err(_) => {
                return status_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "RustProxy: Web Server directory task failed\n",
                )
            }
        };
    entries.retain(|entry| {
        if htaccess::protected_component(service.htaccess.as_ref(), &entry.name) {
            return false;
        }
        let child_path = if effective_path.ends_with('/') {
            format!("{effective_path}{}", entry.name)
        } else {
            format!("{effective_path}/{}", entry.name)
        };
        !hardening_denied_path(service, &child_path)
    });
    let listing = directory_listing(&effective_path, &entries, hide_server);
    let listing_bytes = listing.len();
    let mut response = Response::new(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(listing)
    });
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response.headers_mut().insert(
        CONTENT_LENGTH,
        crate::headers::header_value(&listing_bytes.to_string()).unwrap(),
    );
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .extensions_mut()
        .insert(crate::web_server::metrics::ResponseKind::Static);
    response
}

const ACCEL_REDIRECT: &str = "x-accel-redirect";
const ACCEL_KEPT_HEADERS: [&str; 5] = [
    "content-disposition",
    "cache-control",
    "expires",
    "set-cookie",
    "content-language",
];

async fn accel_redirect_response(
    service: &CompiledService,
    method: &Method,
    client_headers: &HeaderMap,
    backend: Response,
) -> Response {
    let reject = |status: StatusCode, detail: &'static str, target: &str| {
        tracing::warn!(service = %service.id, target, detail, "X-Accel-Redirect rejected");
        builtin_error_response(status, method)
    };
    let Some(raw) = backend
        .headers()
        .get(ACCEL_REDIRECT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
    else {
        return reject(StatusCode::INTERNAL_SERVER_ERROR, "target is not valid text", "");
    };
    let raw_path = raw.split('?').next().unwrap_or_default();
    let Ok(decoded) = crate::acl::routing_path_view(raw_path) else {
        return reject(StatusCode::INTERNAL_SERVER_ERROR, "ambiguous target path", &raw);
    };
    let decoded = decoded.into_owned();
    if crate::acl::validate_decoded_routing_path(&decoded).is_err() {
        return reject(StatusCode::INTERNAL_SERVER_ERROR, "invalid target path", &raw);
    }
    let Some(location) = service.internal_location(&decoded) else {
        return reject(
            StatusCode::INTERNAL_SERVER_ERROR,
            "target is outside the internal locations",
            &raw,
        );
    };
    let Ok(components) = path_components(&decoded) else {
        return reject(StatusCode::INTERNAL_SERVER_ERROR, "invalid target path", &raw);
    };
    if components
        .iter()
        .any(|component| htaccess::protected_component(service.htaccess.as_ref(), component))
    {
        return builtin_error_response(StatusCode::NOT_FOUND, method);
    }
    let (root, relative) = match &location.alias {
        Some(alias) => {
            let skip = location.prefix.trim_matches('/').split('/').count();
            (
                FilesystemRoot::for_alias(service, alias),
                components.iter().skip(skip).cloned().collect::<Vec<_>>(),
            )
        }
        None => (FilesystemRoot::for_service(service), components.clone()),
    };
    if relative.is_empty() {
        return builtin_error_response(StatusCode::NOT_FOUND, method);
    }
    let opened = match tokio::task::spawn_blocking(move || secure_open_sync(&root, &relative)).await {
        Ok(Ok(opened)) if opened.metadata.is_file() => opened,
        Ok(Ok(_)) => return builtin_error_response(StatusCode::NOT_FOUND, method),
        Ok(Err(error)) => return io_response(&error),
        Err(_) => {
            return status_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RustProxy: Web Server file task failed\n",
            )
        }
    };
    let file_method = if *method == Method::HEAD { Method::HEAD } else { Method::GET };
    let mut response = file_response(
        service,
        opened,
        &PathBuf::from(&decoded),
        &file_method,
        client_headers,
        None,
    )
    .await;
    for name in ACCEL_KEPT_HEADERS {
        let values = backend.headers().get_all(name).iter().cloned().collect::<Vec<_>>();
        if values.is_empty() {
            continue;
        }
        response.headers_mut().remove(name);
        for value in values {
            response.headers_mut().append(
                http::HeaderName::from_static(name),
                value,
            );
        }
    }
    response
}

pub async fn serve(
    service: &CompiledService,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    path: &str,
    body: Body,
    context: RequestContext,
) -> Response {
    let start = std::time::Instant::now();
    let _in_flight =
        crate::web_server::metrics::HeadersInFlight::new(&service.web_metrics.in_flight_headers);
    #[cfg(unix)]
    if let Some(entry) = super::file_cache::small_answer(
        service, &method, &headers, &uri, path, start, || context.clone(),
    )
    .await
    {
        let mut response = Response::new(if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(entry.body.clone())
        });
        *response.status_mut() = entry.status;
        *response.headers_mut() = entry.headers.clone();
        let kind = crate::web_server::metrics::ResponseKind::Static;
        response.extensions_mut().insert(kind);
        service.web_metrics.record_web(
            entry.status,
            start.elapsed().as_micros().min(u64::MAX as u128) as u64,
            &method,
            Some(kind),
        );
        return count_body(service, response, None);
    }
    let request_method = method.clone();
    let error_request = ((request_method == Method::GET || request_method == Method::HEAD)
        && htaccess::has_error_documents(service.htaccess.as_ref()))
    .then(|| (headers.clone(), context.clone()));
    let accel_headers = service.accel_redirect.then(|| headers.clone());
    let mut response = serve_inner(service, method, headers, uri, path, body, context).await;
    if response.headers().contains_key(ACCEL_REDIRECT)
        && crate::web_server::metrics::ResponseKind::is_fastcgi(
            response
                .extensions()
                .get::<crate::web_server::metrics::ResponseKind>(),
        )
    {
        response = match &accel_headers {
            Some(client_headers) => {
                accel_redirect_response(service, &request_method, client_headers, response).await
            }
            None => {
                response.headers_mut().remove(ACCEL_REDIRECT);
                response
            }
        };
    }
    let original_status = response.status();
    let mut used_local_error_document = false;
    if (original_status.is_client_error() || original_status.is_server_error())
        && !crate::web_server::metrics::ResponseKind::is_fastcgi(
            response
                .extensions()
                .get::<crate::web_server::metrics::ResponseKind>(),
        )
    {
        if let Some((mut error_headers, replacement_context)) = error_request {
            if let Some(target) =
                htaccess::error_document(service.htaccess.as_ref(), path, original_status)
            {
                let target_path = target.split('?').next().unwrap_or_default();
                if target_path != path {
                    if let Ok(target_uri) = target.parse::<Uri>() {
                        for name in [
                            http::header::RANGE,
                            http::header::IF_RANGE,
                            http::header::IF_MODIFIED_SINCE,
                            http::header::IF_NONE_MATCH,
                            http::header::IF_MATCH,
                            http::header::IF_UNMODIFIED_SINCE,
                        ] {
                            error_headers.remove(name);
                        }
                        let replacement = serve_inner(
                            service,
                            request_method.clone(),
                            error_headers,
                            target_uri,
                            target_path,
                            Body::empty(),
                            replacement_context,
                        )
                        .await;
                        if replacement.status() == StatusCode::OK {
                            response = replacement;
                            used_local_error_document = true;
                            *response.status_mut() = original_status;
                        }
                    }
                }
            }
        }
    }
    if used_local_error_document
        || crate::web_server::metrics::ResponseKind::is_fastcgi(
            response
                .extensions()
                .get::<crate::web_server::metrics::ResponseKind>(),
        )
    {
        response
            .extensions_mut()
            .insert(crate::pages::OriginProvidedResponse);
    }
    if request_method == Method::HEAD {
        *response.body_mut() = Body::empty();
    }
    add_service_headers(&mut response, service);
    htaccess::apply_response(service.htaccess.as_ref(), &mut response, path);
    if used_local_error_document {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response.headers_mut().remove(http::header::EXPIRES);
    }
    strip_unnecessary_headers(&mut response, service);
    let kind = response
        .extensions()
        .get::<crate::web_server::metrics::ResponseKind>()
        .copied();
    service.web_metrics.record_web(
        response.status(),
        start.elapsed().as_micros().min(u64::MAX as u128) as u64,
        &request_method,
        kind,
    );
    let php = if crate::web_server::metrics::ResponseKind::is_fastcgi(kind.as_ref()) {
        service.php.as_ref().map(|p| p.metrics.clone())
    } else {
        None
    };
    count_body(service, response, php)
}

fn count_body(
    service: &CompiledService,
    mut response: Response,
    php: Option<std::sync::Arc<crate::web_server::metrics::PhpMetrics>>,
) -> Response {
    use std::sync::atomic::Ordering;
    let web = service.web_metrics.clone();
    let body = std::mem::replace(response.body_mut(), Body::empty());
    *response.body_mut() = Body::new(http_body_util::BodyExt::map_frame(body, move |frame| {
        if let Some(data) = frame.data_ref() {
            let size = data.len() as u64;
            web.response_bytes.fetch_add(size, Ordering::Relaxed);
            if let Some(metrics) = php.as_ref() {
                metrics.response_bytes.fetch_add(size, Ordering::Relaxed);
            }
        }
        frame
    }));
    response
}
