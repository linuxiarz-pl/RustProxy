use http::{
    header::{HeaderName, CONNECTION},
    HeaderMap,
};
/// Remove both standard hop-by-hop fields and fields named by Connection.
pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    // The common HTTP/1.1 "Connection: keep-alive" case has no dynamic
    // nominated headers to collect.  Keep the general multi-value/token
    // parser for all other requests (including maliciously repeated fields).
    let no_nominations = {
        let mut values = headers.get_all(CONNECTION).iter();
        match (values.next(), values.next()) {
            (None, _) => true,
            (Some(value), None) => value.as_bytes().eq_ignore_ascii_case(b"keep-alive")
                || (value.as_bytes().eq_ignore_ascii_case(b"close")
                    && !headers.contains_key("close")),
            _ => false,
        }
    };
    if !no_nominations {
        let nominated: Vec<HeaderName> = headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        for name in nominated {
            headers.remove(name);
        }
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "transfer-encoding",
        "upgrade",
        "trailer",
        "te",
        "proxy-authenticate",
        "proxy-authorization",
    ] {
        headers.remove(name);
    }
}
pub fn requests_upgrade(headers: &HeaderMap) -> bool {
    if headers.contains_key("upgrade") { return true; }
    let mut connection = headers.get_all(CONNECTION).iter();
    match (connection.next(), connection.next()) {
        (None, _) => return false,
        (Some(value), None) if value.as_bytes().eq_ignore_ascii_case(b"keep-alive")
            || value.as_bytes().eq_ignore_ascii_case(b"close") => return false,
        _ => {}
    }
    headers.get_all(CONNECTION).iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
}
#[cfg(test)]
include!("headers/tests.rs");

/// Cookies are not port-scoped. Remove the local control-plane cookie before
/// authentication/cache processing and return its exact cookie fragments. The
/// guarded self-admin reverse-proxy path may restore only those fragments after
/// the actual backend has been selected and verified.
pub fn strip_admin_cookie(headers: &mut HeaderMap) -> Vec<String> {
    if !headers.contains_key(http::header::COOKIE) {
        return Vec::new();
    }
    let mut retained = Vec::new();
    let mut admin = Vec::new();
    for part in headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|h| h.split(';'))
    {
        let part = part.trim();
        let Some((name, _)) = part.split_once('=') else {
            continue;
        };
        if name == crate::auth::COOKIE_NAME {
            admin.push(part.to_owned());
        } else {
            retained.push(part.to_owned());
        }
    }
    headers.remove(http::header::COOKIE);
    if !retained.is_empty() {
        if let Ok(value) = retained.join("; ").parse() {
            headers.insert(http::header::COOKIE, value);
        }
    }
    admin
}

/// Restore only the reserved administration cookie after the backend has been
/// proven to be the configured local administration listener.
pub fn restore_admin_cookie(headers: &mut HeaderMap, admin: &[String]) {
    if admin.is_empty() {
        return;
    }
    let mut values: Vec<String> = headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok().map(str::to_owned))
        .collect();
    values.extend(admin.iter().cloned());
    headers.remove(http::header::COOKIE);
    if let Ok(value) = values.join("; ").parse() {
        headers.insert(http::header::COOKIE, value);
    }
}
/// Upstreams cannot overwrite the reserved admin cookie through this proxy listener.
pub fn strip_admin_set_cookie(headers: &mut HeaderMap) {
    if !headers.contains_key(http::header::SET_COOKIE) {
        return;
    }
    let retained: Vec<_> = headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter(|h| {
            h.to_str()
                .ok()
                .and_then(|v| v.split_once('='))
                .is_some_and(|(name, _)| name.trim() != crate::auth::COOKIE_NAME)
        })
        .cloned()
        .collect();
    headers.remove(http::header::SET_COOKIE);
    for value in retained {
        headers.append(http::header::SET_COOKIE, value);
    }
}
