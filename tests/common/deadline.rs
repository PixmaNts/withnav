use std::fmt::Debug;
use std::future::Future;
use std::panic::Location;
use std::time::Duration;

/// Upper bound for every wait for something that must happen. Generous on
/// purpose: a loaded CI machine stretches the time, the bound only exists so a
/// real hang fails with a message instead of stalling the suite.
pub const WAIT: Duration = Duration::from_secs(10);

/// What a finished wait holds: the value of a `Result` or an `Option`, or a panic at `at`.
pub trait Settled {
    type Value;
    fn settled(self, at: &Location) -> Self::Value;
}

impl<T, E: Debug> Settled for Result<T, E> {
    type Value = T;
    fn settled(self, at: &Location) -> T {
        self.unwrap_or_else(|error| panic!("{at}: {error:?}"))
    }
}

impl<T> Settled for Option<T> {
    type Value = T;
    fn settled(self, at: &Location) -> T {
        self.unwrap_or_else(|| panic!("{at}: nothing came"))
    }
}

/// Awaits `work` for at most [`WAIT`]; running out of time names the line that called.
#[track_caller]
pub fn within<F: Future>(work: F) -> impl Future<Output = F::Output> {
    let at = Location::caller();
    async move {
        tokio::time::timeout(WAIT, work)
            .await
            .unwrap_or_else(|_| panic!("await timed out at {at}"))
    }
}

/// [`within`], then the value of the `Result` or `Option` it gave.
#[track_caller]
pub fn soon<F: Future<Output: Settled>>(
    work: F,
) -> impl Future<Output = <F::Output as Settled>::Value> {
    let at = Location::caller();
    let work = within(work);
    async move { work.await.settled(at) }
}

/// Re-runs `probe` until it returns `Some`, yielding to the runtime between
/// attempts, and panics with `what` once [`WAIT`] has passed. The deadline, not
/// an attempt count, decides when to give up, so slow machines get the same
/// number of seconds as fast ones.
pub async fn eventually<T, Fut>(what: &str, mut probe: impl FnMut() -> Fut) -> T
where
    Fut: Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(found) = probe().await {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out after {WAIT:?} waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
