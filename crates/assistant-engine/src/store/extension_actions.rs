//! What the buttons of extensions send outside: the question put to the owner, the record written
//! before anything leaves, and his standing word to send without being asked.

use assistant_api::extension::ExtensionWaiver;
use rusqlite::{OptionalExtension, Transaction};

use super::{Store, StoreError};
use crate::extensions::{ActionMade, ActionState, KeptQuestion, NewAction, Start};

/// The records that still hold what left: a content may weigh megabytes. The record itself is never
/// dropped: without it the same press, sent again, acted a second time (review of 2026-12-24).
const WITH_CONTENT: i64 = 100;

/// How long a question waits for its answer.
const QUESTION_MS: i64 = 24 * 60 * 60 * 1000;

/// What the owner said or is asked about what `extension` sends, or about all of them, no longer
/// holds: its standing words go and its questions end.
pub(super) fn forget_consents(
    tx: &Transaction<'_>,
    extension: Option<&str>,
) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM extension_waiver WHERE ?1 IS NULL OR extension_id=?1",
        [extension],
    )?;
    tx.execute(
        "UPDATE extension_question SET settled=1 WHERE ?1 IS NULL OR extension_id=?1",
        [extension],
    )?;
    Ok(())
}

fn kept_question(row: &rusqlite::Row<'_>) -> rusqlite::Result<KeptQuestion> {
    Ok(KeptQuestion {
        id: row.get(0)?,
        extension: row.get(1)?,
        call: row.get(2)?,
        press: row.get(3)?,
    })
}

impl Store {
    /// Puts `question` to the owner, in place of the one the same press had.
    pub(crate) async fn keep_extension_question(
        &self,
        question: KeptQuestion,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "DELETE FROM extension_question WHERE expires_at<=?1",
                [now_ms],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO extension_question(id, extension_id, call, press, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    &question.id,
                    &question.extension,
                    &question.call,
                    &question.press,
                    now_ms + QUESTION_MS,
                ),
            )?;
            Ok(())
        })
        .await
    }

    /// Those that wait for an answer, oldest first.
    pub(crate) fn extension_questions(&self, now_ms: i64) -> Result<Vec<KeptQuestion>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT id, extension_id, call, press FROM extension_question
                 WHERE settled=0 AND expires_at>?1 ORDER BY expires_at, id",
            )?
            .query_map([now_ms], kept_question)?
            .collect()
        })
    }

    /// The question `id`, settled or not.
    pub(crate) fn extension_question(
        &self,
        id: String,
    ) -> Result<Option<KeptQuestion>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT id, extension_id, call, press FROM extension_question WHERE id=?1",
                [&id],
                kept_question,
            )
            .optional()
        })
    }

    /// Ends the wait of `id`; false when it no longer waited. The first answer wins.
    pub(crate) async fn settle_extension_question(
        &self,
        id: String,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let settled = tx.execute(
                "UPDATE extension_question SET settled=1
                 WHERE id=?1 AND settled=0 AND expires_at>?2",
                (&id, now_ms),
            )?;
            Ok(settled == 1)
        })
        .await
    }

    pub(crate) fn extension_action(
        &self,
        extension: String,
        call: String,
    ) -> Result<Option<ActionMade>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT what, target, state, (SELECT status FROM extension_answer a
                   WHERE a.extension_id=?1 AND a.call=?2)
                 FROM extension_action WHERE extension_id=?1 AND call=?2",
                [&extension, &call],
                |row| {
                    let status: Option<u16> = row.get(3)?;
                    let moved = status.is_some_and(|status| (300..400).contains(&status));
                    let state = match row.get::<_, String>(2)?.as_str() {
                        "done" if moved => ActionState::Moved,
                        "done" => ActionState::Done,
                        "error" => ActionState::Error,
                        _ => ActionState::Unknown,
                    };
                    Ok(ActionMade {
                        what: row.get(0)?,
                        target: row.get(1)?,
                        state,
                        status,
                    })
                },
            )
            .optional()
        })
    }

    /// Records that `action` is about to leave. Without the owner's agreement to this very
    /// content it leaves only under a standing word, looked up in the same transaction: one
    /// withdrawn while the press ran does not cover it.
    pub(crate) async fn start_extension_action(
        &self,
        action: NewAction,
        now_ms: i64,
    ) -> Result<Start, StoreError> {
        self.write(move |tx| {
            let key = (
                &action.extension,
                action.version,
                &action.button,
                &action.covers,
                &action.declaration,
            );
            if !action.agreed {
                let waived = tx
                    .prepare(
                        "SELECT 1 FROM extension_waiver WHERE extension_id=?1 AND version=?2
                           AND button=?3 AND target=?4 AND declaration=?5",
                    )?
                    .exists(key)?;
                if !waived {
                    return Ok(Start::Ask);
                }
            }
            let written = tx.execute(
                "INSERT OR IGNORE INTO extension_action(extension_id, call, what, target, content,
                   state, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'sent', ?6)",
                (
                    &action.extension,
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
                "UPDATE extension_action SET content=''
                 WHERE n <= (SELECT max(n) FROM extension_action) - ?1 AND content<>''",
                [WITH_CONTENT],
            )?;
            Ok(Start::Send)
        })
        .await
    }

    /// What came of it; `None` when it never left, and nothing is remembered of it. The owner's
    /// standing word is kept only once the other side answered: ticked on a request that never
    /// reached it, it let the next one leave unread (review of 2026-12-24).
    pub(crate) async fn end_extension_action(
        &self,
        action: NewAction,
        state: Option<ActionState>,
        status: Option<u16>,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            let key = [action.extension.as_str(), action.call.as_str()];
            let state = match state {
                Some(ActionState::Done) => "done",
                Some(ActionState::Moved) => "done",
                Some(ActionState::Error) => "error",
                Some(ActionState::Unknown) => return Ok(()),
                None => {
                    tx.execute(
                        "DELETE FROM extension_action WHERE extension_id=?1 AND call=?2",
                        key,
                    )?;
                    return Ok(());
                }
            };
            tx.execute(
                "UPDATE extension_action SET state=?3 WHERE extension_id=?1 AND call=?2",
                [key[0], key[1], state],
            )?;
            if let Some(status) = status {
                tx.execute(
                    "INSERT OR REPLACE INTO extension_answer(extension_id, call, status)
                     VALUES (?1, ?2, ?3)",
                    (key[0], key[1], status),
                )?;
            }
            if let Some((title, label)) = &action.never {
                tx.execute(
                    "INSERT OR IGNORE INTO extension_waiver(extension_id, version, button, target,
                       declaration, title, label, granted_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    (
                        &action.extension,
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

    pub(crate) fn extension_waivers(&self) -> Result<Vec<ExtensionWaiver>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT id, extension_id, title, label, target, granted_at FROM extension_waiver
                 ORDER BY extension_id, id",
            )?
            .query_map([], |row| {
                Ok(ExtensionWaiver {
                    id: row.get(0)?,
                    extension_id: row.get(1)?,
                    title: row.get(2)?,
                    button: row.get(3)?,
                    target: row.get(4)?,
                    granted_at: row.get(5)?,
                })
            })?
            .collect()
        })
    }

    pub(crate) async fn withdraw_extension_waiver(&self, id: i64) -> Result<bool, StoreError> {
        self.write(move |tx| Ok(tx.execute("DELETE FROM extension_waiver WHERE id=?1", [id])? == 1))
            .await
    }
}
