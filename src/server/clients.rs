//! Keeps part of the connection limit free for other clients when one client opens many.
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

#[derive(Debug, Default)]
struct Open {
    total: usize,
    clients: HashMap<IpAddr, usize>,
}
#[derive(Debug, Default)]
pub struct ClientConnections {
    /// The connection limit these connections share; 0 switches the check off.
    limit: AtomicUsize,
    open: Mutex<Open>,
}
impl ClientConnections {
    pub fn new(limit: usize) -> Arc<Self> {
        let clients = Arc::new(Self::default());
        clients.set_limit(limit);
        clients
    }
    pub fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::Relaxed);
    }
    /// `None` when less than a quarter of the limit is free and this client already has more
    /// than an eighth of it. `exempt` is only asked then.
    pub fn open(
        self: &Arc<Self>,
        address: IpAddr,
        exempt: impl FnOnce() -> bool,
    ) -> Option<ClientConnection> {
        let limit = self.limit.load(Ordering::Relaxed);
        let client = crate::vhost::client_network(address);
        let refused = |open: &Open| {
            limit > 0
                && open.total >= limit - limit / 4
                && open.clients.get(&client).copied().unwrap_or(0) >= (limit / 8).max(1)
        };
        let crowded = refused(&self.lock());
        if crowded && !address.is_loopback() && !exempt() {
            return None;
        }
        let mut open = self.lock();
        open.total += 1;
        *open.clients.entry(client).or_default() += 1;
        Some(ClientConnection {
            owner: self.clone(),
            client,
        })
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}
/// One open connection; counted until it is dropped.
#[derive(Debug)]
pub struct ClientConnection {
    owner: Arc<ClientConnections>,
    client: IpAddr,
}
impl Drop for ClientConnection {
    fn drop(&mut self) {
        let mut open = self.owner.lock();
        open.total = open.total.saturating_sub(1);
        if let Some(count) = open.clients.get_mut(&self.client) {
            *count -= 1;
            if *count == 0 {
                open.clients.remove(&self.client);
            }
        }
    }
}
/// Proxies in front open connections for many clients and keep the full limit.
pub(crate) fn shared_sender(snapshot: &crate::config::Snapshot, address: IpAddr) -> bool {
    snapshot.forwarding.trusted(address)
        || crate::proxy_protocol::trusts(&snapshot.proxy_senders, address)
        || (crate::forwarding::cloudflare_address(address)
            && snapshot
                .envelope
                .config
                .vhosts
                .iter()
                .any(|host| host.cloudflare_client_ip))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_client_cannot_take_every_connection() {
        let connections = ClientConnections::new(64);
        let (greedy, other) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        let held: Vec<_> = std::iter::from_fn(|| connections.open(greedy, || false)).collect();
        assert_eq!(held.len(), 48);
        let others: Vec<_> = (0..8)
            .map(|_| connections.open(other, || false).unwrap())
            .collect();
        assert!(connections.open(other, || false).is_none());
        assert!(connections.open(greedy, || true).is_some());
        drop((held, others));
        assert!(connections.open(greedy, || false).is_some());
        assert!(connections.lock().clients.is_empty());
    }
}
