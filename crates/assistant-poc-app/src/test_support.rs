//! A test harness for the application and the server's route tests: an [`App`] on a temporary
//! state file, a loopback fake model, a settable clock, and mail and workflow fixtures. Never
//! compiled into a build.

use std::sync::{Arc, Mutex};

use assistant_poc_mail::AccountMail;
use assistant_poc_model::{Model, fake::Fake};
use assistant_poc_store::Store;
use serde_json::{Value, json};
use time::{OffsetDateTime, macros::datetime};

pub use crate::persist::unix_ms;
use crate::{App, Decision, ErrorKind, Pending, Reply, ServerState, Workflow};

pub const KEY: &str = "digest-test-only-key";
/// The morning the digests are asked for.
pub const NOW: OffsetDateTime = datetime!(2026-12-09 08:00 UTC);

/// Splits a reply into its outcome and its body: the success body, or the failure's body.
pub fn outcome(reply: Reply) -> (Result<(), ErrorKind>, Value) {
    match reply {
        Ok(body) => (Ok(()), body),
        Err(failure) => (Err(failure.kind), failure.body),
    }
}

pub struct Harness {
    pub app: App,
    pub fake: Fake,
    clock: Arc<Mutex<OffsetDateTime>>,
}

impl Harness {
    /// An app on the state file `path`, whose log starts at `tracking_since` if the file is new,
    /// with a fake model and a clock set to [`NOW`].
    pub async fn new(path: &std::path::Path, tracking_since: OffsetDateTime) -> Self {
        let fake = Fake::default();
        let model = Model::new(&fake.start().await, KEY, "fake-model").unwrap();
        let store = Store::open_at(path, unix_ms(tracking_since)).unwrap();
        let mut state = ServerState::restore(store, true).unwrap();
        let clock = Arc::new(Mutex::new(NOW));
        let read = clock.clone();
        state.clock = Arc::new(move || *read.lock().unwrap());
        Self {
            app: App::from_state(state, Some(model), None),
            fake,
            clock,
        }
    }

    pub fn at(&self, time: OffsetDateTime) {
        *self.clock.lock().unwrap() = time;
    }

    /// Approves `workflow` as if the model had just proposed it.
    pub async fn approve(&self, workflow: Value) {
        let workflow: Workflow = serde_json::from_value(workflow).unwrap();
        approve(&self.app, workflow);
    }

    /// A manual run of the workflow of `kind` on `payload`.
    pub async fn run(&self, kind: &str, payload: Value) -> Result<(), ErrorKind> {
        let request = serde_json::from_value(json!({"kind": kind, "payload": payload}));
        outcome(self.app.run(request.unwrap())).0
    }

    /// Reads `mails` through the real classification path; the fake model answers each with
    /// the matching classification.
    pub async fn read(&self, mails: Vec<(AccountMail, Value)>) {
        let model = self.app.model.clone().unwrap();
        let mut entries = Vec::new();
        for (mail, classification) in mails {
            self.fake.answer(&classification.to_string());
            entries.push(mail);
        }
        self.app.ingest(&model, entries).await.unwrap();
    }

    /// Reads `mail` through the real classification path with a model that answers garbage
    /// twice, so that its classification fails; returns its public id.
    pub async fn read_unclassified(&self, mail: AccountMail) -> String {
        let key = mail.key.clone();
        self.fake.answer("pas du JSON");
        self.fake.answer("toujours pas");
        let model = self.app.model.clone().unwrap();
        self.app.ingest(&model, vec![mail]).await.unwrap();
        assistant_poc_mail::public_id(&key).unwrap()
    }

    /// Asks for the digest; the fake model answers `summary`. Returns the outcome, the answer
    /// and the request body the fake model received.
    pub async fn digest(&self, summary: &str) -> (Result<(), ErrorKind>, Value, Value) {
        self.fake.answer(summary);
        let before = self.fake.requests.lock().unwrap().len();
        let (status, body) = outcome(self.app.digest().await);
        let requests = self.fake.requests.lock().unwrap();
        assert_eq!(requests.len(), before + 1, "exactly one model call");
        (status, body, requests[before].1.clone())
    }
}

/// Approves `workflow` under a fresh proposal id, which it returns.
pub(crate) fn approve(app: &App, workflow: Workflow) -> u64 {
    let id = {
        let mut state = app.lock();
        state.generation += 1;
        state.pending = Some(Pending {
            id: state.generation,
            workflow: Some(workflow),
            valid: true,
        });
        state.generation
    };
    let (status, _) = outcome(app.decide(Decision { proposal_id: id }, true));
    assert_eq!(status, Ok(()));
    id
}

pub fn account_mail(id: &str, subject: &str, received: OffsetDateTime, body: &str) -> AccountMail {
    AccountMail {
        account_id: "account1".into(),
        key: format!("rfc:{id}"),
        locator: assistant_poc_mail::Locator {
            account_id: "account1".into(),
            folder_path: "fake://inbox".into(),
            message: id.into(),
        },
        mail: assistant_poc_mail::mail::Mail {
            message_id: id.into(),
            received_at: received,
            sender: "billing@acme.test".into(),
            subject: subject.into(),
            body: body.into(),
        },
    }
}

pub fn invoice(vendor: &str, amount: f64) -> Value {
    json!({"is_invoice": true, "is_payment_receipt": false, "amount": amount,
        "currency": "EUR", "vendor": vendor, "due_date": null})
}

pub fn receipt(vendor: &str, amount: f64) -> Value {
    json!({"is_invoice": false, "is_payment_receipt": true, "amount": amount,
        "currency": "EUR", "vendor": vendor, "due_date": null})
}

pub fn invoice_workflow() -> Value {
    json!({"id": "invoice", "name": "Factures", "kind": "invoice",
        "schema": {"type": "object", "required": ["amount", "vendor"],
            "properties": {"amount": {"type": "number"}, "vendor": {"type": "string"}}},
        "steps": [
            {"id": "notify", "when": null, "tool": "notify",
                "args": {"owner": "owner", "text": {"n0": "fields.vendor"}}},
            {"id": "task", "when": null, "tool": "create_task",
                "args": {"title": "Payer la facture", "amount": {"n0": "fields.amount"},
                    "vendor": {"n0": "fields.vendor"}}}]})
}

pub fn receipt_workflow() -> Value {
    json!({"id": "receipt", "name": "Reçus", "kind": "receipt",
        "schema": {"type": "object", "required": ["task_id"],
            "properties": {"task_id": {"type": "string"}}},
        "steps": [{"id": "done", "when": "fields.task_id != ''", "tool": "complete_task",
            "args": {"task_id": {"n0": "fields.task_id"}}}]})
}
