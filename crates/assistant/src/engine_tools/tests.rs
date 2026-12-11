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
