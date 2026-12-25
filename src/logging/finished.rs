/// Strings of a finished request that are kept for the log history and the traffic statistics.
const TEXTS: usize = 9;
/// Length that stands for an absent string.
const ABSENT: u16 = u16::MAX;

/// A finished request in two small allocations. The history holds thousands of records and the
/// statistics take theirs a little later, so every request writes to memory that is no longer in
/// the processor cache and frees an old record there. With a full [`LogEntry`] that means about a
/// dozen strings each time, which slowed down all connections of the core.
#[derive(Debug)]
pub(crate) struct Finished {
    /// All strings one after another, see [`Finished::text`].
    texts: Box<str>,
    lengths: [u16; TEXTS],
    status: u16,
    upstream_status: Option<u16>,
    cache_effective_enabled: Option<bool>,
    transform_effective_enabled: Option<bool>,
    id: u64,
    time_ms: u64,
    duration_ms: u64,
    request_bytes: u64,
    response_bytes: u64,
    event: &'static str,
    method: &'static str,
    http_version: &'static str,
    transport: &'static str,
    outcome: &'static str,
    cache: &'static str,
    cache_reason: &'static str,
}
impl Finished {
    /// `None` when the entry has one of the rare fields, which need the full form.
    fn pack(entry: &LogEntry) -> Option<Self> {
        // Names every field, so that a new one cannot be forgotten here.
        let LogEntry {
            event,
            protocol_error: None,
            reason: None,
            error_detail: None,
            error: None,
            local_addr: None,
            tls_sni: None,
            sni: None,
            authority: None,
            matched_by: None,
            vhost,
            redirect_host: None,
            local_host: None,
            route,
            cache_effective_enabled,
            transform_effective_enabled,
            backend,
            id,
            request_id,
            time_ms,
            method: std::borrow::Cow::Borrowed(method),
            host,
            path,
            http_version,
            transport,
            websocket_bootstrap: None,
            websocket_phase: None,
            websocket_error: None,
            h3_reset_code: None,
            upstream_status,
            upstream_error: None,
            client_ip,
            user_agent,
            country,
            status,
            duration_ms,
            request_bytes,
            response_bytes,
            outcome,
            cache,
            cache_reason,
        } = entry
        else {
            return None;
        };
        let all: [Option<&str>; TEXTS] = [
            Some(request_id),
            Some(host),
            Some(path),
            vhost.as_deref(),
            route.as_deref(),
            backend.as_deref(),
            client_ip.as_deref(),
            user_agent.as_deref(),
            country.as_deref(),
        ];
        let mut lengths = [ABSENT; TEXTS];
        let mut total = 0;
        for (length, text) in lengths.iter_mut().zip(all) {
            if let Some(text) = text {
                *length = u16::try_from(text.len()).ok().filter(|n| *n != ABSENT)?;
                total += text.len();
            }
        }
        let mut texts = String::with_capacity(total);
        all.iter().flatten().for_each(|text| texts.push_str(text));
        Some(Self {
            texts: texts.into_boxed_str(),
            lengths,
            status: *status,
            upstream_status: *upstream_status,
            cache_effective_enabled: *cache_effective_enabled,
            transform_effective_enabled: *transform_effective_enabled,
            id: *id,
            time_ms: *time_ms,
            duration_ms: *duration_ms,
            request_bytes: *request_bytes,
            response_bytes: *response_bytes,
            event,
            method,
            http_version,
            transport,
            outcome,
            cache,
            cache_reason,
        })
    }
    fn texts(&self) -> [Option<&str>; TEXTS] {
        let mut rest = &*self.texts;
        self.lengths.map(|length| {
            (length != ABSENT).then(|| {
                let (text, after) = rest.split_at(usize::from(length));
                rest = after;
                text
            })
        })
    }
    fn unpack(&self) -> LogEntry {
        let [request_id, host, path, vhost, route, backend, client_ip, user_agent, country] =
            self.texts().map(|text| text.map(str::to_owned));
        LogEntry {
            event: self.event,
            protocol_error: None,
            reason: None,
            error_detail: None,
            error: None,
            local_addr: None,
            tls_sni: None,
            sni: None,
            authority: None,
            matched_by: None,
            vhost,
            redirect_host: None,
            local_host: None,
            route,
            cache_effective_enabled: self.cache_effective_enabled,
            transform_effective_enabled: self.transform_effective_enabled,
            backend,
            id: self.id,
            request_id: request_id.unwrap_or_default(),
            time_ms: self.time_ms,
            method: self.method.into(),
            host: host.unwrap_or_default(),
            path: path.unwrap_or_default(),
            http_version: self.http_version,
            transport: self.transport,
            websocket_bootstrap: None,
            websocket_phase: None,
            websocket_error: None,
            h3_reset_code: None,
            upstream_status: self.upstream_status,
            upstream_error: None,
            client_ip,
            user_agent,
            country,
            status: self.status,
            duration_ms: self.duration_ms,
            request_bytes: self.request_bytes,
            response_bytes: self.response_bytes,
            outcome: self.outcome,
            cache: self.cache,
            cache_reason: self.cache_reason,
        }
    }
}

/// A finished request, shared by the history and the traffic statistics.
#[derive(Clone, Debug)]
pub(crate) enum Record {
    Finished(Arc<Finished>),
    Full(Arc<LogEntry>),
}
impl Record {
    fn new(entry: &LogEntry) -> Option<Self> {
        Finished::pack(entry).map(|finished| Self::Finished(Arc::new(finished)))
    }
    /// What the traffic statistics count. `cache` and `source` are not part of the record.
    pub(crate) fn facts(
        &self,
        cache: &'static str,
        source: &'static str,
    ) -> crate::traffic::Facts<'_> {
        match self {
            Self::Finished(record) => {
                let [_, _, path, vhost, route, _, client_ip, user_agent, country] = record.texts();
                crate::traffic::Facts {
                    vhost: vhost.unwrap_or(""),
                    route,
                    method: record.method,
                    path: path.unwrap_or(""),
                    client_ip,
                    status: record.status,
                    duration_ms: record.duration_ms,
                    request_bytes: record.request_bytes,
                    response_bytes: record.response_bytes,
                    cache,
                    source,
                    user_agent,
                    country,
                }
            }
            Self::Full(entry) => crate::traffic::Facts {
                vhost: entry.vhost.as_deref().unwrap_or(""),
                route: entry.route.as_deref(),
                method: &entry.method,
                path: &entry.path,
                client_ip: entry.client_ip.as_deref(),
                status: entry.status,
                duration_ms: entry.duration_ms,
                request_bytes: entry.request_bytes,
                response_bytes: entry.response_bytes,
                cache,
                source,
                user_agent: entry.user_agent.as_deref(),
                country: entry.country.as_deref(),
            },
        }
    }
}
