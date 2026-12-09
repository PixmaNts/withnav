//! Explicit, in-process run and node observations; callers supply durations.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Process-local observations, not durable counts or an exporter.
#[derive(Default)]
pub struct Metrics {
    runs: AtomicU64,
    nodes: AtomicU64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Counts {
    pub runs: u64,
    pub nodes: u64,
}

impl Metrics {
    /// Records an observation, not a deduplicated run. No payloads enter tracing.
    pub fn record_run(&self, duration: Duration) {
        self.runs.fetch_add(1, Ordering::Relaxed);
        tracing::info!(
            duration_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
            "assistant run finished"
        );
    }

    /// Records one completed node. Repeated calls count repeated observations.
    pub fn record_node(&self, duration: Duration) {
        self.nodes.fetch_add(1, Ordering::Relaxed);
        tracing::info!(
            duration_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
            "assistant node finished"
        );
    }

    pub fn counts(&self) -> Counts {
        Counts {
            runs: self.runs.load(Ordering::Relaxed),
            nodes: self.nodes.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::{Event, Subscriber};
    use tracing_subscriber::layer::{Context, Layer};
    use tracing_subscriber::prelude::*;

    #[derive(Default)]
    struct Capture(Arc<Mutex<Vec<String>>>);
    struct Visitor<'a>(&'a mut String);
    impl Visit for Visitor<'_> {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!(" {}={value:?}", field.name()));
        }
    }
    impl<S: Subscriber> Layer<S> for Capture {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            let mut line = "event".to_owned();
            event.record(&mut Visitor(&mut line));
            self.0.lock().unwrap().push(line);
        }
    }

    #[test]
    fn supplied_durations_reach_counters_and_trace() {
        let capture = Capture::default();
        let entries = Arc::clone(&capture.0);
        let subscriber = tracing_subscriber::registry().with(capture);
        let metrics = Metrics::default();
        tracing::subscriber::with_default(subscriber, || {
            metrics.record_run(Duration::from_millis(120));
            metrics.record_node(Duration::from_millis(15));
        });
        assert_eq!(metrics.counts(), Counts { runs: 1, nodes: 1 });
        let lines = entries.lock().unwrap();
        assert_eq!(
            &*lines,
            &[
                "event message=assistant run finished duration_ms=120",
                "event message=assistant node finished duration_ms=15"
            ]
        );
    }
}
