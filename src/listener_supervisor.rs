//! Live (no-restart) management of HTTP/HTTPS frontends, HTTP/3 endpoints
//! and TCP/UDP stream listeners.
//!
//! After every configuration snapshot change the supervisor compares the
//! desired listeners with the running ones and applies the difference:
//!
//! * unchanged listeners are not touched;
//! * a listener whose settings changed but whose socket stays the same is
//!   restarted on a duplicate of the already bound socket, so the port is
//!   never released and no connection attempt is refused;
//! * removed listeners stop accepting immediately and release their socket;
//!   established connections drain (HTTP: graceful close within the
//!   shutdown grace period; TCP streams: until the session ends);
//! * new sockets are bound; a bind failure (port in use, missing privilege
//!   for ports below 1024, address not present on the host) is reported in
//!   the status API instead of stopping the process, and retried later.
//!
//! Only portable socket operations are used (bind, `try_clone`, close), so
//! the behaviour is the same on Linux, FreeBSD, macOS and inside containers.
//! No `SO_REUSEPORT` is required.

use crate::{runtime::App, stream, vhost::Listener};
use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Semaphore, task::JoinHandle};
use tokio_util::sync::CancellationToken;

/// How long a failed listener waits before the supervisor retries it.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// Rebinding an address that was released in the same pass can race with
/// the old task closing its socket; retry `AddrInUse` for this long.
const RELEASE_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ApplyError {
    /// `http`, `http3` or `stream`.
    pub kind: &'static str,
    /// Socket address for HTTP/HTTP3, stream id for streams.
    pub id: String,
    pub address: String,
    pub error: String,
    pub since_unix: u64,
}

struct Task {
    stop: CancellationToken,
    handle: JoinHandle<()>,
}
impl Task {
    fn finished_unexpectedly(&self) -> bool {
        self.handle.is_finished() && !self.stop.is_cancelled()
    }
}

struct HttpRunning {
    binding: Listener,
    socket: std::net::TcpListener,
    task: Task,
}

struct QuicRunning {
    binding: Listener,
    task: Task,
}

enum StreamSocket {
    Tcp(std::net::TcpListener),
    Udp(std::net::UdpSocket),
}

struct StreamRunning {
    host: stream::Host,
    socket: StreamSocket,
    task: Task,
}

pub struct Supervisor {
    app: Arc<App>,
    slots: Arc<Semaphore>,
    grace: Duration,
    /// Addresses RustProxy must never bind for listeners (demo origin).
    reserved: Vec<SocketAddr>,
    http: HashMap<SocketAddr, HttpRunning>,
    quic: HashMap<SocketAddr, QuicRunning>,
    streams: HashMap<String, StreamRunning>,
    errors: HashMap<String, ApplyError>,
    retry_at: HashMap<String, Instant>,
    draining: Vec<JoinHandle<()>>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| value.as_secs())
}

fn addr_in_use(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::AddrInUse)
    })
}

/// HTTP/3 settings that are fixed when the UDP endpoint is created; other
/// HTTP/3 settings are read live by the running endpoint.
fn quic_needs_rebind(running: &Listener, desired: &Listener) -> bool {
    match (running.http3, desired.http3) {
        (Some(old), Some(new)) => {
            new.max_concurrent_connections > old.max_concurrent_connections
                || new.udp_receive_buffer_bytes != old.udp_receive_buffer_bytes
                || new.udp_send_buffer_bytes != old.udp_send_buffer_bytes
                || running.tls != desired.tls
        }
        _ => true,
    }
}

fn same_frontend(a: &Listener, b: &Listener) -> bool {
    a.address == b.address
        && a.tls == b.tls
        && a.http2 == b.http2
        && a.http2_settings == b.http2_settings
        && a.h2c == b.h2c
}

async fn bind_tcp(address: SocketAddr, wait: bool) -> Result<std::net::TcpListener> {
    let deadline = Instant::now() + RELEASE_WAIT;
    loop {
        match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => return Ok(listener.into_std()?),
            Err(error)
                if wait
                    && error.kind() == std::io::ErrorKind::AddrInUse
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

async fn bind_udp(address: SocketAddr, wait: bool) -> Result<std::net::UdpSocket> {
    let deadline = Instant::now() + RELEASE_WAIT;
    loop {
        match tokio::net::UdpSocket::bind(address).await {
            Ok(socket) => return Ok(socket.into_std()?),
            Err(error)
                if wait
                    && error.kind() == std::io::ErrorKind::AddrInUse
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn tokio_tcp(socket: &std::net::TcpListener) -> Result<tokio::net::TcpListener> {
    let clone = socket.try_clone()?;
    clone.set_nonblocking(true)?;
    Ok(tokio::net::TcpListener::from_std(clone)?)
}

fn tokio_udp(socket: &std::net::UdpSocket) -> Result<tokio::net::UdpSocket> {
    let clone = socket.try_clone()?;
    clone.set_nonblocking(true)?;
    Ok(tokio::net::UdpSocket::from_std(clone)?)
}

impl Supervisor {
    pub fn new(
        app: Arc<App>,
        slots: Arc<Semaphore>,
        grace: Duration,
        reserved: Vec<SocketAddr>,
    ) -> Self {
        Self {
            app,
            slots,
            grace,
            reserved,
            http: HashMap::new(),
            quic: HashMap::new(),
            streams: HashMap::new(),
            errors: HashMap::new(),
            retry_at: HashMap::new(),
            draining: Vec::new(),
        }
    }

    /// Binds everything from the current snapshot. Used at process start:
    /// any failure is returned, matching the previous fail-fast startup.
    pub async fn start(&mut self) -> Result<()> {
        self.reconcile_inner(true).await
    }

    /// Applies configuration changes until process shutdown, then waits for
    /// every listener task to drain.
    pub async fn run(mut self) -> Result<()> {
        let shutdown = self.app.shutdown.clone();
        loop {
            let retry = !self.errors.is_empty();
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = self.app.listener_changes.notified() => {},
                _ = tokio::time::sleep(RETRY_AFTER), if retry => {
                    self.retry_at.clear();
                },
            }
            if shutdown.is_cancelled() {
                break;
            }
            if let Err(error) = self.reconcile_inner(false).await {
                tracing::error!(error = %format!("{error:#}"), "listener reconciliation failed");
            }
        }
        let mut handles: Vec<JoinHandle<()>> = std::mem::take(&mut self.draining);
        handles.extend(self.http.drain().map(|(_, item)| item.task.handle));
        handles.extend(self.quic.drain().map(|(_, item)| item.task.handle));
        handles.extend(self.streams.drain().map(|(_, item)| item.task.handle));
        for handle in handles {
            let _ = handle.await;
        }
        Ok(())
    }

    fn spawn<F>(&self, kind: &'static str, id: String, future: F, stop: CancellationToken) -> Task
    where
        F: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        let app = self.app.clone();
        let watched = stop.clone();
        let handle = tokio::spawn(async move {
            let result = future.await;
            if watched.is_cancelled() {
                if let Err(error) = result {
                    tracing::debug!(kind, %id, error = %format!("{error:#}"), "listener ended while stopping");
                }
                return;
            }
            match result {
                Ok(()) => tracing::error!(kind, %id, "listener stopped unexpectedly"),
                Err(error) => {
                    tracing::error!(kind, %id, error = %format!("{error:#}"), "listener failed")
                }
            }
            app.listener_changes.notify_one();
        });
        Task { stop, handle }
    }

    fn retire(&mut self, task: Task) {
        task.stop.cancel();
        self.draining.retain(|handle| !handle.is_finished());
        self.draining.push(task.handle);
    }

    fn fail(
        &mut self,
        key: String,
        kind: &'static str,
        id: String,
        address: SocketAddr,
        error: &anyhow::Error,
    ) {
        let message = format!("{error:#}");
        let since_unix = self
            .errors
            .get(&key)
            .filter(|existing| existing.error == message)
            .map_or_else(now_unix, |existing| existing.since_unix);
        if self
            .errors
            .get(&key)
            .is_none_or(|existing| existing.error != message)
        {
            tracing::warn!(kind, %id, %address, error = %message, "listener change could not be applied; will retry");
        }
        self.errors.insert(
            key.clone(),
            ApplyError {
                kind,
                id,
                address: address.to_string(),
                error: message,
                since_unix,
            },
        );
        self.retry_at.insert(key, Instant::now() + RETRY_AFTER);
    }

    fn may_retry(&self, key: &str) -> bool {
        self.retry_at
            .get(key)
            .is_none_or(|at| Instant::now() >= *at)
    }

    fn check_reserved(&self, address: SocketAddr) -> Result<()> {
        for reserved in &self.reserved {
            anyhow::ensure!(
                !crate::vhost::socket_overlap(address, *reserved),
                "{address} conflicts with the demo backend {reserved}"
            );
        }
        Ok(())
    }

    fn spawn_http(&self, binding: Listener, socket: &std::net::TcpListener) -> Result<Task> {
        let listener = tokio_tcp(socket)?;
        let stop = self.app.shutdown.child_token();
        let app = self.app.clone();
        let future = crate::server::serve_frontend_with_http2(
            listener,
            crate::proxy::router(app.clone()),
            stop.clone(),
            self.slots.clone(),
            self.grace,
            app.metrics.clone(),
            binding.tls.then(|| (app.clone(), binding.http2)),
            binding.h2c,
            Some(app.clone()),
            binding.http2_settings.unwrap_or_default(),
        );
        Ok(self.spawn("http", binding.address.to_string(), future, stop))
    }

    async fn spawn_quic(&self, binding: Listener, wait: bool) -> Result<Task> {
        // quinn releases the UDP socket from its driver task shortly after
        // the old endpoint is closed, so a same-port rebind may need to wait.
        let deadline = Instant::now() + RELEASE_WAIT;
        let bound = loop {
            match crate::http3::bind(binding, &self.app) {
                Ok(bound) => break bound,
                Err(error) if wait && addr_in_use(&error) && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(error) => return Err(error),
            }
        };
        let stop = self.app.shutdown.child_token();
        let app = self.app.clone();
        let future = crate::http3::serve_until(
            bound,
            crate::proxy::router(app.clone()),
            app,
            self.grace,
            stop.clone(),
        );
        Ok(self.spawn("http3", binding.address.to_string(), future, stop))
    }

    fn stream_metrics(&self, id: &str) -> Arc<stream::Metrics> {
        if let Some(metrics) = self.app.stream_metrics.load().get(id) {
            return metrics.clone();
        }
        let metrics = Arc::new(stream::Metrics::default());
        let mut next = (**self.app.stream_metrics.load()).clone();
        next.insert(id.to_owned(), metrics.clone());
        self.app.stream_metrics.store(Arc::new(next));
        metrics
    }

    fn spawn_stream(&self, host: stream::Host, socket: &StreamSocket) -> Result<Task> {
        let metrics = self.stream_metrics(&host.id);
        let shutdown = self.app.shutdown.clone();
        let stop = shutdown.child_token();
        let id = host.id.clone();
        match socket {
            StreamSocket::Tcp(socket) => {
                let tls = stream::tls_config(self.app.clone(), &host)?;
                let listener = tokio_tcp(socket)?;
                let future = stream::serve_tcp_until(
                    host,
                    listener,
                    shutdown,
                    stop.clone(),
                    self.grace,
                    metrics,
                    tls,
                );
                Ok(self.spawn("stream", id, future, stop))
            }
            StreamSocket::Udp(socket) => {
                let socket = tokio_udp(socket)?;
                let future = stream::serve_udp_until(host, socket, shutdown, stop.clone(), metrics);
                Ok(self.spawn("stream", id, future, stop))
            }
        }
    }

    async fn bind_stream(&self, host: &stream::Host, wait: bool) -> Result<StreamSocket> {
        self.check_reserved(host.listen)?;
        Ok(match host.protocol {
            stream::Protocol::Tcp => {
                StreamSocket::Tcp(bind_tcp(host.listen, wait).await.with_context(|| {
                    format!("cannot bind TCP stream {} on {}", host.id, host.listen)
                })?)
            }
            stream::Protocol::Udp => {
                StreamSocket::Udp(bind_udp(host.listen, wait).await.with_context(|| {
                    format!("cannot bind UDP stream {} on {}", host.id, host.listen)
                })?)
            }
        })
    }

    async fn reconcile_inner(&mut self, strict: bool) -> Result<()> {
        let snapshot = self.app.config.load_full();
        let desired_http: Vec<Listener> = snapshot.listeners.clone();
        let desired_streams: Vec<stream::Host> = snapshot.envelope.config.streams.clone();

        // Tasks that died on their own are dropped (their socket closes) and
        // retried after a pause.
        let dead: Vec<SocketAddr> = self
            .http
            .iter()
            .filter(|(_, item)| item.task.finished_unexpectedly())
            .map(|(address, _)| *address)
            .collect();
        for address in dead {
            self.http.remove(&address);
            self.fail(
                format!("http:{address}"),
                "http",
                address.to_string(),
                address,
                &anyhow::anyhow!("listener stopped unexpectedly"),
            );
        }
        let dead: Vec<SocketAddr> = self
            .quic
            .iter()
            .filter(|(_, item)| item.task.finished_unexpectedly())
            .map(|(address, _)| *address)
            .collect();
        for address in dead {
            self.quic.remove(&address);
            self.fail(
                format!("http3:{address}"),
                "http3",
                address.to_string(),
                address,
                &anyhow::anyhow!("HTTP/3 endpoint stopped unexpectedly"),
            );
        }
        let dead: Vec<String> = self
            .streams
            .iter()
            .filter(|(_, item)| item.task.finished_unexpectedly())
            .map(|(id, _)| id.clone())
            .collect();
        for id in dead {
            if let Some(item) = self.streams.remove(&id) {
                self.fail(
                    format!("stream:{id}"),
                    "stream",
                    id.clone(),
                    item.host.listen,
                    &anyhow::anyhow!("stream listener stopped unexpectedly"),
                );
            }
        }

        // Phase 1: release sockets that are no longer wanted at all.
        let mut released = false;
        let removed: Vec<SocketAddr> = self
            .http
            .keys()
            .filter(|address| !desired_http.iter().any(|item| item.address == **address))
            .copied()
            .collect();
        for address in removed {
            if let Some(item) = self.http.remove(&address) {
                tracing::info!(%address, "HTTP listener removed");
                self.retire(item.task);
                drop(item.socket);
                released = true;
            }
        }
        let removed: Vec<SocketAddr> = self
            .quic
            .iter()
            .filter(|(address, running)| {
                desired_http
                    .iter()
                    .find(|item| item.address == **address)
                    .is_none_or(|desired| {
                        desired.http3.is_none() || quic_needs_rebind(&running.binding, desired)
                    })
            })
            .map(|(address, _)| *address)
            .collect();
        let mut quic_waits = Vec::new();
        for address in removed {
            if let Some(item) = self.quic.remove(&address) {
                tracing::info!(%address, "HTTP/3 endpoint stopped");
                item.task.stop.cancel();
                quic_waits.push(item.task.handle);
            }
        }
        let wanted_streams: HashMap<&str, &stream::Host> = desired_streams
            .iter()
            .filter(|host| host.enabled)
            .map(|host| (host.id.as_str(), host))
            .collect();
        let removed: Vec<String> = self
            .streams
            .keys()
            .filter(|id| !wanted_streams.contains_key(id.as_str()))
            .cloned()
            .collect();
        for id in removed {
            if let Some(item) = self.streams.remove(&id) {
                tracing::info!(stream = %id, "stream listener removed");
                self.retire(item.task);
                drop(item.socket);
                released = true;
            }
        }
        self.errors.retain(|key, _| {
            if let Some(address) = key.strip_prefix("http:") {
                desired_http
                    .iter()
                    .any(|item| item.address.to_string() == address)
            } else if let Some(address) = key.strip_prefix("http3:") {
                desired_http
                    .iter()
                    .any(|item| item.address.to_string() == address && item.http3.is_some())
            } else if let Some(id) = key.strip_prefix("stream:") {
                wanted_streams.contains_key(id)
            } else {
                false
            }
        });

        // Phase 2: HTTP/HTTPS frontends.
        for binding in &desired_http {
            let key = format!("http:{}", binding.address);
            if let Some(running) = self.http.get(&binding.address) {
                if same_frontend(&running.binding, binding) {
                    self.errors.remove(&key);
                    continue;
                }
                match self.spawn_http(*binding, &running.socket) {
                    Ok(task) => {
                        let mut running = self
                            .http
                            .remove(&binding.address)
                            .expect("running listener");
                        tracing::info!(address = %binding.address, tls = binding.tls, "HTTP listener settings applied live");
                        let old = std::mem::replace(&mut running.task, task);
                        running.binding = *binding;
                        self.http.insert(binding.address, running);
                        self.retire(old);
                        self.errors.remove(&key);
                    }
                    Err(error) => {
                        if strict {
                            return Err(error);
                        }
                        self.fail(
                            key,
                            "http",
                            binding.address.to_string(),
                            binding.address,
                            &error,
                        );
                    }
                }
                continue;
            }
            if !strict && !self.may_retry(&key) {
                continue;
            }
            let result = async {
                self.check_reserved(binding.address)?;
                let socket = bind_tcp(binding.address, released).await.with_context(|| {
                    format!(
                        "cannot bind frontend {} (TLS={}); check local IP, port permissions and conflicts",
                        binding.address, binding.tls
                    )
                })?;
                let task = self.spawn_http(*binding, &socket)?;
                Ok::<_, anyhow::Error>((socket, task))
            }
            .await;
            match result {
                Ok((socket, task)) => {
                    if !strict {
                        tracing::info!(address = %binding.address, tls = binding.tls, "HTTP listener bound live");
                    }
                    self.http.insert(
                        binding.address,
                        HttpRunning {
                            binding: *binding,
                            socket,
                            task,
                        },
                    );
                    self.errors.remove(&key);
                    self.retry_at.remove(&key);
                }
                Err(error) => {
                    if strict {
                        return Err(error);
                    }
                    self.fail(
                        key,
                        "http",
                        binding.address.to_string(),
                        binding.address,
                        &error,
                    );
                }
            }
        }

        // Phase 3: HTTP/3 endpoints. Stopped endpoints that are rebound on
        // the same UDP port must finish closing first.
        let quic_released = !quic_waits.is_empty();
        if quic_released {
            let grace = self.grace + Duration::from_secs(2);
            let _ = tokio::time::timeout(grace, async {
                for handle in quic_waits {
                    let _ = handle.await;
                }
            })
            .await;
        }
        for binding in desired_http.iter().filter(|item| item.http3.is_some()) {
            let key = format!("http3:{}", binding.address);
            if let Some(running) = self.quic.get_mut(&binding.address) {
                // Remaining differences are read live by the endpoint.
                running.binding = *binding;
                self.errors.remove(&key);
                continue;
            }
            if !strict && !self.may_retry(&key) {
                continue;
            }
            match self.spawn_quic(*binding, quic_released).await {
                Ok(task) => {
                    if !strict {
                        tracing::info!(address = %binding.address, "HTTP/3 endpoint bound live");
                    }
                    self.quic.insert(
                        binding.address,
                        QuicRunning {
                            binding: *binding,
                            task,
                        },
                    );
                    self.errors.remove(&key);
                    self.retry_at.remove(&key);
                }
                Err(error) => {
                    if strict {
                        return Err(error);
                    }
                    self.fail(
                        key,
                        "http3",
                        binding.address.to_string(),
                        binding.address,
                        &error,
                    );
                }
            }
        }

        // Phase 4: streams.
        let mut metric_ids: Vec<String> =
            desired_streams.iter().map(|host| host.id.clone()).collect();
        metric_ids.sort();
        for host in desired_streams.iter().filter(|host| host.enabled) {
            let key = format!("stream:{}", host.id);
            if let Some(running) = self.streams.get(&host.id) {
                if running.host == *host {
                    self.errors.remove(&key);
                    continue;
                }
                if running.host.protocol == host.protocol && running.host.listen == host.listen {
                    match self.spawn_stream(host.clone(), &running.socket) {
                        Ok(task) => {
                            let mut running =
                                self.streams.remove(&host.id).expect("running stream");
                            tracing::info!(stream = %host.id, "stream settings applied live");
                            let old = std::mem::replace(&mut running.task, task);
                            running.host = host.clone();
                            self.streams.insert(host.id.clone(), running);
                            self.retire(old);
                            self.errors.remove(&key);
                        }
                        Err(error) => {
                            if strict {
                                return Err(error);
                            }
                            self.fail(key, "stream", host.id.clone(), host.listen, &error);
                        }
                    }
                    continue;
                }
            }
            if !strict && !self.may_retry(&key) {
                continue;
            }
            // New socket: bind it before stopping a previous socket of this
            // stream so a failed change keeps the old listener working. If
            // the old socket itself occupies the address, release it first.
            let mut wait = released;
            let mut socket = self.bind_stream(host, wait).await;
            if let Err(error) = &socket {
                let own_overlap = self.streams.get(&host.id).is_some_and(|running| {
                    running.host.protocol == host.protocol
                        && crate::vhost::socket_overlap(running.host.listen, host.listen)
                });
                if own_overlap && addr_in_use(error) {
                    if let Some(old) = self.streams.remove(&host.id) {
                        self.retire(old.task);
                        drop(old.socket);
                    }
                    wait = true;
                    socket = self.bind_stream(host, wait).await;
                }
            }
            let result = socket.and_then(|socket| {
                let task = self.spawn_stream(host.clone(), &socket)?;
                Ok((socket, task))
            });
            match result {
                Ok((socket, task)) => {
                    if let Some(old) = self.streams.remove(&host.id) {
                        self.retire(old.task);
                        drop(old.socket);
                    }
                    if !strict {
                        tracing::info!(stream = %host.id, listen = %host.listen, "stream listener bound live");
                    }
                    self.streams.insert(
                        host.id.clone(),
                        StreamRunning {
                            host: host.clone(),
                            socket,
                            task,
                        },
                    );
                    self.errors.remove(&key);
                    self.retry_at.remove(&key);
                }
                Err(error) => {
                    if strict {
                        return Err(error);
                    }
                    self.fail(key, "stream", host.id.clone(), host.listen, &error);
                }
            }
        }
        {
            let current = self.app.stream_metrics.load();
            if current
                .keys()
                .any(|id| metric_ids.binary_search(id).is_err())
            {
                let next = current
                    .iter()
                    .filter(|(id, _)| metric_ids.binary_search(id).is_ok())
                    .map(|(id, metrics)| (id.clone(), metrics.clone()))
                    .collect();
                self.app.stream_metrics.store(Arc::new(next));
            }
        }
        self.publish(&desired_http, &desired_streams);
        Ok(())
    }

    /// Publishes what is actually running, in desired order, so that
    /// "pending" in the status API means "could not be applied".
    fn publish(&self, desired_http: &[Listener], desired_streams: &[stream::Host]) {
        let mut active = Vec::with_capacity(desired_http.len());
        for desired in desired_http {
            let Some(http) = self.http.get(&desired.address) else {
                continue;
            };
            let mut binding = http.binding;
            binding.http3 = self
                .quic
                .get(&desired.address)
                .and_then(|quic| quic.binding.http3);
            if binding.http3.is_some() && desired.http3.is_some() {
                binding.http3 = desired.http3;
            }
            active.push(binding);
        }
        self.app.active_listeners.store(Arc::new(active));
        let streams = desired_streams
            .iter()
            .filter_map(|host| {
                if !host.enabled {
                    return Some(host.clone());
                }
                self.streams
                    .get(&host.id)
                    .map(|running| running.host.clone())
            })
            .collect();
        self.app.active_streams.store(Arc::new(streams));
        let mut errors: Vec<ApplyError> = self.errors.values().cloned().collect();
        errors.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
        self.app.listener_errors.store(Arc::new(errors));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener(address: &str) -> Listener {
        Listener {
            address: address.parse().unwrap(),
            tls: true,
            http2: true,
            http2_settings: None,
            h2c: false,
            http3: Some(crate::http3::Settings::default()),
        }
    }

    #[test]
    fn quic_rebind_only_for_socket_level_settings() {
        let old = listener("127.0.0.1:443");
        let mut new = old;
        assert!(!quic_needs_rebind(&old, &new));
        let mut settings = new.http3.unwrap();
        settings.max_concurrent_connections =
            settings.max_concurrent_connections.saturating_sub(1).max(1);
        new.http3 = Some(settings);
        assert!(
            !quic_needs_rebind(&old, &new),
            "lowering the cap is applied live"
        );
        settings.max_concurrent_connections = old.http3.unwrap().max_concurrent_connections + 1;
        new.http3 = Some(settings);
        assert!(quic_needs_rebind(&old, &new));
        let mut buffers = old;
        let mut settings = buffers.http3.unwrap();
        settings.udp_receive_buffer_bytes += 65536;
        buffers.http3 = Some(settings);
        assert!(quic_needs_rebind(&old, &buffers));
    }

    #[tokio::test]
    async fn duplicated_socket_keeps_port_while_task_is_replaced() {
        let socket = bind_tcp("127.0.0.1:0".parse().unwrap(), false)
            .await
            .unwrap();
        let address = socket.local_addr().unwrap();
        let first = tokio_tcp(&socket).unwrap();
        drop(first);
        // The supervisor's copy still owns the port: a connection succeeds
        // and is accepted by a replacement listener on the same socket.
        let client = tokio::spawn(async move { tokio::net::TcpStream::connect(address).await });
        let second = tokio_tcp(&socket).unwrap();
        let (_accepted, _) = tokio::time::timeout(Duration::from_secs(2), second.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(client.await.unwrap().is_ok());
        drop(second);
        drop(socket);
        // After the last copy is closed the port can be bound again.
        assert!(bind_tcp(address, true).await.is_ok());
    }
}
