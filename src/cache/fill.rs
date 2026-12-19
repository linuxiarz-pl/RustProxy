fn detached_header_value(value: &HeaderValue) -> HeaderValue {
    let mut detached = HeaderValue::from_bytes(value.as_bytes())
        .expect("existing HTTP header value must remain valid when copied");
    detached.set_sensitive(value.is_sensitive());
    detached
}

fn detach_header_map(headers: &mut HeaderMap) {
    for value in headers.values_mut() {
        *value = detached_header_value(value);
    }
}

struct ByteGaugeGuard<'a> {
    counter: &'a AtomicU64,
    bytes: u64,
}
impl<'a> ByteGaugeGuard<'a> {
    fn new(counter: &'a AtomicU64, bytes: u64) -> Self {
        counter.fetch_add(bytes, Ordering::Relaxed);
        Self { counter, bytes }
    }
}
impl Drop for ByteGaugeGuard<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

struct FillGauge {
    cache: Arc<Cache>,
    bytes: u64,
    leases: Vec<TransientLease>,
}
impl FillGauge {
    fn new(cache: Arc<Cache>, bytes: usize, settings: &Settings) -> Option<Self> {
        let lease = cache.reserve_fill_allocation(bytes, settings)?;
        Some(Self {
            cache,
            bytes: bytes as u64,
            leases: vec![lease],
        })
    }

    fn grow(&mut self, bytes: usize, settings: &Settings) -> bool {
        if bytes == 0 {
            return true;
        }
        let Some(lease) = self.cache.reserve_fill_allocation(bytes, settings) else {
            return false;
        };
        self.bytes = self.bytes.saturating_add(bytes as u64);
        self.leases.push(lease);
        true
    }

    fn release(&mut self) {
        if self.bytes != 0 {
            self.cache
                .fill_bytes_active
                .fetch_sub(self.bytes, Ordering::Relaxed);
            self.bytes = 0;
        }
        self.leases.clear();
    }
}
impl Drop for FillGauge {
    fn drop(&mut self) {
        self.release();
    }
}

struct Candidate {
    cache: Arc<Cache>,
    ticket: Ticket,
    plan: Plan,
    headers: HeaderMap,
    data: Vec<u8>,
    shared: Option<Bytes>,
    shared_allocated: usize,
    fill_gauge: FillGauge,
    settings: Settings,
    skip_compression: bool,
    origin_etag: Option<HeaderValue>,
    origin_last_modified: Option<HeaderValue>,
    transformed: bool,
    store: Option<StoreJob>,
    _permit: OwnedSemaphorePermit,
    _fill_leader: Option<FillLeaderGuard>,
}

#[derive(Clone, Copy)]
struct StoreJob {
    mode: crate::compression::StoreEncoding,
    level: u8,
    compressible: bool,
}

/// Fills waiting for a compression slot; beyond this the body is stored as received.
const STORE_ENCODE_QUEUE: usize = 64;
static STORE_ENCODE_QUEUED: AtomicU64 = AtomicU64::new(0);

fn store_encode_slots() -> Arc<Semaphore> {
    static SLOTS: std::sync::OnceLock<Arc<Semaphore>> = std::sync::OnceLock::new();
    SLOTS
        .get_or_init(|| {
            let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
            Arc::new(Semaphore::new((cpus / 2).clamp(1, 8)))
        })
        .clone()
}

impl Candidate {
    fn finish(mut self) {
        if self.plan.expected_length.is_some_and(|length| {
            self.shared.as_ref().map_or(self.data.len(), Bytes::len) != length
        }) {
            let reason = if self.transformed {
                "transform_length_mismatch"
            } else {
                "fill_incomplete"
            };
            self.cache
                .record_reason(&self.ticket.scope, &self.ticket.domain, reason);
            self.cache
                .counters
                .rejected_fills
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(job) = self.store.take() else {
            self.commit();
            return;
        };
        let current = crate::compression::content_encoding(&self.headers).ok().flatten();
        let target = if job.compressible { job.mode.codec() } else { None };
        let body_len = self.shared.as_ref().map_or(self.data.len(), Bytes::len);
        let needs_work = current != target
            && (current.is_some() || body_len >= crate::compression::STORE_MIN_BYTES);
        if !needs_work {
            self.apply_stored(crate::compression::StoredBody {
                body: Vec::new(),
                encoding: current,
                changed: false,
            }, body_len);
            self.commit();
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.normalize(job, current);
            return;
        };
        let slots = store_encode_slots();
        if let Ok(permit) = slots.clone().try_acquire_owned() {
            handle.spawn_blocking(move || {
                let _permit = permit;
                self.normalize(job, current);
            });
            return;
        }
        let queued = STORE_ENCODE_QUEUED.fetch_add(1, Ordering::AcqRel);
        if queued < STORE_ENCODE_QUEUE as u64 {
            handle.spawn(async move {
                let permit = slots.acquire_owned().await;
                STORE_ENCODE_QUEUED.fetch_sub(1, Ordering::AcqRel);
                let Ok(permit) = permit else {
                    return;
                };
                let _ = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    self.normalize(job, current);
                })
                .await;
            });
            return;
        }
        STORE_ENCODE_QUEUED.fetch_sub(1, Ordering::AcqRel);
        self.cache
            .counters
            .store_encode_busy
            .fetch_add(1, Ordering::Relaxed);
        self.apply_stored(
            crate::compression::StoredBody {
                body: Vec::new(),
                encoding: current,
                changed: false,
            },
            body_len,
        );
        self.commit();
    }

    fn apply_stored(&mut self, stored: crate::compression::StoredBody, original_len: usize) {
        let header_view = crate::compression::StoredBody {
            body: Vec::new(),
            encoding: stored.encoding,
            changed: stored.changed,
        };
        if stored.changed {
            let new_len = stored.body.len();
            if stored.encoding.is_some() {
                self.cache
                    .counters
                    .store_encoded
                    .fetch_add(1, Ordering::Relaxed);
                let saved = original_len.saturating_sub(new_len) as u64;
                self.cache
                    .counters
                    .store_saved_bytes
                    .fetch_add(saved, Ordering::Relaxed);
                self.cache.domain_stats.store_encoded(
                    &self.ticket.scope,
                    &self.ticket.domain,
                    saved,
                );
            } else {
                self.cache
                    .counters
                    .store_decoded
                    .fetch_add(1, Ordering::Relaxed);
            }
            self.shared = None;
            self.shared_allocated = 0;
            self.data = stored.body;
        }
        let length = self.shared.as_ref().map_or(self.data.len(), Bytes::len);
        crate::compression::apply_stored_headers(&mut self.headers, &header_view);
        self.headers
            .insert(::http::header::CONTENT_LENGTH, HeaderValue::from(length));
    }

    fn normalize(mut self, job: StoreJob, current: Option<crate::compression::AppliedEncoding>) {
        let original_len = self.shared.as_ref().map_or(self.data.len(), Bytes::len);
        let result = {
            let body: &[u8] = match self.shared.as_ref() {
                Some(bytes) => bytes,
                None => &self.data,
            };
            crate::compression::normalize_for_store(
                body,
                current,
                job.mode,
                job.level,
                job.compressible,
                self.settings.max_object_bytes,
            )
        };
        match result {
            Ok(stored) if stored.body.len() <= self.settings.max_object_bytes => {
                self.apply_stored(stored, original_len);
                self.commit();
            }
            Ok(_) => {
                self.cache
                    .record_reason(&self.ticket.scope, &self.ticket.domain, "object_too_large");
                self.cache
                    .counters
                    .rejected_fills
                    .fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {
                self.cache.record_reason(
                    &self.ticket.scope,
                    &self.ticket.domain,
                    "store_compression_failed",
                );
                self.cache
                    .counters
                    .store_encode_errors
                    .fetch_add(1, Ordering::Relaxed);
                self.cache
                    .counters
                    .rejected_fills
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn commit(mut self) {
        if !self.headers.contains_key(::http::header::DATE) {
            if let Ok(value) = httpdate::fmt_http_date(SystemTime::now()).parse() {
                self.headers.insert(::http::header::DATE, value);
            }
        }
        self.headers.remove("x-request-id");
        let vary = std::mem::take(&mut self.plan.vary);
        let (body, body_allocation) = if let Some(body) = self.shared.take() {
            (body, self.shared_allocated)
        } else {
            if self.data.capacity() > self.data.len().saturating_add(self.data.len() / 8) {
                self.data.shrink_to_fit();
            }
            let allocated = self.data.capacity().max(self.data.len());
            (Bytes::from(std::mem::take(&mut self.data)), allocated)
        };
        let scope = self.ticket.scope.clone();
        let scheme = self.ticket.scheme.clone();
        let authority = self.ticket.authority.clone();
        let domain = self.ticket.domain.clone();
        let path = self.ticket.path.clone();
        let target = self.ticket.target.clone();
        detach_header_map(&mut self.headers);
        self.origin_etag = self.origin_etag.as_ref().map(detached_header_value);
        self.origin_last_modified = self
            .origin_last_modified
            .as_ref()
            .map(detached_header_value);
        let tags = cache_tags(&self.headers);
        let cost = hot_entry_cost(
            body_allocation,
            &self.headers,
            &vary,
            &scope,
            &scheme,
            &authority,
            &domain,
            &path,
            &target,
            &tags,
            self.origin_etag.as_ref(),
            self.origin_last_modified.as_ref(),
        );
        let created_at = self.ticket.created_at;
        let base_key = self.ticket.key;
        self.cache.insert(
            self.ticket,
            Entry {
                base_key,
                vary,
                scope,
                scheme,
                authority,
                domain,
                path,
                target,
                tags,
                created_at,
                body,
                body_allocated: body_allocation,
                headers: Arc::new(self.headers),
                received: self.plan.received,
                last_access: Instant::now(),
                resident_since: Instant::now(),
                resident_age_base: Duration::ZERO,
                initial_age: self.plan.initial_age,
                ttl: self.plan.ttl,
                stale_while_revalidate: self.plan.stale_while_revalidate,
                stale_if_error: self.plan.stale_if_error,
                must_revalidate: self.plan.must_revalidate,
                proxy_revalidate: self.plan.proxy_revalidate,
                origin_etag: self.origin_etag,
                origin_last_modified: self.origin_last_modified,
                cost,
                sequence: 0,
                hits: 0,
                transformed: self.transformed,
                skip_compression: self.skip_compression,
                requires_revalidation: self.plan.requires_revalidation,
            },
            &self.settings,
        );
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PendingFill {
    pub max_body_bytes: usize,
}

struct FillBody {
    inner: Body,
    candidate: Option<Candidate>,
    done: bool,
}
impl HttpBody for FillBody {
    type Data = Bytes;
    type Error = axum::Error;
    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                let mut frame = frame;
                if this.inner.is_end_stream() {
                    if let Some(candidate) = &mut this.candidate {
                        let single_frame = candidate.transformed
                            && candidate.data.is_empty()
                            && candidate.shared.is_none()
                            && frame.data_ref().is_some_and(|data| {
                                candidate.plan.expected_length == Some(data.len())
                                    && data.len() <= candidate.settings.max_object_bytes
                            });
                        if single_frame {
                            match frame.into_data() {
                                Ok(bytes) => match bytes.try_into_mut() {
                                    Ok(mutable) => {
                                        let allocation = mutable.capacity();
                                        let bytes = mutable.freeze();
                                        let acceptable_spare =
                                            bytes.len().saturating_div(8).min(64 * 1024);
                                        if allocation
                                            <= bytes.len().saturating_add(acceptable_spare)
                                            && allocation <= candidate.settings.max_object_bytes
                                            && candidate
                                                .fill_gauge
                                                .grow(allocation, &candidate.settings)
                                        {
                                            candidate.shared = Some(bytes.clone());
                                            candidate.shared_allocated = allocation;
                                        }
                                        frame = Frame::data(bytes);
                                    }
                                    Err(bytes) => frame = Frame::data(bytes),
                                },
                                Err(original) => frame = original,
                            }
                        }
                    }
                }
                if let Some(candidate) = &mut this.candidate {
                    if candidate.shared.is_some() {
                    } else if let Some(data) = frame.data_ref() {
                        let needed = candidate.data.len().saturating_add(data.len());
                        if needed <= candidate.settings.max_object_bytes {
                            let before = candidate.data.capacity();
                            let target_capacity = if needed <= before {
                                before
                            } else if let Some(length) =
                                candidate.plan.expected_length.filter(|length| {
                                    *length >= needed
                                        && *length <= candidate.settings.max_object_bytes
                                })
                            {
                                length
                            } else {
                                needed
                                    .max(before.saturating_mul(2))
                                    .min(candidate.settings.max_object_bytes)
                            };
                            let required_growth = target_capacity.saturating_sub(before);
                            if required_growth > 0
                                && !candidate
                                    .fill_gauge
                                    .grow(required_growth, &candidate.settings)
                            {
                                candidate.cache.record_reason(
                                    &candidate.ticket.scope,
                                    &candidate.ticket.domain,
                                    "hot_memory_pressure",
                                );
                                candidate
                                    .cache
                                    .counters
                                    .rejected_fills
                                    .fetch_add(1, Ordering::Relaxed);
                                this.candidate = None;
                            } else if required_growth > 0
                                && candidate
                                    .data
                                    .try_reserve_exact(
                                        target_capacity.saturating_sub(candidate.data.len()),
                                    )
                                    .is_err()
                            {
                                candidate.cache.record_reason(
                                    &candidate.ticket.scope,
                                    &candidate.ticket.domain,
                                    "fill_allocation_failed",
                                );
                                candidate
                                    .cache
                                    .counters
                                    .rejected_fills
                                    .fetch_add(1, Ordering::Relaxed);
                                this.candidate = None;
                            } else {
                                let after = candidate.data.capacity();
                                let unbudgeted =
                                    after.saturating_sub(before.saturating_add(required_growth));
                                if unbudgeted > 0
                                    && !candidate.fill_gauge.grow(unbudgeted, &candidate.settings)
                                {
                                    candidate.cache.record_reason(
                                        &candidate.ticket.scope,
                                        &candidate.ticket.domain,
                                        "fill_allocator_overshoot",
                                    );
                                    candidate
                                        .cache
                                        .counters
                                        .rejected_fills
                                        .fetch_add(1, Ordering::Relaxed);
                                    this.candidate = None;
                                } else {
                                    candidate.data.extend_from_slice(data);
                                }
                            }
                        } else {
                            candidate.cache.record_reason(
                                &candidate.ticket.scope,
                                &candidate.ticket.domain,
                                "object_too_large",
                            );
                            candidate
                                .cache
                                .counters
                                .rejected_fills
                                .fetch_add(1, Ordering::Relaxed);
                            this.candidate = None;
                        }
                    } else {
                        candidate.cache.record_reason(
                            &candidate.ticket.scope,
                            &candidate.ticket.domain,
                            "fill_incomplete",
                        );
                        candidate
                            .cache
                            .counters
                            .rejected_fills
                            .fetch_add(1, Ordering::Relaxed);
                        this.candidate = None;
                    }
                }
                if this.inner.is_end_stream() {
                    this.done = true;
                    if let Some(candidate) = this.candidate.take() {
                        candidate.finish();
                    }
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(None) => {
                this.done = true;
                if let Some(candidate) = this.candidate.take() {
                    candidate.finish();
                }
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(error))) => {
                if let Some(candidate) = &this.candidate {
                    candidate.cache.record_reason(
                        &candidate.ticket.scope,
                        &candidate.ticket.domain,
                        "fill_incomplete",
                    );
                    candidate
                        .cache
                        .counters
                        .rejected_fills
                        .fetch_add(1, Ordering::Relaxed);
                }
                this.candidate = None;
                this.done = true;
                Poll::Ready(Some(Err(error)))
            }
            Poll::Pending => Poll::Pending,
        }
    }
    fn is_end_stream(&self) -> bool {
        self.done
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
impl Drop for FillBody {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Some(candidate) = self.candidate.take() {
            candidate.cache.record_reason(
                &candidate.ticket.scope,
                &candidate.ticket.domain,
                "fill_incomplete",
            );
            candidate
                .cache
                .counters
                .rejected_fills
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}
