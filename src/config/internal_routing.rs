impl Snapshot {
    /// Resolve a vhost-local internal named location. Internal locations are
    /// deliberately excluded from ordinary URI matching and can only be reached
    /// by an explicit internal dispatch such as an error fallback.
    pub fn select_internal_on(
        &self,
        host: &str,
        vhost_id: &str,
        target: &str,
        local: SocketAddr,
        tls: bool,
    ) -> Option<&CompiledRoute> {
        for pattern in Self::host_patterns(host) {
            let owns_host = self.fallbacks.get(&pattern).is_some_and(|routes| {
                routes.iter().any(|route| {
                    route.frontend.as_ref().is_some_and(|frontend| frontend.id == vhost_id)
                        && route.bindings.iter().any(|binding| binding.matches(local, tls))
                })
            });
            if !owns_host {
                continue;
            }
            return self.routes.get(&pattern).and_then(|routes| {
                routes.iter().find(|route| {
                    route.internal
                        && route.name == target
                        && route.frontend.as_ref().is_some_and(|frontend| frontend.id == vhost_id)
                        && route.bindings.iter().any(|binding| binding.matches(local, tls))
                })
            });
        }
        None
    }
}
