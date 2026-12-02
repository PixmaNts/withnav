use super::*;
use crate::{
    api::{ApiState, router},
    domain::Persona,
    workflow::{Effect, RUNTIME_ID, SUPPORTED_STEPS, StandingMandate},
};
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use tempfile::TempDir;
use tower::ServiceExt;

const WF: &str = "invoices";
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

#[tokio::test]
async fn model_tool_is_workflow_bound_and_produces_review_only() {
    use tokio_util::sync::CancellationToken;
    use withnav_harness::tools::ToolContext;

    let (dir, store, _) = fixture(true);
    let tool = crate::workflow::edit_tools::draft_tool(dir.path().join("work.db"), WF.into());
    let context = ToolContext {
        binding: None,
        workspace: dir.path().into(),
        readable_roots: vec![],
        writable_roots: vec![],
        secrets: None,
    };
    let source = store
        .workflow_versions(WF)
        .unwrap()
        .pop()
        .unwrap()
        .definition_text
        .unwrap();
    let text = source.replace(&(2 * DAY).to_string(), &(3 * DAY).to_string());
    let request = "Draft a three-day lead";
    for extra in ["workflow_id", "grant", "activate"] {
        let args = json!({"request":request,"toml":text,(extra):true});
        assert!(
            tool.call(args, CancellationToken::new(), &context)
                .await
                .is_err()
        );
    }
    assert!(current(&store, WF).unwrap().is_none());
    let args = json!({"request":request,"toml":text});
    let result = tool
        .call(args, CancellationToken::new(), &context)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result.output).unwrap()["effects_activated"],
        false
    );
    assert_eq!(current(&store, WF).unwrap().unwrap().phase, Phase::Review);
    assert_eq!(version(&store), 1);
    assert!(!mandate::version_granted(store.connection(), WF, 2, &permissions()).unwrap());
}

fn fixture(granted: bool) -> (TempDir, DomainStore, OwnerGrant) {
    let dir = TempDir::new().unwrap();
    let mut store = DomainStore::open(&dir.path().join("work.db")).unwrap();
    let owner = OwnerGrant::authenticated("test").unwrap();
    store
        .insert_persona(
            &Persona {
                id: "budget".into(),
                name: "Budget".into(),
                role: String::new(),
                topic: String::new(),
                may: vec![],
                asks_first: vec![],
            },
            1,
        )
        .unwrap();
    store
        .insert_workflow(
            &Workflow {
                id: WF.into(),
                name: "Invoices".into(),
                persona_id: "budget".into(),
                status: "active".into(),
                current_version: None,
                problem: None,
            },
            1,
        )
        .unwrap();
    let definition =
        json!({"runtime":RUNTIME_ID,"schema":1,"remind_before_ms":2*DAY,"steps":SUPPORTED_STEPS});
    let permissions = permissions();
    store
        .activate_workflow_version(
            &WorkflowVersion {
                id: "invoices-v1".into(),
                workflow_id: WF.into(),
                version: 1,
                definition_text: Some(toml::to_string(&definition).unwrap()),
                definition,
                diff: String::new(),
                test_cases: json!([]),
                permissions: Some(permissions.clone()),
                permission_delta: permissions.clone(),
                granted: true,
                created_at: 1,
            },
            1,
        )
        .unwrap();
    if granted {
        mandate::grant_version(&mut store, &owner, WF, 1, &permissions, 1).unwrap();
    }
    mandate::set_mandate(
        &mut store,
        &owner,
        &StandingMandate {
            persona_id: "budget".into(),
            effects: Effect::ALL.into_iter().collect(),
        },
        1,
    )
    .unwrap();
    (dir, store, owner)
}

fn version(store: &DomainStore) -> i64 {
    workflow(store.connection(), WF)
        .unwrap()
        .current_version
        .unwrap()
}

#[test]
fn draft_survives_restart_replays_real_input_and_leaves_old_reminders_pinned() {
    use crate::workflow::{
        Clock, Extraction, ExtractionError, ExtractionPort, InvoiceFacts, InvoiceRuntime, Outcome,
        UntrustedMail, studio,
    };
    struct ClockAt(i64);
    impl Clock for ClockAt {
        fn now(&self) -> i64 {
            self.0
        }
    }
    struct Extract;
    impl ExtractionPort for Extract {
        fn extract(
            &self,
            mail: &UntrustedMail,
        ) -> std::result::Result<Extraction, ExtractionError> {
            Ok(Extraction::Invoice(InvoiceFacts {
                payee: "Test supplier".into(),
                amount_minor: 4200,
                currency: "EUR".into(),
                reference: mail.message_id.clone(),
                due_at: Some(10 * DAY),

                due_date: None,
            }))
        }
    }
    let (dir, store, owner) = fixture(true);
    let mut runtime = InvoiceRuntime::new(store, WF, ClockAt(DAY), Extract);
    let mail = UntrustedMail {
        source: "local-test".into(),
        message_id: "old".into(),
        received_at: DAY,
        sender: String::new(),
        subject: String::new(),
        body: String::new(),
    };
    let observed = runtime.observe(&mail).unwrap();
    let Outcome::InvoiceTracked { run_id, .. } = observed.outcome else {
        panic!("invoice not tracked")
    };
    let mut store = DomainStore::open(&dir.path().join("work.db")).unwrap();
    let old = store.reminders().unwrap();
    let edit = start(&mut store, WF, "Remind me two days earlier", DAY + 1).unwrap();
    let view = clarify(&mut store, &edit.id, "new-invoices", DAY + 2)
        .unwrap()
        .view();
    assert_eq!(view["phase"], "review");
    assert_eq!(view["proposal"]["classification"], "ordinary");
    let cases = view["proposal"]["tests"].as_array().unwrap();
    assert_eq!(cases.len(), 7);
    assert!(cases.iter().all(|c| c["pass"] == true), "{cases:?}");
    assert!(cases[0]["name"].as_str().unwrap().contains(&run_id));
    assert_eq!(
        cases[0]["result"],
        "Previous: reminder 604800 seconds after observation; proposed: reminder 432000 seconds after observation."
    );
    assert_eq!(store.reminders().unwrap(), old);
    assert_eq!(store.items().unwrap().len(), 1);
    assert_eq!(version(&store), 1);
    let graph = studio::graph(&store, WF).unwrap();
    assert_eq!(graph["samples"].as_array().unwrap().len(), 1);
    assert_eq!(
        graph["samples"][0]["taken"],
        json!(["mail:0>extract", "extract:0>invoice"])
    );
    drop(store);
    let mut store = DomainStore::open(&dir.path().join("work.db")).unwrap();
    assert_eq!(current(&store, WF).unwrap().unwrap().view(), view);
    activate(&mut store, &edit.id, &owner, false, DAY + 3).unwrap();
    assert_eq!(version(&store), 2);
    assert_eq!(store.reminders().unwrap(), old);
    let mut mail = mail;
    mail.message_id = "new".into();
    assert!(matches!(
        runtime.observe(&mail).unwrap().outcome,
        Outcome::InvoiceTracked { version: 2, .. }
    ));
    assert!(
        store
            .reminders()
            .unwrap()
            .iter()
            .any(|r| r.due_at == 6 * DAY)
    );
    revert(&mut store, &edit.id, &owner, DAY + 4).unwrap();
    assert_eq!(version(&store), 1);
    assert_eq!(store.workflow_versions(WF).unwrap().len(), 2);
    mail.message_id = "after-revert".into();
    assert!(matches!(
        runtime.observe(&mail).unwrap().outcome,
        Outcome::InvoiceTracked { version: 1, .. }
    ));
    assert!(store.runs(WF).unwrap().iter().any(|r| r.version == 2));
    assert!(matches!(
        revert(&mut store, &edit.id, &owner, DAY + 5),
        Err(Error::Stale(_))
    ));
    let next = start(&mut store, WF, "remind-before-7", DAY + 6).unwrap();
    assert_eq!(
        clarify(&mut store, &next.id, "new-invoices", DAY + 7)
            .unwrap()
            .view()["proposal"]["to_version"],
        "v3"
    );
}

#[test]
fn invalid_or_stale_draft_cannot_modify_active_version_or_grant() {
    let (_dir, mut store, owner) = fixture(true);
    let original = store.latest_sequence().unwrap();
    let text = store
        .workflow_versions(WF)
        .unwrap()
        .pop()
        .unwrap()
        .definition_text
        .unwrap();
    assert!(matches!(
        draft_toml(
            &mut store,
            WF,
            "delete",
            &text.replace("wait_paid", "mail.delete"),
            2
        ),
        Err(Error::Invalid(_))
    ));
    assert_eq!(store.latest_sequence().unwrap(), original);
    assert!(current(&store, WF).unwrap().is_none());

    let unsupported = start(
        &mut store,
        WF,
        "Remind me 4 days before the due date and delete the mail",
        3,
    )
    .unwrap();
    assert!(unsupported.lead_ms.is_none());
    assert!(clarify(&mut store, &unsupported.id, "new-invoices", 4).is_err());
    let edit = start(&mut store, WF, "remind-before-4", 5).unwrap();
    clarify(&mut store, &edit.id, "new-invoices", 6).unwrap();
    let old = workflow(store.connection(), WF).unwrap();
    let mut changed = old.clone();
    changed.status = "paused".into();
    store.update_workflow(&old, &changed, 7).unwrap();
    assert!(matches!(
        activate(&mut store, &edit.id, &owner, true, 8),
        Err(Error::Stale(_))
    ));
    assert_eq!(version(&store), 1);
    assert_eq!(store.workflow_versions(WF).unwrap().len(), 1);
    assert!(!mandate::version_granted(store.connection(), WF, 2, &permissions()).unwrap());
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    auth: Option<(&str, &str)>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some((key, value)) = auth {
        request = request.header(key, value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn http_requires_owner_and_explicit_review_grant_and_discards_without_reverting() {
    let (dir, store, _) = fixture(false);
    let db = dir.path().join("work.db");
    let app = router(ApiState::new(db.clone(), TOKEN.into()).unwrap());
    let headers = format!("Bearer {TOKEN}");
    let auth = Some(("authorization", headers.as_str()));
    let edit_path = "/v1/workflows/invoices/edit";
    assert_eq!(
        call(&app, "GET", edit_path, auth, Value::Null).await,
        (StatusCode::OK, Value::Null)
    );
    assert_eq!(
        call(
            &app,
            "POST",
            edit_path,
            None,
            json!({"request":"remind-before-4"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, view) = call(
        &app,
        "POST",
        edit_path,
        auth,
        json!({"request":"remind-before-4"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let id = view["id"].as_str().unwrap();
    let edit_url = |action| format!("/v1/workflow-edits/{id}/{action}");
    let (status, review) = call(
        &app,
        "POST",
        &edit_url("clarify"),
        auth,
        json!({"option_id":"new-invoices"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["proposal"]["permission_delta"], json!(permissions()));
    assert_eq!(
        call(
            &app,
            "POST",
            &edit_url("activate"),
            auth,
            json!({"grant":false})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let mut pairing = crate::pairing::PairingStore::open(&db.with_file_name("browser.db")).unwrap();
    let at = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let code = pairing.mint_code(at).unwrap();
    let (secret, _) = pairing.exchange(&code, at).unwrap().unwrap();
    let cookie = format!("assistant_session={secret}");
    assert_eq!(
        call(
            &app,
            "POST",
            &edit_url("activate"),
            Some(("cookie", &cookie)),
            json!({"grant":true})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(version(&store), 1);
    assert_eq!(
        call(
            &app,
            "POST",
            &edit_url("activate"),
            auth,
            json!({"grant":true})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(version(&store), 2);
    let record =
        list::<mandate::VersionGrant>(store.connection(), mandate::VERSION_GRANT_KIND, Some(WF))
            .unwrap()
            .pop()
            .unwrap();
    assert_eq!(record.permissions, permissions().into_iter().collect());
    assert_eq!(record.granted_via, "bearer");
    assert_eq!(
        call(&app, "POST", &edit_url("discard"), auth, Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&app, "POST", &edit_url("revert"), auth, Value::Null)
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "GET", edit_path, auth, Value::Null).await,
        (StatusCode::OK, Value::Null)
    );
    assert_eq!(version(&store), 2);
}
