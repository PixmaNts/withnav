//! The invoice runtime: admission, deduplicated observations, the paid wait and owner answers.
//!
//! State lives in `work.db`, in the shared `assistant_domain_entities` and
//! `assistant_domain_events` tables, under three entity kinds of its own:
//! - `workflow_observation`: one per (workflow, source, message id), with the outcome. Written in
//!   the same transaction as the effects, so a replay returns the recorded outcome and does
//!   nothing.
//! - `workflow_continuation`: one per run this runtime started, naming the pinned version, the
//!   persona and what the run waits for. A run without one (an older or seeded `waiting` run) is
//!   reported by [`InvoiceRuntime::resume`] and never executed.
//! - `workflow_pending_decision`: one per decision this runtime asked, with what an answer does
//!   and, once applied, its resolution, so an answer takes effect exactly once.

use std::path::Path;

use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::definition::InvoiceDefinition;
use super::mandate::{self, Authority, Denial, Effect, OwnerGrant};
use super::model::{
    Clock, Extraction, ExtractionPort, InvoiceFacts, ReceiptFacts, UntrustedMail, display_amount,
};
use crate::domain::{
    self, Decision, DecisionStatus, DomainStore, Evidence, Handoff, Persona, Reminder,
    ReminderStatus, WorkItem, Workflow, WorkflowRun, WorkflowVersion, add_evidence_in,
    answer_decision_in, get, get_required, insert, insert_decision_in, insert_item_in,
    insert_reminder_in, insert_run_in, list, timeline, update, update_run_in, withdraw_decision_in,
};

pub(super) const OBSERVATION_KIND: &str = "workflow_observation";
pub(super) const CONTINUATION_KIND: &str = "workflow_continuation";
const PENDING_KIND: &str = domain::WORKFLOW_OWNED_DECISION;

/// Options of a decision asking to perform refused effects once.
pub const APPROVE_ONCE: &str = "Approve once";
pub const NOT_NOW: &str = "Not now";
/// The last option of an ambiguous-receipt decision.
pub const NONE_OF_THESE: &str = "None of these";
/// Options of a decision about an invoice sent again with different details.
pub const ATTACH_AS_EVIDENCE: &str = "Attach as evidence";
pub const IGNORE_IT: &str = "Ignore it";

#[derive(Debug, thiserror::Error)]
pub enum WorkflowError {
    #[error(transparent)]
    Domain(#[from] domain::Error),
    /// The extraction port failed; nothing was recorded, the mail can be observed again.
    #[error("extraction failed: {0}")]
    Extraction(String),
    /// The extraction violated its bounds; nothing was recorded.
    #[error("extraction rejected: {0}")]
    InvalidExtraction(String),
    #[error("invalid observation: {0}")]
    InvalidObservation(String),
    /// The decision was not asked by this runtime: answer it with the domain store instead.
    #[error("decision {0} is not owned by this workflow runtime")]
    NotWorkflowDecision(String),
}

impl From<rusqlite::Error> for WorkflowError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Domain(domain::Error::Database(error))
    }
}

type Result<T> = std::result::Result<T, WorkflowError>;

/// Why the runtime did not execute something. Recorded, never retried silently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "refusal", rename_all = "snake_case")]
pub enum Refusal {
    #[error("workflow {workflow_id} is {status}, not active")]
    WorkflowNotActive { workflow_id: String, status: String },
    #[error("workflow {workflow_id} has no active version")]
    NoActiveVersion { workflow_id: String },
    #[error("workflow version {version} is missing")]
    VersionMissing { version: i64 },
    #[error("workflow version {version} cannot run here: {reason}")]
    UnsupportedDefinition { version: i64, reason: String },
    #[error("workflow version {version} has step {step}, which this runtime does not implement")]
    UnimplementedStep { version: i64, step: String },
    #[error("workflow version {version} has unknown permission {permission}")]
    UnknownPermission { version: i64, permission: String },
    #[error("not authorised to {}", denial.effect.describe())]
    NotAuthorized { denial: Denial },
    #[error("item {item_id} is not tracked by this workflow runtime")]
    NotManaged { item_id: String },
    /// The decision record holds an answer that was not given through
    /// [`InvoiceRuntime::answer`] (only possible for data written before the domain refused
    /// generic answers to workflow decisions): nothing proves who gave it, so nothing was executed.
    #[error("the answer was not given through an authenticated owner answer")]
    AnswerNotAuthenticated,
    /// No durable owner grant exists for this version's exact permission set.
    #[error("workflow version {version} has no owner grant for its permissions")]
    VersionNotGranted { version: i64 },
    #[error("workflow {workflow_id} has no effective mandate to process mail")]
    NoMailAuthority { workflow_id: String },
}

/// What an observation did. Stored with the observation and returned again on a replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// A bill item and a run waiting for payment. `denied` effects were not performed; when
    /// `approval_decision_id` is set the owner was asked once to approve them.
    InvoiceTracked {
        run_id: String,
        item_id: String,
        version: i64,
        evidence_id: Option<String>,
        reminder_id: Option<String>,
        denied: Vec<Denial>,
        approval_decision_id: Option<String>,
    },
    /// The same invoice (payee and reference) was already tracked: attached as evidence.
    InvoiceRepeated {
        item_id: String,
        evidence_id: String,
    },
    /// Attached to the one matching bill; a closed bill stays closed.
    ReceiptAttached {
        item_id: String,
        evidence_id: String,
        item_closed: bool,
    },
    /// No bill matches clearly: one decision asks which bill, if any, it belongs to. Nothing
    /// was attached.
    ReceiptAmbiguous {
        decision_id: String,
        candidates: Vec<String>,
        question: ReceiptQuestion,
    },
    /// One bill matches but attaching is not authorised: one decision asks to approve it once.
    ReceiptHeld {
        item_id: String,
        decision_id: String,
    },
    /// An invoice with a tracked bill's payee and reference but a different amount, currency or
    /// due date. The bill was not changed and nothing was attached; `decision_id` is the one
    /// question asked, or `None` when asking was not authorised (blocked, reported only).
    InvoiceConflict {
        item_id: String,
        differences: Vec<String>,
        decision_id: Option<String>,
    },
    ReceiptUnmatched,
    Ignored,
    /// The model did not support a proposal; no invoice or receipt effect was applied.
    Unchecked {
        reason: String,
    },
    /// A receipt decision completed without enough evidence to attach automatically.
    ReceiptNeedsReview {
        reason: String,
    },
    /// The owner was asked to classify an uncertain invoice observation.
    InvoiceReview {
        decision_id: String,
    },
    Blocked {
        refusal: Refusal,
    },
}

/// Why a receipt was not attached without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptQuestion {
    /// More than one bill matches.
    SeveralMatches,
    /// One bill matches by payee, amount and currency, with no shared reference.
    WeakMatch,
    /// A bill shares the receipt's reference, but its payee, amount or currency differ.
    ReferenceConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    /// The mail was already observed; `outcome` is the recorded one and nothing was done.
    pub duplicate: bool,
    pub outcome: Outcome,
}

/// The result of [`InvoiceRuntime::mark_paid`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    Paid {
        item_id: String,
        run_id: String,
        cancelled_reminders: usize,
        withdrawn_decisions: Vec<String>,
    },
    /// Already paid through the runtime or closed elsewhere; the run is (now) finished.
    AlreadyClosed { item_id: String, run_id: String },
    /// Nothing was changed.
    Refused(Refusal),
}

/// What an answered runtime decision did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "resolution", rename_all = "snake_case")]
pub enum Resolution {
    Applied {
        item_id: String,
        evidence_id: Option<String>,
        reminder_id: Option<String>,
        skipped: Vec<String>,
    },
    Declined,
    Withdrawn {
        reason: String,
    },
    Blocked {
        refusal: Refusal,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answered {
    pub decision: Decision,
    /// False when the decision had already been answered (or withdrawn): this answer was not
    /// recorded and `resolution` is the earlier one.
    pub first_answer: bool,
    pub resolution: Resolution,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResumeReport {
    /// Runs whose item was closed outside the runtime, now finished.
    pub reconciled_runs: Vec<String>,
    /// Decisions answered or withdrawn outside the runtime, now resolved.
    pub resolved_decisions: Vec<String>,
    /// Unfinished runs of this workflow without a continuation: left untouched.
    pub unmanaged_runs: Vec<String>,
    /// Records whose decoding or reconciliation failed, by record id, with the error; each was
    /// rolled back on its own and the others still went through. Includes damaged records whose
    /// owning workflow cannot be read, which every workflow's resume reports.
    pub failed: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ObservationRecord {
    workflow_id: String,
    source: String,
    message_id: String,
    outcome: Outcome,
    at: i64,
    #[serde(default)]
    generation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Wait {
    Paid,
    Finished,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Continuation {
    run_id: String,
    workflow_id: String,
    version: i64,
    persona_id: String,
    item_id: String,
    wait: Wait,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Choice {
    option: String,
    item_id: String,
    version: i64,
    persona_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum PendingAction {
    /// Perform these refused effects once, on the owner's approval.
    ApproveOnce {
        item_id: String,
        evidence: Option<Evidence>,
        reminder: Option<Reminder>,
    },
    /// Attach a conflicting reissued invoice to the bill as evidence, nothing else.
    InvoiceConflict {
        item_id: String,
        evidence: Evidence,
        version: i64,
        persona_id: String,
    },
    /// Attach the receipt to the chosen bill.
    ChooseReceiptItem {
        kind: String,
        label: String,
        reference: String,
        choices: Vec<Choice>,
    },
    ChoosePaidItem {
        choices: Vec<PaidChoice>,
    },
    ReviewInvoice {
        review_item_id: String,
        version: i64,
        persona_id: String,
        source: String,
        message_id: String,
        received_at: i64,
        invoice: Option<InvoiceFacts>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PaidChoice {
    option: String,
    item_id: String,
    workflow_id: String,
}

/// Result of an authenticated owner's unqualified payment statement.
pub(crate) enum PaidInstruction {
    Paid(String),
    Question(String),
    NoBills,
    Refused(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingDecision {
    decision_id: String,
    workflow_id: String,
    action: PendingAction,
    resolution: Option<Resolution>,
}

struct Admission {
    version: i64,
    persona_id: String,
    definition: InvoiceDefinition,
    authority: Authority,
}

/// The invoice workflow runtime for one workflow id. Time and extraction are injected.
pub struct InvoiceRuntime<C, X> {
    store: DomainStore,
    workflow_id: String,
    clock: C,
    extractor: X,
}

/// A decision is about this exact candidate, not whichever item happens to match later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReceiptCandidate {
    item_id: String,
    pub(super) evidence: String,
}

impl<C: Clock, X: ExtractionPort> InvoiceRuntime<C, X> {
    pub fn open(path: &Path, workflow_id: &str, clock: C, extractor: X) -> Result<Self> {
        Ok(Self::new(
            DomainStore::open(path)?,
            workflow_id,
            clock,
            extractor,
        ))
    }

    pub fn new(store: DomainStore, workflow_id: &str, clock: C, extractor: X) -> Self {
        Self {
            store,
            workflow_id: workflow_id.to_owned(),
            clock,
            extractor,
        }
    }

    pub fn store(&self) -> &DomainStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut DomainStore {
        &mut self.store
    }

    /// Read the committed observation before starting an expensive asynchronous extraction.
    pub(crate) fn observed(&self, mail: &UntrustedMail) -> Result<Option<Observed>> {
        mail.validate_identity()
            .map_err(WorkflowError::InvalidObservation)?;
        Ok(get::<ObservationRecord>(
            self.store.connection(),
            OBSERVATION_KIND,
            &observation_key(&self.workflow_id, mail),
        )?
        .map(|(record, _)| Observed {
            duplicate: true,
            outcome: record.outcome,
        }))
    }

    /// Attach a stable generation to a legacy observation that predates generation tracking.
    pub(crate) fn unchecked_generation(&mut self, mail: &UntrustedMail) -> Result<Option<String>> {
        let key = observation_key(&self.workflow_id, mail);
        let now = self.clock.now();
        self.store.transact(|tx| {
            let Some((mut record, rev)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)?
            else {
                return Ok(None);
            };
            if !matches!(record.outcome, Outcome::Unchecked { .. }) {
                return Ok(None);
            }
            if let Some(generation) = record.generation {
                return Ok(Some(generation));
            }
            let generation = new_id();
            record.generation = Some(generation.clone());
            update(
                tx,
                OBSERVATION_KIND,
                &key,
                rev,
                &record,
                "workflow_observation.retry_prepared",
                now,
            )?;
            Ok(Some(generation))
        })
    }

    /// Reopen legacy unchecked observations for one fresh classification attempt. Concurrent
    /// workers serialize here; the subsequent observation transaction still deduplicates effects.
    pub(crate) fn retry_unchecked(
        &mut self,
        mail: &UntrustedMail,
        reason: &str,
        generation: &str,
    ) -> Result<bool> {
        let key = observation_key(&self.workflow_id, mail);
        self.store.transact(|tx| {
            let Some((record, rev)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)? else { return Ok(false); };
            if !matches!(record.outcome, Outcome::Unchecked { reason: ref stored } if stored == reason) || record.generation.as_deref() != Some(generation) { return Ok(false); }
            tx.execute("DELETE FROM assistant_domain_entities WHERE kind=?1 AND id=?2 AND revision=?3", rusqlite::params![OBSERVATION_KIND, key, rev])?;
            tx.execute("UPDATE workflow_mail SET status='pending', attempts=0, last_error=NULL WHERE workflow_id=?1 AND source=?2 AND message_id=?3", rusqlite::params![self.workflow_id, mail.source, mail.message_id])?;
            Ok(true)
        })
    }

    #[cfg(test)]
    pub(crate) fn record_unchecked(
        &mut self,
        mail: &UntrustedMail,
        reason: &str,
        retry_legacy: bool,
    ) -> Result<Observed> {
        mail.validate_identity()
            .map_err(WorkflowError::InvalidObservation)?;
        let key = observation_key(&self.workflow_id, mail);
        let wf = self.workflow_id.clone();
        let now = self.clock.now();
        self.store.transact(|tx| {
            if let Some((record, _)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)? {
                return Ok(Observed {
                    duplicate: true,
                    outcome: record.outcome,
                });
            }
            if let Err(refusal) = admit_mail(tx, &wf)? {
                return Ok(Observed {
                    duplicate: false,
                    outcome: Outcome::Blocked { refusal },
                });
            }
            let outcome = if retry_legacy {
                Outcome::Unchecked {
                    reason: reason.into(),
                }
            } else {
                Outcome::ReceiptNeedsReview {
                    reason: reason.into(),
                }
            };
            timeline(
                tx,
                None,
                None,
                &format!("Mail {} needs review: {reason}", mail.evidence_reference()),
                false,
                now,
            )?;
            let record = ObservationRecord {
                workflow_id: wf,
                source: mail.source.clone(),
                message_id: mail.message_id.clone(),
                outcome: outcome.clone(),
                at: now,
                generation: Some(new_id()),
            };
            insert(tx, OBSERVATION_KIND, &key, None, &record, now)?;
            Ok(Observed {
                duplicate: false,
                outcome,
            })
        })
    }

    pub(crate) fn record_classification_review(
        &mut self,
        mail: &UntrustedMail,
        invoice: Option<InvoiceFacts>,
    ) -> Result<Observed> {
        mail.validate_identity()
            .map_err(WorkflowError::InvalidObservation)?;
        let key = observation_key(&self.workflow_id, mail);
        let wf = self.workflow_id.clone();
        let now = self.clock.now();
        self.store.transact(|tx| {
            if let Some((record, _)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)? {
                return Ok(Observed { duplicate: true, outcome: record.outcome });
            }
            let admission = match admit_current(tx, &wf)? {
                Ok(admission) => admission,
                Err(refusal) => return Ok(Observed { duplicate: false, outcome: Outcome::Blocked { refusal } }),
            };
            for effect in [Effect::CreateItem, Effect::AskOwner] {
                if let Err(denial) = admission.authority.permits(effect) {
                    return Ok(Observed { duplicate: false, outcome: blocked(denial) });
                }
            }
            let item_id = new_id();
            let item = WorkItem { id: item_id.clone(), title: "Review possible invoice".into(),
                kind: Some("invoice_review".into()), status: "open".into(),
                persona_id: admission.persona_id.clone(), next_actor: "owner".into(),
                waiting_for: "Invoice classification".into(),
                why: "The invoice classification was uncertain.".into(), due_at: None,
                facts: json!({"mail": mail.evidence_reference()}), workflow_id: Some(wf.clone()), created_at: now };
            insert_item_in(tx, &item, now)?;
            let decision_id = new_id();
            let context = match &invoice {
                Some(facts) => format!("{} · {} · reference {}", facts.payee, display_amount(facts.amount_minor, &facts.currency), facts.reference),
                None => "The extraction did not provide bill details. The mail remains available for review.".into(),
            };
            let mut options = vec!["No, ignore it".into()];
            if invoice.is_some() { options.insert(0, "Yes, track it".into()); }
            let decision = Decision { id: decision_id.clone(), item_id: item_id.clone(), persona_id: admission.persona_id.clone(),
                kind: "question".into(), title: "Is this a bill?".into(), context, evidence_refs: vec![],
                options, status: DecisionStatus::Pending,
                answer: None, answered_via: None, answered_at: None, withdrawn_reason: None,
                withdrawn_at: None, closed_at: None, created_at: now };
            insert_decision_in(tx, &decision, now)?;
            let pending = PendingDecision { decision_id: decision_id.clone(), workflow_id: wf.clone(),
                action: PendingAction::ReviewInvoice { review_item_id: item_id.clone(), version: admission.version,
                    persona_id: admission.persona_id, source: mail.source.clone(), message_id: mail.message_id.clone(),
                    received_at: mail.received_at, invoice }, resolution: None };
            insert(tx, PENDING_KIND, &decision_id, Some(&item_id), &pending, now)?;
            let outcome = Outcome::InvoiceReview { decision_id };
            let record = ObservationRecord { workflow_id: wf, source: mail.source.clone(), message_id: mail.message_id.clone(), outcome: outcome.clone(), at: now, generation: Some(new_id()) };
            insert(tx, OBSERVATION_KIND, &key, None, &record, now)?;
            Ok(Observed { duplicate: false, outcome })
        })
    }

    pub(crate) fn record_negative(&mut self, mail: &UntrustedMail) -> Result<Observed> {
        mail.validate_identity()
            .map_err(WorkflowError::InvalidObservation)?;
        let key = observation_key(&self.workflow_id, mail);
        let wf = self.workflow_id.clone();
        let now = self.clock.now();
        self.store.transact(|tx| {
            if let Some((record, _)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)? {
                return Ok(Observed {
                    duplicate: true,
                    outcome: record.outcome,
                });
            }
            if let Err(refusal) = admit_mail(tx, &wf)? {
                return Ok(Observed {
                    duplicate: false,
                    outcome: Outcome::Blocked { refusal },
                });
            }
            timeline(
                tx,
                None,
                None,
                &format!(
                    "Mail {} was classified as not a bill",
                    mail.evidence_reference()
                ),
                true,
                now,
            )?;
            let outcome = Outcome::Ignored;
            let record = ObservationRecord {
                workflow_id: wf,
                source: mail.source.clone(),
                message_id: mail.message_id.clone(),
                outcome: outcome.clone(),
                at: now,
                generation: Some(new_id()),
            };
            insert(tx, OBSERVATION_KIND, &key, None, &record, now)?;
            Ok(Observed {
                duplicate: false,
                outcome,
            })
        })
    }

    pub(crate) fn record_receipt_review(
        &mut self,
        mail: &UntrustedMail,
        facts: &ReceiptFacts,
        candidate: &ReceiptCandidate,
    ) -> Result<Observed> {
        mail.validate_identity()
            .map_err(WorkflowError::InvalidObservation)?;
        let key = observation_key(&self.workflow_id, mail);
        let wf = self.workflow_id.clone();
        let now = self.clock.now();
        self.store.transact(|tx| {
            if let Some((record, _)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)? {
                return Ok(Observed {
                    duplicate: true,
                    outcome: record.outcome,
                });
            }
            if let Err(refusal) = admit_mail(tx, &wf)? {
                return Ok(Observed {
                    duplicate: false,
                    outcome: Outcome::Blocked { refusal },
                });
            }
            if receipt_candidate(tx, &wf, facts)?.as_ref() != Some(candidate) {
                return Err(WorkflowError::InvalidObservation(
                    "receipt candidate changed; retry decision".into(),
                ));
            }
            let entries = managed_items(tx, &wf)?;
            let entry = entries
                .iter()
                .find(|(item, _)| item.id == candidate.item_id)
                .ok_or_else(|| domain::Error::Stale("receipt candidate disappeared".into()))?;
            let outcome = ask_receipt(
                tx,
                &wf,
                mail,
                facts,
                &[entry],
                ReceiptQuestion::WeakMatch,
                now,
            )?;
            if matches!(outcome, Outcome::Blocked { .. }) {
                return Ok(Observed {
                    duplicate: false,
                    outcome,
                });
            }
            let record = ObservationRecord {
                workflow_id: wf,
                source: mail.source.clone(),
                message_id: mail.message_id.clone(),
                outcome: outcome.clone(),
                at: now,
                generation: Some(new_id()),
            };
            insert(tx, OBSERVATION_KIND, &key, None, &record, now)?;
            Ok(Observed {
                duplicate: false,
                outcome,
            })
        })
    }

    /// Check current admission before handing untrusted mail to the model.
    pub(crate) fn admission(&mut self) -> Result<std::result::Result<(), Refusal>> {
        let wf = self.workflow_id.clone();
        self.store.transact(|tx| admit_mail(tx, &wf))
    }

    pub(crate) fn receipt_candidate(
        &mut self,
        facts: &ReceiptFacts,
    ) -> Result<Option<ReceiptCandidate>> {
        let wf = self.workflow_id.clone();
        self.store.transact(|tx| receipt_candidate(tx, &wf, facts))
    }

    /// A continuation may outlive its workflow's current version or active status.
    pub(crate) fn has_continuations(&self) -> Result<bool> {
        Ok(self.store.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM assistant_domain_entities c JOIN assistant_domain_entities r ON r.kind = 'run' AND r.id = c.id WHERE c.kind = ?1 AND r.parent_id = ?2)",
            rusqlite::params![CONTINUATION_KIND, self.workflow_id], |row| row.get(0),
        )?)
    }

    /// Observes one mail. A mail already observed by this workflow returns its recorded outcome
    /// without calling the extraction port. Extraction errors record nothing.
    pub fn observe(&mut self, mail: &UntrustedMail) -> Result<Observed> {
        self.observe_inner(mail, false, false, None)
    }

    #[cfg(test)]
    pub(crate) fn observe_authorized(&mut self, mail: &UntrustedMail) -> Result<Observed> {
        self.observe_inner(mail, true, false, None)
    }

    pub(crate) fn observe_decided(
        &mut self,
        mail: &UntrustedMail,
        receipt: Option<&ReceiptCandidate>,
    ) -> Result<Observed> {
        self.observe_inner(mail, true, true, receipt)
    }

    fn observe_inner(
        &mut self,
        mail: &UntrustedMail,
        require_current: bool,
        require_decision: bool,
        receipt: Option<&ReceiptCandidate>,
    ) -> Result<Observed> {
        mail.validate_identity()
            .map_err(WorkflowError::InvalidObservation)?;
        let key = observation_key(&self.workflow_id, mail);
        if let Some((record, _)) =
            get::<ObservationRecord>(self.store.connection(), OBSERVATION_KIND, &key)?
        {
            return Ok(Observed {
                duplicate: true,
                outcome: record.outcome,
            });
        }
        let extraction = self
            .extractor
            .extract(mail)
            .map_err(|e| WorkflowError::Extraction(e.0))?;
        extraction
            .validate()
            .map_err(WorkflowError::InvalidExtraction)?;
        let now = self.clock.now();
        let wf = self.workflow_id.clone();
        self.store.transact(|tx| {
            // Re-checked under the write lock: another writer may have observed it meanwhile.
            if let Some((record, _)) = get::<ObservationRecord>(tx, OBSERVATION_KIND, &key)? {
                return Ok(Observed {
                    duplicate: true,
                    outcome: record.outcome,
                });
            }
            if require_current && let Err(refusal) = admit_mail(tx, &wf)? {
                return Ok(Observed {
                    duplicate: false,
                    outcome: Outcome::Blocked { refusal },
                });
            }
            let outcome = match &extraction {
                Extraction::Invoice(facts) => on_invoice(tx, &wf, mail, facts, now)?,
                Extraction::Receipt(facts)
                    if require_decision
                        && receipt_candidate(tx, &wf, facts)?.as_ref() != receipt =>
                {
                    return Err(WorkflowError::InvalidObservation(
                        "receipt candidate changed; retry decision".into(),
                    ));
                }
                Extraction::Receipt(facts) => on_receipt(tx, &wf, mail, facts, now)?,
                Extraction::Unrelated => Outcome::Ignored,
            };
            let record = ObservationRecord {
                workflow_id: wf.clone(),
                source: mail.source.clone(),
                message_id: mail.message_id.clone(),
                outcome: outcome.clone(),
                at: now,
                generation: Some(new_id()),
            };
            insert(tx, OBSERVATION_KIND, &key, None, &record, now)?;
            Ok(Observed {
                duplicate: false,
                outcome,
            })
        })
    }

    /// Records the owner's statement that a tracked bill is paid: closes the item as `paid`,
    /// cancels its reminders, withdraws reminder-only approvals and finishes the run. Never
    /// executes a payment.
    pub fn mark_paid(&mut self, item_id: &str, owner: &OwnerGrant) -> Result<Transition> {
        let via = owner.via();
        let now = self.clock.now();
        let wf = self.workflow_id.clone();
        self.store.transact(|tx| {
            let Some((cont, _)) = continuation_for_item(tx, &wf, item_id)? else {
                return Ok(Transition::Refused(Refusal::NotManaged {
                    item_id: item_id.into(),
                }));
            };
            let (item, _): (WorkItem, _) = get_required(tx, "item", item_id)?;
            let closed = Transition::AlreadyClosed {
                item_id: item_id.into(),
                run_id: cont.run_id.clone(),
            };
            if cont.wait == Wait::Finished {
                return Ok(closed);
            }
            if item.is_closed() {
                if !undo_live(tx, item_id, now)? {
                    finish_run(tx, &cont, "closed_elsewhere", now)?;
                }
                return Ok(closed);
            }
            let admission = match admit_version(tx, &wf, cont.version, &cont.persona_id)? {
                Ok(a) => a,
                Err(refusal) => return Ok(Transition::Refused(refusal)),
            };
            if let Err(denial) = admission.authority.permits(Effect::RecordPayment) {
                return Ok(Transition::Refused(Refusal::NotAuthorized { denial }));
            }
            let cancelled_reminders = list::<Reminder>(tx, "reminder", Some(item_id))?
                .iter()
                .filter(|r| r.status == ReminderStatus::Pending)
                .count();
            domain::complete_item_in(tx, item_id, "paid", now)?;
            let handoff = Handoff {
                id: new_id(),
                item_id: item_id.into(),
                actor: "owner".into(),
                description: format!("Marked paid via {via}"),
                at: now,
            };
            insert(tx, "handoff", &handoff.id, Some(item_id), &handoff, now)?;
            let withdrawn_decisions = withdraw_reminder_approvals(tx, &wf, item_id, now)?;
            finish_run(tx, &cont, "paid", now)?;
            Ok(Transition::Paid {
                item_id: item_id.into(),
                run_id: cont.run_id,
                cancelled_reminders,
                withdrawn_decisions,
            })
        })
    }

    /// Answers a decision this runtime asked, through the domain's decision record, and applies
    /// its effect in the same transaction. A second answer, from any surface, is not recorded
    /// and returns the first resolution.
    pub fn answer(
        &mut self,
        decision_id: &str,
        answer: &str,
        owner: &OwnerGrant,
    ) -> Result<Answered> {
        let via = owner.via();
        let now = self.clock.now();
        let wf = self.workflow_id.clone();
        self.store.transact(|tx| {
            let Some((pending, rev)) = get::<PendingDecision>(tx, PENDING_KIND, decision_id)?
            else {
                return Err(WorkflowError::NotWorkflowDecision(decision_id.into()));
            };
            if pending.workflow_id != wf {
                return Err(WorkflowError::NotWorkflowDecision(decision_id.into()));
            }
            match answer_decision_in(tx, decision_id, answer, via, now) {
                Ok(decision) => {
                    let resolution = resolve(tx, pending, rev, &decision, true, now)?;
                    Ok(Answered {
                        decision,
                        first_answer: true,
                        resolution,
                    })
                }
                Err(domain::Error::Stale(_)) => {
                    let (decision, _): (Decision, _) = get_required(tx, "decision", decision_id)?;
                    let resolution = match pending.resolution.clone() {
                        Some(resolution) => resolution,
                        // Answered on the record without this runtime: resolved as unauthenticated, no effect.
                        None => resolve(tx, pending, rev, &decision, false, now)?,
                    };
                    Ok(Answered {
                        decision,
                        first_answer: false,
                        resolution,
                    })
                }
                Err(error) => Err(error.into()),
            }
        })
    }

    /// Restart reconciliation; executes no step of its own and applies no owner choice. Finishes
    /// runs whose bill was closed outside the runtime, records decisions withdrawn (or, in older
    /// data, answered) outside it, and reports unfinished runs without a continuation untouched.
    /// Each unit runs in its own savepoint: one failure is reported, not fatal to the batch.
    pub fn resume(&mut self) -> Result<ResumeReport> {
        let now = self.clock.now();
        let wf = self.workflow_id.clone();
        self.store.transact(|tx| {
            let mut report = ResumeReport::default();
            // Rows are listed undecoded; each is decoded and reconciled in its own savepoint, so
            // a damaged row (of any workflow) is reported by id and never blocks the others.
            let continuation_rows = raw_rows(tx, CONTINUATION_KIND, None)?;
            for row in &continuation_rows {
                match isolated(tx, || {
                    let Some((cont, _)) = owned::<Continuation>(row, &wf, "run_id")? else {
                        return Ok(false);
                    };
                    if cont.wait != Wait::Paid {
                        return Ok(false);
                    }
                    let (item, _): (WorkItem, _) = get_required(tx, "item", &cont.item_id)?;
                    if item.is_closed() {
                        if undo_live(tx, &cont.item_id, now)? {
                            return Ok(false);
                        }
                        withdraw_reminder_approvals(tx, &wf, &cont.item_id, now)?;
                        finish_run(tx, &cont, "closed_elsewhere", now)?;
                    }
                    Ok(item.is_closed())
                })? {
                    Ok(true) => report.reconciled_runs.push(row.id.clone()),
                    Ok(false) => {}
                    Err(error) => report.failed.push((row.id.clone(), error)),
                }
            }
            for row in raw_rows(tx, PENDING_KIND, None)? {
                match isolated(tx, || {
                    let Some((pending, rev)) = owned::<PendingDecision>(&row, &wf, "decision_id")?
                    else {
                        return Ok(false);
                    };
                    if pending.resolution.is_some() {
                        return Ok(false);
                    }
                    let (decision, _): (Decision, _) =
                        get_required(tx, "decision", &pending.decision_id)?;
                    if decision.status == DecisionStatus::Pending {
                        return Ok(false);
                    }
                    resolve(tx, pending, rev, &decision, false, now)?;
                    Ok(true)
                })? {
                    Ok(true) => report.resolved_decisions.push(row.id.clone()),
                    Ok(false) => {}
                    Err(error) => report.failed.push((row.id.clone(), error)),
                }
            }
            // A continuation's id is its run's id, so a run with any continuation row (even a
            // damaged one, reported above) is not reported again as unmanaged.
            for row in raw_rows(tx, "run", Some(&wf))? {
                if continuation_rows.iter().any(|c| c.id == row.id) {
                    continue;
                }
                match serde_json::from_str::<WorkflowRun>(&row.body) {
                    Ok(run) if run.finished_at.is_none() => report.unmanaged_runs.push(row.id),
                    Ok(_) => {}
                    Err(error) => report
                        .failed
                        .push((row.id, format!("run record is malformed: {error}"))),
                }
            }
            Ok(report)
        })
    }
}

/// Runs `f` inside a savepoint of the caller's transaction: on error its writes are rolled back
/// and the error returned as text, leaving the transaction usable.
fn isolated<T>(
    tx: &Transaction<'_>,
    f: impl FnOnce() -> Result<T>,
) -> Result<std::result::Result<T, String>> {
    tx.execute_batch("SAVEPOINT workflow_unit")?;
    match f() {
        Ok(value) => {
            tx.execute_batch("RELEASE workflow_unit")?;
            Ok(Ok(value))
        }
        Err(error) => {
            tx.execute_batch("ROLLBACK TO workflow_unit; RELEASE workflow_unit")?;
            Ok(Err(error.to_string()))
        }
    }
}

fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}

fn undo_live(tx: &Transaction<'_>, item_id: &str, now: i64) -> Result<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM assistant_domain_undo WHERE kind='item' AND entity_id=?1 AND used=0 AND expires_at>?2)", rusqlite::params![item_id, now], |row| row.get(0))?)
}

/// Length-prefixed so no choice of source or id can collide with another pair.
pub(crate) fn observation_key(workflow_id: &str, mail: &UntrustedMail) -> String {
    format!(
        "{}:{}|{}:{}|{}",
        workflow_id.len(),
        workflow_id,
        mail.source.len(),
        mail.source,
        mail.message_id
    )
}

fn admit_current(
    tx: &Transaction<'_>,
    workflow_id: &str,
) -> Result<std::result::Result<Admission, Refusal>> {
    let (workflow, _): (Workflow, _) = get_required(tx, "workflow", workflow_id)?;
    if workflow.status != "active" {
        return Ok(Err(Refusal::WorkflowNotActive {
            workflow_id: workflow_id.into(),
            status: workflow.status,
        }));
    }
    let Some(version) = workflow.current_version else {
        return Ok(Err(Refusal::NoActiveVersion {
            workflow_id: workflow_id.into(),
        }));
    };
    admit_version(tx, workflow_id, version, &workflow.persona_id)
}

fn admit_mail(tx: &Transaction<'_>, workflow_id: &str) -> Result<std::result::Result<(), Refusal>> {
    let admission = match admit_current(tx, workflow_id)? {
        Ok(admission) => admission,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if [Effect::CreateItem, Effect::AttachEvidence, Effect::AskOwner]
        .into_iter()
        .all(|effect| admission.authority.permits(effect).is_err())
    {
        return Ok(Err(Refusal::NoMailAuthority {
            workflow_id: workflow_id.into(),
        }));
    }
    Ok(Ok(()))
}

/// The authority of a given (pinned) version: its own definition and grant, never the
/// workflow's current ones, intersected with the persona's current standing mandate.
fn admit_version(
    tx: &Transaction<'_>,
    workflow_id: &str,
    version: i64,
    persona_id: &str,
) -> Result<std::result::Result<Admission, Refusal>> {
    let Some(record) = list::<WorkflowVersion>(tx, "workflow_version", Some(workflow_id))?
        .into_iter()
        .find(|v| v.version == version)
    else {
        return Ok(Err(Refusal::VersionMissing { version }));
    };
    let (definition, grant) = match InvoiceDefinition::parse(&record) {
        Ok(parsed) => parsed,
        Err(refusal) => return Ok(Err(refusal)),
    };
    // `parse` succeeded, so the version carries a full permission set.
    let permissions = record.permissions.as_deref().unwrap_or_default();
    if !mandate::version_granted(tx, workflow_id, version, permissions)? {
        return Ok(Err(Refusal::VersionNotGranted { version }));
    }
    let mandate = mandate::load_mandate(tx, persona_id)?;
    Ok(Ok(Admission {
        version,
        persona_id: persona_id.into(),
        definition,
        authority: Authority::new(&mandate, &grant),
    }))
}

/// Interpret only a bare owner statement, never model output or mail, under the write lock
/// that admitted it. Candidate identities are fixed into the resulting decision.
pub(crate) fn paid_instruction_in(
    tx: &Transaction<'_>,
    owner: &OwnerGrant,
    key: &str,
    now: i64,
) -> Result<PaidInstruction> {
    let mut candidates = Vec::new();
    for workflow in list::<Workflow>(tx, "workflow", None)? {
        if workflow.persona_id != "budget" {
            continue;
        }
        for (item, cont) in managed_items(tx, &workflow.id)? {
            if item.persona_id == "budget"
                && item.kind.as_deref() == Some("bill")
                && !item.is_closed()
                && cont.wait == Wait::Paid
            {
                candidates.push((item, cont));
            }
        }
    }
    candidates.sort_by(|(a, _), (b, _)| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    if candidates.is_empty() {
        return Ok(PaidInstruction::NoBills);
    }
    if candidates.len() == 1 {
        let (item, cont) = &candidates[0];
        return match record_owner_paid_in(tx, &cont.workflow_id, &item.id, owner, now)? {
            Ok(()) => Ok(PaidInstruction::Paid(item.title.clone())),
            Err(refusal) => Ok(PaidInstruction::Refused(refusal.to_string())),
        };
    }
    // Asking is itself a delegated effect; all candidates must permit it.
    for (_, cont) in &candidates {
        let admission = match admit_version(tx, &cont.workflow_id, cont.version, &cont.persona_id)?
        {
            Ok(admission) => admission,
            Err(refusal) => return Ok(PaidInstruction::Refused(refusal.to_string())),
        };
        if let Err(denial) = admission.authority.permits(Effect::AskOwner) {
            return Ok(PaidInstruction::Refused(
                Refusal::NotAuthorized { denial }.to_string(),
            ));
        }
    }
    let mut choices: Vec<PaidChoice> = Vec::new();
    for (item, cont) in &candidates {
        let base = format!(
            "{} ({})",
            item.title,
            fact(item, "reference").unwrap_or("no reference")
        );
        let mut option = base.clone();
        let mut n = 2;
        while choices.iter().any(|choice| choice.option == option) || option == NONE_OF_THESE {
            option = format!("{base} #{n}");
            n += 1;
        }
        choices.push(PaidChoice {
            option,
            item_id: item.id.clone(),
            workflow_id: cont.workflow_id.clone(),
        });
    }
    let id = format!("paid-decision-{key}");
    let (anchor, cont) = &candidates[0];
    let mut options: Vec<String> = choices.iter().map(|choice| choice.option.clone()).collect();
    options.push(NONE_OF_THESE.into());
    let decision = Decision {
        id: id.clone(),
        item_id: anchor.id.clone(),
        persona_id: "budget".into(),
        kind: "question".into(),
        title: "Which bill did you pay?".into(),
        context: "You said paid, but more than one bill is open. Nothing has been marked paid."
            .into(),
        evidence_refs: vec![],
        options,
        status: DecisionStatus::Pending,
        answer: None,
        answered_via: None,
        answered_at: None,
        withdrawn_reason: None,
        withdrawn_at: None,
        closed_at: None,
        created_at: now,
    };
    insert_decision_in(tx, &decision, now)?;
    let pending = PendingDecision {
        decision_id: id.clone(),
        workflow_id: cont.workflow_id.clone(),
        action: PendingAction::ChoosePaidItem { choices },
        resolution: None,
    };
    insert(tx, PENDING_KIND, &id, Some(&anchor.id), &pending, now)?;
    Ok(PaidInstruction::Question(id))
}

fn record_owner_paid_in(
    tx: &Transaction<'_>,
    wf: &str,
    item_id: &str,
    owner: &OwnerGrant,
    now: i64,
) -> Result<std::result::Result<(), Refusal>> {
    let Some((cont, _)) = continuation_for_item(tx, wf, item_id)? else {
        return Ok(Err(Refusal::NotManaged {
            item_id: item_id.into(),
        }));
    };
    let (item, _): (WorkItem, _) = get_required(tx, "item", item_id)?;
    if item.is_closed() || cont.wait != Wait::Paid {
        return Err(domain::Error::Stale("bill is already closed".into()).into());
    }
    if item.kind.as_deref() != Some("bill")
        || item.persona_id != "budget"
        || cont.persona_id != "budget"
    {
        return Err(domain::Error::Stale("bill no longer belongs to Budget".into()).into());
    }
    let admission = match admit_version(tx, wf, cont.version, &cont.persona_id)? {
        Ok(admission) => admission,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if let Err(denial) = admission.authority.permits(Effect::RecordPayment) {
        return Ok(Err(Refusal::NotAuthorized { denial }));
    }
    let handoff = Handoff {
        id: new_id(),
        item_id: item_id.into(),
        actor: "owner".into(),
        description: format!("Marked paid via {}", owner.via()),
        at: now,
    };
    insert(tx, "handoff", &handoff.id, Some(item_id), &handoff, now)?;
    domain::complete_item_command_in(tx, item_id, "paid", now)?;
    Ok(Ok(()))
}

fn blocked(denial: Denial) -> Outcome {
    Outcome::Blocked {
        refusal: Refusal::NotAuthorized { denial },
    }
}

fn on_invoice(
    tx: &Transaction<'_>,
    wf: &str,
    mail: &UntrustedMail,
    facts: &InvoiceFacts,
    now: i64,
) -> Result<Outcome> {
    on_invoice_with_version(tx, wf, mail, facts, now, None)
}

fn on_invoice_with_version(
    tx: &Transaction<'_>,
    wf: &str,
    mail: &UntrustedMail,
    facts: &InvoiceFacts,
    now: i64,
    pinned: Option<(i64, &str)>,
) -> Result<Outcome> {
    // An invoice for a tracked bill (same payee and reference) belongs to that bill's pinned run,
    // whatever the workflow's current version is; it never creates a second bill.
    if let Some((item, cont)) = managed_items(tx, wf)?.into_iter().find(|(item, _)| {
        fact(item, "reference") == Some(facts.reference.as_str())
            && fact(item, "payee").is_some_and(|p| same_payee(p, &facts.payee))
    }) {
        return reissued_invoice(tx, wf, mail, facts, &item, &cont, now);
    }
    let admission = match if let Some((version, persona)) = pinned {
        admit_version(tx, wf, version, persona)?
    } else {
        admit_current(tx, wf)?
    } {
        Ok(a) => a,
        Err(refusal) => return Ok(Outcome::Blocked { refusal }),
    };
    let authority = &admission.authority;
    if let Err(denial) = authority.permits(Effect::CreateItem) {
        return Ok(blocked(denial));
    }
    let amount = display_amount(facts.amount_minor, &facts.currency);
    let item = WorkItem {
        id: new_id(),
        title: format!("Pay {}", facts.payee),
        kind: Some("bill".into()),
        status: "open".into(),
        persona_id: admission.persona_id.clone(),
        next_actor: "owner".into(),
        waiting_for: "Payment".into(),
        why: format!(
            "Invoice {} from {} for {amount}",
            facts.reference, facts.payee
        ),
        due_at: facts.due_at,
        facts: json!({
            "payee": facts.payee,
            "amount_minor": facts.amount_minor,
            "currency": facts.currency,
            "reference": facts.reference,
            "due_date": facts.due_date,
        }),
        workflow_id: Some(wf.into()),
        created_at: now,
    };
    insert_item_in(tx, &item, now)?;
    let mut path = vec!["extract".to_owned(), "create_item".to_owned()];
    let mut denied = Vec::new();
    let (mut evidence_id, mut reminder_id) = (None, None);
    let (mut held_evidence, mut held_reminder) = (None, None);

    let evidence = mail_evidence(&item.id, mail, "invoice", "Invoice", now);
    match authority.permits(Effect::AttachEvidence) {
        Ok(()) => {
            add_evidence_in(tx, &evidence, now)?;
            evidence_id = Some(evidence.id);
            path.push("attach_evidence".into());
        }
        Err(denial) => {
            denied.push(denial);
            held_evidence = Some(evidence);
            path.push("attach_evidence:refused".into());
        }
    }
    match facts.due_at {
        None => path.push("schedule_reminder:no_due_date".into()),
        Some(due) => {
            let reminder = Reminder {
                id: new_id(),
                item_id: item.id.clone(),
                due_at: due
                    .saturating_sub(admission.definition.remind_before_ms)
                    .max(now),
                status: ReminderStatus::Pending,
                message: format!("{} is due ({amount})", item.title),
                fired_at: None,
            };
            match authority.permits(Effect::ScheduleReminder) {
                Ok(()) => {
                    insert_reminder_in(tx, &reminder, now)?;
                    reminder_id = Some(reminder.id);
                    path.push("schedule_reminder".into());
                }
                Err(denial) => {
                    denied.push(denial);
                    held_reminder = Some(reminder);
                    path.push("schedule_reminder:refused".into());
                }
            }
        }
    }
    path.push("wait_paid".into());

    let mut approval_decision_id = None;
    if !denied.is_empty() {
        match authority.permits(Effect::AskOwner) {
            Ok(()) => {
                let id = ask_approval(
                    tx,
                    wf,
                    &admission,
                    &item,
                    &denied,
                    evidence_id.iter().cloned().collect(),
                    held_evidence,
                    held_reminder,
                    now,
                )?;
                approval_decision_id = Some(id);
            }
            Err(denial) => denied.push(denial),
        }
    }

    let run = WorkflowRun {
        id: new_id(),
        workflow_id: wf.into(),
        version: admission.version,
        status: "waiting".into(),
        path: json!(path),
        item_id: Some(item.id.clone()),
        created_item_id: Some(item.id.clone()),
        changed_item_id: None,
        started_at: now,
        finished_at: None,
    };
    insert_run_in(tx, &run, now)?;
    let cont = Continuation {
        run_id: run.id.clone(),
        workflow_id: wf.into(),
        version: admission.version,
        persona_id: admission.persona_id.clone(),
        item_id: item.id.clone(),
        wait: Wait::Paid,
    };
    insert(tx, CONTINUATION_KIND, &run.id, Some(&item.id), &cont, now)?;
    timeline(
        tx,
        Some(&item.id),
        Some(&admission.persona_id),
        "Invoice tracked; waiting for payment",
        false,
        now,
    )?;
    Ok(Outcome::InvoiceTracked {
        run_id: run.id,
        item_id: item.id,
        version: admission.version,
        evidence_id,
        reminder_id,
        denied,
        approval_decision_id,
    })
}

fn format_day(at: Option<i64>) -> String {
    at.and_then(|ms| time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok())
        .map_or_else(|| "no due date".into(), |d| d.date().to_string())
}

/// The details in which an invoice differs from the tracked bill it names.
fn invoice_differences(item: &WorkItem, facts: &InvoiceFacts) -> Vec<String> {
    let mut differences = Vec::new();
    let amount = item.facts.get("amount_minor").and_then(|v| v.as_i64());
    let currency = fact(item, "currency");
    if amount != Some(facts.amount_minor) || currency != Some(facts.currency.as_str()) {
        let tracked = match (amount, currency) {
            (Some(a), Some(c)) => display_amount(a, c),
            _ => "unknown amount".into(),
        };
        differences.push(format!(
            "amount {tracked} is now {}",
            display_amount(facts.amount_minor, &facts.currency)
        ));
    }
    if item.due_at != facts.due_at {
        differences.push(format!(
            "due date {} is now {}",
            fact(item, "due_date").map_or_else(|| format_day(item.due_at), str::to_owned),
            facts
                .due_date
                .clone()
                .unwrap_or_else(|| format_day(facts.due_at))
        ));
    }
    differences
}

/// An invoice naming a tracked bill: identical details are evidence; any changed detail is a
/// conflict the owner decides, never a silent update or a second bill.
fn reissued_invoice(
    tx: &Transaction<'_>,
    wf: &str,
    mail: &UntrustedMail,
    facts: &InvoiceFacts,
    item: &WorkItem,
    cont: &Continuation,
    now: i64,
) -> Result<Outcome> {
    let pinned = match admit_version(tx, wf, cont.version, &cont.persona_id)? {
        Ok(a) => a,
        Err(refusal) => return Ok(Outcome::Blocked { refusal }),
    };
    let differences = invoice_differences(item, facts);
    if differences.is_empty() {
        if let Err(denial) = pinned.authority.permits(Effect::AttachEvidence) {
            return Ok(blocked(denial));
        }
        let evidence = mail_evidence(&item.id, mail, "invoice", "Invoice (sent again)", now);
        add_evidence_in(tx, &evidence, now)?;
        return Ok(Outcome::InvoiceRepeated {
            item_id: item.id.clone(),
            evidence_id: evidence.id,
        });
    }
    let mut decision_id = None;
    if pinned.authority.permits(Effect::AskOwner).is_ok() {
        let decision = Decision {
            id: new_id(),
            item_id: item.id.clone(),
            persona_id: pinned.persona_id.clone(),
            kind: "question".into(),
            title: format!(
                "\u{201c}{}\u{201d} was invoiced again with different details",
                item.title
            ),
            context: format!(
                "Invoice {} from {} was sent again, but its {}. The tracked bill was not changed \
                 and nothing was attached.",
                facts.reference,
                facts.payee,
                differences.join("; ")
            ),
            evidence_refs: Vec::new(),
            options: vec![ATTACH_AS_EVIDENCE.into(), IGNORE_IT.into()],
            status: DecisionStatus::Pending,
            answer: None,
            answered_via: None,
            answered_at: None,
            withdrawn_reason: None,
            withdrawn_at: None,
            closed_at: None,
            created_at: now,
        };
        insert_decision_in(tx, &decision, now)?;
        let pending = PendingDecision {
            decision_id: decision.id.clone(),
            workflow_id: wf.into(),
            action: PendingAction::InvoiceConflict {
                item_id: item.id.clone(),
                evidence: mail_evidence(
                    &item.id,
                    mail,
                    "invoice",
                    "Invoice (sent again, different details)",
                    now,
                ),
                version: cont.version,
                persona_id: cont.persona_id.clone(),
            },
            resolution: None,
        };
        insert(
            tx,
            PENDING_KIND,
            &decision.id,
            Some(&item.id),
            &pending,
            now,
        )?;
        decision_id = Some(decision.id);
    } else {
        timeline(
            tx,
            Some(&item.id),
            Some(&pinned.persona_id),
            "Invoice sent again with different details; not attached",
            false,
            now,
        )?;
    }
    Ok(Outcome::InvoiceConflict {
        item_id: item.id.clone(),
        differences,
        decision_id,
    })
}

/// A receipt attaches without asking only to the single bill that shares its reference and
/// agrees on payee, amount and currency. Any weaker or conflicting match asks one decision.
fn on_receipt(
    tx: &Transaction<'_>,
    wf: &str,
    mail: &UntrustedMail,
    facts: &ReceiptFacts,
    now: i64,
) -> Result<Outcome> {
    let mut managed = managed_items(tx, wf)?;
    // `managed_items` is in insertion order, so equal timestamps keep the older bill first.
    managed.sort_by_key(|(item, _)| item.created_at);
    let shares_reference = |item: &WorkItem| {
        facts
            .reference
            .as_deref()
            .is_some_and(|r| fact(item, "reference") == Some(r))
    };
    let details_agree = |item: &WorkItem| {
        fact(item, "payee").is_some_and(|p| same_payee(p, &facts.payee))
            && item.facts.get("amount_minor").and_then(|v| v.as_i64()) == Some(facts.amount_minor)
            && fact(item, "currency") == Some(facts.currency.as_str())
    };
    let (mut strong, mut conflicting, mut weak) = (Vec::new(), Vec::new(), Vec::new());
    for entry in &managed {
        match (shares_reference(&entry.0), details_agree(&entry.0)) {
            (true, true) => strong.push(entry),
            (true, false) => conflicting.push(entry),
            (false, true) => weak.push(entry),
            (false, false) => {}
        }
    }
    let (candidates, question) = match (strong.len(), conflicting.is_empty(), weak.len()) {
        (1, true, _) => return attach_clear_receipt(tx, wf, mail, strong[0], now),
        (0, true, 0) => {
            timeline(
                tx,
                None,
                None,
                "Receipt received; no tracked bill matches it",
                false,
                now,
            )?;
            return Ok(Outcome::ReceiptUnmatched);
        }
        (0, true, 1) => (weak, ReceiptQuestion::WeakMatch),
        (0, true, _) => (weak, ReceiptQuestion::SeveralMatches),
        (0, false, _) => {
            conflicting.append(&mut weak);
            (conflicting, ReceiptQuestion::ReferenceConflict)
        }
        _ => {
            strong.append(&mut conflicting);
            (strong, ReceiptQuestion::SeveralMatches)
        }
    };
    ask_receipt(tx, wf, mail, facts, &candidates, question, now)
}

fn receipt_candidate(
    tx: &Transaction<'_>,
    wf: &str,
    facts: &ReceiptFacts,
) -> Result<Option<ReceiptCandidate>> {
    let mut strong = Vec::new();
    let mut conflict = false;
    for (item, _) in managed_items(tx, wf)? {
        if !facts
            .reference
            .as_deref()
            .is_some_and(|r| fact(&item, "reference") == Some(r))
        {
            continue;
        }
        if fact(&item, "payee").is_some_and(|p| same_payee(p, &facts.payee))
            && item.facts.get("amount_minor").and_then(|v| v.as_i64()) == Some(facts.amount_minor)
            && fact(&item, "currency") == Some(facts.currency.as_str())
        {
            strong.push(item);
        } else {
            conflict = true;
        }
    }
    if conflict || strong.len() != 1 {
        return Ok(None);
    }
    let item = &strong[0];
    Ok(Some(ReceiptCandidate {
        item_id: item.id.clone(),
        evidence: json!({"payee": fact(item, "payee"), "amount_minor": item.facts.get("amount_minor"), "currency": fact(item, "currency"), "reference": fact(item, "reference"), "due_at": item.due_at}).to_string(),
    }))
}

fn attach_clear_receipt(
    tx: &Transaction<'_>,
    wf: &str,
    mail: &UntrustedMail,
    (item, cont): &(WorkItem, Continuation),
    now: i64,
) -> Result<Outcome> {
    // Decisions and evidence about an existing bill act under that bill's pinned run.
    let pinned = match admit_version(tx, wf, cont.version, &cont.persona_id)? {
        Ok(a) => a,
        Err(refusal) => return Ok(Outcome::Blocked { refusal }),
    };
    let evidence = mail_evidence(&item.id, mail, "receipt", "Receipt", now);
    match pinned.authority.permits(Effect::AttachEvidence) {
        Ok(()) => {
            add_evidence_in(tx, &evidence, now)?;
            Ok(Outcome::ReceiptAttached {
                item_id: item.id.clone(),
                evidence_id: evidence.id,
                item_closed: item.is_closed(),
            })
        }
        Err(denial) => {
            if pinned.authority.permits(Effect::AskOwner).is_err() {
                return Ok(blocked(denial));
            }
            let id = ask_approval(
                tx,
                wf,
                &pinned,
                item,
                &[denial],
                Vec::new(),
                Some(evidence),
                None,
                now,
            )?;
            Ok(Outcome::ReceiptHeld {
                item_id: item.id.clone(),
                decision_id: id,
            })
        }
    }
}

fn describe_bill(item: &WorkItem) -> String {
    let amount = match (
        item.facts.get("amount_minor").and_then(|v| v.as_i64()),
        fact(item, "currency"),
    ) {
        (Some(minor), Some(currency)) => display_amount(minor, currency),
        _ => "unknown amount".into(),
    };
    format!(
        "\u{201c}{}\u{201d}: {}, {amount}, reference {}",
        item.title,
        fact(item, "payee").unwrap_or("unknown payee"),
        fact(item, "reference").unwrap_or("none")
    )
}

/// One decision about an unclear receipt, anchored on the oldest candidate; nothing attached
/// until the owner chooses a bill.
fn ask_receipt(
    tx: &Transaction<'_>,
    wf: &str,
    mail: &UntrustedMail,
    facts: &ReceiptFacts,
    candidates: &[&(WorkItem, Continuation)],
    question: ReceiptQuestion,
    now: i64,
) -> Result<Outcome> {
    let (anchor, anchor_cont) = candidates[0];
    let pinned = match admit_version(tx, wf, anchor_cont.version, &anchor_cont.persona_id)? {
        Ok(a) => a,
        Err(refusal) => return Ok(Outcome::Blocked { refusal }),
    };
    if let Err(denial) = pinned.authority.permits(Effect::AskOwner) {
        return Ok(blocked(denial));
    }
    let mut choices: Vec<Choice> = Vec::new();
    for (item, cont) in candidates.iter().copied() {
        let base = format!(
            "{} ({})",
            item.title,
            fact(item, "reference").unwrap_or("no reference")
        );
        let mut option = base.clone();
        let mut n = 2;
        while choices.iter().any(|c| c.option == option) || option == NONE_OF_THESE {
            option = format!("{base} #{n}");
            n += 1;
        }
        choices.push(Choice {
            option,
            item_id: item.id.clone(),
            version: cont.version,
            persona_id: cont.persona_id.clone(),
        });
    }
    let mut options: Vec<String> = choices.iter().map(|c| c.option.clone()).collect();
    options.push(NONE_OF_THESE.into());
    let receipt = format!(
        "A receipt from {} for {}{}",
        facts.payee,
        display_amount(facts.amount_minor, &facts.currency),
        facts
            .reference
            .as_deref()
            .map(|r| format!(", reference {r}"))
            .unwrap_or_default()
    );
    let (title, why) = match question {
        ReceiptQuestion::SeveralMatches => (
            "Which bill does this receipt belong to?",
            format!("matches {} tracked bills", candidates.len()),
        ),
        ReceiptQuestion::WeakMatch => (
            "Does this receipt belong to this bill?",
            "matches a tracked bill by payee and amount only, without a shared reference".into(),
        ),
        ReceiptQuestion::ReferenceConflict => (
            "This receipt's reference matches a bill, but its details differ",
            "shares its reference with a tracked bill whose payee, amount or currency differ"
                .into(),
        ),
    };
    let bills: Vec<String> = candidates.iter().map(|(i, _)| describe_bill(i)).collect();
    let decision = Decision {
        id: new_id(),
        item_id: anchor.id.clone(),
        persona_id: pinned.persona_id.clone(),
        kind: "question".into(),
        title: title.into(),
        context: format!(
            "{receipt} {why}. Nothing was attached. Bills: {}. Choose \u{201c}{NONE_OF_THESE}\u{201d} \
             to leave it unassigned.",
            bills.join("; ")
        ),
        evidence_refs: Vec::new(),
        options,
        status: DecisionStatus::Pending,
        answer: None,
        answered_via: None,
        answered_at: None,
        withdrawn_reason: None,
        withdrawn_at: None,
        closed_at: None,
        created_at: now,
    };
    insert_decision_in(tx, &decision, now)?;
    let pending = PendingDecision {
        decision_id: decision.id.clone(),
        workflow_id: wf.into(),
        action: PendingAction::ChooseReceiptItem {
            kind: "receipt".into(),
            label: "Receipt".into(),
            reference: mail.evidence_reference(),
            choices,
        },
        resolution: None,
    };
    insert(
        tx,
        PENDING_KIND,
        &decision.id,
        Some(&anchor.id),
        &pending,
        now,
    )?;
    Ok(Outcome::ReceiptAmbiguous {
        decision_id: decision.id,
        candidates: candidates.iter().map(|(i, _)| i.id.clone()).collect(),
        question,
    })
}

#[allow(clippy::too_many_arguments)]
fn ask_approval(
    tx: &Transaction<'_>,
    wf: &str,
    admission: &Admission,
    item: &WorkItem,
    denied: &[Denial],
    evidence_refs: Vec<String>,
    evidence: Option<Evidence>,
    reminder: Option<Reminder>,
    now: i64,
) -> Result<String> {
    let persona = get::<Persona>(tx, "persona", &admission.persona_id)?
        .map(|(p, _)| p.name)
        .unwrap_or_else(|| admission.persona_id.clone());
    let reasons: Vec<String> = denied
        .iter()
        .map(|d| {
            let why = match (d.missing_mandate, d.missing_grant) {
                (true, true) => "outside its standing mandate and the workflow's permissions",
                (true, false) => "outside its standing mandate",
                _ => "not granted by this workflow version",
            };
            format!("{} ({why})", d.effect.describe())
        })
        .collect();
    let decision = Decision {
        id: new_id(),
        item_id: item.id.clone(),
        persona_id: admission.persona_id.clone(),
        kind: "approval".into(),
        title: format!(
            "Let {persona} do this once for \u{201c}{}\u{201d}?",
            item.title
        ),
        context: format!(
            "{persona} may not {} (workflow version {}). Approving does it for this bill only and \
             changes no permission.",
            reasons.join("; "),
            admission.version
        ),
        evidence_refs,
        options: vec![APPROVE_ONCE.into(), NOT_NOW.into()],
        status: DecisionStatus::Pending,
        answer: None,
        answered_via: None,
        answered_at: None,
        withdrawn_reason: None,
        withdrawn_at: None,
        closed_at: None,
        created_at: now,
    };
    insert_decision_in(tx, &decision, now)?;
    let pending = PendingDecision {
        decision_id: decision.id.clone(),
        workflow_id: wf.into(),
        action: PendingAction::ApproveOnce {
            item_id: item.id.clone(),
            evidence,
            reminder,
        },
        resolution: None,
    };
    insert(
        tx,
        PENDING_KIND,
        &decision.id,
        Some(&item.id),
        &pending,
        now,
    )?;
    Ok(decision.id)
}

/// Applies an answered or withdrawn decision and stores the resolution, in the caller's
/// transaction. Callers only reach it while `pending.resolution` is `None`. `authenticated` is
/// true only when the answer was recorded in this same transaction from an [`OwnerGrant`]; an
/// answer found already on the record executes nothing, since nothing proves who gave it.
fn resolve(
    tx: &Transaction<'_>,
    mut pending: PendingDecision,
    rev: i64,
    decision: &Decision,
    authenticated: bool,
    now: i64,
) -> Result<Resolution> {
    let resolution = match decision.status {
        DecisionStatus::Pending => {
            return Err(domain::Error::Invalid("decision is still pending".into()).into());
        }
        DecisionStatus::Withdrawn => Resolution::Withdrawn {
            reason: decision.withdrawn_reason.clone().unwrap_or_default(),
        },
        // Owner choices take effect only when answered through `InvoiceRuntime::answer`.
        DecisionStatus::Answered if !authenticated => Resolution::Blocked {
            refusal: Refusal::AnswerNotAuthenticated,
        },
        DecisionStatus::Answered => {
            let answer = decision.answer.as_deref().unwrap_or_default();
            match &pending.action {
                PendingAction::ReviewInvoice {
                    review_item_id,
                    version,
                    persona_id,
                    source,
                    message_id,
                    received_at,
                    invoice,
                } => {
                    let admission = admit_version(tx, &pending.workflow_id, *version, persona_id)?;
                    if let Err(refusal) = admission {
                        return Err(domain::Error::Stale(format!(
                            "invoice review can no longer be applied: {refusal}"
                        ))
                        .into());
                    } else if answer == "No, ignore it" {
                        domain::complete_item_in(tx, review_item_id, "done", now)?;
                        Resolution::Declined
                    } else if let Some(invoice) = invoice {
                        let mail = UntrustedMail {
                            source: source.clone(),
                            message_id: message_id.clone(),
                            received_at: *received_at,
                            sender: String::new(),
                            subject: String::new(),
                            body: String::new(),
                        };
                        match on_invoice_with_version(
                            tx,
                            &pending.workflow_id,
                            &mail,
                            invoice,
                            now,
                            Some((*version, persona_id)),
                        )? {
                            Outcome::Blocked { refusal } => {
                                return Err(domain::Error::Stale(format!(
                                    "invoice review can no longer be applied: {refusal}"
                                ))
                                .into());
                            }
                            Outcome::InvoiceTracked {
                                item_id,
                                evidence_id,
                                reminder_id,
                                ..
                            } => {
                                domain::complete_item_in(tx, review_item_id, "done", now)?;
                                Resolution::Applied {
                                    item_id,
                                    evidence_id,
                                    reminder_id,
                                    skipped: vec![],
                                }
                            }
                            Outcome::InvoiceRepeated {
                                item_id,
                                evidence_id,
                            } => {
                                domain::complete_item_in(tx, review_item_id, "done", now)?;
                                Resolution::Applied {
                                    item_id,
                                    evidence_id: Some(evidence_id),
                                    reminder_id: None,
                                    skipped: vec![],
                                }
                            }
                            Outcome::InvoiceConflict {
                                item_id,
                                decision_id: Some(_),
                                ..
                            } => {
                                domain::complete_item_in(tx, review_item_id, "done", now)?;
                                Resolution::Applied { item_id, evidence_id: None, reminder_id: None, skipped: vec!["Invoice differs from the existing bill; a separate decision is pending".into()] }
                            }
                            _ => {
                                return Err(domain::Error::Stale(
                                    "invoice candidate changed while awaiting review".into(),
                                )
                                .into());
                            }
                        }
                    } else {
                        return Err(
                            domain::Error::Invalid("invoice details are missing".into()).into()
                        );
                    }
                }
                PendingAction::InvoiceConflict {
                    item_id,
                    evidence,
                    version,
                    persona_id,
                } => {
                    if answer != ATTACH_AS_EVIDENCE {
                        Resolution::Declined
                    } else {
                        match admit_version(tx, &pending.workflow_id, *version, persona_id)? {
                            Err(refusal) => Resolution::Blocked { refusal },
                            Ok(admission) => {
                                match admission.authority.permits(Effect::AttachEvidence) {
                                    Err(denial) => Resolution::Blocked {
                                        refusal: Refusal::NotAuthorized { denial },
                                    },
                                    Ok(()) => {
                                        add_evidence_in(tx, evidence, now)?;
                                        Resolution::Applied {
                                            item_id: item_id.clone(),
                                            evidence_id: Some(evidence.id.clone()),
                                            reminder_id: None,
                                            skipped: Vec::new(),
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                PendingAction::ApproveOnce {
                    item_id,
                    evidence,
                    reminder,
                } => {
                    if answer != APPROVE_ONCE {
                        Resolution::Declined
                    } else {
                        // The owner's approval authorises exactly these held effects, once.
                        let (item, _): (WorkItem, _) = get_required(tx, "item", item_id)?;
                        if item.is_closed() && reminder.is_some() && undo_live(tx, item_id, now)? {
                            return Err(domain::Error::Stale(
                                "wait for the payment undo window before answering this reminder"
                                    .into(),
                            )
                            .into());
                        }
                        let mut skipped = Vec::new();
                        let mut evidence_id = None;
                        let mut reminder_id = None;
                        if let Some(evidence) = evidence {
                            add_evidence_in(tx, evidence, now)?;
                            evidence_id = Some(evidence.id.clone());
                        }
                        if let Some(reminder) = reminder {
                            if item.is_closed() {
                                skipped.push("reminder: the bill is already closed".into());
                            } else {
                                insert_reminder_in(tx, reminder, now)?;
                                reminder_id = Some(reminder.id.clone());
                            }
                        }
                        Resolution::Applied {
                            item_id: item_id.clone(),
                            evidence_id,
                            reminder_id,
                            skipped,
                        }
                    }
                }
                PendingAction::ChooseReceiptItem {
                    kind,
                    label,
                    reference,
                    choices,
                } => match choices.iter().find(|c| c.option == answer) {
                    None => Resolution::Declined,
                    Some(choice) => {
                        match admit_version(
                            tx,
                            &pending.workflow_id,
                            choice.version,
                            &choice.persona_id,
                        )? {
                            Err(refusal) => {
                                return Err(domain::Error::Stale(format!(
                                    "receipt choice cannot be applied: {refusal}"
                                ))
                                .into());
                            }
                            Ok(admission) => {
                                match admission.authority.permits(Effect::AttachEvidence) {
                                    Err(denial) => {
                                        return Err(domain::Error::Stale(format!(
                                            "receipt choice cannot be applied: {}",
                                            Refusal::NotAuthorized { denial }
                                        ))
                                        .into());
                                    }
                                    Ok(()) => {
                                        let evidence = Evidence {
                                            id: new_id(),
                                            item_id: choice.item_id.clone(),
                                            kind: kind.clone(),
                                            label: label.clone(),
                                            reference: reference.clone(),
                                            at: now,
                                        };
                                        add_evidence_in(tx, &evidence, now)?;
                                        Resolution::Applied {
                                            item_id: choice.item_id.clone(),
                                            evidence_id: Some(evidence.id),
                                            reminder_id: None,
                                            skipped: Vec::new(),
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                PendingAction::ChoosePaidItem { choices } => {
                    match choices.iter().find(|choice| choice.option == answer) {
                        None => Resolution::Declined,
                        Some(choice) => {
                            let via = decision.answered_via.as_deref().unwrap_or_default();
                            let owner = OwnerGrant::authenticated(via).ok_or_else(|| {
                                domain::Error::Invalid("invalid authenticated surface".into())
                            })?;
                            match record_owner_paid_in(
                                tx,
                                &choice.workflow_id,
                                &choice.item_id,
                                &owner,
                                now,
                            )? {
                                Ok(()) => Resolution::Applied {
                                    item_id: choice.item_id.clone(),
                                    evidence_id: None,
                                    reminder_id: None,
                                    skipped: Vec::new(),
                                },
                                Err(refusal) => {
                                    return Err(domain::Error::Invalid(refusal.to_string()).into());
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    pending.resolution = Some(resolution.clone());
    update(
        tx,
        PENDING_KIND,
        &decision.id,
        rev,
        &pending,
        "workflow_pending_decision.resolved",
        now,
    )?;
    Ok(resolution)
}

fn finish_run(tx: &Transaction<'_>, cont: &Continuation, step: &str, now: i64) -> Result<()> {
    let (mut run, _): (WorkflowRun, _) = get_required(tx, "run", &cont.run_id)?;
    // A run already finished (by another writer) keeps its record; only the wait ends.
    if run.finished_at.is_none() {
        if let Some(path) = run.path.as_array_mut() {
            path.push(json!(step));
        }
        run.status = "completed".into();
        run.finished_at = Some(now);
        run.changed_item_id = Some(cont.item_id.clone());
        update_run_in(tx, &run, now)?;
    }
    let (current, rev): (Continuation, _) = get_required(tx, CONTINUATION_KIND, &cont.run_id)?;
    if current.wait == Wait::Finished {
        return Ok(());
    }
    let finished = Continuation {
        wait: Wait::Finished,
        ..cont.clone()
    };
    update(
        tx,
        CONTINUATION_KIND,
        &cont.run_id,
        rev,
        &finished,
        "workflow_continuation.finished",
        now,
    )?;
    Ok(())
}

/// An entity row as stored, before decoding.
struct RawRow {
    id: String,
    body: String,
    revision: i64,
}

fn raw_rows(tx: &Transaction<'_>, kind: &str, parent: Option<&str>) -> Result<Vec<RawRow>> {
    let mut statement = tx.prepare(
        "SELECT id, body, revision FROM assistant_domain_entities \
         WHERE kind = ?1 AND (?2 IS NULL OR parent_id = ?2) ORDER BY rowid",
    )?;
    let rows = statement.query_map(rusqlite::params![kind, parent], |r| {
        Ok(RawRow {
            id: r.get(0)?,
            body: r.get(1)?,
            revision: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Decodes `row` when it belongs to workflow `wf`. `Ok(None)` when it names another workflow.
/// An error when it is malformed: not JSON, no readable `workflow_id` (owner unknown, so it is
/// never assumed to belong elsewhere; `parent_id` is an item, not a workflow), a body that does
/// not decode, or an `id_field` that disagrees with the row id.
fn owned<T: serde::de::DeserializeOwned>(
    row: &RawRow,
    wf: &str,
    id_field: &str,
) -> Result<Option<(T, i64)>> {
    let malformed = |why: String| -> WorkflowError {
        domain::Error::Invalid(format!("malformed workflow record {}: {why}", row.id)).into()
    };
    let value: serde_json::Value =
        serde_json::from_str(&row.body).map_err(|e| malformed(format!("not JSON ({e})")))?;
    match value.get("workflow_id").and_then(serde_json::Value::as_str) {
        None => return Err(malformed("no workflow_id; owner unknown".into())),
        Some(owner) if owner != wf => return Ok(None),
        Some(_) => {}
    }
    if value.get(id_field).and_then(serde_json::Value::as_str) != Some(row.id.as_str()) {
        return Err(malformed(format!(
            "{id_field} does not match the record id"
        )));
    }
    let decoded = serde_json::from_value(value).map_err(|e| malformed(e.to_string()))?;
    Ok(Some((decoded, row.revision)))
}

/// This workflow's rows of `kind`. Rows of other workflows and rows whose owner cannot be read
/// are skipped (`resume` reports the latter); a damaged row that names this workflow is an
/// error, because acting without it could duplicate or lose a bill.
fn owned_rows<T: serde::de::DeserializeOwned>(
    tx: &Transaction<'_>,
    kind: &str,
    parent: Option<&str>,
    wf: &str,
    id_field: &str,
) -> Result<Vec<(T, i64)>> {
    let mut out = Vec::new();
    for row in raw_rows(tx, kind, parent)? {
        match owned::<T>(&row, wf, id_field) {
            Ok(Some(entry)) => out.push(entry),
            Ok(None) => {}
            Err(error) => {
                let names_us = serde_json::from_str::<serde_json::Value>(&row.body)
                    .ok()
                    .and_then(|v| v.get("workflow_id")?.as_str().map(|o| o == wf))
                    .unwrap_or(false);
                if names_us {
                    return Err(error);
                }
            }
        }
    }
    Ok(out)
}

fn continuations(tx: &Transaction<'_>, wf: &str) -> Result<Vec<(Continuation, i64)>> {
    owned_rows(tx, CONTINUATION_KIND, None, wf, "run_id")
}

fn continuation_for_item(
    tx: &Transaction<'_>,
    wf: &str,
    item_id: &str,
) -> Result<Option<(Continuation, i64)>> {
    Ok(
        owned_rows::<Continuation>(tx, CONTINUATION_KIND, Some(item_id), wf, "run_id")?
            .into_iter()
            .next(),
    )
}

fn managed_items(tx: &Transaction<'_>, wf: &str) -> Result<Vec<(WorkItem, Continuation)>> {
    let mut out = Vec::new();
    for (cont, _) in continuations(tx, wf)? {
        let (item, _): (WorkItem, _) = get_required(tx, "item", &cont.item_id)?;
        out.push((item, cont));
    }
    Ok(out)
}

fn pending_for_item(
    tx: &Transaction<'_>,
    wf: &str,
    item_id: &str,
) -> Result<Vec<(PendingDecision, i64)>> {
    Ok(
        owned_rows::<PendingDecision>(tx, PENDING_KIND, Some(item_id), wf, "decision_id")?
            .into_iter()
            .filter(|(p, _)| p.resolution.is_none())
            .collect(),
    )
}

fn withdraw_reminder_approvals(
    tx: &Transaction<'_>,
    wf: &str,
    item_id: &str,
    now: i64,
) -> Result<Vec<String>> {
    let mut withdrawn = Vec::new();
    for (mut pending, rev) in pending_for_item(tx, wf, item_id)? {
        let reminder_only = matches!(
            &pending.action,
            PendingAction::ApproveOnce {
                evidence: None,
                reminder: Some(_),
                ..
            }
        );
        let (decision, _): (Decision, _) = get_required(tx, "decision", &pending.decision_id)?;
        if reminder_only && decision.status == DecisionStatus::Pending {
            let reason = "Bill marked paid; the reminder is no longer needed";
            withdraw_decision_in(tx, &pending.decision_id, reason, now)?;
            pending.resolution = Some(Resolution::Withdrawn {
                reason: reason.into(),
            });
            update(
                tx,
                PENDING_KIND,
                &pending.decision_id,
                rev,
                &pending,
                "workflow_pending_decision.resolved",
                now,
            )?;
            withdrawn.push(pending.decision_id);
        }
    }
    Ok(withdrawn)
}

fn mail_evidence(
    item_id: &str,
    mail: &UntrustedMail,
    kind: &str,
    label: &str,
    now: i64,
) -> Evidence {
    Evidence {
        id: new_id(),
        item_id: item_id.into(),
        kind: kind.into(),
        label: label.into(),
        reference: mail.evidence_reference(),
        at: now,
    }
}

fn fact<'a>(item: &'a WorkItem, key: &str) -> Option<&'a str> {
    item.facts.get(key).and_then(|v| v.as_str())
}

fn same_payee(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}
