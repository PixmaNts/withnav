//! The authenticated API's door into the workflow runtime.
//!
//! Only owner answers pass through here. The API never observes mail, so the runtime it builds
//! gets an extraction port that refuses every call: if a future change routed mail through this
//! path, it would fail loudly instead of reading untrusted content with an effect-capable handle.

use std::path::Path;

use serde_json::{Value, json};

use super::mandate::OwnerGrant;
use super::model::{Clock, Extraction, ExtractionError, ExtractionPort, UntrustedMail};
use super::runtime::{InvoiceRuntime, WorkflowError};
use crate::domain::{self, DomainStore, WORKFLOW_OWNED_DECISION, get};

/// The surface recorded on answers given through the HTTP API.
const VIA: &str = "web";

/// An extraction port for surfaces that never observe mail.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoExtraction;

impl ExtractionPort for NoExtraction {
    fn extract(&self, _mail: &UntrustedMail) -> Result<Extraction, ExtractionError> {
        Err(ExtractionError(
            "this surface does not observe mail; extraction is refused".into(),
        ))
    }
}

/// The request's time, so both answer paths stamp the same instant.
struct At(i64);

impl Clock for At {
    fn now(&self) -> i64 {
        self.0
    }
}

/// Answers a decision for the owner, who the caller has already authenticated with the API
/// bearer token or paired browser session.
///
/// A decision with a workflow pending-decision record is answered through
/// [`InvoiceRuntime::answer`] under the workflow id stored in that record, so the answer and its
/// effect commit in one transaction. Any other decision is answered through the domain store as
/// before. A decision already answered or withdrawn returns [`domain::Error::Stale`] either way,
/// and a repeated workflow answer applies nothing.
pub(crate) fn answer_decision(
    db: &Path,
    id: &str,
    answer: &str,
    now: i64,
) -> Result<Value, WorkflowError> {
    answer_decision_via(db, id, answer, VIA, now)
}

/// The caller must authenticate the owner and the answer's channel before calling.
pub(crate) fn answer_decision_via(
    db: &Path,
    id: &str,
    answer: &str,
    via: &str,
    now: i64,
) -> Result<Value, WorkflowError> {
    let mut store = DomainStore::open(db)?;
    let Some(workflow_id) = owning_workflow(&store, id)? else {
        // A record created after this read is still refused inside the domain's transaction.
        return Ok(json!(store.answer_decision(id, answer, via, now)?));
    };
    let owner = OwnerGrant::authenticated(via)
        .ok_or_else(|| domain::Error::Invalid("invalid authenticated surface".into()))?;
    let mut runtime = InvoiceRuntime::new(store, &workflow_id, At(now), NoExtraction);
    let answered = runtime.answer(id, answer, &owner)?;
    if !answered.first_answer {
        return Err(domain::Error::Stale(format!("decision {id} was already resolved")).into());
    }
    Ok(json!(answered.decision))
}

/// The workflow that asked decision `id`, read from its pending-decision record. A record
/// without a usable workflow id is an error, never a guess.
fn owning_workflow(store: &DomainStore, id: &str) -> Result<Option<String>, WorkflowError> {
    let Some((record, _)) = get::<Value>(store.connection(), WORKFLOW_OWNED_DECISION, id)? else {
        return Ok(None);
    };
    match record.get("workflow_id").and_then(Value::as_str) {
        Some(wf) if !wf.trim().is_empty() => Ok(Some(wf.to_owned())),
        _ => Err(WorkflowError::NotWorkflowDecision(id.into())),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::*;
    use crate::api::{ApiState, router};
    use crate::domain::{
        Decision, DecisionStatus, Persona, WorkItem, Workflow, WorkflowVersion, insert,
    };
    use crate::workflow::{
        Effect, InvoiceFacts, Outcome, RUNTIME_ID, SUPPORTED_STEPS, StandingMandate,
        mandate::grant_version, runtime::APPROVE_ONCE, set_mandate,
    };

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const DAY: i64 = 86_400_000;
    const WF: &str = "invoices";

    fn wall_clock() -> i64 {
        i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
    }

    struct Invoice(i64);

    impl ExtractionPort for Invoice {
        fn extract(&self, _mail: &UntrustedMail) -> Result<Extraction, ExtractionError> {
            Ok(Extraction::Invoice(InvoiceFacts {
                payee: "School".into(),
                amount_minor: 8250,
                currency: "EUR".into(),
                reference: "FAC".into(),
                due_at: Some(self.0 + 10 * DAY),

                due_date: None,
            }))
        }
    }

    fn owner() -> OwnerGrant {
        OwnerGrant::authenticated("test").unwrap()
    }

    fn persona(store: &mut DomainStore, now: i64) {
        store
            .insert_persona(
                &Persona {
                    id: "budget".into(),
                    name: "Budget".into(),
                    role: "Keeps track of bills".into(),
                    topic: "Budget".into(),
                    may: vec![],
                    asks_first: vec![],
                },
                now,
            )
            .unwrap();
    }

    /// An active invoice workflow whose persona may not schedule reminders, and one observed
    /// invoice: the runtime asks the owner to approve the reminder once.
    fn workflow_decision() -> (TempDir, PathBuf, String, String) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("work.db");
        let now = wall_clock();
        let mut store = DomainStore::open(&path).unwrap();
        persona(&mut store, now);
        store
            .insert_workflow(
                &Workflow {
                    id: WF.into(),
                    name: "Track invoices".into(),
                    persona_id: "budget".into(),
                    status: "active".into(),
                    current_version: None,
                    problem: None,
                },
                now,
            )
            .unwrap();
        let permissions: Vec<String> = Effect::ALL
            .iter()
            .map(|e| e.permission().to_owned())
            .collect();
        let definition = json!({"runtime": RUNTIME_ID, "schema": 1, "remind_before_ms": 2 * DAY, "steps": SUPPORTED_STEPS});
        store
            .activate_workflow_version(
                &WorkflowVersion {
                    id: format!("{WF}-v1"),
                    workflow_id: WF.into(),
                    version: 1,
                    definition_text: Some(toml::to_string(&definition).unwrap()),
                    definition,
                    diff: "v1".into(),
                    test_cases: json!([]),
                    permission_delta: permissions.clone(),
                    permissions: Some(permissions.clone()),
                    granted: true,
                    created_at: now,
                },
                now,
            )
            .unwrap();
        grant_version(&mut store, &owner(), WF, 1, &permissions, now).unwrap();
        set_mandate(
            &mut store,
            &owner(),
            &StandingMandate {
                persona_id: "budget".into(),
                effects: Effect::ALL
                    .into_iter()
                    .filter(|e| *e != Effect::ScheduleReminder)
                    .collect(),
            },
            now,
        )
        .unwrap();
        let mut runtime = InvoiceRuntime::new(store, WF, At(now), Invoice(now));
        let mail = UntrustedMail {
            source: "family-mailbox".into(),
            message_id: "m".into(),
            received_at: now,
            sender: "billing@example.test".into(),
            subject: "Invoice".into(),
            body: "Invoice FAC".into(),
        };
        let outcome = runtime.observe(&mail).unwrap().outcome;
        let Outcome::InvoiceTracked {
            item_id,
            approval_decision_id: Some(decision_id),
            reminder_id: None,
            ..
        } = outcome
        else {
            panic!("{outcome:?}")
        };
        (dir, path, item_id, decision_id)
    }

    fn regular_decision(store: &mut DomainStore, now: i64) -> String {
        store
            .insert_item(
                &WorkItem {
                    id: "item".into(),
                    title: "Renew passport".into(),
                    kind: None,
                    status: "watching".into(),
                    persona_id: "budget".into(),
                    next_actor: "owner".into(),
                    waiting_for: "owner".into(),
                    why: "expires".into(),
                    due_at: None,
                    facts: json!({}),
                    workflow_id: None,
                    created_at: now,
                },
                now,
            )
            .unwrap();
        store
            .insert_decision(
                &Decision {
                    id: "plain".into(),
                    item_id: "item".into(),
                    persona_id: "budget".into(),
                    kind: "choice".into(),
                    title: "Renew now?".into(),
                    context: String::new(),
                    evidence_refs: vec![],
                    options: vec!["Yes".into(), "No".into()],
                    status: DecisionStatus::Pending,
                    answer: None,
                    answered_via: None,
                    answered_at: None,
                    withdrawn_reason: None,
                    withdrawn_at: None,
                    closed_at: None,
                    created_at: now,
                },
                now,
            )
            .unwrap();
        "plain".into()
    }

    async fn post_answer(
        path: &Path,
        id: &str,
        body: &str,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        let app = router(ApiState::new(path.to_owned(), TOKEN.into()).unwrap());
        let mut request = Request::post(format!("/v1/decisions/{id}/answer"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let response = app
            .oneshot(request.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn answer_body(answer: &str) -> String {
        json!({ "answer": answer }).to_string()
    }

    #[tokio::test]
    async fn authentication_runs_before_the_body_or_the_workflow_is_read() {
        let (_dir, path, _, decision_id) = workflow_decision();
        for token in [None, Some("ffffffffffffffffffffffffffffffff")] {
            let (status, body) = post_answer(&path, &decision_id, "not json", token).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert_eq!(body, json!({"error": "unauthorized"}));
            let (status, _) =
                post_answer(&path, &decision_id, &answer_body(APPROVE_ONCE), token).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let store = DomainStore::open(&path).unwrap();
        assert_eq!(
            store.decision(&decision_id).unwrap().unwrap().status,
            DecisionStatus::Pending
        );
        assert!(store.reminders().unwrap().is_empty());
    }

    #[tokio::test]
    async fn web_answer_to_a_workflow_decision_applies_once_then_is_stale() {
        let (_dir, path, item_id, decision_id) = workflow_decision();
        let (status, body) =
            post_answer(&path, &decision_id, &answer_body(APPROVE_ONCE), Some(TOKEN)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "answered");
        assert_eq!(body["answered_via"], "web");
        assert_eq!(body["item_id"], item_id.as_str());
        let reminders = DomainStore::open(&path).unwrap().reminders().unwrap();
        assert_eq!(reminders.len(), 1, "the approved reminder was scheduled");

        for answer in [APPROVE_ONCE, "Not now"] {
            let (status, body) =
                post_answer(&path, &decision_id, &answer_body(answer), Some(TOKEN)).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(body, json!({"error": "stale"}));
        }
        let store = DomainStore::open(&path).unwrap();
        assert_eq!(
            store.reminders().unwrap(),
            reminders,
            "a repeat has no effect"
        );
        let decision = store.decision(&decision_id).unwrap().unwrap();
        assert_eq!(decision.answer.as_deref(), Some(APPROVE_ONCE));
    }

    #[test]
    fn authenticated_telegram_answer_applies_workflow_effect_once() {
        let (_dir, path, _item_id, decision_id) = workflow_decision();
        let now = wall_clock();
        let answer =
            answer_decision_via(&path, &decision_id, APPROVE_ONCE, "telegram", now).unwrap();
        assert_eq!(answer["answered_via"], "telegram");
        assert_eq!(
            DomainStore::open(&path).unwrap().reminders().unwrap().len(),
            1
        );
        assert!(matches!(
            answer_decision_via(&path, &decision_id, APPROVE_ONCE, "telegram", now + 1),
            Err(WorkflowError::Domain(domain::Error::Stale(_)))
        ));
        assert_eq!(
            DomainStore::open(&path).unwrap().reminders().unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn workflow_answer_requires_cookie_csrf_and_returns_decision_json() {
        let (_dir, path, item_id, decision_id) = workflow_decision();
        let now = wall_clock();
        let mut pairing =
            crate::pairing::PairingStore::open(&path.with_file_name("browser.db")).unwrap();
        let code = pairing.mint_code(now).unwrap();
        let (secret, _) = pairing.exchange(&code, now).unwrap().unwrap();
        let cookie = format!("assistant_session={secret}");
        let app = router(ApiState::new(path.clone(), TOKEN.into()).unwrap());
        let request = |csrf: bool, origin: &str| {
            let mut request = Request::post(format!("/v1/decisions/{decision_id}/answer"))
                .header(header::HOST, "assistant.test:8711")
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json");
            if csrf {
                request = request.header("x-assistant-request", "1");
            }
            request.body(Body::from(answer_body(APPROVE_ONCE))).unwrap()
        };
        for (csrf, origin) in [
            (false, "http://assistant.test:8711"),
            (true, "http://evil.example"),
        ] {
            let response = app.clone().oneshot(request(csrf, origin)).await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            let store = DomainStore::open(&path).unwrap();
            assert_eq!(
                store.decision(&decision_id).unwrap().unwrap().status,
                DecisionStatus::Pending
            );
            assert!(store.reminders().unwrap().is_empty());
        }
        let response = app
            .oneshot(request(true, "http://assistant.test:8711"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["id"], decision_id);
        assert_eq!(body["item_id"], item_id);
        assert_eq!(body["status"], "answered");
        assert_eq!(
            DomainStore::open(&path).unwrap().reminders().unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn regular_decisions_still_answer_through_the_domain_store() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("work.db");
        let now = wall_clock();
        let mut store = DomainStore::open(&path).unwrap();
        persona(&mut store, now);
        let id = regular_decision(&mut store, now);
        let (status, body) = post_answer(&path, &id, &answer_body("Yes"), Some(TOKEN)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["id"], "plain");
        assert_eq!(body["answer"], "Yes");
        assert_eq!(body["answered_via"], "web");
        let (status, body) = post_answer(&path, &id, &answer_body("No"), Some(TOKEN)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body, json!({"error": "stale"}));
        let (status, _) = post_answer(&path, "missing", &answer_body("Yes"), Some(TOKEN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_workflow_record_without_a_workflow_id_is_never_guessed() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("work.db");
        let now = wall_clock();
        let mut store = DomainStore::open(&path).unwrap();
        persona(&mut store, now);
        let id = regular_decision(&mut store, now);
        store
            .transact(|tx| {
                insert(
                    tx,
                    WORKFLOW_OWNED_DECISION,
                    &id,
                    Some("item"),
                    &json!({"decision_id": id}),
                    now,
                )
            })
            .unwrap();
        let (status, body) = post_answer(&path, &id, &answer_body("Yes"), Some(TOKEN)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, json!({"error": "internal"}));
        let decision = DomainStore::open(&path)
            .unwrap()
            .decision(&id)
            .unwrap()
            .unwrap();
        assert_eq!(decision.status, DecisionStatus::Pending, "not consumed");
    }

    #[test]
    fn the_api_runtime_refuses_to_extract_mail() {
        let mail = UntrustedMail {
            source: "s".into(),
            message_id: "m".into(),
            received_at: 0,
            sender: String::new(),
            subject: String::new(),
            body: String::new(),
        };
        assert!(NoExtraction.extract(&mail).is_err());
    }

    struct OtherInvoice;
    impl ExtractionPort for OtherInvoice {
        fn extract(&self, _: &UntrustedMail) -> Result<Extraction, ExtractionError> {
            Ok(Extraction::Invoice(InvoiceFacts {
                payee: "Electricity".into(),
                amount_minor: 1000,
                currency: "EUR".into(),
                reference: "ELEC".into(),
                due_at: None,

                due_date: None,
            }))
        }
    }

    fn second_bill(path: &Path, now: i64) -> String {
        let mut runtime = InvoiceRuntime::open(path, WF, At(now), OtherInvoice).unwrap();
        let mail = UntrustedMail {
            source: "fixture".into(),
            message_id: "other".into(),
            received_at: now,
            sender: String::new(),
            subject: String::new(),
            body: String::new(),
        };
        match runtime.observe(&mail).unwrap().outcome {
            Outcome::InvoiceTracked { item_id, .. } => item_id,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn owner_paid_direct_is_atomic_idempotent_and_cancels_reminders() {
        use crate::ask::{Channel, Conversations};
        use crate::personas::Persona as Thread;
        let (_dir, path, item_id, _) = workflow_decision();
        let now = wall_clock();
        let mut store = DomainStore::open(&path).unwrap();
        store
            .insert_reminder(
                &crate::domain::Reminder {
                    id: "r".into(),
                    item_id: item_id.clone(),
                    due_at: now + 50_000,
                    status: crate::domain::ReminderStatus::Pending,
                    message: "due".into(),
                    fired_at: None,
                },
                now,
            )
            .unwrap();
        drop(store);
        let channel = Channel::Web {
            client_id: Some("paid-once".into()),
        };
        let mut chat = Conversations::open(&path).unwrap();
        assert!(
            chat.admit(Thread::Coordinator, &channel, "paid", now)
                .unwrap()
                .new
        );
        drop(chat);
        let mut chat = Conversations::open(&path).unwrap();
        assert!(
            !chat
                .admit(Thread::Coordinator, &channel, "paid", now + 1)
                .unwrap()
                .new
        );
        assert_eq!(chat.thread(Thread::Coordinator).unwrap().len(), 2);
        let store = DomainStore::open(&path).unwrap();
        assert_eq!(store.item(&item_id).unwrap().unwrap().status, "paid");
        assert_eq!(
            store.reminders().unwrap()[0].status,
            crate::domain::ReminderStatus::Cancelled
        );
        let events = store.after(0).unwrap();
        let handoff = events
            .iter()
            .find(|e| e.kind == "handoff.created")
            .expect("handoff event");
        assert_eq!(handoff.data["actor"].as_str(), Some("owner"));
        let token = events
            .iter()
            .find(|e| e.kind == "undo.created")
            .unwrap()
            .entity_id
            .clone();
        drop(store);
        let mut store = DomainStore::open(&path).unwrap();
        store.undo(&token, now + 1).unwrap();
        assert_eq!(store.item(&item_id).unwrap().unwrap().status, "open");
        assert_eq!(
            store.reminders().unwrap()[0].status,
            crate::domain::ReminderStatus::Pending
        );
        assert_eq!(
            store
                .after(0)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "item.completed")
                .count(),
            1
        );
    }

    #[test]
    fn ambiguous_owner_paid_choice_applies_once_across_surfaces() {
        use crate::ask::{Channel, Conversations};
        use crate::personas::Persona as Thread;
        let (_dir, path, first, _) = workflow_decision();
        let now = wall_clock();
        let second = second_bill(&path, now);
        let channel = Channel::Web {
            client_id: Some("ambiguous".into()),
        };
        let mut chat = Conversations::open(&path).unwrap();
        chat.admit(Thread::Coordinator, &channel, "paid", now)
            .unwrap();
        let reply = chat.thread(Thread::Coordinator).unwrap().pop().unwrap();
        let id = reply.decision_id.unwrap();
        drop(chat);
        let store = DomainStore::open(&path).unwrap();
        let decision = store.decision(&id).unwrap().unwrap();
        assert_eq!(decision.persona_id, "budget");
        assert_eq!(store.item(&first).unwrap().unwrap().status, "open");
        assert_eq!(store.item(&second).unwrap().unwrap().status, "open");
        let choice = decision
            .options
            .iter()
            .find(|o| o.contains("ELEC"))
            .unwrap();
        assert!(store.connection().is_autocommit());
        drop(store);
        answer_decision_via(&path, &id, choice, "telegram", now + 1).unwrap();
        assert!(matches!(
            answer_decision_via(&path, &id, choice, "web", now + 2),
            Err(WorkflowError::Domain(domain::Error::Stale(_)))
        ));
        let store = DomainStore::open(&path).unwrap();
        assert_eq!(store.item(&first).unwrap().unwrap().status, "open");
        assert_eq!(store.item(&second).unwrap().unwrap().status, "paid");
        let handoff = store
            .after(0)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "handoff.created")
            .expect("handoff event");
        assert_eq!(
            handoff.data["description"].as_str(),
            Some("Marked paid via telegram")
        );
    }

    #[test]
    fn owner_paid_obeys_mandate_and_other_personas_do_not_interpret_it() {
        use crate::ask::{Channel, Conversations};
        use crate::personas::Persona as Thread;
        let (_dir, path, item, _) = workflow_decision();
        let now = wall_clock();
        let mut store = DomainStore::open(&path).unwrap();
        set_mandate(
            &mut store,
            &owner(),
            &StandingMandate {
                persona_id: "budget".into(),
                effects: [Effect::AskOwner].into_iter().collect(),
            },
            now,
        )
        .unwrap();
        let mut chat = Conversations::open(&path).unwrap();
        chat.admit(
            Thread::Coordinator,
            &Channel::Web {
                client_id: Some("denied".into()),
            },
            "paid",
            now,
        )
        .unwrap();
        assert!(
            chat.thread(Thread::Coordinator).unwrap()[1]
                .text
                .contains("not authorised")
        );
        assert_eq!(
            DomainStore::open(&path)
                .unwrap()
                .item(&item)
                .unwrap()
                .unwrap()
                .status,
            "open"
        );
        chat.admit(
            Thread::Ops,
            &Channel::Web {
                client_id: Some("ops".into()),
            },
            "paid",
            now,
        )
        .unwrap();
        assert_eq!(chat.awaiting(Thread::Ops).unwrap().len(), 1);
        assert_eq!(
            DomainStore::open(&path)
                .unwrap()
                .item(&item)
                .unwrap()
                .unwrap()
                .status,
            "open"
        );
    }

    #[test]
    fn telegram_budget_paid_is_replayed_once_and_sends_to_same_topic() {
        use crate::ask::{Channel, Conversations};
        use crate::gateway::telegram::ReplyTarget;
        use crate::personas::Persona as Thread;
        let (_dir, path, item, _) = workflow_decision();
        let now = wall_clock();
        let target = ReplyTarget {
            owner_id: 7,
            chat_id: -1001,
            topic_id: 9,
        };
        // This table is normally created by the authenticated Telegram gateway.
        DomainStore::open(&path).unwrap().connection().execute_batch(
            "CREATE TABLE telegram_outbox(key TEXT PRIMARY KEY, owner INTEGER, chat INTEGER, topic INTEGER, text TEXT, state TEXT DEFAULT 'queued', decision TEXT, message INTEGER, attempts INTEGER DEFAULT 0, retry_at INTEGER DEFAULT 0);"
        ).unwrap();
        let channel = Channel::Telegram {
            sequence: 5,
            target,
        };
        let mut chat = Conversations::open(&path).unwrap();
        assert!(
            chat.admit(Thread::Budget, &channel, "paid", now)
                .unwrap()
                .new
        );
        drop(chat);
        let mut chat = Conversations::open(&path).unwrap();
        assert!(
            !chat
                .admit(Thread::Budget, &channel, "paid", now + 1)
                .unwrap()
                .new
        );
        assert_eq!(chat.thread(Thread::Budget).unwrap().len(), 2);
        let store = DomainStore::open(&path).unwrap();
        assert_eq!(store.item(&item).unwrap().unwrap().status, "paid");
        let (count, topic): (i64, i64) = store
            .connection()
            .query_row(
                "SELECT COUNT(*), MAX(topic) FROM telegram_outbox",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, topic), (1, 9));
    }
}
