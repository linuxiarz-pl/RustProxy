use http::{
    header::{HeaderName, CONNECTION},
    HeaderMap,
};
pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let no_nominations = {
        let mut values = headers.get_all(CONNECTION).iter();
        match (values.next(), values.next()) {
            (None, _) => true,
            (Some(value), None) => {
                value.as_bytes().eq_ignore_ascii_case(b"keep-alive")
                    || (value.as_bytes().eq_ignore_ascii_case(b"close")
                        && !headers.contains_key("close"))
            }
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
    // Usually none or one of these is present: look once at the names instead of hashing each.
    while let Some(name) = headers.keys().find(|name| is_hop_by_hop(name)).cloned() {
        headers.remove(name);
    }
}
fn is_hop_by_hop(name: &HeaderName) -> bool {
    use http::header;
    match *name {
        CONNECTION
        | header::TRANSFER_ENCODING
        | header::UPGRADE
        | header::TRAILER
        | header::TE
        | header::PROXY_AUTHENTICATE
        | header::PROXY_AUTHORIZATION => true,
        _ => matches!(name.as_str(), "keep-alive" | "proxy-connection"),
    }
}
pub fn requests_upgrade(headers: &HeaderMap) -> bool {
    if headers.contains_key(::http::header::UPGRADE) {
        return true;
    }
    let mut connection = headers.get_all(CONNECTION).iter();
    match (connection.next(), connection.next()) {
        (None, _) => return false,
        (Some(value), None)
            if value.as_bytes().eq_ignore_ascii_case(b"keep-alive")
                || value.as_bytes().eq_ignore_ascii_case(b"close") =>
        {
            return false
        }
        _ => {}
    }
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
}
/// CGI, WSGI and PHP turn `-` and `_` into the same variable name. A client could therefore send
/// `Remote_User` next to, or instead of, the `Remote-User` that the proxy sets or removes.
pub(crate) fn ambiguous_name(name: &str) -> bool {
    if !name.contains('_') {
        return false;
    }
    let name = name.replace('_', "-");
    ["remote-", "x-forwarded-", "x-original-", "x-auth-request-", "x-authentik-", "x-remote-"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || matches!(
            name.as_str(),
            "x-real-ip" | "x-request-id" | "x-user" | "x-email" | "cf-connecting-ip" | "cf-ipcountry"
        )
}
pub fn strip_ambiguous_names(headers: &mut HeaderMap) {
    while let Some(name) = headers
        .keys()
        .find(|name| ambiguous_name(name.as_str()))
        .cloned()
    {
        headers.remove(name);
    }
}
/// Removes names with `_` for which the same name with `-` is an identity header.
pub fn strip_identity_twins(headers: &mut HeaderMap, strip: impl Fn(&mut HeaderMap)) {
    let twins: Vec<HeaderName> = headers
        .keys()
        .filter(|name| name.as_str().contains('_'))
        .filter(|name| {
            let Ok(twin) = name.as_str().replace('_', "-").parse::<HeaderName>() else {
                return true;
            };
            let mut probe = HeaderMap::new();
            probe.insert(twin, ::http::HeaderValue::from_static("1"));
            strip(&mut probe);
            probe.is_empty()
        })
        .cloned()
        .collect();
    for name in twins {
        headers.remove(name);
    }
}
#[cfg(test)]
include!("tests.rs");

pub fn strip_admin_cookie(headers: &mut HeaderMap) -> Vec<String> {
    if !headers.contains_key(::http::header::COOKIE) {
        return Vec::new();
    }
    let mut retained = Vec::new();
    let mut admin = Vec::new();
    for part in headers
        .get_all(::http::header::COOKIE)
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
    headers.remove(::http::header::COOKIE);
    if !retained.is_empty() {
        if let Ok(value) = retained.join("; ").parse() {
            headers.insert(::http::header::COOKIE, value);
        }
    }
    admin
}

pub fn restore_admin_cookie(headers: &mut HeaderMap, admin: &[String]) {
    if admin.is_empty() {
        return;
    }
    let mut values: Vec<String> = headers
        .get_all(::http::header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok().map(str::to_owned))
        .collect();
    values.extend(admin.iter().cloned());
    headers.remove(::http::header::COOKIE);
    if let Ok(value) = values.join("; ").parse() {
        headers.insert(::http::header::COOKIE, value);
    }
}
pub fn strip_admin_set_cookie(headers: &mut HeaderMap) {
    if !headers.contains_key(::http::header::SET_COOKIE) {
        return;
    }
    let retained: Vec<_> = headers
        .get_all(::http::header::SET_COOKIE)
        .iter()
        .filter(|h| {
            h.to_str()
                .ok()
                .and_then(|v| v.split_once('='))
                .is_some_and(|(name, _)| name.trim() != crate::auth::COOKIE_NAME)
        })
        .cloned()
        .collect();
    headers.remove(::http::header::SET_COOKIE);
    for value in retained {
        headers.append(::http::header::SET_COOKIE, value);
    }
}
