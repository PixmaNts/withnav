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
            kind != Kind::TaskCreate,
            "{description}"
        );
    }
}
