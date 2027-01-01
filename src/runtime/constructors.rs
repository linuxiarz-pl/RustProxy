impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Store,
        snapshot: Snapshot,
        policy: ValidationPolicy,
        auth: Arc<crate::auth::Auth>,
        max_inflight: usize,
        header_timeout: Duration,
        body_idle_timeout: Duration,
        websocket_idle_timeout: Duration,
    ) -> Arc<Self> {
        let defaults = (policy.proxy_addr, policy.tls_addr);
        Self::new_with_defaults(
            store,
            snapshot,
            policy,
            auth,
            max_inflight,
            header_timeout,
            body_idle_timeout,
            websocket_idle_timeout,
            defaults,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_defaults(
        store: Store,
        snapshot: Snapshot,
        policy: ValidationPolicy,
        auth: Arc<crate::auth::Auth>,
        max_inflight: usize,
        header_timeout: Duration,
        body_idle_timeout: Duration,
        websocket_idle_timeout: Duration,
        startup_listeners: (std::net::SocketAddr, Option<std::net::SocketAddr>),
    ) -> Arc<Self> {
        Self::new_with_defaults_geoip(
            store,
            snapshot,
            policy,
            auth,
            max_inflight,
            header_timeout,
            body_idle_timeout,
            websocket_idle_timeout,
            startup_listeners,
            Arc::new(crate::geoip::Database::empty()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_defaults_geoip(
        store: Store,
        snapshot: Snapshot,
        policy: ValidationPolicy,
        auth: Arc<crate::auth::Auth>,
        max_inflight: usize,
        header_timeout: Duration,
        body_idle_timeout: Duration,
        websocket_idle_timeout: Duration,
        startup_listeners: (std::net::SocketAddr, Option<std::net::SocketAddr>),
        geoip: Arc<crate::geoip::Database>,
    ) -> Arc<Self> {
        Self::new_with_startup_locks_geoip(
            store,
            snapshot,
            policy,
            auth,
            max_inflight,
            header_timeout,
            body_idle_timeout,
            websocket_idle_timeout,
            startup_listeners,
            crate::settings::StartupLocks::default(),
            geoip,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_startup_locks_geoip(
        store: Store,
        snapshot: Snapshot,
        policy: ValidationPolicy,
        auth: Arc<crate::auth::Auth>,
        max_inflight: usize,
        header_timeout: Duration,
        body_idle_timeout: Duration,
        websocket_idle_timeout: Duration,
        startup_listeners: (std::net::SocketAddr, Option<std::net::SocketAddr>),
        startup_locks: crate::settings::StartupLocks,
        geoip: Arc<crate::geoip::Database>,
    ) -> Arc<Self> {
        let shutdown = tokio_util::sync::CancellationToken::new();
        let diagnostics = crate::diagnostics::Diagnostics::start(shutdown.clone());
        let docker = crate::docker::Manager::new();
        let cache_data_root = policy
            .cert_dir
            .as_ref()
            .and_then(|path| path.parent())
            .map(std::path::Path::to_path_buf);
        let cache = crate::cache::Cache::start_with_scope_revisions(
            cache_revision(&snapshot.envelope.config),
            cache_data_root,
            snapshot.envelope.config.cache.clone(),
            shutdown.clone(),
            vhost_cache_revisions(&snapshot.envelope.config),
        );
        cache.set_control_revision(snapshot.envelope.revision);
        let cache_invalidation = Arc::new(crate::cache::MaintenanceGate::new(
            snapshot.envelope.config.cache.invalidation_concurrency,
        ));
        let active_listeners = snapshot.listeners.clone();
        let active_streams = snapshot.envelope.config.streams.clone();
        let stream_metrics = active_streams
            .iter()
            .map(|stream| {
                (
                    stream.id.clone(),
                    Arc::new(crate::stream::Metrics::default()),
                )
            })
            .collect();
        let active_prometheus = snapshot.envelope.config.prometheus.clone();
        let log_settings = snapshot.envelope.config.logging.clone();
        let mut active_administration = snapshot.envelope.config.administration.clone();
        let active_administration_tls_policy = snapshot.envelope.config.tls.policy.clone();
        let active_administration_certificate_files = active_administration
            .certificate_id
            .as_deref()
            .and_then(|id| {
                snapshot
                    .envelope
                    .config
                    .tls
                    .certificates
                    .iter()
                    .find(|certificate| certificate.id == id)
            })
            .map(|certificate| (certificate.cert_file.clone(), certificate.key_file.clone()));
        active_administration.listen = Some(policy.admin_addr);
        if let Some(id) = active_administration.certificate_id.as_deref() {
            if let Some(certificate) = snapshot
                .envelope
                .config
                .tls
                .certificates
                .iter()
                .find(|certificate| certificate.id == id)
            {
                active_administration
                    .allowed_hosts
                    .extend(certificate.hosts.clone());
            }
        }
        active_administration.include_public_origin_host();
        active_administration.allowed_hosts.sort();
        active_administration.allowed_hosts.dedup();
        let logs = Logs::start(log_settings, shutdown.clone());
        let traffic = crate::traffic::Analytics::start(shutdown.clone());
        let app = Arc::new(Self {
            basic_workers: Arc::new(Semaphore::new(2)),
            basic_limits: Default::default(),
            active_prometheus,
            prometheus_token_hash: arc_swap::ArcSwapOption::from(None),
            active_administration,
            active_administration_tls_policy,
            active_administration_certificate_files,
            max_inflight,
            client_connections: Default::default(),
            active_listeners: ArcSwap::from_pointee(active_listeners),
            active_streams: ArcSwap::from_pointee(active_streams),
            stream_metrics: ArcSwap::from_pointee(stream_metrics),
            listener_errors: ArcSwap::from_pointee(Vec::new()),
            listener_changes: tokio::sync::Notify::new(),
            cache,
            geoip: ArcSwap::from(geoip),
            rate_limiter: Arc::new(crate::rate_limit::Limiter::new()),
            acme: crate::acme::Manager::new(),
            diagnostics,
            docker,
            config: ArcSwap::from_pointee(snapshot),
            store,
            policy,
            startup_listeners,
            startup_locks,
            auth,
            viewer_slots: Arc::new(Semaphore::new(8)),
            certificate_slots: Arc::new(Semaphore::new(2)),
            cache_invalidation,
            metrics: Arc::new(Metrics::default()),
            transform_metrics: Arc::new(crate::transform::Metrics::default()),
            traffic,
            logs,
            software_update: Arc::new(crate::update_check::SharedStatus::default()),
            shutdown,
            tunnels: tokio_util::task::TaskTracker::new(),
            tunnel_registry: Arc::new(crate::proxy::websocket::TunnelRegistry::default()),
            websocket_idle_timeout,
            inflight: Arc::new(RequestSlots::new(max_inflight)),
            started: Instant::now(),
            header_timeout,
            body_idle_timeout,
            config_file: Mutex::new(None),
            update_lock: Mutex::new(()),
            docker_applied: std::sync::Mutex::new(None),
            update_slots: Arc::new(Semaphore::new(8)),
        });
        let weak = Arc::downgrade(&app);
        let shutdown = app.shutdown.clone();
        app.tunnels
            .spawn(crate::balance::health_loop(weak, shutdown));
        if !headless_enabled() {
            app.tunnels.spawn(crate::acme::renewal_loop(
                Arc::downgrade(&app),
                app.shutdown.clone(),
            ));
            if !cfg!(test) {
                app.tunnels
                    .spawn(crate::acme::runtime_setup_once(Arc::downgrade(&app)));
            }
        }
        app.tunnels.spawn(crate::local_metrics::sampler(
            Arc::downgrade(&app),
            app.shutdown.clone(),
        ));
        app.tunnels.spawn(crate::docker::poll_loop(
            Arc::downgrade(&app),
            app.shutdown.clone(),
        ));
        let trim_shutdown = app.shutdown.clone();
        let trim_app = Arc::downgrade(&app);
        app.tunnels.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            tick.tick().await;
            loop {
                tokio::select! {
                    _ = trim_shutdown.cancelled() => break,
                    _ = tick.tick() => {
                        if let Some(app) = trim_app.upgrade() {
                            app.rate_limiter.maintenance();
                        }
                        let _ = tokio::task::spawn_blocking(crate::diagnostics::trim_allocator).await;
                    }
                }
            }
        });
        app
    }
}
