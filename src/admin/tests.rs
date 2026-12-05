mod tests {
    use super::*;
    use crate::{
        config::{self, Config, ValidationPolicy},
        db::Store,
    };
    use axum::body::Body;
    use http::Request;
    use tower::ServiceExt;
    async fn fixture() -> (Router, Store, tempfile::TempDir, String, String) {
        fixture_with_config(Config::default()).await
    }
    async fn fixture_with_config(
        config: Config,
    ) -> (Router, Store, tempfile::TempDir, String, String) {
        fixture_with_metrics_dir(config, false).await
    }
    async fn fixture_with_metrics_dir(
        config: Config,
        with_data_dir: bool,
    ) -> (Router, Store, tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let policy = ValidationPolicy {
            tls_addr: None,
            cert_dir: None,
            data_dir: with_data_dir.then(|| dir.path().to_path_buf()),
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        };
        let store = Store::open(&dir.path().join("db"), &config).await.unwrap();
        store
            .initialize_admin("owner", "unused-test-hash", "test")
            .await
            .unwrap();
        let auth = auth::Auth::new(store.clone(), dir.path().to_path_buf())
            .await
            .unwrap();
        let issued = store
            .create_session(1, "browser", None)
            .await
            .unwrap()
            .unwrap();
        let snapshot = config::compile(config, 0, &policy).unwrap();
        let state = App::new(
            store.clone(),
            snapshot,
            policy,
            auth,
            10,
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(300),
        );
        (
            router(state),
            store,
            dir,
            issued.secret,
            issued.session.csrf,
        )
    }
    async fn fixture_with_certificate_storage(
        config: Config,
    ) -> (Router, Store, tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let certificate_directory = dir.path().join("certs");
        crate::tls::initialize_default(&certificate_directory).unwrap();
        let policy = ValidationPolicy {
            tls_addr: None,
            cert_dir: Some(certificate_directory),
            data_dir: None,
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
        };
        let store = Store::open(&dir.path().join("db"), &config).await.unwrap();
        store
            .initialize_admin("owner", "unused-test-hash", "test")
            .await
            .unwrap();
        let auth = auth::Auth::new(store.clone(), dir.path().to_path_buf())
            .await
            .unwrap();
        let issued = store
            .create_session(1, "browser", None)
            .await
            .unwrap()
            .unwrap();
        let snapshot = config::compile(config, 0, &policy).unwrap();
        let state = App::new(
            store.clone(),
            snapshot,
            policy,
            auth,
            10,
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(300),
        );
        (
            router(state),
            store,
            dir,
            issued.secret,
            issued.session.csrf,
        )
    }
    fn request(path: &str) -> http::request::Builder {
        Request::builder()
            .uri(path)
            .header("host", "127.0.0.1:9090")
    }
    async fn json_body(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    include!("cache_api_tests.rs");
    include!("certificate_inspection_tests.rs");
    include!("certificate_tests.rs");
    include!("config_section_tests.rs");
    include!("local_metrics_tests.rs");
    include!("origin_tests.rs");
    include!("panel_asset_tests.rs");
    include!("policy_access_tests.rs");
    include!("preferences_tests.rs");
    include!("session_access_tests.rs");
    include!("status_api_tests.rs");
    include!("stored_log_tests.rs");
}
