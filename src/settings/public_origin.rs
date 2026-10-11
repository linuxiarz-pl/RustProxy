// Normalize the browser-facing HTTPS origin independently of the optional
// additional DNS allowlist. It is never inferred from forwarding headers.
fn normalize_public_admin_origin(public_origin: &str) -> Result<String> {
    ensure!(
        public_origin.len() <= 255 && !public_origin.chars().any(|c| matches!(c, '@' | '#' | '?' | ',' | '\\')),
        "administration public_origin must be a single HTTPS origin without userinfo, query or fragment"
    );
    let uri = public_origin.parse::<http::Uri>()
        .context("invalid administration public_origin")?;
    ensure!(
        uri.scheme_str() == Some("https")
            && uri.query().is_none()
            && matches!(uri.path(), "" | "/"),
        "administration public_origin must be HTTPS without a path or query"
    );
    let authority = uri.authority()
        .context("administration public_origin requires an authority")?;
    // This setting is for a named HTTPS origin. Use the existing direct
    // listener/Host policy for IP addresses and localhost.
    let host = crate::config::normalize_host(authority.host())?;
    ensure!(
        host.parse::<std::net::IpAddr>().is_err() && host != "localhost",
        "administration public_origin must name a DNS hostname"
    );
    let port = if authority.as_str().contains(':') {
        let port = authority.port_u16()
            .context("invalid administration public_origin port")?;
        ensure!(port > 0, "administration public_origin port must be nonzero");
        format!(":{port}")
    } else {
        String::new()
    };
    Ok(format!("https://{host}{port}"))
}

impl Administration {
    /// The origin is validated and normalized before it is stored, so this
    /// returns only its DNS hostname (never a forwarded or client-supplied host).
    pub fn public_origin_host(&self) -> Option<&str> {
        self.public_origin.as_deref()
            .and_then(|url| url.strip_prefix("https://"))
            .and_then(|authority| authority.split(':').next())
    }
    /// Used only by the explicitly opted-in panel session-cookie passthrough.
    pub fn explicitly_allowed_panel_host(&self, host: &str) -> bool {
        self.allowed_hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(host))
            || self.public_origin_host().is_some_and(|name| name.eq_ignore_ascii_case(host))
    }
    /// Build the access-control allowlist for the active/desired panel state.
    /// Never mutate the saved configuration or accumulate stale hosts on edits.
    pub fn include_public_origin_host(&mut self) {
        if let Some(host) = self.public_origin_host().map(str::to_owned) {
            if !self.allowed_hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(&host)) {
                self.allowed_hosts.push(host);
            }
        }
    }
}
