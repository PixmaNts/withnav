//! The Coordinator's `settings_read` and `settings_propose`, through a running host.

use super::*;

/// Every file the six settings documents are kept in.
fn settings_files(host: &Host) -> Vec<Option<String>> {
    ["bosco.json", "telegram.json", "config.json"]
        .iter()
        .map(|name| std::fs::read_to_string(host.dirs.config_dir.join(name)).ok())
        .collect()
}

async fn call(host: &Host, id: &str, tool: &str, args: Value) -> (Vec<Value>, String) {
    let requests = host
        .turn_all("coordinator", id, &format!("call {tool} {args}"))
        .await;
    let result = tool_result(requests.last().unwrap());
    (requests, result)
}

async fn coordinator() -> (Host, String) {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    std::fs::write(
        host.dirs.config_dir.join("telegram.json"),
        json!({"owner_user_id": 7, "chat_id": 7, "web_url": "https://private.example"}).to_string(),
    )
    .unwrap();
    let id = host.create("coordinator").await;
    (host, id)
}

/// The proposal the model's last call left, as the owner sees it.
async fn proposed(host: &Host, requests: &[Value]) -> Value {
    let told = tool_json(requests.last().unwrap());
    host.proposal(told["proposal"].as_str().expect("a proposal"))
        .await
}

async fn accept(host: &Host, proposal: &Value) -> Response {
    host.answer(
        proposal["id"].as_str().unwrap(),
        &proposal["shown"],
        "accept",
    )
    .await
}

fn setting<'a>(read: &'a Value, document: &str, key: &str) -> &'a Value {
    let document = read["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["document"] == document)
        .unwrap_or_else(|| panic!("no {document}: {read}"));
    document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["setting"] == key)
        .unwrap_or_else(|| panic!("no {key}: {document}"))
}

// Given an owner's home with Telegram set up, its web address among its settings
// When the Coordinator reads the settings
// Then the six documents come with each value, the page's name, its bounds, when a change
//   applies and the revision the page reads; neither a secret nor any other setting is told
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_reads_the_six_settings_documents_and_nothing_else() {
    let (host, id) = coordinator().await;
    let (requests, result) = call(&host, &id, "settings_read", json!({})).await;
    assert!(support::offered(&requests[0]).contains(&"settings_propose".to_owned()));
    let read = tool_json(requests.last().unwrap());
    let documents: Vec<&str> = read["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["document"].as_str().unwrap())
        .collect();
    assert_eq!(
        documents,
        [
            "settings",
            "timezone",
            "conversations",
            "retention",
            "backups"
        ]
    );
    let total = setting(&read, "settings", "total");
    assert_eq!(total["value"], 4);
    assert_eq!(total["name"], "Au total à la fois");
    assert_eq!(total["bounds"], "1 to 100");
    assert_eq!(setting(&read, "backups", "keep")["value"], 7);
    assert_eq!(read["documents"][0]["applies"], "tout de suite");
    assert!(read["documents"][0]["restart"].is_null());
    let page = json_body(
        host.owner("GET", "/api/v1/admin/settings", &json!({}))
            .await,
    )
    .await;
    assert_eq!(read["documents"][0]["revision"], page["revision"]);
    for hidden in [
        "private.example",
        "web_url",
        "test-key",
        "owner_user_id",
        "rest_minutes",
        "api_key",
    ] {
        assert!(!result.contains(hidden), "{hidden}: {result}");
    }
}

// Given the Coordinator
// When it proposes several changes, some wrong and some of settings these tools leave out
// Then every problem is answered at once, naming where the owner finds a left-out setting,
//   and no file is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_proposal_names_every_problem_and_writes_nothing() {
    let (host, id) = coordinator().await;
    let before = settings_files(&host);
    let (_, result) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "settings", "changes": {
            "per_persona": 900, "total": "many",
            "web_url": "https://elsewhere.example", "password": "x"}}),
    )
    .await;
    for told in [
        "per_persona",
        "total",
        "web_url",
        "Adresse publique",
        "Administration › Connexion",
    ] {
        assert!(result.contains(told), "{told}: {result}");
    }
    let (_, result) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "providers", "changes": {"model": "x"}}),
    )
    .await;
    assert!(result.contains("Administration › Fournisseurs"), "{result}");
    let (_, result) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "retention", "changes": {"days": 0}}),
    )
    .await;
    assert!(result.contains("days must be"), "{result}");
    assert_eq!(settings_files(&host), before);
}

// Given settings as they are
// When the Coordinator proposes a change of the automatic tasks and another of the conversations,
//   and the owner accepts the first after another save, then a new one
// Then each proposal holds only what changes, before and after in words, and writes nothing; the
//   outdated one cannot be accepted and says why; the new one is saved as the page saves it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_setting_is_saved_only_when_accepted_on_the_settings_it_read() {
    let (host, id) = coordinator().await;
    let before = settings_files(&host);
    let change = json!({"document": "settings", "changes": {"total": 8, "per_hour": 6}});
    let (requests, _) = call(&host, &id, "settings_propose", change.clone()).await;
    let shown = proposed(&host, &requests).await;
    assert_eq!(
        shown["lines"],
        json!([
            {"label": "Tâches automatiques : Au total à la fois", "value": "4 → 8"},
            {"label": "S’applique", "value": "tout de suite"}
        ])
    );
    assert_eq!(shown["summary"], "Réglages : Tâches automatiques");
    assert_eq!(shown["link"], "#administration/reglages/taches");
    let (requests, _) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "conversations", "changes": {"chunk_tokens": 30000}}),
    )
    .await;
    let conversations = proposed(&host, &requests).await;
    assert_eq!(
        line(&conversations, "S’applique"),
        "dès le prochain message de chaque conversation"
    );
    assert_eq!(settings_files(&host), before);

    let mut page = json_body(
        host.owner("GET", "/api/v1/admin/settings", &json!({}))
            .await,
    )
    .await;
    page["auto_tasks"]["total"] = json!(9);
    let saved = host.owner("PUT", "/api/v1/admin/settings", &page).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let outdated = host.proposal(shown["id"].as_str().unwrap()).await;
    assert!(
        outdated["blocked"].as_str().unwrap().contains("ont changé"),
        "{outdated}"
    );
    let refused = accept(&host, &outdated).await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let (requests, _) = call(&host, &id, "settings_propose", change).await;
    let again = proposed(&host, &requests).await;
    assert_eq!(accept(&host, &again).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        accept(&host, &conversations).await.status(),
        StatusCode::NO_CONTENT
    );
    let page = json_body(
        host.owner("GET", "/api/v1/admin/settings", &json!({}))
            .await,
    )
    .await;
    assert_eq!(page["auto_tasks"]["total"], 8, "{page}");
    let page = json_body(
        host.owner("GET", "/api/v1/admin/conversations", &json!({}))
            .await,
    )
    .await;
    assert_eq!(page["chunk_tokens"], 30000, "{page}");
}

// Given proposals of the other documents
// When the owner accepts each
// Then each is saved where its page reads it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_setting_is_saved_where_its_page_reads_it() {
    let (host, id) = coordinator().await;
    for (document, changes, path, field, value) in [
        (
            "timezone",
            json!({"timezone": "Europe/London"}),
            "/api/v1/admin/timezone",
            "/timezone",
            json!("Europe/London"),
        ),
        (
            "retention",
            json!({"days": 7}),
            "/api/v1/admin/retention",
            "/days",
            json!(7),
        ),
        (
            "backups",
            json!({"keep": 2}),
            "/api/v1/admin/backups",
            "/automatic/keep",
            json!(2),
        ),
    ] {
        let change = json!({"document": document, "changes": changes});
        let (requests, _) = call(&host, &id, "settings_propose", change).await;
        let shown = proposed(&host, &requests).await;
        let accepted = accept(&host, &shown).await;
        assert_eq!(accepted.status(), StatusCode::NO_CONTENT, "{document}");
        let page = json_body(host.owner("GET", path, &json!({})).await).await;
        assert_eq!(page.pointer(field), Some(&value), "{document}: {page}");
    }
}

// Given four automatic backups and keeping seven
// When the Coordinator proposes keeping two, then stopping them
// Then the sheet says which are kept from the next backup on, then that none is made anymore
//   and what turning them on again keeps
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_says_what_accepting_would_lose() {
    let (host, id) = coordinator().await;
    let nights = HostState::new(
        host.engine.clone(),
        host.dirs.browser_db(),
        TOKEN.into(),
        &HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        },
    )
    .unwrap()
    .with_assistant_dirs(&host.dirs);
    for day in 2..6 {
        host.clock
            .set(std::time::SystemTime::now() + Duration::from_secs(day * 86_400));
        nights.look_at_automatic_backups().await;
    }
    let (requests, _) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "backups", "changes": {"keep": 2}}),
    )
    .await;
    let out = proposed(&host, &requests).await;
    let newest = |count: &str| {
        format!(
            "Dès la prochaine sauvegarde automatique, {count} ; les automatiques plus anciennes seront supprimées."
        )
    };
    assert_eq!(
        out["warnings"],
        json!([newest("seules les 2 plus récentes seront gardées")]),
        "{out}"
    );
    let (requests, _) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "backups", "changes": {"enabled": false, "keep": 1}}),
    )
    .await;
    let out = proposed(&host, &requests).await;
    assert_eq!(
        out["warnings"],
        json!([
            "Plus aucune sauvegarde automatique ne sera faite.",
            "Si vous les réactivez, seule la plus récente sera gardée."
        ]),
        "{out}"
    );
    assert_eq!(accept(&host, &out).await.status(), StatusCode::NO_CONTENT);
    let (requests, _) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "backups", "changes": {"enabled": true}}),
    )
    .await;
    let out = proposed(&host, &requests).await;
    assert_eq!(
        out["warnings"],
        json!([newest("seule la plus récente sera gardée")]),
        "{out}"
    );
}

// Given no finished run
// When the Coordinator proposes a shorter retention
// Then the proposal gives the rule
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shorter_retention_is_said_as_a_rule() {
    let (host, id) = coordinator().await;
    let change = json!({"document": "retention", "changes": {"days": 7}});
    let rule = "Le détail des exécutions terminées depuis plus de 7 jours sera effacé définitivement, dès maintenant.";
    let (requests, _) = call(&host, &id, "settings_propose", change.clone()).await;
    let out = proposed(&host, &requests).await;
    assert_eq!(out["warnings"], json!([rule]), "{out}");
}

const FIRST: &str = "Ces réglages ont un problème à corriger d’abord : ouvrez ";

// Given a configuration whose review is a word the harness refuses, so it reads as off
// When the Coordinator reads the settings, then proposes another value of that document
// Then the draft is refused with the page to correct it in, the other documents are read,
//   and nothing is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_document_with_a_problem_of_its_own_is_not_proposed() {
    let (host, id) = coordinator().await;
    let path = host.dirs.config_dir.join("config.json");
    let mut config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    config["permissions"] = json!({"review": "sometimes"});
    std::fs::write(&path, config.to_string()).unwrap();
    let before = settings_files(&host);
    let told = format!("{FIRST}Administration › Réglages › Conversations.");
    let (_, result) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "conversations", "changes": {"chunk_tokens": 30000}}),
    )
    .await;
    assert!(result.contains(&told), "{result}");
    assert!(!result.contains("\"proposal\""), "{result}");
    let (requests, _) = call(&host, &id, "settings_read", json!({})).await;
    let read = tool_json(requests.last().unwrap());
    assert_eq!(read["documents"][2]["problem"], told, "{read}");
    assert_eq!(read["documents"][2]["settings"], json!([]), "{read}");
    assert_eq!(setting(&read, "backups", "keep")["value"], 7);
    assert_eq!(settings_files(&host), before);
}

// Given a settings file edited by hand into something that cannot be read, holding a word of
//   the owner's
// When the Coordinator reads and proposes
// Then each document it spoils is told by one fixed sentence: neither the word nor where the
//   home is reaches the model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_file_is_told_without_its_content_or_path() {
    let (host, id) = coordinator().await;
    std::fs::write(
        host.dirs.config_dir.join("bosco.json"),
        r#"{"timezone": "Nulle/Part", "backups": {"at": "HIDDEN-WORD"}, "auto_tasks": {"total": "HIDDEN-WORD"}}"#,
    )
    .unwrap();
    let home = host.dirs.config_dir.to_string_lossy().into_owned();
    let (requests, result) = call(&host, &id, "settings_read", json!({})).await;
    let read = tool_json(requests.last().unwrap());
    for index in [0, 1, 4] {
        let document = &read["documents"][index];
        assert!(
            document["problem"]
                .as_str()
                .is_some_and(|p| p.starts_with(FIRST)),
            "{document}"
        );
    }
    let (_, drafted) = call(
        &host,
        &id,
        "settings_propose",
        json!({"document": "backups", "changes": {"keep": 2}}),
    )
    .await;
    assert!(drafted.contains("Sauvegardes."), "{drafted}");
    for told in [&result, &drafted] {
        assert!(
            !told.contains("HIDDEN-WORD") && !told.contains(&home),
            "{told}"
        );
    }
}

// Given the tools as the model is offered them, and the installed Coordinator
// When a turn starts, and Budget's rights are read
// Then the description and the role each say outside text never leads to a draft, and no
//   other persona may be granted the group
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_text_never_leads_to_a_proposal_and_only_the_coordinator_may_hold_it() {
    let (host, id) = coordinator().await;
    let requests = host.turn_all("coordinator", &id, "Bonjour").await;
    let draft = requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "settings_propose")
        .unwrap()["function"]["description"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        draft.contains("Only when the owner himself asks"),
        "{draft}"
    );
    assert!(
        draft.contains("page, a mail, a file or an extension"),
        "{draft}"
    );
    let (system, ..) = request_parts(&requests[0]);
    assert!(
        system.contains("ne proposez un changement de réglage que si le propriétaire"),
        "{system}"
    );
    let budget = host.definition().await;
    let group = budget["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "settings")
        .expect("the settings group");
    assert!(
        group["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["available"] == false),
        "{group}"
    );
}

// Given the Coordinator as installed, and no permission rule of the owner's
// When it reads the settings and proposes a change
// Then neither call asks him anything: the sheet's press is his only question
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn neither_settings_tool_asks_a_question_before_the_proposal() {
    let (host, id) = coordinator().await;
    for text in [
        "call settings_read {}".to_owned(),
        format!(
            "call settings_propose {}",
            json!({"document": "backups", "changes": {"keep": 2}})
        ),
    ] {
        let service = host.personas.service(Persona::Coordinator).unwrap().clone();
        let cursor = service
            .session_summary(id.parse().unwrap())
            .await
            .unwrap()
            .current_seq;
        let sent = host
            .owner(
                "POST",
                &format!("/api/v1/personas/coordinator/conversations/{id}/messages"),
                &json!({"content": [{"type": "text", "text": text}]}),
            )
            .await;
        assert_eq!(sent.status(), StatusCode::OK);
        let events = host.until_turn_end("coordinator", &id, cursor).await;
        assert!(
            events.iter().all(|e| e["kind"] != "permission.requested"),
            "{text}: {events:?}"
        );
    }
}
