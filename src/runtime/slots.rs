//! Limit of requests in progress. Every request takes and returns a slot, often on different CPU
//! cores, and nothing ever waits for one, so a counter replaces a semaphore and its queue lock.
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

pub struct RequestSlots {
    limit: usize,
    used: AtomicUsize,
}
impl RequestSlots {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            used: AtomicUsize::new(0),
        }
    }

    /// `None` when all slots are in use.
    pub fn take(self: &Arc<Self>) -> Option<RequestSlot> {
        if self.used.fetch_add(1, Ordering::Relaxed) >= self.limit {
            self.used.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        Some(RequestSlot(self.clone()))
    }

    pub fn available(&self) -> usize {
        self.limit
            .saturating_sub(self.used.load(Ordering::Relaxed))
    }
}

pub struct RequestSlot(Arc<RequestSlots>);
impl Drop for RequestSlot {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_holds_under_contention() {
        let slots = Arc::new(RequestSlots::new(3));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..20_000 {
                        let taken: Vec<_> = (0..2).filter_map(|_| slots.take()).collect();
                        assert!(taken.len() <= 2);
                    }
                });
            }
        });
        assert_eq!(slots.available(), 3);
        let held: Vec<_> = std::iter::from_fn(|| slots.take()).collect();
        assert_eq!((held.len(), slots.available()), (3, 0));
        drop(held);
        assert_eq!(slots.available(), 3);
    }
}
