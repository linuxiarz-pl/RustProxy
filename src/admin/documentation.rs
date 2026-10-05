//! Authenticated documentation Reader and OpenAPI/Swagger UI on the admin listener.
//! Documentation and vendor assets are embedded at compile time; no runtime filesystem or CDN access.
use axum::{
    response::{Html, IntoResponse, Response},
    Json,
};
use http::StatusCode;
use serde_json::{json, Value};
use std::sync::OnceLock;

// Keep Reader input independent from build-script output. `include_str!` makes every
// document a direct compiler input, so a clean or partially removed target directory
// cannot leave the crate pointing at a missing OUT_DIR artifact.
static READER_DOCUMENTS: &[(&str, &str, &str)] = &[
    (
        "README.md",
        "project",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")),
    ),
    (
        "ROADMAP.md",
        "project",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/ROADMAP.md")),
    ),
    (
        "CHANGELOG.md",
        "project",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/CHANGELOG.md")),
    ),
    (
        "docs/ACME_PROVIDERS.md",
        "guides",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/ACME_PROVIDERS.md"
        )),
    ),
    (
        "docs/ACME_RFC2136.md",
        "historical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/ACME_RFC2136.md")),
    ),
    (
        "docs/API.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/API.md")),
    ),
    (
        "docs/API_ACCESS.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/API_ACCESS.md")),
    ),
    (
        "docs/ARCHITECTURE.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/ARCHITECTURE.md")),
    ),
    (
        "docs/CACHE.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/CACHE.md")),
    ),
    (
        "docs/CACHE_DIAGNOSTICS.md",
        "technical",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/CACHE_DIAGNOSTICS.md"
        )),
    ),
    (
        "docs/CHANGELOG_TECHNICAL_ARCHIVE.md",
        "historical",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/CHANGELOG_TECHNICAL_ARCHIVE.md"
        )),
    ),
    (
        "docs/CONTAINER.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/CONTAINER.md")),
    ),
    (
        "docs/CUSTOM_LOCATIONS.md",
        "guides",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/CUSTOM_LOCATIONS.md"
        )),
    ),
    (
        "docs/DOCKER_DISCOVERY.md",
        "guides",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/DOCKER_DISCOVERY.md"
        )),
    ),
    (
        "docs/ERROR_LOGGING.md",
        "technical",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/ERROR_LOGGING.md"
        )),
    ),
    (
        "docs/HTTP3.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/HTTP3.md")),
    ),
    (
        "docs/INSTALL.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/INSTALL.md")),
    ),
    (
        "docs/INTEGRATIONS_040.md",
        "historical",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/INTEGRATIONS_040.md"
        )),
    ),
    (
        "docs/LIVE_LOGS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/LIVE_LOGS.md")),
    ),
    (
        "docs/MANAGEMENT.md",
        "historical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/MANAGEMENT.md")),
    ),
    (
        "docs/MIGRATION.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/MIGRATION.md")),
    ),
    (
        "docs/MOCK_AUTH.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/MOCK_AUTH.md")),
    ),
    (
        "docs/MOCK_SERVER.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/MOCK_SERVER.md")),
    ),
    (
        "docs/NOT_FOUND_HOSTS.md",
        "guides",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/NOT_FOUND_HOSTS.md"
        )),
    ),
    (
        "docs/NPM_MIGRATION.md",
        "guides",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/NPM_MIGRATION.md"
        )),
    ),
    (
        "docs/PHP_FPM.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/PHP_FPM.md")),
    ),
    (
        "docs/PROMETHEUS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/PROMETHEUS.md")),
    ),
    (
        "docs/README.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/README.md")),
    ),
    (
        "docs/REDIRECTS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/REDIRECTS.md")),
    ),
    (
        "docs/REFERENCES.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/REFERENCES.md")),
    ),
    (
        "docs/RENEWAL.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/RENEWAL.md")),
    ),
    (
        "docs/ROADMAP_HISTORY.md",
        "historical",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/ROADMAP_HISTORY.md"
        )),
    ),
    (
        "docs/SECRET_STORE_BACKUP.md",
        "guides",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/SECRET_STORE_BACKUP.md"
        )),
    ),
    (
        "docs/SECURITY.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/SECURITY.md")),
    ),
    (
        "docs/SECURITY_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/SECURITY_AUDIT.md"
        )),
    ),
    (
        "docs/SETTINGS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/SETTINGS.md")),
    ),
    (
        "docs/STREAMS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/STREAMS.md")),
    ),
    (
        "docs/TEST_REPORT.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/TEST_REPORT.md")),
    ),
    (
        "docs/TODO.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/TODO.md")),
    ),
    (
        "docs/TRANSFORM.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/TRANSFORM.md")),
    ),
    (
        "docs/TRANSPORT.md",
        "technical",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/TRANSPORT.md")),
    ),
    (
        "docs/V0.21.0_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.21.0_AUDIT.md"
        )),
    ),
    (
        "docs/V0.22.0_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.22.0_AUDIT.md"
        )),
    ),
    (
        "docs/V0.22.1_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.22.1_AUDIT.md"
        )),
    ),
    (
        "docs/V0.22.2_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.22.2_AUDIT.md"
        )),
    ),
    (
        "docs/V0.22.3_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.22.3_AUDIT.md"
        )),
    ),
    (
        "docs/V0.23.0_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.23.0_AUDIT.md"
        )),
    ),
    (
        "docs/V0.23.1_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.23.1_AUDIT.md"
        )),
    ),
    (
        "docs/V0.23.2_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.23.2_AUDIT.md"
        )),
    ),
    (
        "docs/V0.23.3_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.23.3_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.0_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.0_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.1_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.1_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.3_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.3_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.4_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.4_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.5_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.5_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.6_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.6_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.7_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.7_AUDIT.md"
        )),
    ),
    (
        "docs/V0.24.8_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.24.8_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.0_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.0_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.1_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.1_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.5_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.5_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.4_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.4_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.3_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.3_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.2_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.2_AUDIT.md"
        )),
    ),
    (
        "docs/V0.25.0_SECURITY_PREPROD_AUDIT.md",
        "audits",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/V0.25.0_SECURITY_PREPROD_AUDIT.md"
        )),
    ),
    (
        "docs/VHOSTS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/VHOSTS.md")),
    ),
    (
        "docs/VHOST_ACCESS.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/VHOST_ACCESS.md")),
    ),
    (
        "docs/WEB_SERVER.md",
        "guides",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/WEB_SERVER.md")),
    ),
];

pub(super) async fn index() -> Html<&'static str> {
    Html(include_str!("web/docs.html"))
}

pub(super) async fn script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("web/docs.js"),
    )
}

pub(super) async fn style() -> impl IntoResponse {
    (
        [("content-type", "text/css; charset=utf-8")],
        include_str!("web/docs.css"),
    )
}

fn reader_bundle() -> &'static [u8] {
    static BUNDLE: OnceLock<Vec<u8>> = OnceLock::new();
    BUNDLE
        .get_or_init(|| {
            let documents: Vec<_> = READER_DOCUMENTS
                .iter()
                .copied()
                .map(|(path, category, content)| {
                    let file_name = path.rsplit('/').next().unwrap_or(path);
                    let title = content
                        .lines()
                        .find_map(|line| line.strip_prefix("# "))
                        .filter(|title| !title.trim().is_empty())
                        .unwrap_or_else(|| file_name.trim_end_matches(".md"));
                    json!({
                        "path": path,
                        "title": title,
                        "category": category,
                        "content": content,
                    })
                })
                .collect();
            serde_json::to_vec(&json!({ "documents": documents }))
                .expect("embedded documentation must serialize")
        })
        .as_slice()
}

pub(super) async fn content() -> impl IntoResponse {
    (
        [("content-type", "application/json; charset=utf-8")],
        reader_bundle(),
    )
}

pub(super) async fn schema() -> Json<Value> {
    static DOCUMENT: OnceLock<Value> = OnceLock::new();
    Json(
        DOCUMENT
            .get_or_init(|| {
                let mut value: Value = serde_json::from_str(include_str!("openapi.json"))
                    .expect("validated embedded OpenAPI");
                value["info"]["version"] = Value::String(env!("CARGO_PKG_VERSION").into());
                value
            })
            .clone(),
    )
}

pub(super) fn asset(name: &'static str) -> Response {
    // Bytes are embedded for debug AND release, and always served through the
    // authenticated router. Never read a file or fetch a CDN on an HTTP request.
    let (content_type, bytes): (&'static str, &'static [u8]) = match name {
        "swagger-ui-bundle.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/swagger-ui/swagger-ui-bundle.js")),
        ),
        "swagger-ui.css" => (
            "text/css; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/swagger-ui/swagger-ui.css")),
        ),
        "licenses.txt" => (
            "text/plain; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/swagger-ui/licenses.txt")),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([("content-type", content_type)], bytes).into_response()
}

#[cfg(test)]
include!("documentation/tests.rs");
