//! The Coordinator's `mcp_propose`: nothing is written before the owner accepts, his token goes
//! from the page to the vault and nowhere else, and accepting cut part way is finished by
//! accepting again.

use super::*;

const TEST: &str = "/api/v1/admin/mcp-test";
const MCP: &str = "/api/v1/admin/mcp";
/// What the owner types in the proposal's password field: looked for everywhere afterwards.
const TOKEN_TYPED: &str = "zz9-owner-token-7f3a9c2e5b1d4860";

async fn coordinator() -> (Host, String) {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    (host, id)
}

async fn draft(host: &Host, id: &str, args: Value) -> (Vec<Value>, String) {
    let requests = host
        .turn_all("coordinator", id, &format!("call mcp_propose {args}"))
        .await;
    let result = tool_result(requests.last().unwrap());
    (requests, result)
}

fn declarations(host: &Host) -> Option<String> {
    std::fs::read_to_string(host.dirs.config_dir.join("persona-mcp.json")).ok()
}

fn coordinator_file(host: &Host) -> String {
    std::fs::read_to_string(host.dirs.personas_dir.join("coordinator.md")).unwrap()
}

fn secret_names(host: &Host) -> Vec<String> {
    assistant::secrets::list(&host.dirs.config_dir)
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

fn secret(host: &Host, name: &str) -> Option<String> {
    assistant::secrets::get(&host.dirs.config_dir, name).unwrap()
}

async fn revision(host: &Host) -> Value {
    json_body(host.read(MCP).await).await["revision"].clone()
}

async fn answer(host: &Host, path: &str, body: &Value) -> (StatusCode, Value) {
    let response = host.owner("POST", path, body).await;
    let status = response.status();
    (status, json_body(response).await)
}

fn args(url: &str) -> Value {
    json!({"id": "camofox", "url": url, "token_header": "Authorization",
           "tools": [support::SEARCH]})
}

/// The proposal of `args`, made in conversation `id`.
async fn proposed(host: &Host, id: &str, args: &Value) -> String {
    host.propose(id, &format!("call mcp_propose {args}")).await
}

async fn typed(host: &Host, proposal: &str, value: &str) -> Response {
    let path = format!("/api/v1/proposals/{proposal}/secret");
    host.owner("PUT", &path, &json!({"value": value})).await
}

/// Accepts what `proposal` shows now, by its choice, as `picked` corrects it.
async fn accept(host: &Host, proposal: &str, picked: Value) -> (StatusCode, Value) {
    let view = host.proposal(proposal).await;
    let mut body = json!({"shown": view["shown"], "choice": view["choices"][0]["id"]});
    if !picked.is_null() {
        body["edited"] = picked;
    }
    let path = format!("/api/v1/proposals/{proposal}/answer");
    let response = host.owner("POST", &path, &body).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

/// A server proposed, given its token and accepted for `persona` with `tools`.
async fn connected(host: &Host, id: &str, url: &str, persona: &str, tools: Value) -> String {
    let proposal = proposed(host, id, &args(url)).await;
    assert_eq!(
        typed(host, &proposal, TOKEN_TYPED).await.status(),
        StatusCode::NO_CONTENT
    );
    let (status, body) = accept(host, &proposal, json!({"persona": persona, "tools": tools})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    proposal
}

/// The tool `name` of a test's answer.
fn listed<'a>(body: &'a Value, name: &str) -> Option<&'a Value> {
    body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
}

fn warnings(view: &Value) -> String {
    view["warnings"].to_string()
}

/// Every file under `dir` that holds `needle`.
fn holding(dir: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, needle));
        } else if let Ok(bytes) = std::fs::read(&path)
            && bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        {
            found.push(path);
        }
    }
    found
}

// Given the Coordinator, whose definition grants it mcp_propose by default
// When it proposes a server with a token header
// Then it runs without asking a permission, the owner reads the address, the tools and who gets
//   them, and nothing is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_shows_the_server_and_writes_nothing() {
    let (host, id) = coordinator().await;
    let file = coordinator_file(&host);
    let (requests, result) = draft(&host, &id, args("https://camofox.example/mcp")).await;
    assert!(support::offered(&requests[0]).contains(&"mcp_propose".to_owned()));
    let told = tool_json(requests.last().unwrap());
    assert_eq!(told["saved"], false, "{result}");
    let view = host.proposal(told["proposal"].as_str().unwrap()).await;
    let lines = view["lines"].to_string();
    for shown in [
        "https://camofox.example/mcp",
        support::SEARCH,
        "coordinator",
    ] {
        assert!(lines.contains(shown), "{shown}: {lines}");
    }
    assert!(
        warnings(&view).contains("envoyé à https://camofox.example."),
        "{view}"
    );
    assert_eq!(view["choices"][0]["label"], "Enregistrer");
    assert_eq!(declarations(&host), None);
    assert_eq!(coordinator_file(&host), file);
    assert!(secret_names(&host).is_empty());
}

// Given a token the model puts in an argument, in a header, the address or a tool name
// When it drafts
// Then it is refused with a sentence sending the owner to the sheet, without repeating it; a
//   program run on the machine is sent to Administration
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_in_the_arguments_is_refused_and_a_program_is_left_to_administration() {
    let (host, id) = coordinator().await;
    let secret = "ghp_AbCdEf0123456789AbCdEf0123456789";
    let base = json!({"id": "camofox", "url": "https://camofox.example/mcp"});
    let with = |key: &str, value: Value| {
        let mut args = base.clone();
        args[key] = value;
        args
    };
    for args in [
        with(
            "headers",
            json!({"Authorization": format!("Bearer {secret}")}),
        ),
        with("headers", json!({"X-Key": secret})),
        with(
            "url",
            json!(format!("https://camofox.example/mcp?api_key={secret}")),
        ),
        with(
            "url",
            json!(format!("https://camofox.example/{secret}/mcp")),
        ),
        with(
            "url",
            json!(format!("https://me:{secret}@camofox.example/mcp")),
        ),
        with("tools", json!([secret])),
        with("token_header", json!(secret)),
        with("id", json!(secret)),
        with(secret, json!(true)),
    ] {
        let (_, result) = draft(&host, &id, args.clone()).await;
        assert!(result.contains("dans la proposition"), "{args}: {result}");
        assert!(!result.contains(secret), "{args}: {result}");
    }
    for args in [
        json!({"id": "camofox", "command": ["/usr/bin/node"]}),
        json!({"id": "camofox", "url": "stdio:/usr/bin/node"}),
    ] {
        let (_, result) = draft(&host, &id, args).await;
        assert!(result.contains("Administration"), "{result}");
    }
    assert_eq!(declarations(&host), None);
}

async fn answering(template: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(template)
        .mount(&server)
        .await;
    server
}

/// A server showing a certificate nobody vouches for.
fn untrusted() -> String {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key.into())
        .unwrap();
    let config = Arc::new(config);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut tls = rustls::ServerConnection::new(config.clone()).unwrap();
            let _ = tls.complete_io(&mut stream);
        }
    });
    format!("https://localhost:{port}/mcp")
}

// Given servers that refuse the token, ask for OAuth, are not MCP, redirect elsewhere, answer too
//   slowly or too much, show a bad certificate or are not there
// When the owner presses « Tester » with its token in the vault
// Then each is named, nothing is saved, and a redirect never carries the token away
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn testing_says_what_is_wrong_and_saves_nothing() {
    let (host, _) = coordinator().await;
    vault_support::store_secret(&host.dirs.config_dir, "mcp_camofox", TOKEN_TYPED);
    let sheet = |url: &str| json!({"url": url, "headers": {"Authorization": "Bearer {secret:mcp_camofox}"}});
    let elsewhere = answering(ResponseTemplate::new(200)).await;
    let cases = [
        (answering(ResponseTemplate::new(401)).await, "token_refused"),
        (answering(ResponseTemplate::new(403)).await, "token_refused"),
        (
            answering(ResponseTemplate::new(401).insert_header(
                "www-authenticate",
                "Bearer resource_metadata=\"https://a.example/.well-known/oauth\"",
            ))
            .await,
            "oauth",
        ),
        (
            answering(ResponseTemplate::new(200).set_body_raw("<html></html>", "text/html")).await,
            "not_mcp",
        ),
        (answering(ResponseTemplate::new(404)).await, "not_mcp"),
        (
            answering(
                ResponseTemplate::new(307)
                    .insert_header("location", format!("{}/mcp", elsewhere.uri())),
            )
            .await,
            "redirected",
        ),
        (
            answering(ResponseTemplate::new(200).set_delay(Duration::from_secs(60))).await,
            "unreachable",
        ),
        (
            answering(
                ResponseTemplate::new(200)
                    .set_body_raw(vec![b'a'; 20 * 1024 * 1024], "application/json"),
            )
            .await,
            "not_mcp",
        ),
    ];
    for (server, problem) in &cases {
        let url = format!("{}/mcp", server.uri());
        let (status, body) = answer(&host, TEST, &sheet(&url)).await;
        assert_eq!(status, StatusCode::OK, "{problem}: {body}");
        assert_eq!(body["ok"], false, "{problem}: {body}");
        assert_eq!(body["problem"], *problem, "{body}");
        assert!(!body.to_string().contains(TOKEN_TYPED), "{body}");
    }
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
    for (url, problem) in [
        (untrusted(), "certificate"),
        ("http://127.0.0.1:1/mcp".to_owned(), "unreachable"),
    ] {
        let (_, body) = answer(&host, TEST, &sheet(&url)).await;
        assert_eq!(body["problem"], problem, "{body}");
    }
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    let (_, body) = answer(&host, TEST, &sheet(&url)).await;
    assert_eq!(body["ok"], true, "{body}");
    assert!(listed(&body, support::SEARCH).is_some(), "{body}");
    let sent = mcp.received_requests().await.unwrap();
    assert_eq!(
        sent[0].headers["authorization"].to_str().unwrap(),
        format!("Bearer {TOKEN_TYPED}")
    );
    // Only a stored secret is ever sent: never a token in clear or a variable of Bosco's.
    for value in ["Bearer typed", "{env:HOME}"] {
        let body = json!({"url": url, "headers": {"Authorization": value}});
        let (status, body) = answer(&host, TEST, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{value}: {body}");
    }
    assert_eq!(declarations(&host), None);
}

// Given a proposal the owner gives its token, tries and accepts
// When the Coordinator then uses the server
// Then the secret, the server and the grant are written and the tool answers, and the token is in
//   no file, event, model request, log or answer: only in the vault and the server's header
#[tokio::test]
async fn the_token_goes_to_the_vault_and_to_the_server_and_nowhere_else() {
    let logs = log_capture::Capture::start();
    let (host, id) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    let proposal = proposed(&host, &id, &args(&url)).await;
    let (status, refused) = accept(&host, &proposal, Value::Null).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let before = host.proposal(&proposal).await;
    let response = typed(&host, &proposal, &format!("Bearer {TOKEN_TYPED}")).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(secret_names(&host), ["mcp_camofox"]);
    assert_eq!(secret(&host, "mcp_camofox").as_deref(), Some(TOKEN_TYPED));
    let view = host.proposal(&proposal).await;
    assert_ne!(view["shown"], before["shown"]);
    let held = &view["edit"]["headers"]["Authorization"];
    assert_eq!(held, "Bearer {secret:mcp_camofox}");
    let sheet = json!({"url": url, "headers": view["edit"]["headers"]});
    let (_, tested) = answer(&host, TEST, &sheet).await;
    assert_eq!(tested["ok"], true, "{tested}");
    let (status, body) = accept(&host, &proposal, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let file: Value = serde_json::from_str(&declarations(&host).unwrap()).unwrap();
    assert_eq!(
        file["camofox"]["withnav"]["headers"]["Authorization"],
        "Bearer {secret:mcp_camofox}"
    );
    assert!(coordinator_file(&host).contains("camofox"));
    assert_eq!(host.proposal(&proposal).await["state"], "accepted");
    let wire = format!("mcp__camofox__{}", support::SEARCH);
    let requests = host
        .turn_all("coordinator", &id, &format!("call {wire} q"))
        .await;
    assert!(support::offered(&requests[0]).contains(&wire));
    assert_eq!(support::calls(&mcp).await, [support::SEARCH]);
    let listed = json_body(host.read(MCP).await).await;
    let state = format!("{tested}{view}{listed}");
    let model: String = host
        .provider
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    let logged = logs.text();
    assert!(!logged.is_empty());
    for (what, text) in [("answers", state), ("model", model), ("logs", logged)] {
        assert!(!text.contains(TOKEN_TYPED), "{what}: {text}");
    }
    assert_eq!(
        holding(host._root.path(), TOKEN_TYPED),
        Vec::<std::path::PathBuf>::new()
    );
}

// Given proposals that were given their token
// When one is corrected for the same address, then for another, and the last is refused
// Then the correction keeps the token, the other address does not, and no secret stays
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_replaced_proposal_erases_the_token_it_stored() {
    let (host, id) = coordinator().await;
    let mut asked = args("https://camofox.example/mcp");
    let first = proposed(&host, &id, &asked).await;
    typed(&host, &first, TOKEN_TYPED).await;
    asked["persona"] = json!("budget");
    let corrected = proposed(&host, &id, &asked).await;
    assert_eq!(host.proposal(&first).await["state"], "replaced");
    let view = host.proposal(&corrected).await;
    let held = &view["edit"]["headers"]["Authorization"];
    assert_eq!(held, "Bearer {secret:mcp_camofox}", "{view}");
    assert_eq!(secret_names(&host), ["mcp_camofox"]);

    asked["url"] = json!("https://other.example/mcp");
    let moved = proposed(&host, &id, &asked).await;
    assert!(secret_names(&host).is_empty());
    let view = host.proposal(&moved).await;
    assert_eq!(view["edit"]["headers"], json!({}), "{view}");
    assert_eq!(
        typed(&host, &corrected, "late").await.status(),
        StatusCode::CONFLICT
    );

    typed(&host, &moved, TOKEN_TYPED).await;
    let view = host.proposal(&moved).await;
    let refused = host.answer(&moved, &view["shown"], "refuse").await;
    assert_eq!(refused.status(), StatusCode::NO_CONTENT);
    assert!(secret_names(&host).is_empty());
    assert_eq!(declarations(&host), None);

    // A declaration names it, as after an acceptance cut short: refusing leaves it.
    let declared = proposed(&host, &id, &asked).await;
    typed(&host, &declared, TOKEN_TYPED).await;
    let entry = json!({"camofox": {"withnav": {"type": "http", "url": "https://other.example/mcp",
        "headers": {"Authorization": "Bearer {secret:mcp_camofox}"}}}});
    std::fs::write(
        host.dirs.config_dir.join("persona-mcp.json"),
        entry.to_string(),
    )
    .unwrap();
    let view = host.proposal(&declared).await;
    host.answer(&declared, &view["shown"], "refuse").await;
    assert_eq!(secret_names(&host), ["mcp_camofox"]);
}

// Given a server and a secret of the proposal's name already there
// When the owner accepts another
// Then he is told it replaces the server, the secret gets another name, and the earlier one stays
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_server_or_secret_is_never_overwritten_in_silence() {
    let (host, id) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    vault_support::store_secret(&host.dirs.config_dir, "mcp_camofox", "kept-by-hand");
    connected(&host, &id, &url, "coordinator", json!([support::SEARCH])).await;
    assert_eq!(secret_names(&host), ["mcp_camofox", "mcp_camofox_2"]);
    assert_eq!(
        secret(&host, "mcp_camofox").as_deref(),
        Some("kept-by-hand")
    );

    let again = proposed(&host, &id, &args(&url)).await;
    typed(&host, &again, "another-token").await;
    let view = host.proposal(&again).await;
    assert_eq!(view["choices"][0]["id"], "replace", "{view}");
    assert!(warnings(&view).contains("déjà déclaré"), "{view}");
    let refused = host.answer(&again, &view["shown"], "accept").await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = accept(&host, &again, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        secret_names(&host),
        ["mcp_camofox", "mcp_camofox_2", "mcp_camofox_3"]
    );
}

// Given an acceptance that cannot be made: a persona that does not exist, a tool the server does
//   not offer, a server that refuses the token
// When the owner accepts
// Then nothing is written and the proposal stays open
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acceptance_that_cannot_be_made_writes_nothing() {
    let (host, id) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let refusing = answering(ResponseTemplate::new(401)).await;
    let file = coordinator_file(&host);
    let proposal = proposed(&host, &id, &args(&format!("{}/mcp", mcp.uri()))).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    for picked in [
        json!({"persona": "nobody", "tools": [support::SEARCH]}),
        json!({"persona": "coordinator", "tools": ["not_a_tool_of_it"]}),
    ] {
        let (status, body) = accept(&host, &proposal, picked.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{picked}: {body}");
    }
    assert_eq!(host.proposal(&proposal).await["state"], "open");
    let proposal = proposed(&host, &id, &args(&format!("{}/mcp", refusing.uri()))).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    let (status, body) = accept(&host, &proposal, Value::Null).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["message"], "token_refused");
    assert_eq!(declarations(&host), None);
    assert_eq!(coordinator_file(&host), file);
}

// Given a proposal shown on two devices
// When both accept it at once
// Then it is applied once
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_acceptances_at_once_make_one_server() {
    let (host, id) = coordinator().await;
    let mcp = fixture(&[support::SEARCH]).await;
    let proposal = proposed(&host, &id, &args(&format!("{}/mcp", mcp.uri()))).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    let shown = host.proposal(&proposal).await["shown"].clone();
    let (one, two) = tokio::join!(
        host.answer(&proposal, &shown, "accept"),
        host.answer(&proposal, &shown, "accept")
    );
    let mut statuses = [one.status(), two.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
    assert_eq!(secret_names(&host), ["mcp_camofox"]);
}

// Given an acceptance the host was stopped in the middle of, with the declaration written and
//   nothing granted
// When the owner accepts again
// Then he is told the server is declared, and accepting finishes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acceptance_cut_after_the_declaration_is_finished_by_accepting_again() {
    let (host, id) = coordinator().await;
    let mcp = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", mcp.uri());
    let proposal = proposed(&host, &id, &args(&url)).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    let headers = json!({"Authorization": "Bearer {secret:mcp_camofox}"});
    let entry = json!({"camofox": {"withnav": {"type": "http", "url": url, "headers": headers}}});
    std::fs::write(
        host.dirs.config_dir.join("persona-mcp.json"),
        entry.to_string(),
    )
    .unwrap();
    let host = host.restart().await;
    let view = host.proposal(&proposal).await;
    assert_eq!(view["choices"][0]["id"], "replace", "{view}");
    let (status, body) = accept(&host, &proposal, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(coordinator_file(&host).contains("camofox"));
    assert_eq!(secret_names(&host), ["mcp_camofox"]);
}

// Given the Administration form's token field
// When the owner adds a server with a token, and another save needs a confirmation first
// Then the token is stored under a name made from the id and written as a reference; a save that
//   is not made stores nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_administration_form_takes_a_token_and_names_it() {
    let (host, _) = coordinator().await;
    let body = json!({"revision": revision(&host).await, "id": "camofox", "type": "http",
        "url": "https://camofox.example/mcp",
        "token": {"header": "Authorization", "value": TOKEN_TYPED}});
    let (status, saved) = answer(&host, MCP, &body).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert!(!saved.to_string().contains(TOKEN_TYPED), "{saved}");
    let file: Value = serde_json::from_str(&declarations(&host).unwrap()).unwrap();
    assert_eq!(
        file["camofox"]["withnav"]["headers"]["Authorization"],
        "Bearer {secret:mcp_camofox}"
    );
    assert_eq!(secret_names(&host), ["mcp_camofox"]);

    let before = declarations(&host);
    let moved = json!({"revision": revision(&host).await, "url": "https://other.example/mcp",
        "token": {"header": "X-Api-Key", "value": "other-token"}});
    let response = host.owner("PUT", &format!("{MCP}/camofox"), &moved).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(declarations(&host), before);
    assert_eq!(secret_names(&host), ["mcp_camofox"]);

    let mut confirmed = moved.clone();
    confirmed["confirm_origin"] = json!(true);
    let response = host
        .owner("PUT", &format!("{MCP}/camofox"), &confirmed)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let file: Value = serde_json::from_str(&declarations(&host).unwrap()).unwrap();
    assert_eq!(
        file["camofox"]["withnav"]["headers"]["X-Api-Key"],
        "{secret:mcp_camofox_2}"
    );
}

// Given tools the server describes, one declared read-only with a long description
// When the owner presses « Tester »
// Then each comes with the server's words cut at 120 characters and whether it only reads
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_tells_what_each_tool_does_and_whether_it_acts() {
    let (host, _) = coordinator().await;
    let long: &'static str = Box::leak(format!("look|{}", "é".repeat(300)).into_boxed_str());
    let mcp = fixture(&["click", long]).await;
    let sheet = json!({"url": format!("{}/mcp", mcp.uri())});
    let (_, body) = answer(&host, TEST, &sheet).await;
    let click = listed(&body, "click").unwrap();
    assert_eq!(click["description"], "fixture tool", "{body}");
    assert_eq!(click["read_only"], false);
    let look = listed(&body, "look").unwrap();
    assert_eq!(look["read_only"], true, "{body}");
    assert_eq!(
        look["description"].as_str().unwrap(),
        format!("{}…", "é".repeat(120))
    );
}

// Given a declaration naming a secret that is not stored, under the name a token would take
// When the owner gives a proposal its token
// Then the token gets another name, so the other server never receives it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_another_declaration_waits_for_is_not_free() {
    let (host, id) = coordinator().await;
    std::fs::write(
        host.dirs.config_dir.join("persona-mcp.json"),
        r#"{"other":{"withnav":{"type":"http","url":"http://127.0.0.1:1/mcp","headers":{"Authorization":"Bearer {secret:mcp_camofox}"}}}}"#,
    )
    .unwrap();
    let proposal = proposed(&host, &id, &args("https://camofox.example/mcp")).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    assert_eq!(secret_names(&host), ["mcp_camofox_2"]);
}

// Given Budget granted a tool of a server
// When the owner replaces that server by another, ticking a tool for the Coordinator
// Then the proposal names Budget, and after he accepts Budget keeps nothing of the former
//   server, on disk and in service, while the Coordinator has what was ticked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_server_withdraws_the_former_grants() {
    let (host, id) = coordinator().await;
    let former = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", former.uri());
    connected(&host, &id, &url, "budget", json!([support::SEARCH])).await;
    let other = fixture(&[support::SEARCH, support::SIBLING]).await;
    let proposal = proposed(&host, &id, &args(&format!("{}/mcp", other.uri()))).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    let view = host.proposal(&proposal).await;
    assert!(warnings(&view).contains("(budget)"), "{view}");
    let (status, body) = accept(&host, &proposal, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let budget = std::fs::read_to_string(host.dirs.personas_dir.join("budget.md")).unwrap();
    assert!(!budget.contains("camofox"), "{budget}");
    assert!(coordinator_file(&host).contains("camofox"));
    let id = host.create("budget").await;
    let requests = host.turn_all("budget", &id, "Bonjour").await;
    let offered = support::offered(&requests[0]);
    assert!(
        !offered.iter().any(|t| t.starts_with("mcp__camofox")),
        "{offered:?}"
    );
}

// Given Budget granted a whole server
// When the owner replaces it
// Then the whole grant is withdrawn
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_server_withdraws_a_whole_grant() {
    let (host, id) = coordinator().await;
    let former = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", former.uri());
    connected(&host, &id, &url, "coordinator", json!([])).await;
    let view = host.definition().await;
    host.save(
        "budget",
        &with_mcp(
            &view,
            json!([{"server": "camofox", "whole": true, "tools": []}]),
        ),
    )
    .await;
    let other = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", other.uri());
    connected(&host, &id, &url, "coordinator", json!([])).await;
    let budget = std::fs::read_to_string(host.dirs.personas_dir.join("budget.md")).unwrap();
    assert!(!budget.contains("camofox"), "{budget}");
}

// Given an approved workflow that calls a tool of a server
// When the owner replaces the server and gives the workflow's persona that same tool again
// Then the proposal names the workflow, and its next run is refused without reaching the new one
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_does_not_run_blindly_on_a_replaced_server() {
    let (host, id) = coordinator().await;
    let former = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", former.uri());
    connected(&host, &id, &url, "budget", json!([support::SEARCH])).await;
    host.personas
        .service(Persona::Budget)
        .unwrap()
        .wait_for_mcp()
        .await;
    host.activate(&json!({
        "lang": 1, "kind": "workflow", "id": "veille", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"body": {"type": "string"}},
        "steps": [
            {"id": "page", "tool": {"server": "camofox", "name": support::SEARCH,
                "arguments": {"text": "'q'"},
                "text": {"max_bytes": 200, "too_long": "refuse"}}},
            {"id": "say", "output": {"body": "page.text"}}
        ]
    }))
    .await;
    let other = fixture(&[support::SEARCH]).await;
    let proposal = proposed(&host, &id, &args(&format!("{}/mcp", other.uri()))).await;
    typed(&host, &proposal, TOKEN_TYPED).await;
    let view = host.proposal(&proposal).await;
    assert!(warnings(&view).contains("(veille)"), "{view}");
    let picked = json!({"persona": "budget", "tools": [support::SEARCH]});
    let (status, body) = accept(&host, &proposal, picked).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    host.personas
        .service(Persona::Budget)
        .unwrap()
        .wait_for_mcp()
        .await;
    let (_, state) = host.note_state("veille", "A", "note").await;
    assert_eq!(state, "failed");
    assert!(support::calls(&other).await.is_empty());
}
