//! What the owner changes in the page is in effect without a restart, in the conversations
//! already open too, from their next message.

use super::*;

const MCP: &str = "/api/v1/admin/mcp";

impl Host {
    /// A host holding the secret `name`, whose `persona-mcp.json` is then `declarations`.
    async fn with_secret(declarations: Value, name: &str, value: &str) -> Self {
        let host = Self::new().await;
        store_secret(&host.dirs, name, value);
        std::fs::write(
            host.dirs.config_dir.join("persona-mcp.json"),
            declarations.to_string(),
        )
        .unwrap();
        host
    }

    /// The MCP servers `persona`'s service holds, in name order.
    fn inventory(&self, persona: &str) -> Vec<String> {
        let found = self.personas.roster().persona(persona).cloned().unwrap();
        let mut ids: Vec<String> = self
            .personas
            .service(&found)
            .unwrap()
            .mcp_statuses()
            .into_iter()
            .map(|status| status.server_id)
            .collect();
        ids.sort();
        ids
    }

    async fn wait_ready(&self, persona: &str) {
        let found = self.personas.roster().persona(persona).cloned().unwrap();
        self.personas.service(&found).unwrap().wait_for_mcp().await;
    }

    async fn mcp_state(&self) -> Value {
        json_body(self.read(MCP).await).await
    }

    /// Declares `server` as the plain HTTP server `id`, at the revision read.
    async fn declare(&self, id: &str, url: &str) -> Value {
        let revision = self.mcp_state().await["revision"].clone();
        let response = self
            .owner(
                "POST",
                MCP,
                &json!({"revision": revision, "id": id,
                    "server": {"type": "http", "url": url, "enabled": true}}),
            )
            .await;
        let status = response.status();
        let body = json_body(response).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body
    }

    /// Grants Budget `tools` of `searxng`, or nothing.
    async fn grant_budget(&self, tools: &[&str]) -> Value {
        let view = self.definition().await;
        let grants = if tools.is_empty() {
            json!([])
        } else {
            json!([{"server": "searxng", "tools": tools}])
        };
        self.save("budget", &with_mcp(&view, grants)).await
    }

    /// The `command.result` events of Budget's conversation `id` named `tools_changed`.
    async fn tool_notes(&self, id: &str) -> Vec<Value> {
        let found = self.personas.roster().persona("budget").cloned().unwrap();
        let service = self.personas.service(&found).unwrap();
        service
            .history()
            .replay(id.parse().unwrap(), None, u64::MAX >> 1)
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "command.result" && e.payload["name"] == "tools_changed")
            .map(|e| e.payload["data"].clone())
            .collect()
    }
}

// Given a conversation with Budget already open
// When the owner adds an MCP server in Administration and grants one of its tools
// Then the conversation's next message is offered the tool and can call it, with its history,
//   one line says it was added, and the model is told; removing the grant takes it away the
//   same way, and no restart is asked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_added_server_reaches_the_open_conversation_at_its_next_message() {
    let mcp = fixture(&[support::SEARCH]).await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let open = host.create("budget").await;
    host.turn("budget", &open, "Bonjour").await;

    host.declare("searxng", &format!("{}/mcp", mcp.uri())).await;
    let saved = host.grant_budget(&[support::SEARCH]).await;
    assert_eq!(saved["pending_restart"], json!([]), "{saved}");

    let requests = host
        .turn_all(
            "budget",
            &open,
            &format!("call {} q", wire(support::SEARCH)),
        )
        .await;
    let offered = support::offered(&requests[0]);
    assert!(offered.contains(&wire(support::SEARCH)), "{offered:?}");
    assert_eq!(support::calls(&mcp).await, [support::SEARCH]);
    let sent = requests[0]["messages"].to_string();
    assert!(sent.contains("Bonjour"), "{sent}");
    assert!(sent.contains("tools_changed"), "{sent}");
    assert_eq!(
        host.tool_notes(&open).await,
        [json!({"added": [wire(support::SEARCH)]})]
    );

    host.grant_budget(&[]).await;
    let requests = host.turn_all("budget", &open, "Encore").await;
    assert!(!support::offered(&requests[0]).contains(&wire(support::SEARCH)));
    assert_eq!(
        host.tool_notes(&open).await[1],
        json!({"removed": [wire(support::SEARCH)]})
    );
    host.personas.close().await;
}

// Given Budget granted a tool of a server it reaches
// When the owner points the server at an address that does not answer
// Then the save says which persona kept its former connection and why, and the next call still
//   reaches the former server
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_that_cannot_be_put_in_service_keeps_the_former_server() {
    let mcp = fixture(&[support::SEARCH]).await;
    let host = Host::with_provider(
        support::scripted_model().await,
        Some(support::declaration(&mcp)),
    )
    .await;
    host.grant_budget(&[support::SEARCH]).await;
    host.wait_ready("budget").await;

    let revision = host.mcp_state().await["revision"].clone();
    let response = host
        .owner(
            "PUT",
            &format!("{MCP}/searxng"),
            &json!({"revision": revision,
                "server": {"type": "http", "url": "http://127.0.0.1:9/mcp", "enabled": true}}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["not_in_service"][0]["persona"], "budget", "{body}");
    assert_eq!(body["not_in_service"][0]["server"], "searxng", "{body}");

    let (offered, calls) = host.mcp_turn("budget", &wire(support::SEARCH), &mcp).await;
    assert_eq!(offered, [wire(support::SEARCH)]);
    assert_eq!(calls, [support::SEARCH]);
    host.personas.close().await;
}

// Given a running host
// When the owner creates a persona, then deletes it
// Then it answers at once, and once deleted its service, conversations and definition are gone,
//   the others' conversations going on untouched
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_persona_runs_at_once_and_a_deleted_one_is_erased_at_once() {
    let host = Host::new().await;
    let other = host.create("budget").await;
    host.turn("budget", &other, "Bonjour").await;

    let mut edit = edit_of(&host.definition().await);
    edit["revision"] = json!("new");
    edit["role"] = json!("Tiens la liste des courses.");
    let response = host
        .owner("PUT", "/api/v1/personas/courses/definition", &edit)
        .await;
    let status = response.status();
    let created = json_body(response).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = host.create("courses").await;
    let request = host.turn("courses", &id, "Du lait").await;
    assert!(request_parts(&request).0.contains("liste des courses"));

    let path = "/api/v1/personas/courses/deletion";
    let shown = json_body(host.read(path).await).await;
    let response = host
        .owner(
            "POST",
            path,
            &json!({"confirm": "courses", "folder": shown["folder"]["path"]}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert!(!host.dirs.data_dir.join("personas/courses.db").exists());
    assert!(
        !definition_file(&host.dirs.personas_dir, Persona::custom("courses").unwrap()).exists()
    );
    let gone = host.read("/api/v1/personas/courses/conversations").await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let changes = json_body(host.read("/api/v1/persona-changes").await).await;
    assert_eq!(changes["changes"], json!([]), "{changes}");
    let request = host.turn("budget", &other, "Et ensuite ?").await;
    assert!(request["messages"].to_string().contains("Bonjour"));
    host.personas.close().await;
}

// Given a conversation with Budget already open
// When the owner moves Budget's folder
// Then it is in effect at once: the open conversation follows and writes in the new folder at
//   its next message, and nothing waits for a restart
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_folder_is_in_effect_at_once() {
    let host = Host::new().await;
    let earlier = host.create("budget").await;
    let elsewhere = host
        .dirs
        .persona_roots
        .parent()
        .unwrap()
        .join("budget-notes");
    let mut edit = edit_of(&host.definition().await);
    edit["root"] = json!(elsewhere);
    let saved = host.save("budget", &edit).await;
    assert_eq!(saved["pending_restart"], json!([]), "{saved}");
    assert_eq!(saved["root"]["running"], json!(elsewhere));
    assert!(elsewhere.is_dir());
    host.turn("budget", &earlier, "Bonjour").await;
    let listed = json_body(host.read("/api/v1/personas/budget/conversations").await).await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["sessions"][0]["id"], json!(earlier));
    let found = host.personas.service(Persona::Budget).unwrap();
    let summary = found
        .session_summary(earlier.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(
        std::path::Path::new(&summary.workspace),
        std::fs::canonicalize(&elsewhere).unwrap()
    );
    host.personas.close().await;
}

impl Host {
    /// Sends `text` and returns without waiting for the turn: the cursor to read it from.
    async fn post_message(&self, persona: &str, id: &str, text: &str) -> u64 {
        let found = self.personas.roster().persona(persona).cloned().unwrap();
        let cursor = self
            .personas
            .service(&found)
            .unwrap()
            .session_summary(id.parse().unwrap())
            .await
            .unwrap()
            .current_seq;
        let sent = self
            .owner(
                "POST",
                &format!("/api/v1/personas/{persona}/conversations/{id}/messages"),
                &json!({"content": [{"type": "text", "text": text}]}),
            )
            .await;
        assert_eq!(sent.status(), StatusCode::OK);
        cursor
    }

    async fn last_request(&self) -> Value {
        let requests = self.provider.received_requests().await.unwrap();
        serde_json::from_slice(&requests.last().unwrap().body).unwrap()
    }
}

/// A model that takes a moment to answer, so that a change can land inside a turn.
async fn slow() -> MockServer {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply().set_delay(Duration::from_millis(800)))
        .mount(&provider)
        .await;
    provider
}

// Given a turn under way
// When the owner changes the persona's tools
// Then the turn ends with what it had, and the next message has the new tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_under_way_ends_with_the_tools_it_had() {
    let mcp = fixture(&[support::SEARCH]).await;
    let host = Host::with_provider(slow().await, Some(support::declaration(&mcp))).await;
    let id = host.create("budget").await;
    let cursor = host.post_message("budget", &id, "Longue question").await;
    host.grant_budget(&[support::SEARCH]).await;
    host.until_turn_end("budget", &id, cursor).await;
    let during = support::offered(&host.last_request().await);
    assert!(!during.contains(&wire(support::SEARCH)), "{during:?}");
    let next = host.turn("budget", &id, "Et maintenant ?").await;
    assert!(support::offered(&next).contains(&wire(support::SEARCH)));
    host.personas.close().await;
}

// Given an open conversation
// When a message is sent at the instant the owner saves a change, and two saves are made on one
//   revision
// Then the message is answered, one save wins and the other is refused, and the message after has
//   the winning tools
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_at_the_same_instant_leave_one_consistent_set_of_tools() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let host = Host::with_provider(slow().await, Some(support::declaration(&mcp))).await;
    let id = host.create("budget").await;
    host.turn("budget", &id, "Bonjour").await;
    let view = host.definition().await;
    let edit = |tool: &str| with_mcp(&view, json!([{"server": "searxng", "tools": [tool]}]));
    let (first, second) = (edit(support::SEARCH), edit(support::SIBLING));
    let (one, two, cursor) = tokio::join!(
        host.owner("PUT", BUDGET, &first),
        host.owner("PUT", BUDGET, &second),
        host.post_message("budget", &id, "En même temps"),
    );
    let statuses = [one.status(), two.status()];
    assert!(statuses.contains(&StatusCode::OK), "{statuses:?}");
    assert!(statuses.contains(&StatusCode::CONFLICT), "{statuses:?}");
    host.until_turn_end("budget", &id, cursor).await;
    let granted = if statuses[0] == StatusCode::OK {
        support::SEARCH
    } else {
        support::SIBLING
    };
    let next = host.turn("budget", &id, "Après").await;
    let offered: Vec<_> = support::offered(&next)
        .into_iter()
        .filter(|name| name.starts_with("mcp__"))
        .collect();
    assert_eq!(offered, [wire(granted)]);
    host.personas.close().await;
}

// Given Bosco granted introspection
// When it calls `mcp_servers`, then again once the owner wrote a `deny` rule for it
// Then it runs without a permission question, and the written rule still refuses it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_of_what_the_owner_sees_asks_nothing_and_a_deny_still_wins() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(&mut edit, "introspection", true, &[]);
    host.save("bosco", &edit).await;
    let id = host.create("bosco").await;
    let call = |name: &str| format!("call {name} {{}}");
    for name in ["mcp_servers", "personas_list", "models_list"] {
        let cursor = host.post_message("bosco", &id, &call(name)).await;
        let events = host.until_turn_end("bosco", &id, cursor).await;
        assert!(
            events.iter().all(|e| e["kind"] != "permission.requested"),
            "{name}: {events:?}"
        );
    }
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            "mcp_servers",
            "*",
            Effect::Deny,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let cursor = host.post_message("bosco", &id, &call("mcp_servers")).await;
    host.until_turn_end("bosco", &id, cursor).await;
    let last = host.last_request().await;
    let result = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .unwrap()
        .to_string();
    assert!(
        result.contains("denied") || result.contains("deny"),
        "{result}"
    );
    host.personas.close().await;
}

// Given a conversation whose model the owner chose
// When the owner changes the persona's model and tools
// Then the conversation takes the tools and keeps its model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_keeps_the_model_it_chose() {
    let host = Host::new().await;
    let id = host.create("budget").await;
    let response = host
        .owner(
            "POST",
            &format!("/api/v1/personas/budget/conversations/{id}/model"),
            &json!({"model": "mock/other-model"}),
        )
        .await;
    assert!(response.status().is_success(), "{}", response.status());
    host.turn("budget", &id, "Bonjour").await;
    let mut edit = edit_of(&host.definition().await);
    edit["model"] = json!("mock/mock-model");
    set_group(&mut edit, "files", false, &["read"]);
    host.save("budget", &edit).await;
    let (_, tools, model) = request_parts(&host.turn("budget", &id, "Encore").await);
    assert_eq!(model, "other-model");
    assert!(!tools.contains(&"write".to_owned()), "{tools:?}");
    host.personas.close().await;
}

/// A reviewer that counts what it was asked and finds nothing to say.
struct Counting(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl withnav_harness::session::permission_review::PermissionReviewer for Counting {
    fn model(&self) -> String {
        "counting".into()
    }

    fn review<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a tokio_util::sync::CancellationToken,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<
            withnav_harness::session::permission_review::ReviewReply,
            withnav_harness::session::permission_review::ReviewFailure,
        >,
    > {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async {
            Ok(withnav_harness::session::permission_review::ReviewReply {
                text: String::new(),
                input_tokens: None,
                output_tokens: None,
            })
        })
    }
}

// Given an open conversation while the second opinion is off
// When the owner sets it to watch in « Conversations »
// Then the conversation's next question is reviewed, without a new conversation
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_setting_reaches_the_open_conversation() {
    let judge = support::Judge {
        requested: 0.0,
        read_only: 0.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    let path = host.dirs.config_dir.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["permissions"] = json!({"review": "off"});
    std::fs::write(&path, config.to_string()).unwrap();
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    host.personas
        .service(Persona::Budget)
        .unwrap()
        .install_permission_reviewer(
            std::sync::Arc::new(Counting(asked.clone())),
            Duration::from_secs(5),
        );
    let id = host.create("budget").await;
    // A system file, so that the call is asked.
    let write = format!(
        "call write {}",
        json!({"path": "/etc/hosts/note.md", "content": "one"})
    );
    host.turn_all("budget", &id, &write).await;
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);

    let read = json_body(host.read("/api/v1/admin/conversations").await).await;
    let response = host
        .owner(
            "PUT",
            "/api/v1/admin/conversations",
            &json!({"revision": read["revision"], "review": "shadow",
                    "compaction_writer": null, "chunk_tokens": null}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["applies"], "next_message");
    host.turn_all("budget", &id, &write).await;
    for _ in 0..100 {
        if asked.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    host.personas.close().await;
}

// Given two servers granted to a persona, one naming a stored secret
// When the owner deletes the secret, then confirms
// Then the deletion is first refused naming the server, then only that server leaves service,
//   and the next restart check and start go through
#[tokio::test]
async fn deleting_a_secret_in_use_is_confirmed_and_withdraws_only_its_server() {
    let keyed = fixture(&[support::SEARCH]).await;
    let plain = fixture(&[support::SIBLING]).await;
    let declared = json!({
        "keyed": {"withnav": {"type": "http", "url": format!("{}/mcp", keyed.uri()),
            "headers": {"Authorization": "Bearer {secret:search_token}"}}},
        "plain": {"type": "http", "url": format!("{}/mcp", plain.uri())},
    });
    let host = Host::with_secret(declared, "search_token", "good").await;
    let view = host.definition_of("budget").await;
    let grants = json!([
        {"server": "keyed", "tools": [support::SEARCH]},
        {"server": "plain", "tools": [support::SIBLING]},
    ]);
    host.save("budget", &with_mcp(&view, grants)).await;
    host.wait_ready("budget").await;
    let secret = "/api/v1/admin/secrets/search_token";

    let refused = host.owner("DELETE", secret, &Value::Null).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let refused = json_body(refused).await;
    assert_eq!(refused["code"], "secret_in_use", "{refused}");
    assert!(refused.to_string().contains("keyed"), "{refused}");
    assert_eq!(host.inventory("budget"), ["keyed", "plain"]);

    let confirmed = format!("{secret}?confirm=true");
    let deleted = host.owner("DELETE", &confirmed, &Value::Null).await;
    assert!(deleted.status().is_success());
    assert_eq!(host.inventory("budget"), ["plain"]);
    let state = host.mcp_state().await;
    assert_eq!(
        state["servers"][0]["unresolved"]["code"], "secret_missing",
        "{state}"
    );
    PersonaHost::start(&host.dirs, None, &host.engine)
        .map(drop)
        .expect("a missing secret does not keep Bosco from starting");
}

// Given a server in service with a stored secret
// When the owner stores a value the server refuses
// Then the answer says the server keeps its former connection
#[tokio::test]
async fn a_refused_new_secret_is_told_in_the_answer() {
    let keyed = fixture(&[support::SEARCH]).await;
    Mock::given(wiremock::matchers::header("authorization", "Bearer bad"))
        .respond_with(ResponseTemplate::new(401))
        .with_priority(1)
        .mount(&keyed)
        .await;
    let declared = json!({"keyed": {"withnav": {"type": "http", "url": format!("{}/mcp", keyed.uri()),
        "headers": {"Authorization": "Bearer {secret:search_token}"}}}});
    let host = Host::with_secret(declared, "search_token", "good").await;
    let view = host.definition_of("budget").await;
    host.save(
        "budget",
        &with_mcp(
            &view,
            json!([{"server": "keyed", "tools": [support::SEARCH]}]),
        ),
    )
    .await;
    host.wait_ready("budget").await;

    let stored = host
        .owner(
            "PUT",
            "/api/v1/admin/secrets/search_token",
            &json!({"value": "bad"}),
        )
        .await;
    assert_eq!(stored.status(), StatusCode::OK);
    let stored = json_body(stored).await;
    assert_eq!(stored["not_in_service"][0]["server"], "keyed", "{stored}");
    assert_eq!(stored["not_in_service"][0]["kept_former"], true, "{stored}");
    assert_eq!(host.inventory("budget"), ["keyed"]);
}

// Given a server that never answers, being granted to a persona
// When the owner saves another persona meanwhile
// Then that save is not held back for the silent server's start timeout
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_server_does_not_hold_back_other_saves() {
    let silent = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(60)))
        .mount(&silent)
        .await;
    let host = Host::new().await;
    host.declare("silent", &format!("{}/mcp", silent.uri()))
        .await;
    let granted = with_mcp(
        &host.definition_of("budget").await,
        json!([{"server": "silent", "tools": ["search"]}]),
    );
    let other = with_mcp(&host.definition_of("ops").await, json!([]));
    let meanwhile = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let before = std::time::Instant::now();
        host.save("ops", &other).await;
        before.elapsed()
    };
    let (_, held) = tokio::join!(host.save("budget", &granted), meanwhile);
    // The editor itself waits 3 s for a catalogue; the silent server's start takes 11 s.
    assert!(held < std::time::Duration::from_secs(6), "{held:?}");
}

// Given a conversation that has used a persona granted two tools of one server
// When the owner withdraws one and writes again
// Then the model is told which one is gone before it answers, and one event says so
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_withdrawn_tool_is_told_to_the_model_once() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let host = Host::with_provider(
        support::scripted_model().await,
        Some(support::declaration(&mcp)),
    )
    .await;
    host.grant_budget(&[support::SEARCH, support::SIBLING])
        .await;
    host.wait_ready("budget").await;
    let open = host.create("budget").await;
    host.turn("budget", &open, "Bonjour").await;

    host.grant_budget(&[support::SEARCH]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let request = host.turn("budget", &open, "Encore").await;
    let sent = request["messages"].to_string();
    assert_eq!(sent.matches("Note from the host").count(), 1, "{sent}");
    assert!(sent.contains(&wire(support::SIBLING)), "{sent}");
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    let events = host
        .personas
        .service(&found)
        .unwrap()
        .history()
        .replay(open.parse().unwrap(), None, u64::MAX >> 1)
        .await
        .unwrap();
    let told: Vec<_> = events
        .into_iter()
        .filter(|e| e.kind == "command.result")
        .filter(|e| e.payload["name"] == "mcp_tools" || e.payload["name"] == "tools_changed")
        .map(|e| (e.payload["name"].clone(), e.payload["data"].clone()))
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        told[0].1["removed"],
        json!([wire(support::SIBLING)]),
        "{told:?}"
    );
    host.personas.close().await;
}

// Given a conversation using two tools of a server
// When the server itself stops offering one, then the owner writes again
// Then the model is told which one is gone before it answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_the_server_drops_is_told_to_the_model() {
    let listed = Arc::new(std::sync::Mutex::new(vec![
        support::SEARCH,
        support::SIBLING,
    ]));
    let mcp = support::mcp_server_listing(Arc::clone(&listed), None).await;
    let host = Host::with_provider(
        support::scripted_model().await,
        Some(support::declaration(&mcp)),
    )
    .await;
    host.grant_budget(&[support::SEARCH, support::SIBLING])
        .await;
    host.wait_ready("budget").await;
    let open = host.create("budget").await;
    host.turn("budget", &open, "Bonjour").await;

    *listed.lock().unwrap() = vec![support::SEARCH];
    let call = format!("call {} q", wire(support::SEARCH));
    host.turn_all("budget", &open, &call).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let request = host.turn("budget", &open, "Encore").await;
    let sent = request["messages"].to_string();
    assert_eq!(sent.matches("Note from the host").count(), 1, "{sent}");
    assert!(sent.contains(&wire(support::SIBLING)), "{sent}");
    host.personas.close().await;
}

// Given a conversation that has used a tool of a server
// When the owner points the server at one whose tool of that name takes other inputs
// Then the model and the conversation are told that tool changed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_whose_inputs_changed_is_told_too() {
    let former = fixture(&[support::SEARCH]).await;
    let other = support::mcp_server_changing(&["searxng_web_search#query"], None).await;
    let host = Host::with_provider(
        support::scripted_model().await,
        Some(support::declaration(&former)),
    )
    .await;
    host.grant_budget(&[support::SEARCH]).await;
    host.wait_ready("budget").await;
    let open = host.create("budget").await;
    host.turn("budget", &open, "Bonjour").await;

    let revision = host.mcp_state().await["revision"].clone();
    let url = format!("{}/mcp", other.uri());
    let response = host
        .owner(
            "PUT",
            &format!("{MCP}/searxng"),
            &json!({"revision": revision,
                "server": {"type": "http", "url": url, "enabled": true}}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let request = host.turn("budget", &open, "Encore").await;
    let sent = request["messages"].to_string();
    assert!(sent.contains("changed"), "{sent}");
    assert_eq!(
        host.tool_notes(&open).await,
        [json!({"changed": [wire(support::SEARCH)]})]
    );
    host.personas.close().await;
}

// Given a persona's declared servers that cannot be read
// When the owner deletes a secret
// Then nothing is deleted until confirmed, and the answer says what could not be read
#[tokio::test]
async fn a_secret_is_not_deleted_blind() {
    let host = Host::new().await;
    store_secret(&host.dirs, "search_token", "good");
    std::fs::write(host.dirs.config_dir.join("persona-mcp.json"), "{ not json").unwrap();
    let secret = "/api/v1/admin/secrets/search_token";
    let refused = host.owner("DELETE", secret, &Value::Null).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let refused = json_body(refused).await;
    assert_eq!(refused["errors"][0]["code"], "unreadable", "{refused}");
    assert!(
        refused.to_string().contains("persona-mcp.json"),
        "{refused}"
    );
    let confirmed = format!("{secret}?confirm=true");
    let deleted = host.owner("DELETE", &confirmed, &Value::Null).await;
    assert!(deleted.status().is_success());
}

/// A server offering [`support::SEARCH`] that takes `delay` to answer each request.
async fn delayed(delay: Duration) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let Some(id) = body.get("id").cloned() else {
                return ResponseTemplate::new(202);
            };
            let result = if body["method"] == "initialize" {
                json!({"protocolVersion": body["params"]["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "slow", "version": "1"}})
            } else {
                json!({"tools": [{"name": support::SEARCH, "description": "slow",
                    "inputSchema": {"type": "object"}}]})
            };
            ResponseTemplate::new(200)
                .set_body_json(json!({"jsonrpc": "2.0", "id": id, "result": result}))
                .set_delay(delay)
        })
        .mount(&server)
        .await;
    server
}

// Given a server that works, a slow replacement saved, then a third address that fails later
// When the slow one is ready while the third is still being prepared
// Then the slow one is never put in service: the first stays, with the third's reason told
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_superseded_server_is_never_put_in_service() {
    let first = fixture(&[support::SEARCH]).await;
    let slow = delayed(Duration::from_millis(600)).await;
    let broken = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500).set_delay(Duration::from_secs(4)))
        .mount(&broken)
        .await;
    let host = Host::with_provider(
        support::scripted_model().await,
        Some(support::declaration(&first)),
    )
    .await;
    host.grant_budget(&[support::SEARCH]).await;
    host.wait_ready("budget").await;

    let save = async |url: String, after: u64| {
        tokio::time::sleep(Duration::from_millis(after)).await;
        let revision = host.mcp_state().await["revision"].clone();
        let response = host
            .owner(
                "PUT",
                &format!("{MCP}/searxng"),
                &json!({"revision": revision,
                "server": {"type": "http", "url": url, "enabled": true}}),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        json_body(response).await
    };
    let (_, third) = tokio::join!(
        save(format!("{}/mcp", slow.uri()), 0),
        save(format!("{}/mcp", broken.uri()), 300),
    );
    assert_eq!(third["not_in_service"][0]["kept_former"], true, "{third}");
    let (_, calls) = host
        .mcp_turn("budget", &wire(support::SEARCH), &first)
        .await;
    assert_eq!(calls, [support::SEARCH]);
    host.personas.close().await;
}
