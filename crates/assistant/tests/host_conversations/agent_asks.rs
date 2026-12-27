//! An agent's permission questions, answered by the owner on the page.

use super::*;

const QUESTIONS: &str = "/api/v1/questions";

fn command(text: &str) -> Value {
    json!({"toolCallId": format!("t-{text}"), "title": format!("Run {text}"), "kind": "execute",
           "rawInput": {"command": text}})
}

fn question(text: &str) -> Value {
    json!({"toolCall": command(text)})
}

fn option(id: &str, kind: &str) -> Value {
    json!({"optionId": id, "name": id, "kind": kind})
}

/// A host whose agent asks `questions` once the work is entrusted, and the task's id.
async fn asking(scenario: &str, questions: Value) -> (Host, tempfile::TempDir, String) {
    let (host, folder) = agent_host(scenario).await;
    std::fs::write(folder.path().join("ask.json"), questions.to_string()).unwrap();
    let id = task_of(&entrust(&host).await);
    (host, folder, id)
}

async fn read(host: &Host, path: &str) -> Value {
    let response = host.read(path).await;
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await
}

/// The list's questions of agents, then each as its own task shows it, and the answers.
async fn listed(host: &Host) -> Value {
    let summary = read(host, QUESTIONS).await;
    let mut tasks: Vec<String> = Vec::new();
    for question in summary["items"].as_array().unwrap() {
        assert_eq!(question["kind"], "agent", "{summary}");
        tasks.push(question["detail"]["task_id"].as_str().unwrap().to_owned());
    }
    let board = read(host, "/api/v1/tasks?category=agent").await;
    for task in board["items"].as_array().unwrap() {
        tasks.push(task["id"].as_str().unwrap().to_owned());
    }
    tasks.sort();
    tasks.dedup();
    let (mut asks, mut decided) = (Vec::new(), Vec::new());
    for task in tasks {
        let of = read(host, &format!("{QUESTIONS}?task={task}")).await;
        let items = of["items"].as_array().unwrap();
        asks.extend(items.iter().map(|question| question["detail"].clone()));
        decided.extend(of["decided"].as_array().cloned().unwrap_or_default());
    }
    json!({"asks": asks, "decided": decided})
}

/// The `count` questions waiting.
async fn waiting(host: &Host, count: usize) -> Vec<Value> {
    for _ in 0..400 {
        let asks = listed(host).await["asks"].as_array().unwrap().clone();
        if asks.len() == count {
            return asks;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never {count} questions: {}", listed(host).await);
}

fn of_question(ask: &Value) -> String {
    format!("{QUESTIONS}/agent:{}", ask["id"].as_str().unwrap())
}

async fn answer(host: &Host, ask: &Value, allow: bool) -> (StatusCode, Value) {
    reply(host, ask, if allow { "allow" } else { "refuse" }).await
}

async fn reply(host: &Host, ask: &Value, reply: &str) -> (StatusCode, Value) {
    let path = of_question(ask);
    let body = json!({"reply": reply});
    let response = host.owner("POST", &path, body).await;
    let status = response.status();
    (status, json_body(response).await)
}

fn shown(ask: &Value, label: &str) -> String {
    let part = ask["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["label"] == label);
    part.and_then(|part| part["text"].as_str())
        .unwrap_or_else(|| panic!("no {label}: {ask}"))
        .to_owned()
}

fn said(task: &Value) -> &str {
    task["result"]["answer"].as_str().unwrap_or_default().trim()
}

fn decided(task: &Value) -> Vec<(String, bool, String)> {
    task["result"]["permissions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            (
                d["what"].as_str().unwrap().to_owned(),
                d["allowed"].as_bool().unwrap(),
                d["by"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn row(what: &str, allowed: bool, by: &str) -> (String, bool, String) {
    (what.into(), allowed, by.into())
}

// Given a question of the agent
// When the owner allows, refuses or ignores it on the page
// Then the agent gets that option alone, the task keeps who decided, and a second answer is a
//   conflict that grants nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_allows_once_or_refuses() {
    for (given, got, expected, by) in [
        ("allow", "q1=a", true, "vous"),
        ("refuse", "q1=r", false, "vous"),
        ("ignore", "q1=r", false, "ignorée"),
    ] {
        let (host, _folder, id) = asking("ask", json!([question("ls /srv")])).await;
        let ask = waiting(&host, 1).await.remove(0);
        assert_eq!(shown(&ask, "Nature"), "commande");
        assert_eq!(ask["task_id"], id);
        assert_eq!(ask["agent"], "Helper");
        assert_eq!(ask["can_allow"], true, "{ask}");
        assert_eq!(shown(&ask, "Commande"), "ls /srv");
        assert!(ask["expires_at"].as_str().is_some(), "{ask}");
        let (status, body) = reply(&host, &ask, given).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let task = ended(&host, &id).await;
        assert_eq!(said(&task), got, "{task}");
        assert_eq!(decided(&task), [row("ls /srv", expected, by)]);
        assert_eq!(listed(&host).await["asks"], json!([]));
        let (status, body) = answer(&host, &ask, !expected).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "question_gone", "{body}");
        host.personas.close().await;
    }
}

// Given an answer of an unknown id, of another task, or ill formed, and no browser proof
// When it is sent
// Then nothing is granted and the question still waits
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_answer_grants_nothing() {
    let (host, _folder, _) = asking("ask", json!([question("ls")])).await;
    let ask = waiting(&host, 1).await.remove(0);
    let path = of_question(&ask);
    for (path, body, expected) in [
        (
            format!("{QUESTIONS}/agent:nothing"),
            json!({"reply": "allow"}),
            StatusCode::CONFLICT,
        ),
        (
            path.clone(),
            json!({"reply": "allow", "always": true}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (path.clone(), json!({}), StatusCode::BAD_REQUEST),
        (
            path.clone(),
            json!({"reply": "yes"}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let response = host.owner("POST", &path, body.clone()).await;
        assert_eq!(response.status(), expected, "{path} {body}");
    }
    let body = json!({"reply": "allow"}).to_string();
    for headers in [
        vec![("cookie", host.cookie.as_str()), ("origin", ORIGIN)],
        vec![
            ("cookie", host.cookie.as_str()),
            ("x-assistant-request", "1"),
        ],
    ] {
        let response = host.send("POST", &path, &body, &headers).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    waiting(&host, 1).await;
    host.personas.close().await;
}

// Given a question without a single `allow_once`, or one not shown whole
// When the owner tries to allow it
// Then only a refusal is offered and taken, with the reason
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_single_allow_once_or_the_whole_call_only_refusal_is_offered() {
    let reject = option("r", "reject_once");
    for (questions, got) in [
        (
            json!([{"toolCall": command("ls"), "options": [option("A", "allow_always"), reject]}]),
            "q1=r",
        ),
        (
            json!([{"toolCall": command("ls"), "options":
                [option("a", "allow_once"), option("b", "allow_once"), reject]}]),
            "q1=r",
        ),
        (
            json!([{"toolCall": command("ls"), "options":
                [option("a", "allow_once"), option("a", "allow_always"), reject]}]),
            "q1=r",
        ),
        (
            json!([{"toolCall": command("ls"), "options": []}]),
            "q1=cancelled",
        ),
        (json!([{"toolCall": {"toolCallId": "unseen"}}]), "q1=r"),
    ] {
        let (host, _folder, id) = asking("ask", questions.clone()).await;
        let ask = waiting(&host, 1).await.remove(0);
        assert_eq!(ask["can_allow"], false, "{questions}: {ask}");
        assert!(ask["why_not"].as_str().is_some(), "{ask}");
        let (status, body) = answer(&host, &ask, true).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "allow_refused");
        let (status, body) = answer(&host, &ask, false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(said(&ended(&host, &id).await), got, "{questions}");
        host.personas.close().await;
    }
}

// Given two questions waiting at once
// When they are answered the last first
// Then each gets its own answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_questions_are_answered_each_for_itself() {
    let (host, _folder, id) = asking("ask", json!([question("one"), question("two")])).await;
    let asks = waiting(&host, 2).await;
    let of = |name: &str| {
        let found = asks.iter().find(|a| shown(a, "Commande") == name);
        found.unwrap().clone()
    };
    assert_ne!(of("one")["id"], of("two")["id"]);
    answer(&host, &of("two"), true).await;
    let left = waiting(&host, 1).await;
    assert_eq!(left[0]["id"], of("one")["id"]);
    let live = listed(&host).await["decided"].clone();
    assert_eq!(live[0]["what"], "two", "{live}");
    assert_eq!(live[0]["task_id"], id);
    answer(&host, &of("one"), false).await;
    let task = ended(&host, &id).await;
    assert_eq!(said(&task), "q2=a q1=r", "{task}");
    assert_eq!(
        decided(&task),
        [row("two", true, "vous"), row("one", false, "vous")]
    );
    host.personas.close().await;
}

// Given more questions than a run may hold
// When the agent asks
// Then the ones beyond are refused at once and the task says so
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn questions_beyond_the_bound_are_refused_and_told() {
    let many: Vec<Value> = (0..10).map(|n| question(&format!("c{n}"))).collect();
    let (host, _folder, id) = asking("ask", json!(many)).await;
    let asks = waiting(&host, 8).await;
    for ask in &asks {
        answer(&host, ask, false).await;
    }
    let task = ended(&host, &id).await;
    let over = decided(&task);
    assert_eq!(over.iter().filter(|d| d.2 == "limite").count(), 2, "{task}");
    host.personas.close().await;
}

// Given an agent that waits longer than its whole working time, then one never answered
// When the owner answers late, or not at all
// Then the wait costs no working time, the deadline refuses, and a late answer grants nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wait_is_no_working_time_and_the_deadline_refuses() {
    let (host, folder) = agent_host("ask").await;
    host.personas
        .set_agent_limits(Duration::from_secs(1), Duration::from_secs(60));
    std::fs::write(
        folder.path().join("ask.json"),
        json!([question("ls")]).to_string(),
    )
    .unwrap();
    let id = task_of(&entrust(&host).await);
    let ask = waiting(&host, 1).await.remove(0);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    answer(&host, &ask, true).await;
    let task = ended(&host, &id).await;
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(said(&task), "q1=a");

    // Long enough for a slow machine to see the question before it expires.
    host.personas.set_agent_ask_limit(Duration::from_secs(2));
    let id = task_of(&entrust(&host).await);
    let expired = waiting(&host, 1).await.remove(0);
    let task = ended(&host, &id).await;
    assert_eq!(said(&task), "q1=r", "{task}");
    assert_eq!(decided(&task), [row("ls", false, "délai")]);
    let (status, body) = answer(&host, &expired, true).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "question_gone", "{body}");
    host.personas.close().await;
}

// Given a question the agent withdraws, or a work stopped, cut or lost to a restart while it waits
// When the owner then answers
// Then the question is gone, the answer grants nothing and the task says it was withdrawn
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_goes_with_its_run() {
    for way in ["withdrawn", "stopped", "cut", "restart"] {
        let scenario = if way == "cut" {
            "ask-dies"
        } else {
            "ask-withdraw"
        };
        let (host, folder, id) = asking(scenario, json!([question("ls")])).await;
        let ask = waiting(&host, 1).await.remove(0);
        let host = match way {
            "withdrawn" => {
                std::fs::write(folder.path().join("go"), "").unwrap();
                waiting(&host, 0).await;
                let (status, body) = answer(&host, &ask, true).await;
                assert_eq!(status, StatusCode::CONFLICT, "{body}");
                std::fs::write(folder.path().join("end"), "").unwrap();
                host
            }
            "stopped" => {
                assert_eq!(stop(&host, &id).await.status(), StatusCode::ACCEPTED);
                host
            }
            "cut" => {
                std::fs::write(folder.path().join("go"), "").unwrap();
                host
            }
            // As `bosco serve` stops, then starts again.
            _ => {
                host.personas.stop_agent_works().await;
                host.restart(&[Persona::Coordinator, Persona::Budget]).await
            }
        };
        let task = ended(&host, &id).await;
        assert_eq!(
            decided(&task),
            [row("ls", false, "retirée")],
            "{way}: {task}"
        );
        assert_eq!(listed(&host).await["asks"], json!([]), "{way}");
        let (status, body) = answer(&host, &ask, true).await;
        assert_eq!(status, StatusCode::CONFLICT, "{way}: {body}");
        host.personas.close().await;
    }
}

// Given a declared secret inside the call, in its title, input and diff
// When the question is shown, listed and kept
// Then it is masked everywhere, and hidden characters are written out
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secrets_are_masked_and_hidden_characters_written_out() {
    let (host, folder) = agent_host("ask").await;
    let file = json!({"agents": [{
        "id": "helper", "name": "Helper", "command": ["python3", FAKE, "ask"],
        "folder": folder.path(), "env": {"TOKEN": "{env:HOME}"},
    }]});
    std::fs::write(
        host.dirs.config_dir.join("acp-agents.json"),
        file.to_string(),
    )
    .unwrap();
    let home = std::env::var("HOME").unwrap();
    let call = json!({"toolCallId": "t", "title": format!("Edit {home}\u{202e}"), "kind": "edit",
        "rawInput": {"command": format!("cat {home}/a"), "cwd": home},
        "content": [{"type": "diff", "path": format!("{home}/a"), "oldText": "x", "newText": home}],
        "locations": [{"path": format!("{home}/a"), "line": 3}]});
    std::fs::write(
        folder.path().join("ask.json"),
        json!([{"toolCall": call}]).to_string(),
    )
    .unwrap();
    let id = task_of(&entrust(&host).await);
    let ask = waiting(&host, 1).await.remove(0);
    let whole = listed(&host).await.to_string();
    assert!(!whole.contains(&home), "{whole}");
    assert!(whole.contains("⟨U+202E⟩"), "{whole}");
    assert_eq!(shown(&ask, "Fichier"), "[redacted]/a");
    assert_eq!(shown(&ask, "Texte remplacé"), "x");
    assert_eq!(shown(&ask, "Nouveau texte"), "[redacted]");
    assert_eq!(shown(&ask, "Emplacements"), "[redacted]/a:3");
    assert!(shown(&ask, "Entrée").contains("cwd"), "{ask}");
    answer(&host, &ask, false).await;
    let task = ended(&host, &id).await;
    assert!(!task.to_string().contains(&home), "{task}");
    host.personas.close().await;
}

// Given an agent disabled and its right withdrawn while it works
// When it asks
// Then its question can still be answered and the work goes on
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disabled_agent_keeps_its_running_work_answerable() {
    let (host, folder, id) = asking("ask", json!([question("ls")])).await;
    declare(&host, folder.path(), "ask", false);
    assert_eq!(grant(&host, json!([])).await.status(), StatusCode::OK);
    let ask = waiting(&host, 1).await.remove(0);
    assert_eq!(answer(&host, &ask, true).await.0, StatusCode::OK);
    assert_eq!(said(&ended(&host, &id).await), "q1=a");
    host.personas.close().await;
}

/// Lets the agent send its next update, and waits until the client has had time to read it.
async fn step(folder: &std::path::Path, name: &str) {
    std::fs::write(folder.join(name), "").unwrap();
    let done = folder.join(format!("{name}d"));
    for _ in 0..400 {
        if done.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}

// Given a question waiting on `ls`
// When the agent renames the call, then changes what it runs, and the owner allows what he read
// Then the new title leaves it waiting, the change refuses it and nothing is allowed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_that_changes_under_its_question_is_refused() {
    let (host, folder, id) = asking("ask-changes", json!([question("ls")])).await;
    let ask = waiting(&host, 1).await.remove(0);
    step(folder.path(), "retitle").await;
    waiting(&host, 1).await;
    step(folder.path(), "change").await;
    let (status, body) = answer(&host, &ask, true).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let task = ended(&host, &id).await;
    assert_eq!(said(&task), "q1=r", "{task}");
    assert_eq!(decided(&task), [row("ls", false, "appel changé")]);
    host.personas.close().await;
}

// Given a question waiting on `ls`
// When the agent asks again under the same call id, for another command
// Then the first question is refused, and only the second can be allowed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_question_on_the_same_call_refuses_the_first() {
    let mut second = question("rm -rf /srv");
    second["toolCall"]["toolCallId"] = question("ls")["toolCall"]["toolCallId"].clone();
    let (host, _folder, id) = asking("ask", json!([question("ls"), second])).await;
    for _ in 0..200 {
        let asks = waiting(&host, 1).await;
        if shown(&asks[0], "Commande").contains("rm -rf") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let ask = waiting(&host, 1).await.remove(0);
    assert!(shown(&ask, "Commande").contains("rm -rf"), "{ask}");
    assert_eq!(answer(&host, &ask, true).await.0, StatusCode::OK);
    let task = ended(&host, &id).await;
    assert_eq!(said(&task), "q1=r q2=a", "{task}");
    host.personas.close().await;
}

// Given a question whose `allow_once` option has a name of its own, on a call with a secret
// When it is shown
// Then the name and the masking are told, and the secret is not
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_option_name_and_the_masking_are_told() {
    let options = json!([{"optionId": "a", "name": "allow all edits\u{202e}", "kind": "allow_once"},
        option("r", "reject_once")]);
    let secret =
        "curl -H 'Authorization: Bearer sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789'";
    let (host, _folder, id) = asking(
        "ask",
        json!([{"toolCall": command(secret), "options": options}]),
    )
    .await;
    let ask = waiting(&host, 1).await.remove(0);
    assert_eq!(ask["allow_name"], "allow all edits⟨U+202E⟩", "{ask}");
    assert_eq!(ask["masked"], true, "{ask}");
    assert!(!ask.to_string().contains("sk-ant-api03"), "{ask}");
    answer(&host, &ask, false).await;
    ended(&host, &id).await;
    host.personas.close().await;
}
