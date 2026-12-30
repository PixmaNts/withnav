//! The workflow proposal test cases run against: still open, its base still active and its
//! version still valid against it (the checks acceptance makes), read with the event kinds it
//! subscribes to in one read transaction. Nothing is written or dispatched.

use std::collections::BTreeSet;

use bosco_core::definitions::workflow::Workflow;
use rusqlite::{OptionalExtension, params};

use super::{Host, TARGET, acceptable, offered};
use crate::store::test_cases::{KindDefinition, ProposalSnapshot, Untestable};
use crate::store::{Store, StoreError};

impl Store {
    pub(crate) fn proposal_snapshot(
        &self,
        proposal: String,
        host: Host,
        now_ms: i64,
    ) -> Result<Result<ProposalSnapshot, Untestable>, StoreError> {
        self.read(move |tx| {
            let Some(offered) = offered(tx, &proposal)?.filter(|offered| offered.open) else {
                return Ok(Err(Untestable::Missing));
            };
            if offered.kind != TARGET {
                return Ok(Err(Untestable::NotWorkflow));
            }
            let checked = match acceptable(tx, &offered, &host, now_ms, false)? {
                Ok(checked) => checked,
                Err(why) => return Ok(Err(Untestable::Blocked(why))),
            };
            let subscribed: BTreeSet<(String, i64)> = Workflow::read(&checked.value)
                .iter()
                .flat_map(|workflow| &workflow.subscribe)
                .filter_map(|subscription| subscription.kind_version())
                .map(|(kind, version)| (kind.to_owned(), version))
                .collect();
            let mut read = tx.prepare(
                "SELECT content_hash,definition FROM definition_version
                 WHERE target_kind='event_kind' AND target_id=?1 AND version=?2",
            )?;
            let mut kind_definitions = Vec::new();
            for (id, version) in subscribed {
                let stored = read
                    .query_row(params![id, version], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()?;
                if let Some((content_hash, definition)) = stored {
                    kind_definitions.push(KindDefinition {
                        id,
                        version,
                        content_hash,
                        definition,
                    });
                }
            }
            Ok(Ok(ProposalSnapshot {
                workflow_id: checked.target_id,
                proposed_version: offered.offer.version,
                proposed_hash: hex::encode(checked.canonical.sha256),
                definition: checked.value,
                kind_definitions,
            }))
        })
    }
}
