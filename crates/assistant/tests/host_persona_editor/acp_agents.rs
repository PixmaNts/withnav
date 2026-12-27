//! Outside agents: declared by the owner, tried only on his press, prepared by the Coordinator's
//! `acp_agent_propose`, which writes and starts nothing.

use super::*;

const AGENTS: &str = "/api/v1/admin/acp-agents";
const TEST: &str = "/api/v1/admin/acp-agents-test";
const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp_agent.py");

fn fake(scenario: &str) -> Value {
    json!(["python3", FAKE, scenario])
}

fn agent(host: &Host, scenario: &str) -> Value {
    json!({"id": "nav", "name": "nav ici", "command": fake(scenario),
           "folder": host._root.path()})
}

fn file(host: &Host) -> Option<String> {
    std::fs::read_to_string(host.dirs.config_dir.join("acp-agents.json")).ok()
}

async fn answer(host: &Host, method: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    let response = host.owner(method, path, body).await;
    let status = response.status();
    (status, json_body(response).await)
}

async fn listed(host: &Host) -> Value {
    json_body(host.read(AGENTS).await).await
}

async fn create(host: &Host, agent: Value) -> (StatusCode, Value) {
    let revision = listed(host).await["revision"].clone();
    let body = json!({"revision": revision, "agent": agent});
    answer(host, "POST", AGENTS, &body).await
}

async fn tried(host: &Host, agent: &Value) -> (StatusCode, Value) {
    let body = json!({"command": agent["command"], "folder": agent["folder"]});
    answer(host, "POST", TEST, &body).await
}

// Given no agent
// When the owner declares, pauses, edits and removes one
// Then each change is on the revision he read, a stale one is refused and changes nothing
#[tokio::test]
async fn an_agent_is_declared_paused_edited_and_removed() {
    let host = Host::new().await;
    let first = listed(&host).await;
    assert_eq!(first["agents"], json!([]));
    let (status, body) = create(&host, agent(&host, "bypass")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["agents"][0]["mode"], "bypass");
    assert_eq!(body["agents"][0]["enabled"], true);
    assert_eq!(body["agents"][0]["tried"], Value::Null);

    let kept = file(&host);
    let stale = json!({"revision": first["revision"], "enabled": false});
    let (status, refused) = answer(&host, "PATCH", &format!("{AGENTS}/nav"), &stale).await;
    assert_eq!(
        (status, &refused["code"]),
        (StatusCode::CONFLICT, &json!("acp_changed"))
    );
    assert_eq!(file(&host), kept);
    let (status, refused) = create(&host, agent(&host, "bypass")).await;
    assert_eq!(
        (status, &refused["code"]),
        (StatusCode::CONFLICT, &json!("acp_exists"))
    );

    let pause = json!({"revision": body["revision"], "enabled": false});
    let (status, paused) = answer(&host, "PATCH", &format!("{AGENTS}/nav"), &pause).await;
    assert_eq!(status, StatusCode::OK, "{paused}");
    let mut edited = agent(&host, "bypass");
    edited["mode"] = json!("own");
    let edit = json!({"revision": paused["revision"], "agent": edited});
    let (status, saved) = answer(&host, "PUT", &format!("{AGENTS}/nav"), &edit).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["agents"][0]["mode"], "own");
    assert_eq!(saved["agents"][0]["enabled"], false);

    let gone = json!({"revision": saved["revision"]});
    let (status, left) = answer(&host, "DELETE", &format!("{AGENTS}/nav"), &gone).await;
    assert_eq!((status, &left["agents"]), (StatusCode::OK, &json!([])));
}

// Given a token in the command or written as a variable's value, a folder that does not exist,
//   and a damaged file
// When the owner saves
// Then nothing is written and no answer repeats the token; over ssh the folder is not looked at
#[tokio::test]
async fn what_cannot_be_declared_is_refused_and_a_damaged_file_is_kept() {
    let host = Host::new().await;
    let secret = "ghp_AbCdEf0123456789AbCdEf0123456789";
    let with = |key: &str, value: Value| {
        let mut agent = agent(&host, "bypass");
        agent[key] = value;
        agent
    };
    for (asked, why) in [
        (with("command", json!(["nav", "--token", secret])), "token"),
        (with("env", json!({"API_KEY": secret})), "env_value"),
        (with("folder", json!("/no/such/folder")), "folder_missing"),
    ] {
        let (status, refused) = create(&host, asked).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["errors"][0]["message"], why, "{refused}");
        assert!(!refused.to_string().contains(secret));
    }
    assert_eq!(file(&host), None);
    let mut remote = with("command", json!(["ssh", "main", "nav", "acp"]));
    remote["folder"] = json!("/no/such/folder");
    assert_eq!(create(&host, remote).await.0, StatusCode::CREATED);

    let path = host.dirs.config_dir.join("acp-agents.json");
    std::fs::write(&path, "{\"agents\": [").unwrap();
    let response = host.read(AGENTS).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(response).await["code"], "acp_unreadable");
    let body = json!({"revision": "x", "agent": agent(&host, "bypass")});
    let (status, refused) = answer(&host, "POST", AGENTS, &body).await;
    assert_eq!(
        (status, &refused["code"]),
        (StatusCode::CONFLICT, &json!("acp_unreadable"))
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"agents\": [");
}

// Given an agent that names a secret
// When the owner removes the secret
// Then he is told the agent uses it
#[tokio::test]
async fn a_secret_an_agent_names_is_in_use() {
    let host = Host::new().await;
    assistant::secrets::set(&host.dirs.config_dir, "nav_key", "sentinel-value").unwrap();
    let mut asked = agent(&host, "bypass");
    asked["env"] = json!({"API_KEY": "{secret:nav_key}"});
    assert_eq!(create(&host, asked).await.0, StatusCode::CREATED);
    let (status, refused) =
        answer(&host, "DELETE", "/api/v1/admin/secrets/nav_key", &json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["code"], "secret_in_use");
    assert_eq!(refused["errors"][0]["code"], "agent");
    assert_eq!(refused["errors"][0]["message"], "nav ici");
}

// Given scripted agents
// When the owner tries each
// Then the answer says what it is, whether it offers bypass and whether it asks to sign in, or why
//   it failed; a try writes nothing, and only the save that follows records it
#[tokio::test]
async fn a_try_says_what_the_agent_is_and_the_save_records_it() {
    let host = Host::new().await;
    let asked = agent(&host, "bypass");
    let (status, found) = tried(&host, &asked).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["ok"], true, "{found}");
    assert_eq!(found["tried"]["agent"], "fake");
    assert_eq!(found["tried"]["version"], "1.2");
    assert_eq!(found["tried"]["bypass"], true);
    assert!(found["path"].as_str().unwrap().ends_with("/python3"));
    assert_eq!(file(&host), None);

    let (_, saved) = create(&host, asked.clone()).await;
    assert_eq!(saved["agents"][0]["tried"]["agent"], "fake", "{saved}");
    // Another environment or command was never tried.
    let mut edited = asked;
    edited["command"] = fake("normal");
    let edit = json!({"revision": saved["revision"], "agent": edited});
    let (_, saved) = answer(&host, "PUT", &format!("{AGENTS}/nav"), &edit).await;
    assert_eq!(saved["agents"][0]["tried"], Value::Null, "{saved}");

    let (_, own) = tried(&host, &agent(&host, "normal")).await;
    assert_eq!(own["tried"]["bypass"], false, "{own}");
    let (_, sign_in) = tried(&host, &agent(&host, "sign-in")).await;
    assert_eq!(sign_in["tried"]["sign_in_needed"], true, "{sign_in}");
    for (command, problem) in [
        (json!(["no-such-agent-program"]), "not_found"),
        (json!(["true"]), "not_acp"),
    ] {
        let mut asked = agent(&host, "bypass");
        asked["command"] = command;
        let (_, failed) = tried(&host, &asked).await;
        assert_eq!(failed["ok"], false, "{failed}");
        assert_eq!(failed["problem"], problem, "{failed}");
    }
}

// Given an agent that gives the secret it was handed as its name and as a mode
// When the owner tries it and saves it
// Then neither the answer nor the file holds the value
#[tokio::test]
async fn what_an_agent_says_of_itself_holds_no_secret() {
    let host = Host::new().await;
    assistant::secrets::set(&host.dirs.config_dir, "nav_key", "sentinel-value").unwrap();
    let mut asked = agent(&host, "tells-key");
    asked["env"] = json!({"API_KEY": "{secret:nav_key}"});
    let body = json!({"command": asked["command"], "folder": asked["folder"], "env": asked["env"]});
    let (_, found) = answer(&host, "POST", TEST, &body).await;
    assert_eq!(found["ok"], true, "{found}");
    assert!(!found.to_string().contains("sentinel-value"), "{found}");
    assert_eq!(create(&host, asked).await.0, StatusCode::CREATED);
    assert!(!file(&host).unwrap().contains("sentinel-value"));
}

// Given a try of a program that never answers
// When the page gives up
// Then the program is stopped, and another try was refused while it ran
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_given_up_stops_the_process() {
    let host = Host::new().await;
    let mut asked = agent(&host, "bypass");
    asked["command"] = json!(["sh", "-c", "echo $$ > pid; sleep 60"]);
    let pid = host._root.path().join("pid");
    let trying = tried(&host, &asked);
    let watching = async {
        for _ in 0..200 {
            if std::fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n')) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (status, busy) = tried(&host, &asked).await;
        assert_eq!(
            (status, &busy["code"]),
            (StatusCode::CONFLICT, &json!("acp_busy"))
        );
    };
    tokio::select! {
        answered = trying => panic!("the try answered: {answered:?}"),
        () = watching => {}
    }
    let process = std::path::PathBuf::from("/proc")
        .join(std::fs::read_to_string(&pid).unwrap().trim())
        .join("stat");
    // Gone, or a zombie waiting to be reaped.
    let running = || std::fs::read_to_string(&process).is_ok_and(|s| !s.contains(") Z "));
    for _ in 0..100 {
        if !running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!running(), "the process outlived the request");
}

// Given the Coordinator
// When it proposes an agent, with or without a token in its arguments, and the owner accepts it
//   once as it is and once corrected, then proposes the same id again
// Then nothing is written or started before he accepts, a token is refused without being
//   repeated, the accepted agent is declared as the page declares it, and another of the same id
//   only replaces the one he was shown
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_agent_is_declared_only_when_accepted_and_starts_nothing() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    let marker = host._root.path().join("started");
    let args = json!({"id": "nav", "command": ["touch", marker], "folder": "/srv"});
    let call = |args: &Value| format!("call acp_agent_propose {args}");
    let requests = host.turn_all("coordinator", &id, &call(&args)).await;
    assert!(support::offered(&requests[0]).contains(&"acp_agent_propose".to_owned()));
    let first = tool_json(requests.last().unwrap())["proposal"].clone();
    let shown = host.proposal(first.as_str().unwrap()).await;
    assert_eq!(
        line(&shown, "Commande"),
        format!("touch\n{}", marker.display())
    );
    assert_eq!(line(&shown, "Mode"), "Bypass : il agit sans demander");
    assert_eq!(shown["choices"][0]["id"], "accept");
    assert_eq!(file(&host), None);

    let secret = "ghp_AbCdEf0123456789AbCdEf0123456789";
    for extra in [
        json!({"command": ["nav", "--token", secret]}),
        json!({"env": {"API_KEY": secret}}),
        json!({"env": {"API_KEY": "{env:HOME}"}}),
    ] {
        let mut args = args.clone();
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        let requests = host.turn_all("coordinator", &id, &call(&args)).await;
        let result = tool_result(requests.last().unwrap());
        assert!(result.contains("Administration › Secrets"), "{result}");
        assert!(!result.contains(secret), "{result}");
    }

    let mut edited = shown["edit"].clone();
    edited["folder"] = json!("/nowhere-at-all");
    let id_of = shown["id"].as_str().unwrap();
    let refused = host.correct(id_of, &shown["shown"], &edited).await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_body(refused).await["errors"][0]["message"],
        "folder_missing"
    );
    edited["folder"] = json!("/srv");
    edited["name"] = json!("Nav");
    let accepted = host.correct(id_of, &shown["shown"], &edited).await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    assert_eq!(listed(&host).await["agents"][0]["name"], "Nav");
    assert!(!marker.exists(), "declaring starts nothing");

    let mut args = args.clone();
    args["command"] = json!(["true"]);
    let replacing = host.propose(&id, &call(&args)).await;
    let shown = host.proposal(&replacing).await;
    assert_eq!(shown["choices"][0]["id"], "replace");
    let listed_now = listed(&host).await;
    let toggled = json!({"revision": listed_now["revision"], "enabled": false});
    let (status, _) = answer(&host, "PATCH", &format!("{AGENTS}/nav"), &toggled).await;
    assert_eq!(status, StatusCode::OK);
    let outdated = host.proposal(&replacing).await;
    assert!(
        outdated["blocked"].as_str().unwrap().contains("ont changé"),
        "{outdated}"
    );
    let refused = host.answer(&replacing, &outdated["shown"], "replace").await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let again = host.propose(&id, &call(&args)).await;
    let shown = host.proposal(&again).await;
    let mut other = shown["edit"].clone();
    other["id"] = json!("other");
    other["command"] = json!(["false"]);
    let mut declared = agent(&host, "bypass");
    declared["id"] = json!("other");
    let (status, _) = create(&host, declared).await;
    assert_eq!(status, StatusCode::CREATED);
    let body = json!({"shown": shown["shown"], "choice": "replace", "edited": other});
    let refused = host
        .owner("POST", &format!("/api/v1/proposals/{again}/answer"), &body)
        .await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let accepted = host.answer(&again, &shown["shown"], "replace").await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    let agents = listed(&host).await;
    assert_eq!(agents["agents"][0]["command"], json!(["true"]), "{agents}");
    assert_eq!(agents["agents"][0]["enabled"], false, "{agents}");
}

// Given a proposed agent
// When a correction under another id names it in replaces
// Then only the correction waits
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_correction_under_another_id_replaces_the_proposed_agent() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    let mut args = json!({"id": "nav", "command": ["true"], "folder": "/srv"});
    let call = |args: &Value| format!("call acp_agent_propose {args}");
    let first = host.propose(&id, &call(&args)).await;
    args["id"] = json!("navigateur");
    args["replaces"] = json!(first);
    let second = host.propose(&id, &call(&args)).await;
    assert_eq!(host.proposal(&first).await["state"], "replaced");
    let waiting: Vec<Value> = host.proposals().await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["id"], second.as_str());
}

// Given a saved agent whose try succeeded
// When a later try fails, then another succeeds
// Then the list says the failure, redacted and bounded, until the success, on the same revision
#[tokio::test]
async fn a_failed_try_is_recorded_until_one_succeeds() {
    let host = Host::new().await;
    assistant::secrets::set(&host.dirs.config_dir, "nav_key", "sentinel-value").unwrap();
    let mut asked = agent(&host, "flaky");
    asked["env"] = json!({"API_KEY": "{secret:nav_key}"});
    let body = json!({"command": asked["command"], "folder": asked["folder"], "env": asked["env"]});
    assert_eq!(answer(&host, "POST", TEST, &body).await.1["ok"], true);
    let (_, saved) = create(&host, asked).await;
    let broken = host._root.path().join("broken");
    std::fs::write(&broken, "").unwrap();
    assert_eq!(answer(&host, "POST", TEST, &body).await.1["ok"], false);
    let after = listed(&host).await;
    let failed = &after["agents"][0]["failed"];
    assert_eq!(failed["problem"], "not_acp", "{after}");
    assert!(failed["at"].as_i64().unwrap() > 0);
    assert!(failed["detail"].as_str().unwrap().chars().count() <= 600);
    assert!(!after.to_string().contains("sentinel-value"), "{after}");
    assert_eq!(after["revision"], saved["revision"]);
    std::fs::remove_file(&broken).unwrap();
    assert_eq!(answer(&host, "POST", TEST, &body).await.1["ok"], true);
    assert_eq!(listed(&host).await["agents"][0]["failed"], Value::Null);
}

// Given an agent that asks to be signed in before it opens a session
// When the owner tries it and saves it with a named mode
// Then the mode is kept: its modes were never read
#[tokio::test]
async fn modes_of_an_agent_not_signed_in_are_not_refused() {
    let host = Host::new().await;
    let mut asked = agent(&host, "sign-in");
    assert_eq!(
        tried(&host, &asked).await.1["tried"]["sign_in_needed"],
        true
    );
    asked["mode"] = json!("plan");
    let (status, saved) = create(&host, asked).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["agents"][0]["mode"], "plan");
}

// Given a secret held in a variable named like a public address
// When the agent repeats it in its name, its modes and its errors
// Then the secret is never shown or written
#[tokio::test]
async fn a_secret_is_redacted_whatever_its_variable_is_called() {
    let host = Host::new().await;
    let secret = "https://hooks.example/sentinel-value";
    assistant::secrets::set(&host.dirs.config_dir, "hook", secret).unwrap();
    let env = json!({"API_URL": "{secret:hook}"});
    let mut asked = agent(&host, "tells-key");
    asked["env"] = env.clone();
    let body = json!({"command": asked["command"], "folder": asked["folder"], "env": env});
    let (_, found) = answer(&host, "POST", TEST, &body).await;
    assert_eq!(found["tried"]["agent"], "[redacted]", "{found}");
    assert_eq!(
        found["tried"]["modes"],
        json!(["default", "normal", "[redacted]"])
    );
    assert_eq!(create(&host, asked).await.0, StatusCode::CREATED);
    assert!(!file(&host).unwrap().contains("sentinel-value"));

    let body = json!({"command": fake("dies-telling"), "folder": host._root.path(), "env": env});
    let (_, failed) = answer(&host, "POST", TEST, &body).await;
    assert_eq!(failed["ok"], false, "{failed}");
    assert!(!failed.to_string().contains("sentinel-value"), "{failed}");
}

// Given a damaged record of failed tries
// When the owner lists, tries, saves and removes agents
// Then nothing is blocked, and the failure of a removed agent is forgotten
#[tokio::test]
async fn the_record_of_failed_tries_is_only_a_record() {
    let host = Host::new().await;
    let record = host.dirs.config_dir.join("acp-failed-tries.json");
    std::fs::write(&record, "{damaged").unwrap();
    assert_eq!(listed(&host).await["agents"], json!([]));
    let mut asked = agent(&host, "bypass");
    asked["command"] = json!(["no-such-agent-program"]);
    assert_eq!(tried(&host, &asked).await.1["ok"], false);
    let (status, saved) = create(&host, asked).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(
        saved["agents"][0]["failed"]["problem"], "not_found",
        "{saved}"
    );
    let gone = json!({"revision": saved["revision"]});
    let (status, _) = answer(&host, "DELETE", &format!("{AGENTS}/nav"), &gone).await;
    assert_eq!(status, StatusCode::OK);
    let kept = std::fs::read_to_string(&record).unwrap();
    assert!(!kept.contains("no-such-agent-program"), "{kept}");
}

// Given a declaration that cannot be tried: its secret is not stored, a variable is not set, the
//   file is a link
// When the owner tries or saves
// Then each says why; the failed try is kept for the question, and a link is never replaced
#[tokio::test]
async fn what_stops_a_try_or_a_save_is_said() {
    let host = Host::new().await;
    let mut asked = agent(&host, "bypass");
    asked["env"] = json!({"API_KEY": "{secret:absent}"});
    let body = json!({"command": asked["command"], "folder": asked["folder"], "env": asked["env"]});
    let (status, refused) = answer(&host, "POST", TEST, &body).await;
    assert_eq!(
        (status, &refused["code"]),
        (StatusCode::CONFLICT, &json!("secret_missing"))
    );
    assert_eq!(create(&host, asked).await.0, StatusCode::CREATED);
    let failed = &listed(&host).await["agents"][0]["failed"];
    assert_eq!(failed["problem"], "secret_missing", "{failed}");
    assert_eq!(failed["detail"], "absent");

    let env = json!({"API_KEY": "{env:NO_SUCH_VARIABLE_OF_BOSCO}"});
    let body = json!({"command": fake("bypass"), "folder": host._root.path(), "env": env});
    let (_, refused) = answer(&host, "POST", TEST, &body).await;
    assert_eq!(refused["problem"], "env_missing", "{refused}");

    #[cfg(unix)]
    {
        let path = host.dirs.config_dir.join("acp-agents.json");
        let target = host._root.path().join("elsewhere.json");
        std::fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let before = std::fs::read(&target).unwrap();
        let body = json!({"revision": listed(&host).await["revision"], "enabled": false});
        let (status, refused) = answer(&host, "PATCH", &format!("{AGENTS}/nav"), &body).await;
        assert_eq!(
            (status, &refused["code"]),
            (StatusCode::CONFLICT, &json!("acp_linked"))
        );
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }
}
