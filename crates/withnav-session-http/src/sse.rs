//! SSE event streaming with `id=seq` and `Last-Event-ID` resume.
//!
//! A session's events are streamed as sequenced `EventEnvelope`s. The SSE `id:` field is the
//! event `seq`, so a reconnecting client sends `Last-Event-ID: <seq>` and resumes gaplessly. The
//! atomic subscribe-then-replay handshake lives behind `Service::subscribe`: it returns the
//! replay through the current head plus a live receiver yielding only later seqs, so nothing is
//! lost or duplicated at the seam. A rejected cursor (`Resync`/`InvalidCursor`) yields a single
//! typed control frame then ends — a per-connection signal, never published back through the
//! bus.

use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures::stream::{self, Stream, StreamExt};
use std::convert::Infallible;

use withnav_harness::bus::ResumeOutcome;
use withnav_harness::bus::event::EventEnvelope;
use withnav_harness::session::Subscription;

/// Parse `Last-Event-ID` into a resume cursor. Absent or non-numeric is
/// `None` (full retained history incl. seq 0), NEVER coerced to `0`.
pub fn parse_last_event_id(headers: &HeaderMap) -> Option<u64> {
    headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

type EventStream = std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>;

/// Turn a subscription into an SSE response: replay events first, then the
/// live receiver; a rejected cursor becomes a single `resync` control frame.
pub fn sse_from_subscription(subscription: Subscription) -> impl IntoResponse + use<> {
    match subscription.replay {
        ResumeOutcome::Replay(events) => {
            let replayed = stream::iter(
                events
                    .into_iter()
                    .map(|e| Ok::<_, Infallible>(envelope_event(&e))),
            );
            let live = match subscription.live {
                Some(rx) => stream::unfold(rx, |mut rx| async move {
                    rx.recv()
                        .await
                        .map(|e| (Ok::<_, Infallible>(envelope_event(&e)), rx))
                })
                .left_stream(),
                None => stream::empty().right_stream(),
            };
            let body: EventStream = replayed.chain(live).boxed();
            Sse::new(body).keep_alive(KeepAlive::default())
        }
        ResumeOutcome::Resync | ResumeOutcome::InvalidCursor => {
            let frame = Ok(Event::default()
                .event("resync")
                .data("cursor out of range; reload"));
            let body = stream::once(async move { frame }).boxed();
            Sse::new(body).keep_alive(KeepAlive::default())
        }
    }
}

/// Serialize an envelope as an SSE frame with `id:` == its `seq`.
fn envelope_event(envelope: &EventEnvelope) -> Event {
    let event = Event::default().id(envelope.seq.to_string());
    match event.json_data(envelope) {
        Ok(event) => event,
        Err(_) => Event::default()
            .id(envelope.seq.to_string())
            .event("error")
            .data("event serialization failed"),
    }
}
