//! Embedded current-version Markdown guides for the authenticated documentation Reader.
//! Keep this list in sync with docs/README.md. The embedded files must exist at build time.

macro_rules! reader_doc {
    ($path:literal, $category:literal) => {
        (
            $path,
            $category,
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path)),
        )
    };
}

pub(super) static READER_DOCUMENTS: &[(&str, &str, &str)] = &[
    reader_doc!("README.md", "project"),
    reader_doc!("CHANGELOG.md", "project"),
    reader_doc!("ROADMAP.md", "project"),
    reader_doc!("docs/README.md", "guides"),
    reader_doc!("docs/INSTALL.md", "guides"),
    reader_doc!("docs/CONTAINER.md", "guides"),
    reader_doc!("docs/CONFIGURATION.md", "guides"),
    reader_doc!("docs/VHOSTS.md", "guides"),
    reader_doc!("docs/CUSTOM_LOCATIONS.md", "guides"),
    reader_doc!("docs/ACCESS.md", "guides"),
    reader_doc!("docs/WEB_SERVER.md", "guides"),
    reader_doc!("docs/PHP_FPM.md", "guides"),
    reader_doc!("docs/CACHE.md", "guides"),
    reader_doc!("docs/RESPONSE_DELIVERY.md", "guides"),
    reader_doc!("docs/TRANSPORT.md", "guides"),
    reader_doc!("docs/STREAMS.md", "guides"),
    reader_doc!("docs/ACME_PROVIDERS.md", "guides"),
    reader_doc!("docs/DOCKER_DISCOVERY.md", "guides"),
    reader_doc!("docs/INTEGRATIONS.md", "guides"),
    reader_doc!("docs/DASHBOARD.md", "guides"),
    reader_doc!("docs/MONITORING.md", "guides"),
    reader_doc!("docs/LOGS.md", "guides"),
    reader_doc!("docs/BACKUP.md", "guides"),
    reader_doc!("docs/MIGRATION.md", "guides"),
    reader_doc!("docs/SECURITY.md", "guides"),
    reader_doc!("docs/API.md", "guides"),
    reader_doc!("docs/API_ACCESS.md", "guides"),
    reader_doc!("docs/TROUBLESHOOTING.md", "guides"),
];
