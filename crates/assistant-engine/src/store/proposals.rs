//! What Bosco prepared and the owner has not settled yet. The content is the host's: the store
//! keeps one open proposal per kind and target, and settles each once.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::{ProposalItem, ProposalState};
use rusqlite::{OptionalExtension, Row, params};

use super::{Store, StoreError};

/// A proposal as its domain prepared it. `content` never holds a secret.
#[derive(Clone, Debug)]
pub struct NewProposal {
    pub kind: String,
    pub target: Option<String>,
    pub persona: Option<String>,
    pub conversation: Option<String>,
    pub summary: String,
    pub content: String,
}

#[derive(Clone, Debug)]
pub struct StoredProposal {
    pub item: ProposalItem,
    pub content: String,
}

const COLUMNS: &str = "id,kind,target,state,summary,persona,conversation,content";

fn state_name(state: ProposalState) -> &'static str {
    match state {
        ProposalState::Open => "open",
        ProposalState::Accepted => "accepted",
        ProposalState::Refused => "refused",
        ProposalState::Replaced => "replaced",
    }
}

fn stored(row: &Row<'_>) -> rusqlite::Result<StoredProposal> {
    let state: String = row.get(3)?;
    let state = match state.as_str() {
        "open" => ProposalState::Open,
        "accepted" => ProposalState::Accepted,
        "refused" => ProposalState::Refused,
        "replaced" => ProposalState::Replaced,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(StoredProposal {
        item: ProposalItem {
            id: row.get(0)?,
            kind: row.get(1)?,
            target: row.get(2)?,
            state,
            summary: row.get(4)?,
            persona: row.get(5)?,
            conversation: row.get(6)?,
        },
        content: row.get(7)?,
    })
}

impl Store {
    /// Keeps `new` under `id` in place of the open proposal of the same target, and returns the
    /// id it is known by: that of the open one when it says the same.
    pub(crate) async fn put_proposal(
        &self,
        id: String,
        new: NewProposal,
        now: i64,
    ) -> Result<String, StoreError> {
        self.write(move |tx| {
            let open: Option<(String, String)> = tx
                .query_row(
                    "SELECT id,content FROM proposal WHERE kind=?1 AND target=?2 AND state='open'",
                    params![new.kind, new.target],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((open, content)) = open {
                if content == new.content {
                    return Ok(open);
                }
                tx.execute(
                    "UPDATE proposal SET state='replaced', settled_at=?2 WHERE id=?1",
                    params![open, now],
                )?;
            }
            tx.execute(
                "INSERT INTO proposal(id,kind,target,persona,conversation,summary,content,state,
                                      created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,'open',?8)",
                params![
                    id,
                    new.kind,
                    new.target,
                    new.persona,
                    new.conversation,
                    new.summary,
                    new.content,
                    now
                ],
            )?;
            Ok(id)
        })
        .await
    }

    pub(crate) fn proposal(&self, id: &str) -> Result<Option<StoredProposal>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                &format!("SELECT {COLUMNS} FROM proposal WHERE id=?1"),
                [id],
                stored,
            )
            .optional()
        })
    }

    /// The proposals waiting for the owner, oldest first.
    pub(crate) fn open_proposals(&self) -> Result<Vec<StoredProposal>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {COLUMNS} FROM proposal WHERE state='open' ORDER BY created_at, rowid"
            ))?
            .query_map([], stored)?
            .collect()
        })
    }

    pub(crate) async fn settle_proposal(
        &self,
        id: &str,
        state: ProposalState,
        now: i64,
    ) -> Result<(), StoreError> {
        let id = id.to_owned();
        self.write(move |tx| {
            tx.execute(
                "UPDATE proposal SET state=?2, settled_at=?3 WHERE id=?1 AND state='open'",
                params![id, state_name(state), now],
            )
            .map(drop)
        })
        .await
    }
}
