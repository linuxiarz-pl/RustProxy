// Custom-location redirect model.
fn redirect_status() -> u16 {
    302
}
fn preserve_redirect_query() -> bool {
    true
}

/// Local redirect action for a custom location. `rewrite_pattern` is optional;
/// when present it is applied to the normalized request path and supports the
/// Rust regex replacement syntax (`$1`, `${name}`, ...).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocationRedirect {
    #[serde(default = "redirect_status")]
    pub status: u16,
    pub target: String,
    #[serde(default)]
    pub rewrite_pattern: Option<String>,
    #[serde(default = "preserve_redirect_query")]
    pub preserve_query: bool,
}
impl Default for LocationRedirect {
    fn default() -> Self {
        Self {
            status: redirect_status(),
            target: String::new(),
            rewrite_pattern: None,
            preserve_query: preserve_redirect_query(),
        }
    }
}


