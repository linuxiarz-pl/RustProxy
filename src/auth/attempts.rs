use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(60);
const PER_CLIENT: u32 = 10;
const MAX_CLIENTS: usize = 4096;

/// Login attempts of each client address, so that one client cannot lock out the others.
#[derive(Default)]
pub(super) struct Attempts(Mutex<HashMap<IpAddr, (Instant, u32)>>);

impl Attempts {
    pub(super) fn admit(&self, client: IpAddr) -> bool {
        let client = crate::vhost::client_network(client);
        let mut clients = self.0.lock().unwrap_or_else(|e| e.into_inner());
        clients.retain(|_, (started, _)| started.elapsed() < WINDOW);
        if clients.len() >= MAX_CLIENTS && !clients.contains_key(&client) {
            return false;
        }
        let entry = clients.entry(client).or_insert((Instant::now(), 0));
        entry.1 = entry.1.saturating_add(1);
        entry.1 <= PER_CLIENT
    }
    pub(super) fn clear(&self, client: IpAddr) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&crate::vhost::client_network(client));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_client_cannot_lock_out_another() {
        let attempts = Attempts::default();
        let (bad, good) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        assert!((0..PER_CLIENT).all(|_| attempts.admit(bad)));
        assert!(!attempts.admit(bad));
        assert!(attempts.admit(good));
        attempts.clear(bad);
        assert!(attempts.admit(bad));
    }
    #[test]
    fn addresses_of_one_ipv6_network_count_together() {
        let attempts = Attempts::default();
        for host in 1..=PER_CLIENT {
            assert!(attempts.admit(format!("2001:db8::{host}").parse().unwrap()));
        }
        assert!(!attempts.admit("2001:db8::ffff".parse().unwrap()));
        assert!(attempts.admit("2001:db8:0:1::1".parse().unwrap()));
    }
}
