use super::panel_content::PanelContent;
use crate::runtime::App;
use axum::{
    extract::{Request, State},
    response::{IntoResponse, Response},
};
use http::StatusCode;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, OnceLock},
};

struct Asset {
    mime: &'static str,
    raw: &'static str,
    content: OnceLock<PanelContent>,
}

const JS: &str = "text/javascript; charset=utf-8";
const JSON: &str = "application/json; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const SVG: &str = "image/svg+xml";

static ASSETS: LazyLock<HashMap<&'static str, Asset>> = LazyLock::new(|| {
    let entries: [(&'static str, &'static str, &'static str); 22] = [
        ("/assets/login.js", JS, include_str!("web/login.js")),
        (
            "/assets/login-langs.json",
            JSON,
            include_str!(concat!(env!("OUT_DIR"), "/login-langs.json")),
        ),
        (
            "/assets/langs.json",
            JSON,
            include_str!(concat!(env!("OUT_DIR"), "/langs.json")),
        ),
        ("/assets/app.js", JS, super::admin_app_javascript()),
        (
            "/assets/management.js",
            JS,
            include_str!("web/management.js"),
        ),
        ("/assets/drafts.js", JS, include_str!("web/drafts.js")),
        (
            "/assets/integrations.js",
            JS,
            include_str!("web/integrations.js"),
        ),
        (
            "/assets/traffic-panel.js",
            JS,
            include_str!("web/traffic-panel.js"),
        ),
        (
            "/assets/cache-panel.js",
            JS,
            include_str!("web/cache-panel.js"),
        ),
        (
            "/assets/transform-panel.js",
            JS,
            include_str!("web/transform-panel.js"),
        ),
        ("/assets/file-logs.js", JS, include_str!("web/file-logs.js")),
        ("/assets/settings.js", JS, include_str!("web/settings.js")),
        ("/assets/acme.js", JS, include_str!("web/acme.js")),
        ("/assets/vhosts.js", JS, super::admin_vhosts_javascript()),
        (
            "/assets/web-server-profiles.js",
            JS,
            include_str!("web/web-server-profiles.js"),
        ),
        (
            "/assets/web-server.js",
            JS,
            include_str!("web/web-server.js"),
        ),
        ("/assets/docker.js", JS, include_str!("web/docker.js")),
        ("/assets/streams.js", JS, include_str!("web/streams.js")),
        ("/assets/redirects.js", JS, include_str!("web/redirects.js")),
        ("/assets/host404.js", JS, include_str!("web/host404.js")),
        (
            "/assets/style.css",
            CSS,
            include_str!(concat!(env!("OUT_DIR"), "/panel-style.css")),
        ),
        ("/favicon.svg", SVG, include_str!("web/favicon.svg")),
    ];
    entries
        .into_iter()
        .map(|(path, mime, raw)| {
            (
                path,
                Asset {
                    mime,
                    raw,
                    content: OnceLock::new(),
                },
            )
        })
        .collect()
});

const FONTS: [(&str, &[u8]); 12] = [
    ("geist-latin.woff2", include_bytes!("web/fonts/geist-latin.woff2")),
    ("geist-latin-ext.woff2", include_bytes!("web/fonts/geist-latin-ext.woff2")),
    ("geist-mono-latin.woff2", include_bytes!("web/fonts/geist-mono-latin.woff2")),
    ("geist-mono-latin-ext.woff2", include_bytes!("web/fonts/geist-mono-latin-ext.woff2")),
    ("ibm-plex-sans-latin.woff2", include_bytes!("web/fonts/ibm-plex-sans-latin.woff2")),
    ("ibm-plex-sans-latin-ext.woff2", include_bytes!("web/fonts/ibm-plex-sans-latin-ext.woff2")),
    ("manrope-latin.woff2", include_bytes!("web/fonts/manrope-latin.woff2")),
    ("manrope-latin-ext.woff2", include_bytes!("web/fonts/manrope-latin-ext.woff2")),
    (
        "atkinson-hyperlegible-next-latin.woff2",
        include_bytes!("web/fonts/atkinson-hyperlegible-next-latin.woff2"),
    ),
    (
        "atkinson-hyperlegible-next-latin-ext.woff2",
        include_bytes!("web/fonts/atkinson-hyperlegible-next-latin-ext.woff2"),
    ),
    ("jetbrains-mono-latin.woff2", include_bytes!("web/fonts/jetbrains-mono-latin.woff2")),
    (
        "jetbrains-mono-latin-ext.woff2",
        include_bytes!("web/fonts/jetbrains-mono-latin-ext.woff2"),
    ),
];

pub(super) fn font_path(path: &str) -> bool {
    path.strip_prefix("/assets/fonts/")
        .is_some_and(|name| FONTS.iter().any(|(file, _)| *file == name))
}

pub(super) async fn serve_font(
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    let Some((_, bytes)) = FONTS.iter().find(|(file, _)| *file == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (http::header::CONTENT_TYPE, "font/woff2"),
            (http::header::CONTENT_LENGTH, &bytes.len().to_string()),
        ],
        *bytes,
    )
        .into_response()
}

pub(super) async fn serve(State(state): State<Arc<App>>, request: Request) -> Response {
    let resolved = super::fingerprinted_path(request.uri().path(), "/assets/");
    let path = match resolved.as_deref() {
        Some(path) => path,
        None if matches!(
            request.uri().path(),
            "/assets/login-langs.json" | "/assets/langs.json" | "/favicon.svg"
        ) =>
        {
            request.uri().path()
        }
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let Some(asset) = ASSETS.get(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let snapshot = state.config.load();
    let codecs = &snapshot.envelope.config.administration.panel_compression;
    asset
        .content
        .get_or_init(|| PanelContent::new(asset.raw))
        .response(request.headers(), codecs, asset.mime)
}
