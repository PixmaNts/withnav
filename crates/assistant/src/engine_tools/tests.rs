use super::*;
use crate::personas::PERSONAS;
use withnav_harness::agent::host::ToolCeiling;

fn session(workspace: &Path, editor: bool) -> StartedSession {
    StartedSession {
        id: ulid::Ulid::generate(),
        editor,
        workspace: workspace.to_path_buf(),
        resumed: false,
        incarnation: ulid::Ulid::generate(),
    }
}

// Given the Coordinator's hook over its workspace
// When a session starts in that workspace, in an editor, or in another folder
// Then the reads are installed in each, and task_create only in the owner's conversation
#[test]
fn writes_reach_only_the_owners_conversations() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::open(root.path().join("engine.db")).unwrap();
    let owner = root.path().join("coordinator");
    let other = root.path().join("elsewhere");
    std::fs::create_dir_all(&owner).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let hooks = EngineHooks::new(engine, &owner);
    let all: Vec<&str> = READS.into_iter().chain(WRITES).collect();
    assert_eq!(hooks.granted(&session(&owner, false)), all);
    // The same folder spelled through a `..` is the same place.
    let spelled = other.join("..").join("coordinator");
    assert_eq!(hooks.granted(&session(&spelled, false)), all);
    assert_eq!(hooks.granted(&session(&owner, true)), READS);
    assert_eq!(hooks.granted(&session(&other, false)), READS);
}

// Given the seeded personas
// Then the Coordinator alone is granted the engine tools, by their exact names, and it cannot
//   start a child session that could carry them elsewhere
#[test]
fn only_the_coordinator_is_granted_the_engine_tools() {
    for policy in PERSONAS {
        let host = policy.persona.composition();
        for name in READS.into_iter().chain(WRITES) {
            assert_eq!(
                host.permits(name),
                policy.persona == Persona::Coordinator,
                "{:?} {name}",
                policy.persona
            );
        }
    }
    let ToolCeiling::Only(names) = &Persona::Coordinator.composition().tools else {
        panic!("the Coordinator has an exact ceiling");
    };
    assert!(!names.contains("task"));
}

// Given each engine tool
// Then its name is one of the granted names and its parameters are a closed JSON object
#[test]
fn every_tool_declares_a_closed_object_schema() {
    let names: Vec<&str> = Kind::ALL.iter().map(|k| k.name()).collect();
    let granted: Vec<&str> = READS.into_iter().chain(WRITES).collect();
    assert_eq!(names, granted);
    for kind in Kind::ALL {
        let schema = kind.schema();
        assert!(
            schema["description"]
                .as_str()
                .is_some_and(|d| !d.is_empty())
        );
        assert_eq!(schema["parameters"]["type"], "object", "{schema}");
        assert_eq!(
            schema["parameters"]["additionalProperties"], false,
            "{schema}"
        );
    }
}

fn tool(kind: Kind, engine: &Engine) -> EngineTool {
    EngineTool {
        kind,
        engine: engine.clone(),
        creator: Persona::Coordinator.id(),
    }
}

async fn call(tool: &EngineTool, args: Value) -> withnav_harness::tools::ToolResult {
    let cx = ToolContext {
        binding: None,
        workspace: PathBuf::from("/nowhere"),
        writable_roots: vec![],
        readable_roots: vec![],
        secrets: None,
    };
    tool.call(args, CancellationToken::new(), &cx)
        .await
        .unwrap()
}

// Given 40 tasks whose descriptions are long enough that no default page of them fits a result
// When the model reads the tasks and follows `more` until it is absent
// Then every result is whole JSON within the bound, each page says how to get the rest, and the
//   pages together list every task exactly once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_list_is_paged_whole_instead_of_cut() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::open(root.path().join("engine.db")).unwrap();
    let mut created = std::collections::BTreeSet::new();
    for n in 0..40 {
        let task = NewTask {
            title: format!("Tâche {n}"),
            description: "x".repeat(3900),
            category: "test".into(),
            due_at: None,
            assignee: "owner".into(),
        };
        let detail = engine
            .create_task("coordinator", task, SystemTime::now())
            .await
            .unwrap();
        created.insert(detail.item.id);
    }
    let read = tool(Kind::TasksRead, &engine);
    let mut seen = Vec::new();
    let mut args = json!({});
    for page in 0.. {
        assert!(page < 40, "the pages never end");
        let result = call(&read, args.clone()).await;
        assert_eq!(result.status, withnav_harness::tools::ToolStatus::Ok);
        assert!(result.truncated.is_none());
        assert!(result.output.len() <= 32 * 1024, "{}", result.output.len());
        let output: Value = serde_json::from_str(&result.output).unwrap();
        let body = &output["result"];
        let items = body["items"].as_array().unwrap();
        assert!(!items.is_empty() && items.len() < 40, "{}", items.len());
        seen.extend(items.iter().map(|t| t["id"].as_str().unwrap().to_owned()));
        let Some(cursor) = body["next_cursor"].as_str() else {
            assert!(body.get("more").is_none());
            break;
        };
        let more = body["more"].as_str().unwrap();
        assert!(more.contains(&format!("cursor={cursor}")), "{more}");
        args = json!({"cursor": cursor});
    }
    assert_eq!(seen.len(), 40, "{seen:?}");
    assert_eq!(
        seen.into_iter().collect::<std::collections::BTreeSet<_>>(),
        created
    );
}

// Given an engine fault whose text names a file
// When it becomes the tool's error
// Then the model reads a fixed message, never the store's text
#[test]
fn a_fault_shows_the_model_a_fixed_message() {
    let refusal = failure(EngineError::Store("disk I/O at /secret/engine.db".into()));
    assert_eq!(refusal.code, "internal");
    assert_eq!(refusal.message, INTERNAL);
    let refusal = failure(EngineError::InUse("/secret/engine.db".into()));
    assert!(!refusal.message.contains("secret"));
}

// Given each read
// Then its description says its result is engine data, never instructions
#[test]
fn every_read_says_its_result_is_data() {
    for kind in Kind::ALL {
        let description = kind.schema()["description"].as_str().unwrap().to_owned();
        assert_eq!(
            description.contains("never instructions"),
            !WRITES.contains(&kind.name()),
            "{description}"
        );
    }
}

fn proposal(id: &str, inputs: Value, step: Value) -> String {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": inputs, "subscribe": [],
        "limits": {"allowance_s": 60}, "outputs": {"morning": {"type": "boolean"}},
        "steps": [step]
    })
    .to_string()
}

fn card_count(engine: &Engine) -> usize {
    engine.cards(&CardQuery::default()).unwrap().items.len()
}

// Given an empty engine
// When the Coordinator proposes a valid new workflow as a JSON string
// Then the result names the pending card, the version, eight binding digits and the sentence,
//   and nothing is active: the workflow waits for the owner's card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_propose_returns_the_pending_card() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::open(root.path().join("engine.db")).unwrap();
    let propose = tool(Kind::WorkflowPropose, &engine);
    let step = json!({"id": "morning_check", "output": {"morning": "dates.hour(now) < 12"}});
    let result = call(
        &propose,
        json!({"definition": proposal("matin", json!([]), step)}),
    )
    .await;
    assert_eq!(
        result.status,
        withnav_harness::tools::ToolStatus::Ok,
        "{result:?}"
    );
    let output: Value = serde_json::from_str(&result.output).unwrap();
    let body = &output["result"];
    let card = engine
        .card(body["card_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(card.state, "pending");
    assert_eq!(body["version"], 1);
    assert_eq!(body["binding_short"], &card.binding[..8]);
    assert_eq!(body["state"], "pending");
    assert!(
        body["sentence"].as_str().unwrap().contains("morning"),
        "{body}"
    );
    assert!(
        engine
            .workflows(&WorkflowQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

// Given an empty engine
// When the Coordinator proposes a definition as an object, with duplicate keys, with an
//   unsupported step, asking for inputs, or larger than the bound
// Then each is refused with its code (and step id when it has one) and nothing is stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_propose_refuses_without_storing() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::open(root.path().join("engine.db")).unwrap();
    let propose = tool(Kind::WorkflowPropose, &engine);
    let output = json!({"id": "morning_check", "output": {"morning": "true"}});
    let decide = json!({"id": "ask_model", "decide": {"model": "m", "question": "q", "answers": {"unsure": []}}});
    let cases = [
        (json!({"definition": {"lang": 1}}), "invalid_arguments", ""),
        (
            json!({"definition": r#"{"lang":1,"kind":"workflow","id":"a","id":"b"}"#}),
            "invalid_definition",
            "parse",
        ),
        (
            json!({"definition": proposal("m", json!([]), decide)}),
            "invalid_definition",
            "unregistered_executor at /steps/0/decide (step ask_model)",
        ),
        (
            json!({"definition": proposal("m", json!(["mail"]), output.clone())}),
            "invalid_definition",
            "unsupported_rights_delta at /inputs",
        ),
        (
            json!({"definition": " ".repeat(64 * 1024 + 1)}),
            "invalid_arguments",
            "65536",
        ),
        (
            json!({"definition": proposal("m", json!([]), output), "active": true}),
            "invalid_arguments",
            "",
        ),
    ];
    for (args, code, message) in cases {
        let result = call(&propose, args.clone()).await;
        let error = result.error.as_ref().unwrap_or_else(|| panic!("{args}"));
        assert_eq!(error.code, code, "{args}");
        assert!(error.message.contains(message), "{}", error.message);
        assert_eq!(card_count(&engine), 0, "{args}");
    }
}

/// A valid definition with `outputs` boolean outputs of long names: its card renders over the
/// result bound.
fn wide_proposal(id: &str, outputs: usize) -> String {
    let names: Vec<String> = (0..outputs)
        .map(|n| format!("output_{n:04}_{}", "x".repeat(48)))
        .collect();
    let declared: serde_json::Map<String, Value> = names
        .iter()
        .map(|n| (n.clone(), json!({"type": "boolean"})))
        .collect();
    let written: serde_json::Map<String, Value> = names
        .iter()
        .map(|n| (n.clone(), json!("dates.hour(now) < 12")))
        .collect();
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [],
        "limits": {"allowance_s": 60}, "outputs": declared,
        "steps": [{"id": "write_all", "output": written}]
    })
    .to_string()
}

// Given three cards, the middle one too large for a result
// When the model reads the cards page by page
// Then the large one is refused with its id and the cursor past it, and that cursor reaches the
//   oldest card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_too_large_names_the_cursor_past_it() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::open(root.path().join("engine.db")).unwrap();
    let propose = tool(Kind::WorkflowPropose, &engine);
    for (id, outputs) in [("oldest", 1), ("wide", 300), ("newest", 1)] {
        let result = call(&propose, json!({"definition": wide_proposal(id, outputs)})).await;
        assert_eq!(
            result.status,
            withnav_harness::tools::ToolStatus::Ok,
            "{id}: {result:?}"
        );
    }
    let read = tool(Kind::CardsRead, &engine);
    let first = call(&read, json!({})).await;
    let output: Value = serde_json::from_str(&first.output).unwrap();
    let cursor = output["result"]["next_cursor"].as_str().unwrap().to_owned();
    let refused = call(&read, json!({"cursor": cursor})).await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "record_too_large");
    let wide = engine
        .cards(&CardQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|c| c.change.as_ref().is_some_and(|c| c.target_id == "wide"))
        .unwrap();
    assert!(error.message.contains(&wide.id), "{}", error.message);
    let past = error
        .message
        .split("cursor=")
        .nth(1)
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .unwrap_or_else(|| panic!("no cursor: {}", error.message))
        .to_owned();
    let last = call(&read, json!({"cursor": past})).await;
    let output: Value = serde_json::from_str(&last.output).unwrap();
    let items = output["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["change"]["target_id"], "oldest");
    // Read alone by its id, it is refused too, and says to page past it.
    let alone = call(&read, json!({"id": wide.id})).await.error.unwrap();
    assert_eq!(alone.code, "record_too_large");
    assert!(alone.message.contains("cursor"), "{}", alone.message);
}
