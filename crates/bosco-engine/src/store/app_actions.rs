//! What the buttons of apps send outside: the question put to the owner, the record written
//! before anything leaves, and his standing word to send without being asked.

use bosco_core::api::app::AppWaiver;
use rusqlite::{OptionalExtension, Transaction};

use super::{Store, StoreError};
use crate::apps::{ActionMade, ActionState, KeptQuestion, NewAction, Start};

/// The records that still hold what left: a content may weigh megabytes. The record itself is never
/// dropped: without it the same press, sent again, acted a second time (review of 2026-12-24).
const WITH_CONTENT: i64 = 100;

/// How long a question waits for its answer.
const QUESTION_MS: i64 = 24 * 60 * 60 * 1000;

/// What the owner said or is asked about what `app` sends, or about all of them, no longer
/// holds: its standing words go and its questions end.
pub(super) fn forget_consents(tx: &Transaction<'_>, app: Option<&str>) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM app_waiver WHERE ?1 IS NULL OR app_id=?1",
        [app],
    )?;
    tx.execute(
        "UPDATE app_question SET settled=1 WHERE ?1 IS NULL OR app_id=?1",
        [app],
    )?;
    Ok(())
}

impl Store {
    /// Puts `question` to the owner, in place of the one the same press had.
    pub(crate) async fn keep_app_question(
        &self,
        question: KeptQuestion,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute("DELETE FROM app_question WHERE expires_at<=?1", [now_ms])?;
            tx.execute(
                "INSERT OR REPLACE INTO app_question(id, app_id, call, what, press,
                   expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    &question.id,
                    &question.app,
                    &question.call,
                    &question.what,
                    &question.press,
                    now_ms + QUESTION_MS,
                ),
            )?;
            Ok(())
        })
        .await
    }

    /// Those not yet expired, settled or not, oldest first.
    pub(crate) fn app_questions(&self, now_ms: i64) -> Result<Vec<KeptQuestion>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT id, app_id, call, what, press, settled=0,
                   strftime('%Y-%m-%dT%H:%M:%SZ', expires_at / 1000, 'unixepoch')
                 FROM app_question
                 WHERE expires_at>?1 ORDER BY expires_at, id",
            )?
            .query_map([now_ms], |row| {
                Ok(KeptQuestion {
                    id: row.get(0)?,
                    app: row.get(1)?,
                    call: row.get(2)?,
                    what: row.get(3)?,
                    press: row.get(4)?,
                    waits: row.get(5)?,
                    expires_at: row.get(6)?,
                })
            })?
            .collect()
        })
    }

    /// Ends the wait of `id`.
    pub(crate) async fn settle_app_question(&self, id: String) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute("UPDATE app_question SET settled=1 WHERE id=?1", [&id])?;
            Ok(())
        })
        .await
    }

    pub(crate) fn app_action(
        &self,
        app: String,
        call: String,
    ) -> Result<Option<ActionMade>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT what, target, state, status FROM app_action
                 WHERE app_id=?1 AND call=?2",
                [&app, &call],
                |row| {
                    let state = match row.get::<_, String>(2)?.as_str() {
                        "done" => ActionState::Done,
                        "error" => ActionState::Error,
                        _ => ActionState::Unknown,
                    };
                    Ok(ActionMade {
                        what: row.get(0)?,
                        target: row.get(1)?,
                        state,
                        status: row.get(3)?,
                    })
                },
            )
            .optional()
        })
    }

    /// Records that `action` is about to leave. Without the owner's agreement to this very
    /// content it leaves only under a standing word, looked up in the same transaction: one
    /// withdrawn while the press ran does not cover it.
    pub(crate) async fn start_app_action(
        &self,
        action: NewAction,
        now_ms: i64,
    ) -> Result<Start, StoreError> {
        self.write(move |tx| {
            let key = (
                &action.app,
                action.version,
                &action.button,
                &action.covers,
                &action.declaration,
            );
            if !action.agreed {
                let waived = tx
                    .prepare(
                        "SELECT 1 FROM app_waiver WHERE app_id=?1 AND version=?2
                           AND button=?3 AND target=?4 AND declaration=?5",
                    )?
                    .exists(key)?;
                if !waived {
                    return Ok(Start::Ask);
                }
            }
            let written = tx.execute(
                "INSERT OR IGNORE INTO app_action(app_id, call, what, target, content,
                   state, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'sent', ?6)",
                (
                    &action.app,
                    &action.call,
                    &action.what,
                    &action.target,
                    &action.content,
                    now_ms,
                ),
            )?;
            if written == 0 {
                return Ok(Start::Already);
            }
            tx.execute(
                "UPDATE app_action SET content=''
                 WHERE n <= (SELECT max(n) FROM app_action) - ?1 AND content<>''",
                [WITH_CONTENT],
            )?;
            Ok(Start::Send)
        })
        .await
    }

    /// What came of it; `None` when it never left, and nothing is remembered of it. The owner's
    /// standing word is kept only once the other side answered: ticked on a request that never
    /// reached it, it let the next one leave unread (review of 2026-12-24).
    pub(crate) async fn end_app_action(
        &self,
        action: NewAction,
        state: Option<ActionState>,
        status: Option<u16>,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            let key = [action.app.as_str(), action.call.as_str()];
            let state = match state {
                Some(ActionState::Done) => "done",
                Some(ActionState::Error) => "error",
                // No answer at all: it stays as it was written.
                Some(ActionState::Unknown) if status.is_none() => return Ok(()),
                Some(ActionState::Unknown) => "sent",
                None => {
                    tx.execute("DELETE FROM app_action WHERE app_id=?1 AND call=?2", key)?;
                    return Ok(());
                }
            };
            tx.execute(
                "UPDATE app_action SET state=?3, status=?4
                 WHERE app_id=?1 AND call=?2",
                (key[0], key[1], state, status),
            )?;
            if let Some((title, label)) = &action.never {
                tx.execute(
                    "INSERT OR IGNORE INTO app_waiver(app_id, version, button, target,
                       declaration, title, label, granted_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    (
                        &action.app,
                        action.version,
                        &action.button,
                        &action.covers,
                        &action.declaration,
                        title,
                        label,
                        now_ms,
                    ),
                )?;
            }
            Ok(())
        })
        .await
    }

    pub(crate) fn app_waivers(&self) -> Result<Vec<AppWaiver>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT id, app_id, title, label, target, granted_at FROM app_waiver
                 ORDER BY app_id, id",
            )?
            .query_map([], |row| {
                Ok(AppWaiver {
                    id: row.get(0)?,
                    app_id: row.get(1)?,
                    title: row.get(2)?,
                    button: row.get(3)?,
                    target: row.get(4)?,
                    granted_at: row.get(5)?,
                })
            })?
            .collect()
        })
    }

    pub(crate) async fn withdraw_app_waiver(&self, id: i64) -> Result<bool, StoreError> {
        self.write(move |tx| Ok(tx.execute("DELETE FROM app_waiver WHERE id=?1", [id])? == 1))
            .await
    }
}
