use super::*;
use crate::ports::models::{Decision, ModelCall, Usage};
use crate::test_support::ports::ScriptedModels;

fn workflow() -> Value {
    json!({"lang":1,"kind":"workflow","id":"tri","persona":"budget","mode":"parallel","sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],"limits":{"allowance_s":60},"outputs":{"label":{"type":"string"}},"steps":[
        {"id":"triage","decide":{"question":"Which category?","answers":{"first":[{"id":"branch_first","task":{"create":{"assignee":"owner","title":"'First'","category":"notes","data":{}}}}],"second":[],"unsure":[]}}},
        {"id":"keep","output":{"label":"triage.decision"}}
    ]})
}

fn models(engine: &Engine, answer: Decision) -> Arc<ScriptedModels> {
    let models = Arc::new(ScriptedModels::default());
    models.push_decision(ModelCall {
        result: Ok(answer),
        usage: Usage {
            input_tokens: Some(7),
            output_tokens: Some(2),
        },
        elapsed: Duration::from_millis(12),
    });
    engine.set_models(models.clone());
    models
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_takes_branch_and_exposes_answer_or_unsure() {
    for (answer, expected, task_count) in [
        (Decision::Answer(0), "first", 1),
        (Decision::Unsure, "unsure", 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        let models = models(&engine, answer);
        let Proposal::Proposed { proposal, .. } = engine
            .propose_workflow(serde_json::to_vec(&workflow()).unwrap())
            .await
            .unwrap()
        else {
            panic!("workflow refused")
        };
        let change = engine
            .proposed_definition(&proposal)
            .unwrap()
            .unwrap()
            .change;
        assert!(
            change
                .sentence
                .contains("demande à un modèle « Which category? »")
                && change
                    .sentence
                    .contains("si first, vous crée la tâche « First »"),
            "{}",
            change.sentence
        );
        engine
            .accept_definition(&proposal, Vec::new())
            .await
            .unwrap()
            .unwrap();
        let submitted = engine
            .run_owner_note("tri", "reference", "hello", None)
            .await
            .unwrap();
        let run_id = match submitted {
            crate::engine::runs::NoteSubmitted::Started(run) => run.run_id,
            other => panic!("{other:?}"),
        };
        let detail = engine.run(&run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "succeeded");
        assert_eq!(detail.path[0].decision.as_deref(), Some(expected));
        let usage = detail.path[0].usage.as_ref().expect("decision usage");
        assert_eq!(
            (usage.input_tokens, usage.output_tokens),
            (Some(7), Some(2))
        );
        assert_eq!(detail.outputs[0].value, json!(expected));
        assert_eq!(invoice_tasks(&engine).len(), task_count);
        assert_eq!(models.counts().0, 1);
        let result = engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='triage'")
            .unwrap();
        let result: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(result["decision"], expected);
        assert_eq!(result["usage"]["input_tokens"], 7);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_validation_rejects_bad_shapes_before_a_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    models(&engine, Decision::Unsure);
    let mut cases = Vec::new();
    let mut missing = workflow();
    missing["steps"][0]["decide"]["answers"]
        .as_object_mut()
        .unwrap()
        .remove("unsure");
    cases.push(missing);
    let mut many = workflow();
    many["steps"][0]["decide"]["answers"] = json!({"a":[],"b":[],"c":[],"d":[],"e":[],"unsure":[]});
    cases.push(many);
    let mut bad = workflow();
    bad["steps"][0]["decide"]["answers"] = json!({"bad-name":[],"unsure":[]});
    cases.push(bad);
    let mut unknown = workflow();
    unknown["steps"][0]["model"] = json!("missing/model");
    cases.push(unknown);
    let mut blank = workflow();
    blank["steps"][0]["decide"]["question"] = json!("   ");
    cases.push(blank);
    let mut collision = workflow();
    collision["steps"][0]["decide"]["answers"] = json!({"keep":[],"unsure":[]});
    cases.push(collision);
    let mut keyword = workflow();
    keyword["steps"][0]["decide"]["answers"] = json!({"if":[],"unsure":[]});
    cases.push(keyword);
    let mut long = workflow();
    long["steps"][0]["decide"]["question"] = json!("é".repeat(501));
    cases.push(long);
    for value in cases {
        assert!(matches!(
            engine
                .propose_workflow(serde_json::to_vec(&value).unwrap())
                .await
                .unwrap(),
            Proposal::Invalid(_)
        ));
    }
    assert!(
        engine
            .run_questions(&Default::default())
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_projects_only_declared_note_fields_and_executes_unsure_branch() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Unsure);
    models.push_decision(ModelCall {
        result: Ok(Decision::Unsure),
        usage: Usage::default(),
        elapsed: Duration::ZERO,
    });
    let mut definition = workflow();
    definition["steps"][0]["decide"]["arguments"] = json!({"text":"event.payload.text"});
    definition["steps"][0]["decide"]["answers"]["unsure"] = json!([{"id":"uncertain_task","task":{"create":{"assignee":"owner","title":"'Unsure'","category":"notes","data":{}}}}]);
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap()
    else {
        panic!("workflow refused")
    };
    assert!(
        engine
            .proposed_definition(&proposal)
            .unwrap()
            .unwrap()
            .change
            .definition
            .contains("event.payload.text")
    );
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();
    for (reference, text) in [
        ("PRIVATE-REF-1", "first note"),
        ("PRIVATE-REF-2", "second note"),
    ] {
        let submitted = engine
            .run_owner_note("tri", reference, text, None)
            .await
            .unwrap();
        let run = match submitted {
            crate::engine::runs::NoteSubmitted::Started(run) => run,
            other => panic!("{other:?}"),
        };
        let detail = engine.run(&run.run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "succeeded");
        let public_history = serde_json::to_string(&detail).unwrap();
        assert_eq!(detail.path[0].decision.as_deref(), Some("unsure"));
        assert!(!public_history.contains(text));
        assert!(!public_history.contains(reference));
        assert!(
            detail
                .path
                .iter()
                .any(|step| step.node_id == "uncertain_task")
        );
    }
    let requests = models.decision_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&requests[0].state).unwrap(),
        json!({"text":"first note"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&requests[1].state).unwrap(),
        json!({"text":"second note"})
    );
    assert_eq!(requests[0].question, requests[1].question);
    assert!(!requests[0].state.contains("PRIVATE-REF"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_argument_errors_never_call_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Unsure);
    for arguments in [
        json!({"bad":"event.payload"}),
        json!({"bad":"missing.field"}),
        json!({"bad":"event.payload.missing"}),
        json!({"bad-name":"event.payload.text"}),
        json!({"a":"1","b":"1","c":"1","d":"1","e":"1","f":"1","g":"1","h":"1","i":"1"}),
    ] {
        let mut bad = workflow();
        bad["steps"][0]["decide"]["arguments"] = arguments;
        assert!(matches!(
            engine
                .propose_workflow(serde_json::to_vec(&bad).unwrap())
                .await
                .unwrap(),
            Proposal::Invalid(_)
        ));
    }
    let mut definition = workflow();
    definition["steps"][0]["decide"]["arguments"] = json!({"bad":"1 // 0"});
    propose(&engine, &definition, true).await;
    let submitted = engine
        .run_owner_note("tri", "runtime", "hello", None)
        .await
        .unwrap();
    let run = match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        engine.run(&run.run_id).unwrap().unwrap().item.state,
        "failed"
    );
    assert_eq!(models.counts().0, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_refuses_oversized_projected_state_without_calling() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Unsure);
    let mut definition = workflow();
    let expression = format!("'{}'", "x".repeat(2100));
    definition["steps"][0]["decide"]["arguments"] = json!({"a":expression,"b":expression,"c":expression,"d":expression,"e":expression,"f":expression,"g":expression,"h":expression});
    propose(&engine, &definition, true).await;
    let submitted = engine
        .run_owner_note("tri", "large", "hello", None)
        .await
        .unwrap();
    let run = match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        engine.run(&run.run_id).unwrap().unwrap().item.state,
        "failed"
    );
    assert_eq!(models.counts().0, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_renews_a_short_live_lease_before_calling() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Unsure);
    propose(&engine, &workflow(), true).await;
    let bytes = crate::notes::event("tri", "lease", "hello", None, "2026-12-09T09:00:00Z").unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    engine
        .store
        .admit_owner_note(event, "tri".into(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let before = move |_: &str, step: &str| {
        if step == "triage" {
            clock.advance(Duration::from_secs(56));
        }
        true
    };
    assert_eq!(engine.drain_stopping(&before).await.unwrap(), 1);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "succeeded");
    assert_eq!(models.counts().0, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_out_of_range_fails_without_branch() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    models(&engine, Decision::Answer(20));
    propose(&engine, &workflow(), true).await;
    let submitted = engine
        .run_owner_note("tri", "bad", "hello", None)
        .await
        .unwrap();
    let run = match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run,
        other => panic!("{other:?}"),
    };
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "failed");
    assert_eq!(detail.path[0].decision, None);
    assert_eq!(
        detail.item.failure_cause.as_deref(),
        Some("invalid_response")
    );
    assert_eq!(detail.path.len(), 1);
    assert_eq!(detail.path[0].usage.as_ref().unwrap().input_tokens, Some(7));
    assert!(detail.outputs.is_empty());
    assert!(invoice_tasks(&engine).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_failed_call_preserves_known_and_unknown_usage() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = Arc::new(ScriptedModels::default());
    models.push_decision(ModelCall {
        result: Err(crate::ports::models::ModelError::InvalidResponse),
        usage: Usage {
            input_tokens: Some(42),
            output_tokens: None,
        },
        elapsed: Duration::from_millis(3),
    });
    engine.set_models(models);
    propose(&engine, &workflow(), true).await;
    let submitted = engine
        .run_owner_note("tri", "failed", "hello", None)
        .await
        .unwrap();
    let run = match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run,
        other => panic!("{other:?}"),
    };
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(
        detail.item.failure_cause.as_deref(),
        Some("invalid_response")
    );
    let usage = detail.path[0].usage.as_ref().unwrap();
    assert_eq!((usage.input_tokens, usage.output_tokens), (Some(42), None));
}

struct LateFailure(ControlledClock);
impl crate::ports::models::Models for LateFailure {
    fn supports(&self, model: &str) -> bool {
        model == assistant_core::definitions::DEFAULT_DECISION_MODEL
    }
    fn decide(
        &self,
        _: crate::ports::models::DecideRequest,
    ) -> crate::ports::models::ModelFuture<'_, Decision> {
        Box::pin(async {
            self.0.advance(Duration::from_secs(11));
            ModelCall {
                result: Err(crate::ports::models::ModelError::InvalidResponse),
                usage: Usage {
                    input_tokens: Some(42),
                    output_tokens: None,
                },
                elapsed: Duration::from_secs(11),
            }
        })
    }
    fn complete(
        &self,
        _: crate::ports::models::CompleteRequest,
    ) -> crate::ports::models::ModelFuture<'_, Value> {
        Box::pin(async {
            ModelCall {
                result: Err(crate::ports::models::ModelError::Unavailable),
                usage: Usage::default(),
                elapsed: Duration::ZERO,
            }
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_failed_after_allowance_commits_usage_and_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    engine.set_models(Arc::new(LateFailure(clock)));
    let mut definition = workflow();
    definition["limits"]["allowance_s"] = json!(10);
    propose(&engine, &definition, true).await;
    let submitted = engine
        .run_owner_note("tri", "late", "hello", None)
        .await
        .unwrap();
    let run = match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run,
        other => panic!("{other:?}"),
    };
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "failed");
    assert_eq!(
        detail.item.failure_cause.as_deref(),
        Some("invalid_response")
    );
    assert_eq!(detail.path.len(), 1);
    assert_eq!(detail.path[0].decision, None);
    assert_eq!(
        detail.path[0].usage.as_ref().unwrap().input_tokens,
        Some(42)
    );
    assert!(detail.outputs.is_empty() && invoice_tasks(&engine).is_empty());
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT CAST(remaining_allowance_ms AS TEXT) FROM run")
            .unwrap(),
        "0"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_history_distinguishes_empty_branches_before_convergence() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Answer(0));
    models.push_decision(ModelCall {
        result: Ok(Decision::Answer(1)),
        usage: Usage::default(),
        elapsed: Duration::ZERO,
    });
    let mut definition = workflow();
    definition["steps"][0]["decide"]["answers"]["first"] = json!([]);
    propose(&engine, &definition, true).await;
    for (reference, expected) in [("first-run", "first"), ("second-run", "second")] {
        let submitted = engine
            .run_owner_note("tri", reference, "PRIVATE-NOTE-CONTENT", None)
            .await
            .unwrap();
        let run = match submitted {
            crate::engine::runs::NoteSubmitted::Started(run) => run,
            other => panic!("{other:?}"),
        };
        let detail = engine.run(&run.run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "succeeded");
        assert_eq!(
            detail
                .path
                .iter()
                .map(|step| step.node_id.as_str())
                .collect::<Vec<_>>(),
            ["triage", "keep"]
        );
        assert_eq!(detail.path[0].decision.as_deref(), Some(expected));
        assert_eq!(detail.path[1].decision, None);
        assert!(
            !serde_json::to_string(&detail)
                .unwrap()
                .contains("PRIVATE-NOTE-CONTENT")
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_resumes_after_checkpoint_without_another_call() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Unsure);
    propose(&engine, &workflow(), true).await;
    let bytes =
        crate::notes::event("tri", "resume", "hello", None, "2026-12-09T09:00:00Z").unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    engine
        .store
        .admit_owner_note(event, "tri".into(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let stop = |_: &str, step: &str| step != "keep";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = open(&dir.path().join("engine.db"), &clock);
    engine.set_models(models.clone());
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&run.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    assert_eq!(models.counts().0, 1);
}

struct AdvancingModels(ControlledClock);
impl crate::ports::models::Models for AdvancingModels {
    fn supports(&self, model: &str) -> bool {
        model == assistant_core::definitions::DEFAULT_DECISION_MODEL || model == "other/model"
    }
    fn decide(
        &self,
        _: crate::ports::models::DecideRequest,
    ) -> crate::ports::models::ModelFuture<'_, Decision> {
        Box::pin(async {
            self.0.advance(Duration::from_secs(2));
            ModelCall {
                result: Ok(Decision::Unsure),
                usage: Usage::default(),
                elapsed: Duration::from_secs(2),
            }
        })
    }
    fn complete(
        &self,
        _: crate::ports::models::CompleteRequest,
    ) -> crate::ports::models::ModelFuture<'_, Value> {
        Box::pin(async {
            ModelCall {
                result: Err(crate::ports::models::ModelError::Unavailable),
                usage: Usage::default(),
                elapsed: Duration::ZERO,
            }
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_accepts_another_resolved_model_and_never_applies_jevs_price_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    engine.set_models(Arc::new(AdvancingModels(clock)));
    let mut definition = workflow();
    definition["steps"][0]["model"] = json!("other/model");
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap()
    else {
        panic!("known model refused")
    };
    let change = engine
        .proposed_definition(&proposal)
        .unwrap()
        .unwrap()
        .change;
    assert!(change.definition.contains("other/model"));
    assert!(!change.sentence.contains("0,042"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decide_debits_monotonic_elapsed_from_allowance() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    engine.set_models(Arc::new(AdvancingModels(clock.clone())));
    propose(&engine, &workflow(), true).await;
    let submitted = engine
        .run_owner_note("tri", "time", "hello", None)
        .await
        .unwrap();
    let run = match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        engine.run(&run.run_id).unwrap().unwrap().item.state,
        "succeeded"
    );
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT CAST(remaining_allowance_ms AS TEXT) FROM run")
            .unwrap(),
        "58000"
    );
}

// Given the owner set the decision model of new workflows to another systemone model
// When a workflow whose decide step names no model is proposed, approved, and run
// Then the proposed and approved version names that model and the decision runs on it, while the
//   permission layer and versions approved before keep their own model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decide_step_without_a_model_runs_on_the_configured_workflow_decision_model() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let models = models(&engine, Decision::Answer(0));
    models.supporting("omniroute/other-decider");
    engine.set_admin_environment(crate::test_support::admin::ScriptedAdmin::new());
    let catalogue = json!({
        "version": 1,
        "providers": {"omniroute": {"base_url": "https://omniroute.example/v1"}},
        "models": [
            {"provider": "omniroute", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"},
            {"provider": "omniroute", "model": "other-decider", "api": "systemone"},
            {"provider": "omniroute", "model": "chat-model"}
        ]
    });
    assert!(matches!(
        engine
            .write_catalogue(0, catalogue, crate::CatalogueConsent::default())
            .await
            .unwrap(),
        crate::AdminWrite::Applied(_)
    ));
    // A chat model is refused as the workflow decision model.
    let refused = engine
        .write_assignments(
            1,
            json!({"version": 1, "agents": {}, "workflow_decision": "omniroute/chat-model"}),
        )
        .await
        .unwrap();
    assert!(
        matches!(refused, crate::AdminWrite::Refused(_)),
        "{refused:?}"
    );
    let outcome = engine
        .write_assignments(
            1,
            json!({"version": 1, "agents": {},
                   "layers": {"instinct": {"model": "omniroute/openrouter/typesafe/jev-1.14"}},
                   "workflow_decision": "omniroute/other-decider"}),
        )
        .await
        .unwrap();
    let crate::AdminWrite::Applied(state) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        state.workflow_decision.as_deref(),
        Some("omniroute/other-decider")
    );
    assert_eq!(
        state.layers[0].model,
        "omniroute/openrouter/typesafe/jev-1.14"
    );

    let proposal = engine
        .propose_workflow(serde_json::to_vec(&workflow()).unwrap())
        .await
        .unwrap();
    let Proposal::Proposed { proposal, .. } = proposal else {
        panic!("workflow refused: {proposal:?}")
    };
    let definition: Value = serde_json::from_str(
        &engine
            .proposed_definition(&proposal)
            .unwrap()
            .unwrap()
            .change
            .definition,
    )
    .unwrap();
    assert_eq!(definition["steps"][0]["model"], "omniroute/other-decider");
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();
    engine
        .run_owner_note("tri", "reference", "hello", None)
        .await
        .unwrap();
    assert_eq!(
        models.decision_requests()[0].model,
        "omniroute/other-decider"
    );

    // Unset again: the approved version keeps its model, a new proposal gets the built-in one.
    engine
        .write_assignments(2, json!({"version": 1, "agents": {}}))
        .await
        .unwrap();
    let mut next = workflow();
    next["id"] = json!("tri2");
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&next).unwrap())
        .await
        .unwrap()
    else {
        panic!("workflow refused")
    };
    let definition: Value = serde_json::from_str(
        &engine
            .proposed_definition(&proposal)
            .unwrap()
            .unwrap()
            .change
            .definition,
    )
    .unwrap();
    assert_eq!(
        definition["steps"][0]["model"],
        assistant_core::definitions::DEFAULT_DECISION_MODEL
    );
    assert_eq!(
        engine
            .admin_model_usage("omniroute/other-decider")
            .unwrap()
            .workflows,
        ["tri"]
    );
}
