//! One event loop for each CPU core. A client connection stays on the core it was given to,
//! together with its timers, its HTTP/2 streams and the backend connections it uses, so that
//! cores do not pass work to each other for every request.
//!
//! Everything else (administration, cache maintenance, HTTP/3, TCP and UDP Streams) stays on the
//! main runtime. Without workers, as in the tests, connections run there as well.
use std::{
    cell::Cell,
    future::Future,
    io,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};
use tokio::runtime::Handle;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}
static WORKERS: OnceLock<Workers> = OnceLock::new();

/// Number of the worker this thread belongs to; `0` outside of the workers.
pub(crate) fn current() -> usize {
    CURRENT.get()
}
#[cfg(test)]
pub(crate) fn pretend(number: usize) {
    CURRENT.set(number);
}
/// Number of different values of [`current`].
pub(crate) fn places() -> usize {
    WORKERS.get().map_or(1, |workers| workers.list.len() + 1)
}
pub(super) fn installed() -> Option<&'static Workers> {
    WORKERS.get()
}

struct Worker {
    handle: Handle,
    connections: Arc<AtomicUsize>,
}
pub(super) struct Workers {
    list: Vec<Worker>,
    next: AtomicUsize,
    listeners: AtomicUsize,
}
struct Counted(Arc<AtomicUsize>);
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Ends the worker threads when dropped.
pub struct Running {
    stop: CancellationToken,
    threads: Vec<std::thread::JoinHandle<()>>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.cancel();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Starts `count` workers for all listeners of this process.
pub fn start(count: usize) -> io::Result<Running> {
    let (workers, running) = Workers::spawn(count)?;
    let _ = WORKERS.set(workers);
    Ok(running)
}

impl Workers {
    pub(super) fn spawn(count: usize) -> io::Result<(Self, Running)> {
        let mut running = Running {
            stop: CancellationToken::new(),
            threads: Vec::with_capacity(count),
        };
        let mut list = Vec::with_capacity(count);
        for number in 1..=count {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                // Tasks between two looks at the sockets. More of them share one system call;
                // each takes a few microseconds.
                .event_interval(256)
                // File and DNS lookups; the default of 512 is meant for the whole process.
                .max_blocking_threads((512 / count).max(16))
                .build()?;
            list.push(Worker {
                handle: runtime.handle().clone(),
                connections: Arc::default(),
            });
            let stop = running.stop.clone();
            let thread = std::thread::Builder::new()
                .name(format!("connections-{number}"))
                .spawn(move || {
                    CURRENT.set(number);
                    runtime.block_on(stop.cancelled());
                    runtime.shutdown_timeout(Duration::from_secs(1));
                })?;
            running.threads.push(thread);
        }
        Ok((
            Self {
                list,
                next: AtomicUsize::new(0),
                listeners: AtomicUsize::new(0),
            },
            running,
        ))
    }

    /// Runs the accept loop of a listener on one of the workers. With an own thread for it, every
    /// new connection would need a thread switch even on a single core.
    pub(super) async fn listen<T: Send + 'static>(
        &self,
        accept: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, tokio::task::JoinError> {
        let number = self.listeners.fetch_add(1, Ordering::Relaxed) % self.list.len();
        let task = self.list[number].handle.spawn(accept);
        // Ends with this future.
        tokio_util::task::AbortOnDropHandle::new(task).await
    }

    /// Runs a connection on the worker with the fewest connections.
    pub(super) fn run(
        &self,
        tasks: &TaskTracker,
        connection: impl Future<Output = ()> + Send + 'static,
    ) {
        let start = self.next.fetch_add(1, Ordering::Relaxed);
        let count = self.list.len();
        let worker = (0..count)
            .map(|offset| &self.list[start.wrapping_add(offset) % count])
            .min_by_key(|worker| worker.connections.load(Ordering::Relaxed))
            .expect("at least one worker");
        worker.connections.fetch_add(1, Ordering::Relaxed);
        let counted = Counted(worker.connections.clone());
        tasks.spawn_on(
            async move {
                let _counted = counted;
                connection.await;
            },
            &worker.handle,
        );
    }
}
