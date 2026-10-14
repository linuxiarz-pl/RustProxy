fn is_graceful_h2_goaway(error: &(dyn std::error::Error + 'static)) -> bool {
    crate::upstream::is_graceful_h2_goaway(error)
}

fn is_related_h2_close(
    error: &(dyn std::error::Error + 'static),
    backend: &crate::config::CompiledBackend,
) -> bool {
    let chain = format!("{error:?}");
    backend.client.recently_saw_graceful_goaway()
        && chain.contains("Canceled")
        && chain.contains("connection closed")
}

fn upstream_health_error_class(
    error: &(dyn std::error::Error + 'static),
    connect_failure: bool,
    backend: &crate::config::CompiledBackend,
) -> &'static str {
    if is_graceful_h2_goaway(error) {
        "h2_graceful_goaway"
    } else if is_related_h2_close(error, backend) {
        "h2_graceful_close"
    } else {
        upstream_error_class(error, connect_failure)
    }
}
