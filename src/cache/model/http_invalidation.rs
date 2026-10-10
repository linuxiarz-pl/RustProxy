// A strict, human-editable IP/CIDR policy. The caller supplies only a client IP
// produced by the existing forwarding trust boundary, never an arbitrary header.
fn parse_invalidation_cidr(value: &str) -> anyhow::Result<ipnet::IpNet> {
    let value = value.trim();
    if let Ok(ip) = value.parse::<std::net::IpAddr>() {
        return Ok(ipnet::IpNet::from(ip));
    }
    value.parse::<ipnet::IpNet>().map_err(|_| anyhow::anyhow!("invalid HTTP invalidation IP/CIDR: {value}"))
}
impl Settings {
    fn validate_http_invalidation_allowlist(&self) -> anyhow::Result<()> {
        ensure!(
            self.http_invalidation_allowed_cidrs.len() <= 32,
            "cache.http_invalidation_allowed_cidrs allows at most 32 entries"
        );
        let mut networks = std::collections::HashSet::new();
        for input in &self.http_invalidation_allowed_cidrs {
            ensure!(input.len() <= 64, "HTTP invalidation address too long");
            let net = parse_invalidation_cidr(input)?;
            ensure!(net.prefix_len() > 0, "HTTP invalidation cannot authorize the entire Internet");
            ensure!(networks.insert(net), "duplicate HTTP invalidation IP/CIDR");
        }
        Ok(())
    }
    pub fn permits_http_invalidation(&self, client: std::net::IpAddr) -> bool {
        let client = crate::vhost::canonical_ip(client);
        self.http_invalidation_allowed_cidrs.iter().any(|value| {
            parse_invalidation_cidr(value).ok().is_some_and(|network| network.contains(&client))
        })
    }
}
