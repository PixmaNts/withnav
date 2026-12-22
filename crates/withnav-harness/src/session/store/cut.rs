//! Replies cut by the end of the process that was writing them.
//!
//! A reply is stored when the model has finished it, and `llm.delta` is never stored: a process
//! that is killed takes with it the text the client was already reading, and leaves a turn no
//! `turn.end` ever closes. A host that is the only server of its database turns
//! [`HistoryStore::keep_cut_replies`] on: the text received so far is then kept beside the
//! session, at most [`SAVE_EVERY`] behind, and the next start closes what the last one left open
//! with that text.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use ulid::Ulid;

use super::{HistoryStore, Msg, WRITER_BUSY_TIMEOUT, Write};
use crate::bus::event::{
    EventEnvelope, EventKind, LlmDelta, LlmResponse, ROOT_ACTOR_ID, TurnEnd, TurnEndOutcome,
    TurnStart,
};
use crate::provider::{AssistantMessage, StreamDelta};

/// How far behind the stream the kept text may be.
const SAVE_EVERY: Duration = Duration::from_millis(200);

/// How far above the last stored event the recovered ones are numbered. The pieces shown since had
/// numbers of their own, which died with the process: a page that applied them comes back with
/// one, and a recovered event under it would never reach that page. No reply has a million pieces.
const ABOVE_SHOWN: i64 = 1_000_000;

/// Why the next start ended a conversation.
const REASON: &str = "the server stopped before ending this conversation";

#[derive(Default)]
struct Unfinished {
    reply: Option<LlmResponse>,
    /// A save of `reply` is on its way.
    saving: bool,
}

/// The reply one session is receiving, kept as it grows.
#[derive(Clone, Default)]
pub(super) struct PartialReply(Arc<Mutex<Unfinished>>);

impl PartialReply {
    fn lock(&self) -> std::sync::MutexGuard<'_, Unfinished> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds one live event to the reply, and saves it soon.
    pub(super) fn received(&self, store: &HistoryStore, id: Ulid, envelope: &EventEnvelope) {
        let Ok(piece) = serde_json::from_value::<LlmDelta>(envelope.payload.clone()) else {
            return;
        };
        let mut state = self.lock();
        if state
            .reply
            .as_ref()
            .is_none_or(|r| r.step_id != piece.step_id)
        {
            state.reply = Some(LlmResponse {
                turn_id: piece.turn_id,
                step_id: piece.step_id,
                message: AssistantMessage::default(),
                usage: None,
                finish_reason: None,
            });
        }
        let Some(reply) = state.reply.as_mut() else {
            return;
        };
        match piece.delta {
            StreamDelta::Text { text } => reply.message.text.push_str(&text),
            StreamDelta::Thinking { text } => reply.message.thinking.push_str(&text),
            StreamDelta::ToolCallStarted { .. } | StreamDelta::ToolCallArgs { .. } => return,
        }
        if state.saving {
            return;
        }
        state.saving = true;
        let (partial, store) = (self.clone(), store.clone());
        tokio::spawn(async move {
            tokio::time::sleep(SAVE_EVERY).await;
            // Sent while locked: the event that ends the reply is queued after `finished`, so
            // the writer never brings a finished reply back.
            let mut state = partial.lock();
            state.saving = false;
            if let Some(reply) = &state.reply {
                store.save_partial(id, reply);
            }
        });
    }

    /// The reply is stored whole, or its turn is over: nothing is left to keep.
    pub(super) fn finished(&self) {
        self.lock().reply = None;
    }
}

/// The durable events that leave no unfinished reply behind them.
pub(super) fn ends_reply(kind: &str) -> bool {
    matches!(
        EventKind::from_wire(kind),
        Some(
            EventKind::LlmResponse
                | EventKind::TurnStart
                | EventKind::TurnEnd
                | EventKind::SessionEnd
        )
    )
}

impl HistoryStore {
    /// Closes every conversation an earlier process left open, each with the text received of its
    /// last reply, and keeps the replies of this one the same way. Only for a host that is the
    /// only server of this database, before it starts any session: a conversation live in
    /// another process looks exactly like one a dead process left.
    pub fn keep_cut_replies(&self) -> Result<(), String> {
        let mut conn = Connection::open(&*self.path).map_err(|e| e.to_string())?;
        conn.busy_timeout(WRITER_BUSY_TIMEOUT)
            .map_err(|e| e.to_string())?;
        super::add_column_if_missing(&conn, "sessions", "partial_reply", "TEXT")
            .map_err(|e| e.to_string())?;
        let open = {
            let mut stmt = conn
                .prepare(
                    "SELECT s.id, s.last_seq, s.partial_reply FROM sessions s
                     JOIN events e ON e.session_id=s.id AND e.seq=s.last_seq
                     WHERE e.kind<>'session.end'",
                )
                .map_err(|e| e.to_string())?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|e| e.to_string())?
        };
        for (id, last_seq, partial) in open {
            close(&mut conn, &id, last_seq, partial.as_deref())
                .map_err(|e| format!("closing conversation {id}: {e}"))?;
        }
        self.keeps_partial.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Not waited for: a reply that could not be kept is only shorter after a kill.
    fn save_partial(&self, id: Ulid, reply: &LlmResponse) {
        if let Ok(reply) = serde_json::to_string(reply) {
            let _ = self
                .tx
                .send(Msg::Write(Box::new(Write::SavePartial { id, reply }), None));
        }
    }
}

fn close(
    conn: &mut Connection,
    id: &str,
    last_seq: i64,
    partial: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let session: Ulid = id.parse()?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let last_turn: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, envelope FROM events
             WHERE session_id=?1 AND kind IN ('turn.start','turn.end')
             ORDER BY seq DESC LIMIT 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let mut task = None;
    let mut missing = Vec::new();
    if let Some((kind, start)) = last_turn
        && kind == EventKind::TurnStart.as_str()
    {
        let start: EventEnvelope = serde_json::from_str(&start)?;
        let turn: TurnStart = serde_json::from_value(start.payload)?;
        task = start.correlation_id;
        // The event that ends a reply empties its text: what is left is the reply that was cut.
        if let Some(reply) = partial
            .and_then(|text| serde_json::from_str::<LlmResponse>(text).ok())
            .filter(|reply| reply.turn_id == turn.turn_id)
        {
            missing.push((EventKind::LlmResponse, serde_json::to_value(reply)?));
        }
        missing.push((
            EventKind::TurnEnd,
            serde_json::to_value(TurnEnd {
                turn_id: turn.turn_id,
                actor_id: ROOT_ACTOR_ID.to_owned(),
                outcome: TurnEndOutcome::Interrupted,
                usage: None,
                // Nobody knows when the process died.
                duration_ms: 0,
                error: None,
            })?,
        ));
    }
    let mut seq = last_seq + ABOVE_SHOWN;
    let final_seq = seq + 1 + i64::try_from(missing.len())?;
    missing.push((
        EventKind::SessionEnd,
        serde_json::json!({"reason": REASON, "final_seq": final_seq}),
    ));
    for (kind, payload) in missing {
        seq += 1;
        let mut envelope = EventEnvelope::new(session, u64::try_from(seq)?, kind, payload);
        if kind != EventKind::SessionEnd {
            envelope.correlation_id = task;
        }
        tx.execute(
            "INSERT INTO events (session_id, seq, kind, envelope) VALUES (?1, ?2, ?3, ?4)",
            params![id, seq, envelope.kind, serde_json::to_string(&envelope)?],
        )?;
    }
    // Not `updated_at`: the conversations keep the order of their last words.
    tx.execute(
        "UPDATE sessions SET last_seq=?2, partial_reply=NULL WHERE id=?1",
        params![id, seq],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given the text kept of a reply its model is still writing
    // When the event that ends the reply is stored, then another kind of event
    // Then the end empties the text in its own transaction, and the other one leaves it
    #[tokio::test]
    async fn the_end_of_a_reply_empties_what_was_kept_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.db");
        let store = HistoryStore::open(&path).unwrap();
        store.keep_cut_replies().unwrap();
        let id = Ulid::generate();
        store.record_session(id, "/w", "m", false).await.unwrap();
        let reply = LlmResponse {
            turn_id: Ulid::generate(),
            step_id: Ulid::generate(),
            message: AssistantMessage::default(),
            usage: None,
            finish_reason: None,
        };
        for (seq, kind, kept) in [
            (0, EventKind::AgentState, true),
            (1, EventKind::LlmResponse, false),
        ] {
            store.save_partial(id, &reply);
            let event = EventEnvelope::new(id, seq, kind, serde_json::json!({}));
            store.append_event_acked(id, event).await.unwrap();
            let partial: Option<String> = Connection::open(&path)
                .unwrap()
                .query_row("SELECT partial_reply FROM sessions", [], |row| row.get(0))
                .unwrap();
            assert_eq!(partial.is_some(), kept, "{kind:?}");
        }
    }
}
