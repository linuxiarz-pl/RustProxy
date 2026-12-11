/// Bounded admission for cache maintenance (HTTP BAN/PURGE and the
/// authenticated purge/invalidate API).
///
/// At most `invalidation_concurrency` operations run at once. Further
/// requests wait in a FIFO queue (Tokio semaphores are fair) for up to
/// `invalidation_queue_timeout_ms`; at most `invalidation_queue_max`
/// requests may wait at the same time. Only a full queue or an expired wait
/// is reported as busy. Limits are read from the live configuration on every
/// request, so a configuration change applies without a restart: a changed
/// slot count swaps in a fresh semaphore while operations admitted by the
/// previous one finish on their own permits.
pub struct MaintenanceGate {
    state: std::sync::Mutex<MaintenanceGateState>,
    waiting: std::sync::atomic::AtomicUsize,
}

struct MaintenanceGateState {
    slots: usize,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceLimits {
    pub slots: usize,
    pub queue_max: usize,
    pub wait: std::time::Duration,
}

impl MaintenanceLimits {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            slots: settings.invalidation_concurrency.max(1),
            queue_max: settings.invalidation_queue_max,
            wait: std::time::Duration::from_millis(settings.invalidation_queue_timeout_ms),
        }
    }

    /// Seconds a rejected client should wait before retrying (at least 1).
    pub fn retry_after_seconds(&self) -> u64 {
        self.wait.as_secs().clamp(1, 60)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaintenanceBusy {
    /// `invalidation_queue_max` requests are already waiting.
    QueueFull,
    /// No slot became free within `invalidation_queue_timeout_ms`.
    Timeout,
}

struct WaitingGuard<'a>(&'a std::sync::atomic::AtomicUsize);

impl Drop for WaitingGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl MaintenanceGate {
    pub fn new(slots: usize) -> Self {
        let slots = slots.max(1);
        Self {
            state: std::sync::Mutex::new(MaintenanceGateState {
                slots,
                semaphore: std::sync::Arc::new(tokio::sync::Semaphore::new(slots)),
            }),
            waiting: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn semaphore(&self, slots: usize) -> std::sync::Arc<tokio::sync::Semaphore> {
        let slots = slots.max(1);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.slots != slots {
            state.slots = slots;
            state.semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(slots));
        }
        state.semaphore.clone()
    }

    /// Number of requests currently waiting for a slot.
    pub fn waiting(&self) -> usize {
        self.waiting.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Takes a slot immediately, or waits in the bounded queue. Dropping the
    /// returned future (for example when the client disconnects) leaves the
    /// queue without consuming a slot.
    pub async fn acquire(
        &self,
        limits: MaintenanceLimits,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, MaintenanceBusy> {
        let semaphore = self.semaphore(limits.slots);
        // Do not jump ahead of requests already queued: try_acquire fails
        // while there are waiters because the semaphore is fair.
        if let Ok(permit) = semaphore.clone().try_acquire_owned() {
            return Ok(permit);
        }
        if limits.wait.is_zero() {
            return Err(MaintenanceBusy::Timeout);
        }
        let previous = self
            .waiting
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let _guard = WaitingGuard(&self.waiting);
        if previous >= limits.queue_max {
            return Err(MaintenanceBusy::QueueFull);
        }
        match tokio::time::timeout(limits.wait, semaphore.acquire_owned()).await {
            Ok(Ok(permit)) => Ok(permit),
            Ok(Err(_)) | Err(_) => Err(MaintenanceBusy::Timeout),
        }
    }
}

#[cfg(test)]
mod maintenance_gate_tests {
    use super::*;
    use std::time::Duration;

    fn limits(slots: usize, queue_max: usize, wait_ms: u64) -> MaintenanceLimits {
        MaintenanceLimits {
            slots,
            queue_max,
            wait: Duration::from_millis(wait_ms),
        }
    }

    #[tokio::test]
    async fn queued_requests_wait_for_a_slot_instead_of_failing() {
        let gate = std::sync::Arc::new(MaintenanceGate::new(2));
        let limits = limits(2, 64, 5_000);
        let mut tasks = Vec::new();
        for _ in 0..10 {
            let gate = gate.clone();
            tasks.push(tokio::spawn(async move {
                let permit = gate.acquire(limits).await?;
                tokio::time::sleep(Duration::from_millis(20)).await;
                drop(permit);
                Ok::<_, MaintenanceBusy>(())
            }));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap(), Ok(()));
        }
        assert_eq!(gate.waiting(), 0);
    }

    #[tokio::test]
    async fn wait_times_out_and_full_queue_is_rejected_immediately() {
        let gate = MaintenanceGate::new(1);
        let held = gate.acquire(limits(1, 1, 50)).await.unwrap();
        // No waiting allowed: old fail-fast behaviour.
        assert_eq!(
            gate.acquire(limits(1, 1, 0)).await.unwrap_err(),
            MaintenanceBusy::Timeout
        );
        // One waiter fits in the queue; it times out because the slot stays held.
        let started = std::time::Instant::now();
        let first = gate.acquire(limits(1, 1, 200));
        let second = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let result = gate.acquire(limits(1, 1, 200)).await;
            (result, started.elapsed())
        };
        let (first, (second, rejected_after)) = tokio::join!(first, second);
        assert_eq!(first.unwrap_err(), MaintenanceBusy::Timeout);
        assert_eq!(second.unwrap_err(), MaintenanceBusy::QueueFull);
        assert!(rejected_after < Duration::from_millis(150));
        assert_eq!(gate.waiting(), 0);
        drop(held);
        assert!(gate.acquire(limits(1, 1, 0)).await.is_ok());
    }

    #[tokio::test]
    async fn cancelled_waiter_leaves_the_queue() {
        let gate = MaintenanceGate::new(1);
        let held = gate.acquire(limits(1, 1, 1_000)).await.unwrap();
        let cancelled =
            tokio::time::timeout(Duration::from_millis(20), gate.acquire(limits(1, 1, 1_000)))
                .await;
        assert!(cancelled.is_err());
        assert_eq!(gate.waiting(), 0);
        drop(held);
        assert!(gate.acquire(limits(1, 1, 1_000)).await.is_ok());
    }

    #[tokio::test]
    async fn slot_count_follows_live_configuration() {
        let gate = MaintenanceGate::new(1);
        let _a = gate.acquire(limits(1, 0, 0)).await.unwrap();
        assert!(gate.acquire(limits(1, 0, 0)).await.is_err());
        let _b = gate.acquire(limits(3, 0, 0)).await.unwrap();
        let _c = gate.acquire(limits(3, 0, 0)).await.unwrap();
        let _d = gate.acquire(limits(3, 0, 0)).await.unwrap();
        assert!(gate.acquire(limits(3, 0, 0)).await.is_err());
    }

    #[test]
    fn retry_after_is_bounded() {
        assert_eq!(limits(1, 1, 0).retry_after_seconds(), 1);
        assert_eq!(limits(1, 1, 5_000).retry_after_seconds(), 5);
        assert_eq!(limits(1, 1, 60_000).retry_after_seconds(), 60);
    }
}
