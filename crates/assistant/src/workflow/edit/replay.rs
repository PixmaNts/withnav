//! Dry-run the real runtime, with scripted typed inputs and no production store or connectors.

use rusqlite::Transaction;
use serde::{Deserialize, Serialize};

use super::DAY;
use crate::domain::{
    DomainStore, Error, Persona, ReminderStatus, Result, WorkItem, Workflow, WorkflowVersion,
};
use crate::workflow::{
    Clock, Effect, Extraction, ExtractionError, ExtractionPort, InvoiceDefinition, InvoiceFacts,
    InvoiceRuntime, Outcome, OwnerGrant, ReceiptFacts, ReceiptQuestion, StandingMandate,
    Transition, UntrustedMail, WorkflowError, mandate, runtime,
};

#[derive(Serialize, Deserialize)]
pub(super) struct Case {
    pub name: String,
    pub result: String,
    pub pass: bool,
}

const NOW: i64 = 1_800_000_000_000;
const WF: &str = "sandbox-invoices";
const PERSONA: &str = "sandbox-budget";

#[derive(Clone, Copy)]
struct At(i64);
impl Clock for At {
    fn now(&self) -> i64 {
        self.0
    }
}

struct Script {
    invoice: InvoiceFacts,
    second: InvoiceFacts,
}
impl ExtractionPort for Script {
    fn extract(&self, mail: &UntrustedMail) -> std::result::Result<Extraction, ExtractionError> {
        let f = &self.invoice;
        match mail.message_id.as_str() {
            "invoice" => Ok(Extraction::Invoice(f.clone())),
            "second" => Ok(Extraction::Invoice(self.second.clone())),
            "receipt" => Ok(Extraction::Receipt(ReceiptFacts {
                payee: f.payee.clone(),
                amount_minor: f.amount_minor,
                currency: f.currency.clone(),
                reference: None,
                paid_at: None,
            })),
            _ => Err(ExtractionError("unknown scripted input".into())),
        }
    }
}

struct Sandbox {
    runtime: InvoiceRuntime<At, Script>,
    owner: OwnerGrant,
    at: i64,
}

impl Sandbox {
    fn new(version: &WorkflowVersion, facts: InvoiceFacts, at: i64) -> Result<Self> {
        let mut store = DomainStore::in_memory()?;
        // This owner and its full mandate exist only inside fresh in-memory SQLite. This
        // exercises the runtime contract, not anyone's production authority.
        let owner = OwnerGrant::authenticated("sandbox").expect("valid sandbox surface");
        store.insert_persona(
            &Persona {
                id: PERSONA.into(),
                name: "Sandbox Budget".into(),
                role: String::new(),
                topic: String::new(),
                may: vec![],
                asks_first: vec![],
            },
            at,
        )?;
        let mandate = StandingMandate {
            persona_id: PERSONA.into(),
            effects: Effect::ALL.into_iter().collect(),
        };
        mandate::set_mandate(&mut store, &owner, &mandate, at)?;
        store.insert_workflow(
            &Workflow {
                id: WF.into(),
                name: "Sandbox invoice replay".into(),
                persona_id: PERSONA.into(),
                status: "active".into(),
                current_version: None,
                problem: None,
            },
            at,
        )?;
        let mut version = version.clone();
        version.workflow_id = WF.into();
        version.id = "sandbox-version".into();
        let permissions = version.permissions.clone().unwrap_or_default();
        version.permission_delta = permissions.clone();
        version.granted = true;
        store.activate_workflow_version(&version, at)?;
        mandate::grant_version(&mut store, &owner, WF, version.version, &permissions, at)?;
        let second = InvoiceFacts {
            reference: "SECOND".into(),
            ..facts.clone()
        };
        Ok(Self {
            runtime: InvoiceRuntime::new(
                store,
                WF,
                At(at),
                Script {
                    invoice: facts,
                    second,
                },
            ),
            owner,
            at,
        })
    }

    fn observe(&mut self, message: &str) -> Result<crate::workflow::Observed> {
        let mail = UntrustedMail {
            source: "sandbox".into(),
            message_id: message.into(),
            received_at: self.at,
            sender: String::new(),
            subject: String::new(),
            body: String::new(),
        };
        self.runtime.observe(&mail).map_err(runtime_error)
    }
}

fn runtime_error(error: WorkflowError) -> Error {
    match error {
        WorkflowError::Domain(err) => err,
        _ => Error::Invalid("sandbox input was rejected by the runtime".into()),
    }
}

fn fixture(due_at: Option<i64>) -> InvoiceFacts {
    InvoiceFacts {
        payee: "Sandbox supplier".into(),
        amount_minor: 1200,
        currency: "EUR".into(),
        reference: "FIXTURE".into(),
        due_at,

        due_date: None,
    }
}

/// Reconstruct only proven new invoice inputs, from the original item-created event and
/// runtime-owned continuation. Never replay a seeded/legacy run or current mutable facts.
fn past_invoices(
    tx: &Transaction<'_>,
    workflow_id: &str,
) -> Result<Vec<(String, i64, InvoiceFacts)>> {
    let mut stmt = tx.prepare(
        "SELECT r.id, json_extract(r.body, '$.started_at'), e.data
        FROM assistant_domain_entities r
        JOIN assistant_domain_entities c ON c.kind=?2 AND c.id=r.id
        JOIN assistant_domain_events e ON e.seq=(SELECT MIN(seq) FROM assistant_domain_events
            WHERE kind='item.created' AND entity_id=json_extract(r.body, '$.created_item_id'))
        WHERE r.kind='run' AND r.parent_id=?1
        ORDER BY CAST(json_extract(r.body, '$.started_at') AS INTEGER) DESC, r.rowid DESC LIMIT 5",
    )?;
    let rows = stmt.query_map((workflow_id, runtime::CONTINUATION_KIND), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut results = Vec::new();
    for row in rows {
        let (run, at, body) = row?;
        let item: WorkItem = serde_json::from_str(&body)?;
        let mut facts = item.facts;
        facts["due_at"] = serde_json::to_value(item.due_at)?;
        results.push((run, at, serde_json::from_value(facts)?));
    }
    Ok(results)
}

fn timing(sandbox: &mut Sandbox, due: Option<i64>, lead: i64) -> Result<(bool, String)> {
    let observed = sandbox.observe("invoice")?;
    let store = sandbox.runtime.store();
    let Outcome::InvoiceTracked {
        item_id,
        reminder_id,
        evidence_id: Some(_),
        denied,
        ..
    } = observed.outcome
    else {
        return Ok((false, "Did not track one invoice with evidence.".into()));
    };
    let reminder = store.reminders()?.pop();
    let expected = due.map(|d| d.saturating_sub(lead).max(sandbox.at));
    let scheduled = reminder.as_ref().map(|r| r.due_at);
    let pass = denied.is_empty()
        && scheduled == expected
        && reminder_id.as_ref() == reminder.as_ref().map(|r| &r.id)
        && reminder
            .as_ref()
            .is_none_or(|r| r.item_id == item_id && r.status == ReminderStatus::Pending)
        && store
            .runs(WF)?
            .first()
            .is_some_and(|r| r.status == "waiting");
    let result = match scheduled {
        None => "no reminder scheduled".into(),
        Some(at) if at == sandbox.at => "reminder at observation time".into(),
        Some(at) => format!(
            "reminder {} seconds after observation",
            at.saturating_sub(sandbox.at) / 1000
        ),
    };
    Ok((pass, result))
}

fn case(name: impl Into<String>, (pass, result): (bool, String)) -> Case {
    Case {
        name: name.into(),
        result,
        pass,
    }
}

pub(super) fn run(
    tx: &Transaction<'_>,
    workflow: &Workflow,
    base: &WorkflowVersion,
    candidate: &WorkflowVersion,
) -> Result<Vec<Case>> {
    let lead = |version| {
        InvoiceDefinition::parse(version)
            .map(|(d, _)| d.remind_before_ms)
            .map_err(|_| Error::Invalid("invalid sandbox definition".into()))
    };
    let new_lead = lead(candidate)?;
    let old_lead = lead(base)?;
    let mut cases = Vec::new();
    // If old permissions were narrower, compare timing independent of policy by using the
    // candidate's local effect set on both sides. The report labels these sandbox checks.
    let mut baseline = base.clone();
    baseline.permissions.clone_from(&candidate.permissions);
    let past = past_invoices(tx, &workflow.id)?;
    let history = !past.is_empty();
    for (id, at, facts) in past {
        let due = facts.due_at;
        let (old_ok, before) = timing(
            &mut Sandbox::new(&baseline, facts.clone(), at)?,
            due,
            old_lead,
        )?;
        let (new_ok, after) = timing(&mut Sandbox::new(candidate, facts, at)?, due, new_lead)?;
        cases.push(case(
            format!("Stored invoice run {id} · sandbox"),
            (
                old_ok && new_ok,
                format!("Previous: {before}; proposed: {after}."),
            ),
        ));
    }
    for (label, due) in [
        ("Due in the future", Some(NOW + 61 * DAY)),
        ("Already overdue", Some(NOW - DAY)),
        ("No due date", None),
    ] {
        cases.push(case(
            format!("Fixture · {label}"),
            timing(
                &mut Sandbox::new(candidate, fixture(due), NOW)?,
                due,
                new_lead,
            )?,
        ));
    }
    if !history {
        cases[0]
            .result
            .push_str(". No recorded invoice-run inputs were available; only fixture cases ran.");
    }

    let mut sandbox = Sandbox::new(candidate, fixture(Some(NOW + 61 * DAY)), NOW)?;
    let original = sandbox.observe("invoice")?;
    let duplicate = sandbox.observe("invoice")?;
    let pass = duplicate.duplicate
        && duplicate.outcome == original.outcome
        && sandbox.runtime.store().items()?.len() == 1
        && sandbox.runtime.store().reminders()?.len() == 1;
    cases.push(case(
        "Fixture · Duplicate message",
        (
            pass,
            format!(
                "{} bill(s), {} reminder(s) after re-observing one mail.",
                sandbox.runtime.store().items()?.len(),
                sandbox.runtime.store().reminders()?.len()
            ),
        ),
    ));

    let pass = if let Outcome::InvoiceTracked { item_id, .. } = original.outcome {
        matches!(
            sandbox
                .runtime
                .mark_paid(&item_id, &sandbox.owner)
                .map_err(runtime_error)?,
            Transition::Paid {
                cancelled_reminders: 1,
                ..
            }
        ) && sandbox
            .runtime
            .store()
            .reminders()?
            .iter()
            .all(|r| r.status == ReminderStatus::Cancelled)
    } else {
        false
    };
    cases.push(case(
        "Fixture · Paid before reminder",
        (
            pass,
            if pass {
                "The owner’s paid statement cancelled the pending reminder."
            } else {
                "The pending reminder was not cancelled."
            }
            .into(),
        ),
    ));

    sandbox.observe("second")?;
    let receipt = sandbox.observe("receipt")?;
    let pass = matches!(receipt.outcome, Outcome::ReceiptAmbiguous { ref candidates, question: ReceiptQuestion::SeveralMatches, .. } if candidates.len() == 2)
        && sandbox.runtime.store().decisions()?.len() == 1;
    cases.push(case(
        "Fixture · Ambiguous receipt",
        (
            pass,
            if pass {
                "Two matching bills yielded one owner question, not an automatic attachment."
            } else {
                "Expected one owner question for two bills."
            }
            .into(),
        ),
    ));
    Ok(cases)
}
