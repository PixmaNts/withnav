//! Work entrusted to an outside agent, through the Coordinator's tool and the owner's routes,
//! with the scripted agent of `fixtures/acp_agent.py`.

use super::*;

#[path = "agent_asks.rs"]
mod asks;

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp_agent.py");
const DEFINITION: &str = "/api/v1/personas/coordinator/definition";

fn declare(host: &Host, folder: &std::path::Path, scenario: &str, enabled: bool) {
    let file = json!({"agents": [{
        "id": "helper", "name": "Helper", "command": ["python3", FAKE, scenario],
        "folder": folder, "enabled": enabled,
    }]});
    std::fs::write(
        host.dirs.config_dir.join("acp-agents.json"),
        file.to_string(),
    )
    .unwrap();
}

fn call() -> (&'static str, &'static str, Value) {
    let args = json!({"agent": "helper", "goal": "Range the shelf", "title": "Shelf"});
    ("c1", "agent_delegate", args)
}

/// A host whose Coordinator holds the agent `helper`, playing `scenario` in the given folder.
async fn agent_host(scenario: &str) -> (Host, tempfile::TempDir) {
    agent_host_calling(scenario, vec![call()]).await
}

async fn agent_host_calling(
    scenario: &str,
    calls: Vec<(&'static str, &'static str, Value)>,
) -> (Host, tempfile::TempDir) {
    let provider = model_calling_together(calls).await;
    let base = provider.uri();
    let host = Host::serving(
        provider,
        &base,
        &[Persona::Coordinator, Persona::Budget],
        None,
        None,
        false,
    )
    .await;
    let folder = tempfile::tempdir().unwrap();
    declare(&host, folder.path(), scenario, true);
    let response = grant(&host, json!(["helper"])).await;
    assert_eq!(response.status(), StatusCode::OK);
    // `serving` hands the services the roster they started with; a restart reads the live one.
    let host = host.restart(&[Persona::Coordinator, Persona::Budget]).await;
    host.allow_tools(Persona::Coordinator, &["agent_delegate"]);
    (host, folder)
}

async fn grant(host: &Host, agents: Value) -> Response {
    let view = json_body(host.read(DEFINITION).await).await;
    let mut edit = definition_edit(&view, false);
    edit["agents"] = agents;
    host.owner("PUT", DEFINITION, edit).await
}

async fn entrust(host: &Host) -> Value {
    let id = host.create_for("coordinator").await;
    single_result(&host.turn("coordinator", &id, "Fais ranger l'étagère").await)
}

/// The id of the task a successful call made.
fn task_of(result: &Value) -> String {
    let output = result["output"].as_str().unwrap();
    let body: Value = serde_json::from_str(output).expect(output);
    body["task_id"].as_str().unwrap().to_owned()
}

async fn ended(host: &Host, id: &str) -> Value {
    for _ in 0..400 {
        let task = host.task_detail(id).await;
        if task["state"] != "running" {
            return task;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the task never ended: {}", host.task_detail(id).await);
}

async fn running_saying_working(host: &Host, folder: &std::path::Path) {
    // The prompt has reached the agent once it is in its log.
    for _ in 0..400 {
        let log = std::fs::read_to_string(folder.join("received.jsonl")).unwrap_or_default();
        if log.contains("session/prompt") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "the agent never got the prompt: {}",
        host.tool_messages().await.join("\n")
    );
}

async fn stop(host: &Host, id: &str) -> Response {
    let task = host.task_detail(id).await;
    assert_eq!(task["stoppable"], true, "{task}");
    let revision = format!("\"{}\"", task["revision"]);
    host.send(
        "POST",
        &format!("/api/v1/tasks/{id}/stop"),
        "",
        &[
            ("cookie", &host.cookie),
            ("x-assistant-request", "1"),
            ("origin", ORIGIN),
            ("if-match", &revision),
        ],
    )
    .await
}

fn text(value: &Value) -> String {
    value.to_string()
}

// Given an agent granted to the Coordinator
// When he entrusts a work
// Then the call returns a task id at once, the agent got the goal and the owner's words, and the
//   task ends done with the answer, the tools, the mode and the version
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entrusted_work_ends_done_with_answer_tools_and_mode() {
    let (host, folder) = agent_host("bypass").await;
    let result = entrust(&host).await;
    let id = task_of(&result);
    let task = ended(&host, &id).await;
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["title"], "Shelf");
    assert_eq!(task["assignee"]["id"], "coordinator");
    assert_eq!(task["result"]["answer"], "Hello world", "{task}");
    assert_eq!(task["result"]["tools"][0]["title"], "read a.txt");
    assert_eq!(task["agent"]["name"], "Helper");
    assert_eq!(task["agent"]["mode"], "bypassPermissions", "{task}");
    assert_eq!(task["agent"]["version"], "1.2");
    assert_eq!(task["provenance"], "external");
    let log = std::fs::read_to_string(folder.path().join("received.jsonl")).unwrap();
    let prompt = log
        .lines()
        .find(|line| line.contains("session/prompt"))
        .unwrap();
    assert!(prompt.contains("Range the shelf"), "{prompt}");
    assert!(prompt.contains("owner's own words"), "{prompt}");
    assert!(prompt.contains("Fais ranger"), "{prompt}");
    host.personas.close().await;
}

// Given an agent granted and then withdrawn, removed or disabled, or a persona that may not hold one
// When the Coordinator calls, or the owner grants
// Then nothing is started and the reason is said
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_right_or_agent_starts_nothing() {
    let (host, folder) = agent_host("bypass").await;
    // The tool is in the session's ceiling and refused at the call, read live.
    for change in ["withdrawn", "removed", "disabled"] {
        match change {
            "withdrawn" => assert_eq!(grant(&host, json!([])).await.status(), StatusCode::OK),
            "removed" => {
                assert_eq!(
                    grant(&host, json!(["helper"])).await.status(),
                    StatusCode::OK
                );
                std::fs::remove_file(host.dirs.config_dir.join("acp-agents.json")).unwrap();
            }
            _ => declare(&host, folder.path(), "bypass", false),
        }
        let result = entrust(&host).await;
        assert_eq!(result["status"], "error", "{change}: {result}");
        assert!(!text(&result).contains("task_id"), "{change}: {result}");
    }
    let board = json_body(host.read("/api/v1/tasks?category=agent").await).await;
    assert_eq!(board["items"].as_array().unwrap().len(), 0, "{board}");

    // Another persona may not be granted one, and an unknown id is refused.
    declare(&host, folder.path(), "bypass", true);
    let path = "/api/v1/personas/budget/definition";
    let view = json_body(host.read(path).await).await;
    let mut edit = definition_edit(&view, false);
    edit["agents"] = json!(["helper"]);
    let response = host.owner("PUT", path, edit).await;
    assert_ne!(response.status(), StatusCode::OK);
    let body = text(&json_body(response).await);
    assert!(body.contains("Coordinator only"), "{body}");
    let response = grant(&host, json!(["helper", "nobody"])).await;
    assert_ne!(response.status(), StatusCode::OK);
    host.personas.close().await;
}

// Given a work under way
// When the Coordinator calls again, and twice at once
// Then each further call is refused busy, naming the running task
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_work_at_a_time_per_agent() {
    let (host, folder) = agent_host_calling(
        "gate",
        vec![call(), {
            let mut second = call();
            second.0 = "c2";
            second
        }],
    )
    .await;
    let id = host.create_for("coordinator").await;
    let frames = host.turn("coordinator", &id, "Fais ranger").await;
    let results = payloads(&frames, "tool.post_call");
    assert_eq!(results.len(), 2, "{results:?}");
    let all: Vec<String> = results.iter().map(|r| text(r)).collect();
    let started: Vec<_> = all.iter().filter(|r| !r.contains("is busy")).collect();
    assert_eq!(started.len(), 1, "{all:?}");
    let task = task_of(&serde_json::from_str(started[0]).unwrap());
    let busy = all.iter().find(|r| r.contains("is busy")).unwrap();
    assert!(busy.contains(&task), "{busy}");
    let board = json_body(host.read("/api/v1/tasks?category=agent").await).await;
    assert_eq!(board["items"].as_array().unwrap().len(), 1, "{board}");

    // The conversation that asked is closed: the work goes on.
    host.service()
        .close_session(id.parse().unwrap())
        .await
        .unwrap();
    std::fs::write(folder.path().join("go"), "").unwrap();
    let done = ended(&host, &task).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["result"]["answer"], "working finished", "{done}");
    host.personas.close().await;
}

// Given agents that refuse, lose the link, ask a permission, or outlast the deadline
// When each runs
// Then each task says how it ended
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_end_is_written_on_the_task() {
    for (scenario, state, says, may_go_on) in [
        ("refusal", "failure", "a refusé", false),
        ("dies-after", "failure", "Résultat inconnu", true),
        ("stop-cancelled", "failure", "Délai", false),
        ("cancel-ignored", "failure", "Délai", true),
        ("permission", "done", "délai", false),
    ] {
        let (host, _folder) = agent_host(scenario).await;
        host.personas
            .set_agent_limits(Duration::from_secs(1), Duration::from_secs(60));
        host.personas
            .set_agent_ask_limit(Duration::from_millis(100));
        let id = task_of(&entrust(&host).await);
        let task = ended(&host, &id).await;
        assert_eq!(task["state"], state, "{scenario}: {task}");
        assert!(text(&task["result"]).contains(says), "{scenario}: {task}");
        assert_eq!(
            text(&task["result"]).contains("peut continuer"),
            may_go_on,
            "{scenario}: {task}"
        );
        if scenario == "permission" {
            // The refusal offered is what the agent got.
            assert!(task["result"]["answer"] == "r", "{task}");
        }
        host.personas.close().await;
    }
}

// Given running works whose agents do and do not confirm a cancel
// When the owner stops them
// Then each ends cancelled, the unconfirmed one saying the work may go on
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_stops_a_work() {
    for (scenario, may_go_on) in [("stop-cancelled", false), ("cancel-ignored", true)] {
        let (host, folder) = agent_host(scenario).await;
        let id = task_of(&entrust(&host).await);
        running_saying_working(&host, folder.path()).await;
        assert_eq!(stop(&host, &id).await.status(), StatusCode::ACCEPTED);
        let task = ended(&host, &id).await;
        assert_eq!(task["state"], "cancelled", "{scenario}: {task}");
        assert_eq!(
            text(&task["result"]).contains("peut continuer"),
            may_go_on,
            "{scenario}: {task}"
        );
        host.personas.close().await;
    }
}

// Given a work under way
// When Bosco stops
// Then the task is a failure saying the result is unknown, and nothing new starts
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_bosco_ends_the_agent_and_says_unknown() {
    let (host, folder) = agent_host("gate").await;
    let id = task_of(&entrust(&host).await);
    running_saying_working(&host, folder.path()).await;
    host.personas.stop_agent_works().await;
    let task = host.task_detail(&id).await;
    assert_eq!(task["state"], "failure", "{task}");
    assert!(text(&task["result"]).contains("Résultat inconnu"), "{task}");
    let result = entrust(&host).await;
    assert!(text(&result).contains("stopping"), "{result}");
    host.personas.close().await;
}

// Given a work a stopped host left running, then the failed task it became
// When Bosco starts again and the owner relaunches or reopens it
// Then it is failed with an unknown result and nothing takes it again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_work_is_never_started_again() {
    let (host, folder) = agent_host("gate").await;
    let id = task_of(&entrust(&host).await);
    running_saying_working(&host, folder.path()).await;
    // What the next start does before it serves.
    assert_eq!(host.engine.fail_interrupted_delegations().await.unwrap(), 1);
    let task = host.task_detail(&id).await;
    assert_eq!(task["state"], "failure", "{task}");
    assert!(text(&task["result"]).contains("Résultat inconnu"), "{task}");
    let revision = format!("\"{}\"", task["revision"]);
    let headers = [
        ("cookie", host.cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
        ("if-match", revision.as_str()),
    ];
    let response = host
        .send(
            "POST",
            &format!("/api/v1/tasks/{id}/relaunch"),
            "",
            &headers,
        )
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = text(&json_body(response).await);
    assert!(body.contains("redemandez-le"), "{body}");

    // A task to do with an agent's mark, which nothing should leave behind: still never taken.
    let todo = host.new_task("To do", "", "persona:coordinator").await;
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
    db.execute(
        "INSERT INTO task_agent(task_id,agent_id,agent_name,mode_wanted)
         VALUES (?1,'helper','Helper','bypass')",
        [&todo],
    )
    .unwrap();
    drop(db);
    host.set_auto_tasks("coordinator", true).await;
    assert!(!host.state.start_auto_task().await);
    assert_eq!(host.task_detail(&todo).await["state"], "todo");
    host.personas.close().await;
}

// Given a work whose lease is shorter than the work
// When the board's sweep runs while it lives
// Then the renewed lock keeps it running and it ends done
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_work_outlives_its_lease() {
    let (host, folder) = agent_host("gate").await;
    host.personas
        .set_agent_limits(Duration::from_secs(60), Duration::from_millis(500));
    let id = task_of(&entrust(&host).await);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        host.engine
            .fail_expired_delegations(Duration::from_millis(100))
            .await
            .unwrap(),
        0
    );
    std::fs::write(folder.path().join("go"), "").unwrap();
    assert_eq!(ended(&host, &id).await["state"], "done");
    host.personas.close().await;
}

// Given the owner's « N’utiliser que ce modèle » on the Coordinator
// When he asks
// Then nothing is entrusted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_this_model_keeps_the_work_here() {
    let (host, _folder) = agent_host("bypass").await;
    let view = json_body(host.read(DEFINITION).await).await;
    let mut edit = definition_edit(&view, false);
    edit["only_model"] = json!(true);
    assert_eq!(
        host.owner("PUT", DEFINITION, edit).await.status(),
        StatusCode::OK
    );
    let result = entrust(&host).await;
    assert!(text(&result).contains("its own model"), "{result}");
    host.personas.close().await;
}

// Given the Coordinator drafting its own definition
// When it names a declared agent
// Then the draft shows the right and nothing is saved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persona_draft_can_name_an_agent() {
    let args = json!({"persona": "coordinator", "agents": ["helper"]});
    let (host, _folder) = agent_host_calling("bypass", vec![("c1", "persona_draft", args)]).await;
    assert_eq!(grant(&host, json!([])).await.status(), StatusCode::OK);
    host.allow_tools(Persona::Coordinator, &["persona_draft"]);
    let id = host.create_for("coordinator").await;
    let frames = host.turn("coordinator", &id, "Accorde-toi helper").await;
    let results = payloads(&frames, "tool.post_call");
    let draft = text(results[0]);
    assert!(
        draft.contains("add_agents") && draft.contains("helper"),
        "{draft}"
    );
    let view = json_body(host.read(DEFINITION).await).await;
    assert_eq!(view["agents"], json!([]), "{view}");
    assert_eq!(view["declared_agents"][0]["name"], "Helper");
    host.personas.close().await;
}

// Given the Coordinator holding an enabled outside agent and granted agent_delegate
// When the owner turns the agent off in Admin without restarting, then restarts the host, and
//   the Coordinator's model is asked in each state
// Then agent_delegate is no longer offered to the model once the agent is off, live and after
//   the restart
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disabled_agent_is_no_longer_offered_to_its_persona() {
    let (host, _folder) = agent_host("bypass").await;
    let id = host.create_for("coordinator").await;
    let _ = host.turn("coordinator", &id, "Bonjour").await;
    let before = host.provider.received_requests().await.unwrap();
    let first: Value = serde_json::from_slice(&before.last().unwrap().body).unwrap();
    assert!(
        support::offered(&first).contains(&"agent_delegate".to_owned()),
        "{:?}",
        support::offered(&first)
    );
    let listed = json_body(host.read("/api/v1/admin/acp-agents").await).await;
    let toggled = host
        .owner(
            "PATCH",
            "/api/v1/admin/acp-agents/helper",
            json!({"revision": listed["revision"], "enabled": false}),
        )
        .await;
    assert_eq!(toggled.status(), StatusCode::OK);
    let id = host.create_for("coordinator").await;
    let _ = host.turn("coordinator", &id, "Bonjour").await;
    let after = host.provider.received_requests().await.unwrap();
    let second: Value = serde_json::from_slice(&after.last().unwrap().body).unwrap();
    assert!(
        !support::offered(&second).contains(&"agent_delegate".to_owned()),
        "{:?}",
        support::offered(&second)
    );
    let host = host.restart(&[Persona::Coordinator, Persona::Budget]).await;
    let id = host.create_for("coordinator").await;
    let _ = host.turn("coordinator", &id, "Bonjour").await;
    let after_restart = host.provider.received_requests().await.unwrap();
    let third: Value = serde_json::from_slice(&after_restart.last().unwrap().body).unwrap();
    assert!(
        !support::offered(&third).contains(&"agent_delegate".to_owned()),
        "{:?}",
        support::offered(&third)
    );
    host.personas.close().await;
}

// Given a task of the Coordinator's own, started by the owner: a turn nobody attends
// When its model calls agent_delegate
// Then nothing is entrusted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_turn_entrusts_nothing() {
    let (host, _folder) = agent_host("bypass").await;
    let id = host.new_task("Own task", "", "persona:coordinator").await;
    let task = host.task_detail(&id).await;
    let revision = format!("\"{}\"", task["revision"]);
    let headers = [
        ("cookie", host.cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
        ("if-match", revision.as_str()),
    ];
    let response = host
        .send("POST", &format!("/api/v1/tasks/{id}/start"), "", &headers)
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    ended(&host, &id).await;
    let asked = host.tool_messages().await.join("\n");
    assert!(
        asked.contains("agent_delegate") && !asked.contains("task_id"),
        "{asked}"
    );
    let board = json_body(host.read("/api/v1/tasks?category=agent").await).await;
    assert_eq!(board["items"].as_array().unwrap().len(), 0, "{board}");
    host.personas.close().await;
}

// Given an agent whose answer is longer than what is kept
// When its work ends
// Then the end of the answer is kept and the task says its beginning is cut
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_answer_keeps_its_end() {
    let (host, _folder) = agent_host("long").await;
    let task = ended(&host, &task_of(&entrust(&host).await)).await;
    let answer = task["result"]["answer"].as_str().unwrap();
    assert!(answer.ends_with("RAPPORT FINAL"), "{}", &answer[..80]);
    assert!(!answer.contains("NARRATION"));
    assert!(
        text(&task["result"]["notes"]).contains("début"),
        "{}",
        task["result"]["notes"]
    );
    host.personas.close().await;
}

// Given an agent that ends its turn as cancelled though nobody asked
// When its work ends
// Then the task is a failure saying the agent interrupted it, with what was refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_cancelling_by_itself_is_not_the_owners_stop() {
    let (host, _folder) = agent_host("gives-up").await;
    host.personas
        .set_agent_ask_limit(Duration::from_millis(100));
    let task = ended(&host, &task_of(&entrust(&host).await)).await;
    assert_eq!(task["state"], "failure", "{task}");
    let result = text(&task["result"]);
    assert!(
        result.contains("L’agent a interrompu le travail"),
        "{result}"
    );
    assert!(
        result.contains(r#""allowed":false"#) && !result.contains("Arrêté"),
        "{result}"
    );
    host.personas.close().await;
}

// Given a live run whose lock has expired, as after the machine slept
// When the board's sweep passes, then the run finishes
// Then the agent stays busy until then and the answer is kept
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sweep_leaves_a_live_run_whose_lock_expired() {
    let (host, folder) = agent_host("gate").await;
    let id = task_of(&entrust(&host).await);
    running_saying_working(&host, folder.path()).await;
    // Past the first renewal; the next one is half a minute away.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
    db.execute("UPDATE task SET lock_expiry=1 WHERE id=?1", [&id])
        .unwrap();
    drop(db);
    let sweep = host.start_auto_tasks();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(host.task_detail(&id).await["state"], "running");
    let second = entrust(&host).await;
    assert!(text(&second).contains("is busy"), "{second}");
    std::fs::write(folder.path().join("go"), "").unwrap();
    let task = ended(&host, &id).await;
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["result"]["answer"], "working finished", "{task}");
    sweep.abort();
    host.personas.close().await;
}

// Given the Coordinator granted `helper`
// When it reads the personas and drafts another list of agents
// Then it sees what it holds, and the draft names what is added and what is removed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_draft_names_the_agents_it_removes() {
    let args = json!({"persona": "coordinator", "agents": ["other"]});
    let calls = vec![
        ("c1", "personas_list", json!({})),
        ("c2", "persona_draft", args),
    ];
    let (host, folder) = agent_host_calling("bypass", calls).await;
    let agent =
        |id: &str| json!({"id": id, "name": id, "command": ["true"], "folder": folder.path()});
    std::fs::write(
        host.dirs.config_dir.join("acp-agents.json"),
        json!({"agents": [agent("helper"), agent("other")]}).to_string(),
    )
    .unwrap();
    host.allow_tools(Persona::Coordinator, &["persona_draft"]);
    let id = host.create_for("coordinator").await;
    let frames = host.turn("coordinator", &id, "Accorde-toi other").await;
    let results = payloads(&frames, "tool.post_call");
    let of = |call: &str| -> Value {
        let result = results.iter().find(|r| r["tool_call_id"] == call).unwrap();
        serde_json::from_str(result["output"].as_str().unwrap())
            .unwrap_or_else(|_| panic!("{}", text(result)))
    };
    let listed = of("c1");
    let coordinator = listed["personas"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "coordinator")
        .unwrap();
    assert_eq!(
        coordinator["grants"]["agents"],
        json!(["helper"]),
        "{coordinator}"
    );
    let changes = &of("c2")["draft"]["changes"];
    assert_eq!(changes["add_agents"], json!(["other"]), "{changes}");
    assert_eq!(changes["remove_agents"], json!(["helper"]), "{changes}");
    host.personas.close().await;
}

// Given an agent ticked on the Coordinator
// When the owner reads who reads what, with and without « N’utiliser que ce modèle »
// Then the agent is named as a reader, or as what is not done
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_reads_names_the_ticked_agent() {
    let (host, _folder) = agent_host("bypass").await;
    let view = json_body(host.read(DEFINITION).await).await;
    let lines = text(&view["readers"]["lines"]);
    assert!(lines.contains("Agent « Helper »"), "{lines}");
    let mut edit = definition_edit(&view, false);
    edit["only_model"] = json!(true);
    assert_eq!(
        host.owner("PUT", DEFINITION, edit).await.status(),
        StatusCode::OK
    );
    let view = json_body(host.read(DEFINITION).await).await;
    assert!(!text(&view["readers"]["lines"]).contains("Helper"));
    let not_run = text(&view["readers"]["not_run"]);
    assert!(not_run.contains("Helper"), "{not_run}");
    host.personas.close().await;
}

// Given no rule of the owner's about agent_delegate and no « Décision » model
// When the Coordinator calls it
// Then the card is asked and nothing starts before the owner answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_starts_before_the_card_is_answered() {
    let provider = model_calling_together(vec![call()]).await;
    let base = provider.uri();
    let host = Host::serving(provider, &base, &[Persona::Coordinator], None, None, false).await;
    let folder = tempfile::tempdir().unwrap();
    declare(&host, folder.path(), "bypass", true);
    assert_eq!(
        grant(&host, json!(["helper"])).await.status(),
        StatusCode::OK
    );
    let host = host.restart(&[Persona::Coordinator]).await;
    let id = host.create_for("coordinator").await;
    assert_eq!(host.say(&id, "Fais ranger").await.status(), StatusCode::OK);
    let frames = host
        .frames(&id, None, |f| f.kind() == Some("permission.requested"))
        .await;
    let asked = payloads(&frames, "permission.requested");
    assert_eq!(asked.len(), 1, "{frames:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let board = json_body(host.read("/api/v1/tasks?category=agent").await).await;
    assert_eq!(board["items"].as_array().unwrap().len(), 0, "{board}");
    assert!(!folder.path().join("received.jsonl").exists());
    host.personas.close().await;
}
