//! Fixed-cardinality PHP counters. Values are per compiled Web Service snapshot.
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub(crate) struct PhpMetrics {
    pub(crate) requests: AtomicU64,
    pub(crate) status_2xx: AtomicU64,
    pub(crate) status_3xx: AtomicU64,
    pub(crate) status_4xx: AtomicU64,
    pub(crate) status_5xx: AtomicU64,
    pub(crate) response_headers_us: AtomicU64,
}

impl PhpMetrics {
    pub fn record(&self, status: http::StatusCode, elapsed_us: u64) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let counter = match status.as_u16() / 100 {
            2 => Some(&self.status_2xx),
            3 => Some(&self.status_3xx),
            4 => Some(&self.status_4xx),
            5 => Some(&self.status_5xx),
            _ => None,
        };
        if let Some(counter) = counter { counter.fetch_add(1, Ordering::Relaxed); }
        self.response_headers_us.fetch_add(elapsed_us, Ordering::Relaxed);
    }
}
