//! What Bosco prepared and the owner settles: one open proposal per kind and target, settled
//! once. What it says is the host's, except a workflow's or a source's version, which the engine
//! proposes and accepts itself (`definitions`).
#![allow(clippy::disallowed_macros)]

use bosco_core::api::web::ProposalItem;
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::{Store, StoreError};

const COLUMNS: &str = "id,kind,target,state,summary,persona,conversation,content";

fn item(row: &Row<'_>) -> rusqlite::Result<ProposalItem> {
    Ok(ProposalItem {
        id: row.get(0)?,
        kind: row.get(1)?,
        target: row.get(2)?,
        state: row.get(3)?,
        summary: row.get(4)?,
        persona: row.get(5)?,
        conversation: row.get(6)?,
        content: row.get(7)?,
    })
}

/// Settles an open proposal; one already settled is left as it is.
pub(super) fn settle(tx: &Transaction<'_>, id: &str, state: &str) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE proposal SET state=?2 WHERE id=?1 AND state='open'",
        params![id, state],
    )
    .map(drop)
}

/// Writes `new` as open, in place of the open one of the same target and of `replaces`, and
/// returns what those held.
pub(super) fn put(
    tx: &Transaction<'_>,
    new: &ProposalItem,
    replaces: Option<&str>,
) -> rusqlite::Result<Vec<String>> {
    let former = tx
        .prepare(
            "UPDATE proposal SET state='replaced'
             WHERE state='open' AND kind=?1 AND (target=?2 OR id=?3) RETURNING content",
        )?
        .query_map(params![new.kind, new.target, replaces], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute(
        "INSERT INTO proposal(id,kind,target,persona,conversation,summary,content,state)
         VALUES (?1,?2,?3,?4,?5,?6,?7,'open')",
        params![
            new.id,
            new.kind,
            new.target,
            new.persona,
            new.conversation,
            new.summary,
            new.content
        ],
    )?;
    Ok(former)
}

impl Store {
    /// [`put`] alone in its transaction.
    pub(crate) async fn put_proposal(
        &self,
        new: ProposalItem,
        replaces: Option<String>,
    ) -> Result<Vec<String>, StoreError> {
        self.write(move |tx| put(tx, &new, replaces.as_deref()))
            .await
    }

    pub(crate) fn proposal(&self, id: &str) -> Result<Option<ProposalItem>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                &format!("SELECT {COLUMNS} FROM proposal WHERE id=?1"),
                [id],
                item,
            )
            .optional()
        })
    }

    /// The proposals waiting for the owner, oldest first.
    pub(crate) fn open_proposals(&self) -> Result<Vec<ProposalItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {COLUMNS} FROM proposal WHERE state='open' ORDER BY rowid"
            ))?
            .query_map([], item)?
            .collect()
        })
    }

    /// Replaces what an open proposal holds.
    pub(crate) async fn rewrite_proposal(
        &self,
        id: &str,
        content: String,
    ) -> Result<(), StoreError> {
        let id = id.to_owned();
        self.write(move |tx| {
            tx.execute(
                "UPDATE proposal SET content=?2 WHERE id=?1 AND state='open'",
                params![id, content],
            )
            .map(drop)
        })
        .await
    }

    pub(crate) async fn settle_proposal(
        &self,
        id: &str,
        state: &'static str,
    ) -> Result<(), StoreError> {
        let id = id.to_owned();
        self.write(move |tx| settle(tx, &id, state)).await
    }
}
