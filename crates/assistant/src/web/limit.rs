//! Fixed-window request budget per client address, for the routes that need no credential.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Addresses tracked at once; past it, the oldest windows are forgotten first.
const MAX_CLIENTS: usize = 1024;

pub(crate) struct RateLimit {
    budget: u32,
    window: Duration,
    clients: Mutex<HashMap<Option<IpAddr>, (Instant, u32)>>,
}

impl RateLimit {
    pub(crate) fn new(budget: u32, window: Duration) -> Self {
        Self {
            budget,
            window,
            clients: Mutex::new(HashMap::new()),
        }
    }

    /// `Ok` when `client` still has budget in its window, else the seconds until it refills.
    /// An unknown address (no socket information) shares one budget.
    pub(crate) fn admit(&self, client: Option<IpAddr>, now: Instant) -> Result<(), u64> {
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if clients.len() >= MAX_CLIENTS && !clients.contains_key(&client) {
            clients.retain(|_, (start, _)| now.duration_since(*start) < self.window);
            if clients.len() >= MAX_CLIENTS
                && let Some(oldest) = clients
                    .iter()
                    .min_by_key(|(_, (start, _))| *start)
                    .map(|(key, _)| *key)
            {
                clients.remove(&oldest);
            }
        }
        let entry = clients.entry(client).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        if entry.1 >= self.budget {
            let left = self.window.saturating_sub(now.duration_since(entry.0));
            return Err(left.as_secs().max(1));
        }
        entry.1 += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_over_budget_waits_for_its_window_while_others_pass() {
        let limit = RateLimit::new(2, Duration::from_secs(60));
        let start = Instant::now();
        let a = Some(IpAddr::from([127, 0, 0, 1]));
        let b = Some(IpAddr::from([127, 0, 0, 2]));
        assert_eq!(limit.admit(a, start), Ok(()));
        assert_eq!(limit.admit(a, start), Ok(()));
        assert_eq!(limit.admit(a, start + Duration::from_secs(10)), Err(50));
        assert_eq!(limit.admit(b, start), Ok(()));
        assert_eq!(limit.admit(a, start + Duration::from_secs(60)), Ok(()));
    }
}
