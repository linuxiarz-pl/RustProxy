// Active checks are only started for explicit verification modes. Probes are
// bounded globally and use the serving task's cancellation token.
fn probe_permits() -> &'static Arc<Semaphore> {
    static PERMITS: std::sync::OnceLock<Arc<Semaphore>> = std::sync::OnceLock::new();
    PERMITS.get_or_init(|| Arc::new(Semaphore::new(16)))
}
fn spawn_health(pool: Arc<Pool>, tasks: &mut JoinSet<()>, shutdown: CancellationToken) {
    for backend in &pool.backends {
        if backend.health.mode == HealthMode::Off
            || (backend.health.mode == HealthMode::UdpProbe && backend.health.expect_hex.is_none())
        {
            continue;
        }
        let backend = backend.clone();
        let stop = shutdown.clone();
        tasks.spawn(async move {
            let interval = Duration::from_secs(backend.health.interval_seconds);
            loop {
                let permit = tokio::select! {
                    _ = stop.cancelled() => break,
                    result = probe_permits().clone().acquire_owned() => match result { Ok(p) => p, Err(_) => break },
                };
                let check = check_backend(&backend);
                let result = tokio::select! {
                    _ = stop.cancelled() => break,
                    result = check => result,
                };
                drop(permit);
                record_probe(&backend, result);
                tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(interval) => {} }
            }
        });
    }
}
async fn check_backend(backend: &RuntimeBackend) -> std::result::Result<u64, String> {
    let began = Instant::now();
    let timeout = Duration::from_millis(backend.health.timeout_ms);
    match backend.health.mode {
        HealthMode::TcpConnect => {
            match tokio::time::timeout(timeout, TcpStream::connect(backend.address)).await {
                Ok(Ok(stream)) => {
                    drop(stream);
                    Ok(began.elapsed().as_millis() as u64)
                }
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("TCP connect timeout".into()),
            }
        }
        HealthMode::UdpProbe => {
            let payload =
                decode_probe_hex(&backend.health.payload_hex).map_err(|e| e.to_string())?;
            let expected = decode_probe_hex(backend.health.expect_hex.as_deref().unwrap_or(""))
                .map_err(|e| e.to_string())?;
            // Socket connect alone can succeed even when the remote UDP service is absent.
            let local = match backend.address {
                SocketAddr::V4(_) => "0.0.0.0:0",
                SocketAddr::V6(_) => "[::]:0",
            };
            let socket = UdpSocket::bind(local).await.map_err(|e| e.to_string())?;
            socket
                .connect(backend.address)
                .await
                .map_err(|e| e.to_string())?;
            tokio::time::timeout(timeout, async {
                socket.send(&payload).await.map_err(|e| e.to_string())?;
                let mut buf = [0u8; 512];
                let received = socket.recv(&mut buf).await.map_err(|e| e.to_string())?;
                if buf[..received] != expected {
                    return Err("UDP response mismatch".into());
                }
                Ok(began.elapsed().as_millis() as u64)
            })
            .await
            .map_err(|_| "UDP probe timeout".to_owned())?
        }
        HealthMode::Off => Err("health checking disabled".into()),
    }
}
fn record_probe(backend: &RuntimeBackend, result: std::result::Result<u64, String>) {
    let mut observation = backend
        .observation
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    observation.last_checked_unix_ms = Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    );
    match result {
        Ok(latency_ms) => {
            observation.successful += 1;
            observation.rises = observation.rises.saturating_add(1);
            observation.falls = 0;
            observation.last_result = Some("success");
            observation.latency_ms = Some(latency_ms);
            if observation.rises >= backend.health.rise {
                backend.state.store(HEALTH_HEALTHY, Ordering::Relaxed);
            }
        }
        Err(error) => {
            observation.failed += 1;
            observation.falls = observation.falls.saturating_add(1);
            observation.rises = 0;
            observation.last_result = Some("failure");
            observation.last_error = Some(error.chars().take(192).collect());
            observation.latency_ms = None;
            if observation.falls >= backend.health.fall {
                backend.state.store(HEALTH_UNHEALTHY, Ordering::Relaxed);
            }
        }
    }
}
