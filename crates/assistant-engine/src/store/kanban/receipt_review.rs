//! Explicit owner resolution of an ambiguous receipt checkpoint.
use super::waiting::{close_receipt, receipt_match, waiting_matches};
use super::*;
use assistant_api::web::{ReceiptCandidate, ReceiptChoices};
use serde_json::{Value, json};
use time::OffsetDateTime;

#[derive(Debug)]
pub enum ReceiptReview<T> {
    Found(T),
    Missing,
    Changed,
    Refused,
}

struct Review {
    category: String,
    evidence: String,
    fields: Value,
}

fn revision(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<u64>> {
    tx.query_row("SELECT revision FROM task WHERE id=?1", [id], |row| {
        u64::try_from(row.get::<_, i64>(0)?).map_err(|_| rusqlite::Error::InvalidQuery)
    })
    .optional()
}

fn review(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<Review>> {
    // The checkpoint's generated task ID ties the review to an actual completed node, not
    // merely to user-visible title, data or evidence which could resemble a receipt review.
    let stored: Option<(String, String, String)> = tx.query_row(
        "SELECT t.category,e.payload,'mail:' || substr(e.event_id,14)
         FROM task t JOIN run r ON t.id LIKE 'run:' || r.id || ':%'
         JOIN node_result n ON n.run_id=r.id AND t.id='run:' || r.id || ':' || n.node_id || ':' || n.iteration
         JOIN event e ON e.admission_id=r.event_admission_id
         JOIN mail_extraction x ON x.admission_id=e.admission_id
         WHERE t.id=?1 AND t.revision=0 AND t.kind='task' AND t.state='todo'
           AND t.creator_kind='workflow' AND t.assignee_kind='owner' AND t.source_label=?2
           AND e.source_id='mail' AND e.kind='mail.receipt' AND e.kind_version=1 AND e.trust='external'
           AND json_extract(n.result,'$.review')='ambiguous_match'
           AND e.event_id='mail-receipt:' || json_extract(e.payload,'$.message_ref')
           AND EXISTS(SELECT 1 FROM json_each(t.evidence) WHERE value='mail:' || substr(e.event_id,14))
           AND NOT EXISTS(SELECT 1 FROM task_receipt WHERE evidence='mail:' || substr(e.event_id,14))",
        params![id, crate::mail_events::RECEIPT_LABEL],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
    ).optional()?;
    stored
        .map(|(category, payload, evidence)| {
            let fields =
                serde_json::from_str(&payload).map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(Review {
                category,
                evidence,
                fields,
            })
        })
        .transpose()
}

fn choices(tx: &Transaction<'_>, review: &Review) -> rusqlite::Result<ReceiptChoices> {
    let key = review.fields["reference"]
        .as_str()
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let (matches, truncated) = waiting_matches(
        tx,
        &review.category,
        ("receipt_reference", key),
        &receipt_match(&review.fields)?,
        OffsetDateTime::UNIX_EPOCH,
        4,
    )?;
    let candidates = matches.into_iter().map(|(id, revision)| {
        let (title, received_at) = tx.query_row(
            "SELECT t.title,(SELECT e.occurred FROM json_each(t.evidence) a JOIN event e
                 ON e.source_id='mail' AND e.kind='mail.invoice' AND e.event_id='mail-invoice:' || substr(a.value,6)
                 WHERE substr(a.value,1,5)='mail:' LIMIT 1) FROM task t WHERE t.id=?1",
            [&id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(ReceiptCandidate { id, revision, title, received_at })
    }).collect::<rusqlite::Result<_>>()?;
    Ok(ReceiptChoices {
        review_revision: 0,
        candidates,
        truncated,
    })
}

impl Store {
    pub(crate) fn receipt_choices(
        &self,
        id: String,
    ) -> Result<ReceiptReview<ReceiptChoices>, StoreError> {
        self.read(move |tx| {
            if revision(tx, &id)?.is_none() {
                return Ok(ReceiptReview::Missing);
            }
            let Some(review) = review(tx, &id)? else {
                return Ok(ReceiptReview::Refused);
            };
            Ok(ReceiptReview::Found(choices(tx, &review)?))
        })
    }

    pub(crate) async fn choose_receipt(
        &self,
        id: String,
        expected: u64,
        invoice: String,
        invoice_revision: u64,
    ) -> Result<ReceiptReview<()>, StoreError> {
        self.write(move |tx| {
            let Some(current) = revision(tx, &id)? else {
                return Ok(ReceiptReview::Missing);
            };
            if current != expected {
                return Ok(ReceiptReview::Changed);
            }
            let Some(review) = review(tx, &id)? else {
                return Ok(ReceiptReview::Refused);
            };
            if revision(tx, &invoice)?.is_some_and(|rev| rev != invoice_revision) {
                return Ok(ReceiptReview::Changed);
            }
            if !choices(tx, &review)?
                .candidates
                .iter()
                .any(|row| row.id == invoice && row.revision == invoice_revision)
            {
                return Ok(ReceiptReview::Refused);
            }
            if !close_receipt(
                tx,
                &invoice,
                invoice_revision,
                &review.fields,
                &review.evidence,
            )? {
                return Ok(ReceiptReview::Changed);
            }
            let closed = apply_state_update(
                tx,
                StateUpdate {
                    task_id: id.clone(),
                    expected_revision: expected,
                    target: TaskState::Done,
                    actor: Actor::Owner,
                },
            )?;
            if !matches!(closed, UpdateResult::Applied { .. }) {
                // Roll back the invoice update as well.
                return Err(rusqlite::Error::InvalidQuery);
            }
            tx.execute(
                "UPDATE task SET result=?2 WHERE id=?1",
                params![id, json!({"matched_task_id":invoice}).to_string()],
            )?;
            Ok(ReceiptReview::Found(()))
        })
        .await
    }
}
