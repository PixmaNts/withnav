//! What an update of Bosco brings to a built-in persona whose file the owner keeps.

use sha2::{Digest, Sha256};

use super::*;

const UPDATES: &str = "/api/v1/persona-updates";
const COORDINATOR_UPDATE: &str = "/api/v1/personas/coordinator/update";
const SHIPPED: &str = include_str!("../../assets/personas/coordinator.md");
/// The tools a former Bosco did not ship yet.
const SINCE: [&str; 4] = [
    "workflow_start",
    "settings_propose",
    "mcp_propose",
    "acp_agent_propose",
];

fn without(text: &str, tools: &[&str]) -> String {
    tools.iter().fold(text.to_owned(), |text, tool| {
        text.replace(&format!("\n  {tool}: true"), "")
    })
}

/// A definition a former Bosco wrote: fewer tools and another role.
fn former() -> String {
    let (head, _) = SHIPPED.split_once("\n---\n").unwrap();
    format!("{}\n---\nAncien rôle.\n", without(head, &SINCE))
}

/// The record of the home that Bosco left: his file's tools and role were its own.
fn record_of_former(host: &Host, answered: Option<&str>) {
    let tools: Vec<String> = former()
        .lines()
        .filter_map(|line| Some(line.trim().strip_suffix(": true")?.to_owned()))
        .collect();
    let held = format!("sha256:{}", hex::encode(Sha256::digest("Ancien rôle.")));
    let record = json!({"coordinator": {
        "tools": tools, "held": held, "role": answered, "sure": true,
    }});
    std::fs::write(
        host.dirs.config_dir.join("persona-defaults.json"),
        record.to_string(),
    )
    .unwrap();
}

/// A home a former Bosco wrote, served by today's.
async fn upgraded() -> Host {
    let host = host(&former()).await;
    record_of_former(&host, None);
    host
}

async fn host(coordinator: &str) -> Host {
    Host::with_definitions(
        MockServer::start().await,
        None,
        &[("coordinator.md", coordinator)],
    )
    .await
}

async fn update_of(host: &Host, persona: &str) -> Option<Value> {
    let response = host.read(UPDATES).await;
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await["updates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["persona"] == persona)
        .cloned()
}

fn tools(update: &Value) -> Vec<String> {
    update["rights"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            assert!(!r["words"].as_str().unwrap().is_empty());
            r["tool"].as_str().unwrap().to_owned()
        })
        .collect()
}

fn file(host: &Host) -> String {
    std::fs::read_to_string(host.dirs.personas_dir.join("coordinator.md")).unwrap()
}

// Given a new home
// When the owner removes a right Bosco wrote and restarts
// Then nothing is proposed
#[tokio::test]
async fn a_right_the_owner_removed_is_never_proposed() {
    let host = Host::with_definitions(MockServer::start().await, None, &[]).await;
    assert_eq!(update_of(&host, "coordinator").await, None);
    std::fs::write(
        host.dirs.personas_dir.join("coordinator.md"),
        without(SHIPPED, &["workflow_start"]),
    )
    .unwrap();
    let host = host.restart().await;
    assert_eq!(update_of(&host, "coordinator").await, None);
}

// Given the untouched definition of a former version
// When the owner reads the updates
// Then the new rights are proposed as new, with the new role, and the file is not changed
#[tokio::test]
async fn an_untouched_former_definition_is_proposed_the_new_rights_and_role() {
    let host = upgraded().await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let offered = tools(&update);
    for tool in SINCE {
        assert!(offered.contains(&tool.to_owned()), "{offered:?}");
    }
    assert!(!offered.contains(&"read".to_owned()));
    assert_eq!(update["maybe_removed"], false);
    assert_eq!(update["role"]["edited"], false);
    assert!(
        update["role"]["proposed"]
            .as_str()
            .unwrap()
            .contains("Vous")
    );
    assert_eq!(file(&host), former());
}

// Given an untouched former role, after an answer about another release's role
// When the owner reads the updates
// Then today's role is still offered to be taken
#[tokio::test]
async fn a_declined_role_leaves_the_former_one_untouched() {
    let host = upgraded().await;
    record_of_former(&host, Some("sha256:00"));
    let update = update_of(&host, "coordinator").await.expect("an update");
    assert_eq!(update["role"]["edited"], false);
}

// Given an edited definition in a home that never recorded what it had
// When the owner gives the rights
// Then they are in effect at once, his role is kept, and a right removed afterwards is not
// proposed again
#[tokio::test]
async fn giving_the_rights_takes_effect_and_is_not_asked_twice() {
    let mine = "---\ndescription: \"Mien\"\ntools:\n  \"read\": true\n---\nMon rôle.\n";
    let host = host(mine).await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    assert_eq!(update["maybe_removed"], true);
    assert_eq!(update["role"]["edited"], true);
    let offered = tools(&update);
    let response = host
        .owner(
            "POST",
            COORDINATOR_UPDATE,
            &json!({"revision": update["revision"], "take": true, "tools": offered}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let granted = host.personas.roster().granted(&Persona::Coordinator);
    assert!(granted.contains("workflow_start"));
    assert!(file(&host).ends_with("Mon rôle.\n"));
    let left = update_of(&host, "coordinator").await.expect("the role");
    assert_eq!(tools(&left), Vec::<String>::new());

    std::fs::write(
        host.dirs.personas_dir.join("coordinator.md"),
        without(&file(&host), &["\"workflow_start\""]),
    )
    .unwrap();
    let host = host.restart().await;
    let left = update_of(&host, "coordinator").await.expect("the role");
    assert_eq!(tools(&left), Vec::<String>::new());
}

// Given a proposed update
// When the owner declines rights and role
// Then the file is unchanged and nothing is proposed, even after a restart
#[tokio::test]
async fn a_declined_update_is_not_proposed_again() {
    let host = upgraded().await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let response = host
        .owner(
            "POST",
            COORDINATOR_UPDATE,
            &json!({"revision": update["revision"], "take": false, "tools": tools(&update), "role": update["role"]["digest"]}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(file(&host), former());
    let host = host.restart().await;
    assert_eq!(update_of(&host, "coordinator").await, None);
}

// Given a proposed update and a file changed by hand since it was read
// When the owner answers it, or names a tool no default ships or another role
// Then the answer is refused and nothing changes
#[tokio::test]
async fn a_stale_or_foreign_answer_changes_nothing() {
    let host = upgraded().await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let offered = tools(&update);
    let answer = |take: bool, tools: &[String], role: &Value| json!({"revision": update["revision"], "take": take, "tools": tools, "role": role});
    for (body, status) in [
        (
            answer(true, &["bash".to_owned()], &Value::Null),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (answer(true, &[], &json!("sha256:00")), StatusCode::CONFLICT),
    ] {
        let response = host.owner("POST", COORDINATOR_UPDATE, &body).await;
        assert_eq!(response.status(), status);
    }
    let changed = former().replace("\n  read: true", "");
    std::fs::write(host.dirs.personas_dir.join("coordinator.md"), &changed).unwrap();
    for take in [true, false] {
        let response = host
            .owner(
                "POST",
                COORDINATOR_UPDATE,
                &answer(take, &offered, &Value::Null),
            )
            .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }
    assert_eq!(file(&host), changed);
    assert_eq!(
        tools(&update_of(&host, "coordinator").await.expect("still")),
        offered
    );
}

// Given the untouched former role
// When the owner takes the new one
// Then the file holds it and no right is changed by that answer
#[tokio::test]
async fn taking_the_role_gives_no_right() {
    let host = upgraded().await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let before = host.definition_of("coordinator").await;
    let response = host
        .owner(
            "POST",
            COORDINATOR_UPDATE,
            &json!({"revision": update["revision"], "take": true, "role": update["role"]["digest"]}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let after = host.definition_of("coordinator").await;
    assert_eq!(after["role"], update["role"]["proposed"]);
    assert!(file(&host).ends_with(&format!("---\n{}\n", after["role"].as_str().unwrap())));
    for kept in ["description", "model", "access", "tools", "auto_tasks"] {
        assert_eq!(after[kept], before[kept], "{kept}");
    }
    let left = update_of(&host, "coordinator").await.expect("the rights");
    assert_eq!(left["role"], Value::Null);
    assert_eq!(tools(&left), tools(&update));
}

// Given the persona guide's example of a persona that needs the owner's context
// When the Coordinator drafts it as written
// Then the draft is accepted and grants the memory tool
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_guide_example_with_memory_is_drafted_as_written() {
    const GUIDE: &str = include_str!("../../assets/skills/persona-authoring/SKILL.md");
    let start = GUIDE.find("```json\n").expect("the example") + 8;
    let example = GUIDE[start..start + GUIDE[start..].find("```").unwrap()].trim();
    let mcp = fixture(&["memory_search"]).await;
    let declaration = json!({"memory": support::declaration(&mcp)["searxng"]});
    let host = Host::with_provider(support::scripted_model().await, Some(declaration)).await;
    let mut coordinator = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut coordinator, "introspection", true, &[]);
    host.save("coordinator", &coordinator).await;
    let id = host.create("coordinator").await;
    let answer = tool_json(
        host.turn_all(
            "coordinator",
            &id,
            &format!("call persona_propose {example}"),
        )
        .await
        .last()
        .unwrap(),
    );
    let lines = answer["proposed"]["lines"].as_array().unwrap();
    let granted = json!({"label": "MCP memory", "value": "memory_search"});
    assert!(lines.contains(&granted), "{answer}");
}

// Given today's role and a shipped tool taken away, in a home that never recorded it
// When the owner reads the updates
// Then nothing is proposed: Bosco wrote that role with its tools
#[tokio::test]
async fn todays_role_without_a_record_proposes_nothing() {
    let host = host(&without(SHIPPED, &["workflow_start"])).await;
    assert_eq!(update_of(&host, "coordinator").await, None);
}

const MINE: &str = "---\ndescription: \"Mien\"\ntools:\n  \"read\": true\n---\nMon rôle.\n";

async fn answer(host: &Host, body: Value) -> StatusCode {
    host.owner("POST", COORDINATOR_UPDATE, &body).await.status()
}

// Given the same offer read in two tabs
// When it is declined in one and then accepted in the other
// Then the acceptance is refused and the file is unchanged
#[tokio::test]
async fn an_offer_declined_elsewhere_cannot_be_accepted() {
    let host = upgraded().await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let rights = json!({"revision": update["revision"], "take": false, "tools": tools(&update)});
    let role =
        json!({"revision": update["revision"], "take": false, "role": update["role"]["digest"]});
    assert_eq!(answer(&host, rights.clone()).await, StatusCode::OK);
    assert_eq!(answer(&host, role.clone()).await, StatusCode::OK);
    for mut stale in [rights, role] {
        stale["take"] = json!(true);
        assert_eq!(answer(&host, stale).await, StatusCode::CONFLICT);
    }
    assert_eq!(file(&host), former());
}

// Given a role the owner edited
// When an answer asks to replace it
// Then it is refused and his role stays
#[tokio::test]
async fn an_edited_role_is_never_replaced() {
    let host = host(MINE).await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let take =
        json!({"revision": update["revision"], "take": true, "role": update["role"]["digest"]});
    assert_eq!(answer(&host, take).await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(file(&host), MINE);
}

// Given an answer that cannot be recorded
// When the owner gives the rights
// Then nothing is given: the file and the running grants are unchanged
#[cfg(unix)]
#[tokio::test]
async fn rights_are_not_given_when_the_answer_cannot_be_recorded() {
    use std::os::unix::fs::PermissionsExt;
    let host = upgraded().await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    let mode = |mode| {
        std::fs::set_permissions(&host.dirs.config_dir, std::fs::Permissions::from_mode(mode))
            .unwrap()
    };
    mode(0o500);
    let status = answer(
        &host,
        json!({"revision": update["revision"], "take": true, "tools": tools(&update)}),
    )
    .await;
    mode(0o700);
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(file(&host), former());
    assert!(
        !host
            .personas
            .roster()
            .granted(&Persona::Coordinator)
            .contains("workflow_start")
    );
    assert_eq!(
        tools(&update_of(&host, "coordinator").await.expect("still")),
        tools(&update)
    );
}

// Given a tool written `false` in his file
// When the updates are read, or an answer names it
// Then it is not offered and cannot be turned on that way
#[tokio::test]
async fn a_tool_written_false_is_a_refusal() {
    let mine = former().replace(
        "\n  skill: true",
        "\n  skill: true\n  workflow_start: false",
    );
    let host = host(&mine).await;
    let update = update_of(&host, "coordinator").await.expect("an update");
    assert!(!tools(&update).contains(&"workflow_start".to_owned()));
    let take = json!({"revision": update["revision"], "take": true, "tools": ["workflow_start"]});
    assert_eq!(answer(&host, take).await, StatusCode::CONFLICT);
    assert_eq!(file(&host), mine);
}

// Given a damaged record
// When the updates are read
// Then they are offered once, said possibly removed, and the damaged file is kept aside
#[tokio::test]
async fn a_damaged_record_is_kept_aside_and_offers_again() {
    let host = upgraded().await;
    let record = host.dirs.config_dir.join("persona-defaults.json");
    std::fs::write(&record, "{broken").unwrap();
    let update = update_of(&host, "coordinator").await.expect("an update");
    assert_eq!(update["maybe_removed"], true);
    assert_eq!(
        std::fs::read_to_string(host.dirs.config_dir.join("persona-defaults.json.damaged"))
            .unwrap(),
        "{broken"
    );
    let decline = json!({"revision": update["revision"], "take": false, "tools": tools(&update)});
    assert_eq!(answer(&host, decline).await, StatusCode::OK);
    let host = host.restart().await;
    let left = update_of(&host, "coordinator").await.expect("the role");
    assert_eq!(tools(&left), Vec::<String>::new());
}
