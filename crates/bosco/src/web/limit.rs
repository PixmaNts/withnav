//! Limits per client address: the fixed-window request budget of the routes that need no credential,
//! and the growing wait after failed tries of a password.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Addresses tracked at once; past it, the oldest are forgotten first.
const MAX_CLIENTS: usize = 1024;

/// Makes room for `key` in `clients`: those that no longer `matter` go, then the oldest by `since`.
fn make_room<K: Copy + Eq + Hash, V, T: Ord>(
    clients: &mut HashMap<K, V>,
    key: &K,
    matters: impl Fn(&V) -> bool,
    since: impl Fn(&V) -> T,
) {
    if clients.len() < MAX_CLIENTS || clients.contains_key(key) {
        return;
    }
    clients.retain(|_, client| matters(client));
    if clients.len() >= MAX_CLIENTS
        && let Some(oldest) = clients
            .iter()
            .min_by_key(|(_, client)| since(client))
            .map(|(key, _)| *key)
    {
        clients.remove(&oldest);
    }
}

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
        make_room(
            &mut clients,
            &client,
            |(start, _)| now.duration_since(*start) < self.window,
            |(start, _)| *start,
        );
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

/// The wait after a first failure, doubled by each next one up to [`LONGEST_WAIT`].
const FIRST_WAIT: Duration = Duration::from_millis(500);
/// Long enough to make guessing pointless, short enough for an owner who mistyped.
const LONGEST_WAIT: Duration = Duration::from_secs(4);
/// An address that has not tried for this long starts again without a wait.
const FORGET: Duration = Duration::from_secs(15 * 60);

/// The tries of each client address, spaced further apart by each failure. No address is ever
/// refused for good, and one address never slows another.
#[derive(Default)]
pub(crate) struct Slowdown {
    clients: Mutex<HashMap<Option<IpAddr>, Tries>>,
}

struct Tries {
    /// Those not known to have succeeded: one still running counts, or a burst would pass whole.
    failures: u32,
    /// When the last one starts.
    last: tokio::time::Instant,
}

impl Slowdown {
    /// When `client`'s next try may start; or, when tries already waiting would hold it longer than
    /// [`LONGEST_WAIT`], the seconds after which to come back.
    pub(crate) fn reserve(
        &self,
        client: Option<IpAddr>,
        now: tokio::time::Instant,
    ) -> Result<tokio::time::Instant, u64> {
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        let recent = |tries: &Tries| now.saturating_duration_since(tries.last) < FORGET;
        make_room(&mut clients, &client, recent, |tries| tries.last);
        let tries = clients
            .entry(client)
            .and_modify(|tries| {
                if !recent(tries) {
                    tries.failures = 0;
                }
            })
            .or_insert(Tries {
                failures: 0,
                last: now,
            });
        let wait = match tries.failures {
            0 => Duration::ZERO,
            // Three doublings reach the longest wait.
            failures => (FIRST_WAIT * 2_u32.pow((failures - 1).min(3))).min(LONGEST_WAIT),
        };
        let start = tries.last.max(now) + wait;
        let held = start - now;
        if held > LONGEST_WAIT {
            return Err(held.as_secs() + 1);
        }
        tries.failures = tries.failures.saturating_add(1);
        tries.last = start;
        Ok(start)
    }

    /// `client` gave the right password: its next try does not wait.
    pub(crate) fn forget(&self, client: Option<IpAddr>) {
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        clients.remove(&client);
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

    #[test]
    fn an_address_left_alone_starts_again_and_the_table_stays_bounded() {
        let slowdown = Slowdown::default();
        let now = tokio::time::Instant::now();
        let a = Some(IpAddr::from([127, 0, 0, 1]));
        assert_eq!(slowdown.reserve(a, now), Ok(now));
        assert_eq!(slowdown.reserve(a, now), Ok(now + FIRST_WAIT));
        let later = now + FIRST_WAIT + FORGET;
        assert_eq!(slowdown.reserve(a, later), Ok(later));
        for n in 0..=u16::MAX {
            let [high, low] = n.to_be_bytes();
            let _ = slowdown.reserve(Some(IpAddr::from([10, 0, high, low])), later);
        }
        assert!(slowdown.clients.lock().unwrap().len() <= MAX_CLIENTS);
    }
}
