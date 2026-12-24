//! The Coordinator's `mcp_draft` and the sheet it opens: the draft writes nothing, the token goes
//! from the page to the vault and nowhere else, and a save is the secret, the server and the
//! grants together or nothing.

use std::io::Write;
use std::sync::Mutex;

use super::*;

const TEST: &str = "/api/v1/admin/mcp-test";
const INSTALL: &str = "/api/v1/admin/mcp-install";
const MCP: &str = "/api/v1/admin/mcp";
/// What the owner types in the sheet's password field: looked for everywhere afterwards.
const TOKEN_TYPED: &str = "zz9-owner-token-7f3a9c2e5b1d4860";

async fn coordinator() -> (Host, String) {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("coordinator").await;
    (host, id)
}

async fn draft(host: &Host, id: &str, args: Value) -> (Vec<Value>, String) {
    let requests = host
        .turn_all("coordinator", id, &format!("call mcp_draft {args}"))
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

async fn revision(host: &Host) -> Value {
    json_body(host.read(MCP).await).await["revision"].clone()
}

async fn answer(host: &Host, path: &str, body: &Value) -> (StatusCode, Value) {
    let response = host.owner("POST", path, body).await;
    let status = response.status();
    (status, json_body(response).await)
}

fn sheet(url: &str, token: &str) -> Value {
    json!({"id": "camofox", "url": url, "token_header": "Authorization", "token": token})
}

async fn install(host: &Host, url: &str, token: &str, extra: Value) -> (StatusCode, Value) {
    let mut body = sheet(url, token);
    body["revision"] = revision(host).await;
    body["persona"] = json!("coordinator");
    body["tools"] = json!([support::SEARCH]);
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    answer(host, INSTALL, &body).await
}

/// The tool `name` of a test's answer.
fn listed<'a>(body: &'a Value, name: &str) -> Option<&'a Value> {
    body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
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

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// Given the Coordinator, whose definition grants it mcp_draft by default
// When it prepares a server with a token header
// Then it runs without asking a permission, answers a draft on the declarations' revision, and
//   nothing is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_prepares_a_server_and_writes_nothing() {
    let (host, id) = coordinator().await;
    let file = coordinator_file(&host);
    let (requests, result) = draft(
        &host,
        &id,
        json!({"id": "camofox", "url": "https://camofox.example/mcp",
               "token_header": "Authorization", "tools": ["browse"]}),
    )
    .await;
    assert!(support::offered(&requests[0]).contains(&"mcp_draft".to_owned()));
    let draft = tool_json(requests.last().unwrap());
    assert_eq!(draft["saved"], false, "{result}");
    assert_eq!(draft["draft"]["id"], "camofox");
    assert_eq!(draft["draft"]["persona"], "coordinator");
    assert_eq!(draft["draft"]["token_header"], "Authorization");
    assert_eq!(draft["draft"]["tools"], json!(["browse"]));
    assert_eq!(draft["draft"]["base_revision"], revision(&host).await);
    assert!(result.contains("à ouvrir dans la page"), "{result}");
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
        assert!(result.contains("dans la fiche"), "{args}: {result}");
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
// When the owner presses « Tester »
// Then each is named, nothing is saved, and a redirect never carries the token away
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn testing_says_what_is_wrong_and_saves_nothing() {
    let (host, _) = coordinator().await;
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
        let (status, body) = answer(&host, TEST, &sheet(&url, TOKEN_TYPED)).await;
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
        let (_, body) = answer(&host, TEST, &sheet(&url, TOKEN_TYPED)).await;
        assert_eq!(body["problem"], problem, "{body}");
    }
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let (_, body) = answer(
        &host,
        TEST,
        &sheet(&format!("{}/mcp", mcp.uri()), TOKEN_TYPED),
    )
    .await;
    assert_eq!(body["ok"], true, "{body}");
    assert!(listed(&body, support::SEARCH).is_some(), "{body}");
    let sent = mcp.received_requests().await.unwrap();
    assert_eq!(
        sent[0].headers["authorization"].to_str().unwrap(),
        format!("Bearer {TOKEN_TYPED}")
    );
    // A token that would name a variable of Bosco's environment is never sent.
    let (status, body) = answer(
        &host,
        TEST,
        &sheet(&format!("{}/mcp", mcp.uri()), "{env:HOME}"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(declarations(&host), None);
    assert!(secret_names(&host).is_empty());
}

// Given a draft the owner saves with the token typed in the sheet
// When it is saved, then used by the Coordinator
// Then the secret, the server and the grant are written and the tool answers, and the token is in
//   no file, event, model request, log or answer: only in the vault and the server's header
#[tokio::test]
async fn the_token_goes_to_the_vault_and_to_the_server_and_nowhere_else() {
    let logs = Logs::default();
    let written = logs.clone();
    let _capture = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_env_filter("trace,rmcp=off,withnav_harness::mcp=off")
            .with_writer(move || written.clone())
            .finish(),
    );
    let (host, id) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    draft(
        &host,
        &id,
        json!({"id": "camofox", "url": url, "token_header": "Authorization"}),
    )
    .await;
    let (status, tested) = answer(&host, TEST, &sheet(&url, TOKEN_TYPED)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, saved) = install(&host, &url, TOKEN_TYPED, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["secret"], "mcp_camofox");
    let file: Value = serde_json::from_str(&declarations(&host).unwrap()).unwrap();
    assert_eq!(
        file["camofox"]["withnav"]["headers"]["Authorization"],
        "Bearer {secret:mcp_camofox}"
    );
    assert!(coordinator_file(&host).contains("camofox"));
    assert_eq!(secret_names(&host), ["mcp_camofox"]);
    assert_eq!(
        assistant::secrets::get(&host.dirs.config_dir, "mcp_camofox")
            .unwrap()
            .as_deref(),
        Some(TOKEN_TYPED)
    );
    let wire = format!("mcp__camofox__{}", support::SEARCH);
    let requests = host
        .turn_all("coordinator", &id, &format!("call {wire} q"))
        .await;
    assert!(support::offered(&requests[0]).contains(&wire));
    assert_eq!(support::calls(&mcp).await, [support::SEARCH]);
    let listed = json_body(host.read(MCP).await).await;
    let state = format!("{tested}{saved}{listed}");
    let model: String = host
        .provider
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    let logged = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(!logged.is_empty());
    for (what, text) in [("answers", state), ("model", model), ("logs", logged)] {
        assert!(!text.contains(TOKEN_TYPED), "{what}: {text}");
    }
    assert_eq!(
        holding(host._root.path(), TOKEN_TYPED),
        Vec::<std::path::PathBuf>::new()
    );
}

// Given a server and a secret of the sheet's name already there
// When the owner saves
// Then nothing is overwritten unless he says so: the server is refused until `replace`, the
//   secret gets another name, and the earlier one stays
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_server_or_secret_is_never_overwritten_in_silence() {
    let (host, _) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    vault_support::store_secret(&host.dirs.config_dir, "mcp_camofox", "kept-by-hand");
    let (status, saved) = install(&host, &url, TOKEN_TYPED, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["secret"], "mcp_camofox_2");
    let value = |name: &str| assistant::secrets::get(&host.dirs.config_dir, name).unwrap();
    assert_eq!(value("mcp_camofox").as_deref(), Some("kept-by-hand"));

    let before = declarations(&host);
    let (status, refused) = install(&host, &url, "another-token", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "mcp_exists");
    assert_eq!(declarations(&host), before);
    assert_eq!(value("mcp_camofox_2").as_deref(), Some(TOKEN_TYPED));
    assert_eq!(secret_names(&host), ["mcp_camofox", "mcp_camofox_2"]);

    let (status, saved) = install(&host, &url, "another-token", json!({"replace": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["secret"], "mcp_camofox_3");
    assert_eq!(
        secret_names(&host),
        ["mcp_camofox", "mcp_camofox_2", "mcp_camofox_3"]
    );
}

// Given a save that cannot be finished: a persona that does not exist, a tool the server does not
//   offer, a server that refuses the token, a draft made before the file changed, a locked vault
// When the owner saves
// Then nothing at all is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_writes_everything_or_nothing() {
    let (host, _) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    let refusing = answering(ResponseTemplate::new(401)).await;
    let file = coordinator_file(&host);
    for extra in [
        json!({"persona": "nobody"}),
        json!({"tools": ["not_a_tool_of_it"]}),
        json!({"url": format!("{}/mcp", refusing.uri())}),
        json!({"revision": "sha256:00"}),
        json!({"id": "Bad Id"}),
    ] {
        let (status, body) = install(&host, &url, TOKEN_TYPED, extra.clone()).await;
        assert!(status.is_client_error(), "{extra}: {status} {body}");
        assert!(!body.to_string().contains(TOKEN_TYPED), "{body}");
        assert_eq!(declarations(&host), None, "{extra}");
        assert!(secret_names(&host).is_empty(), "{extra}");
        assert_eq!(coordinator_file(&host), file, "{extra}");
    }
}

// Given two saves of the same server pressed at once
// When both run
// Then one is saved and the other refused, with one secret and no trace of the loser
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_saves_at_once_make_one_server() {
    let (host, _) = coordinator().await;
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", mcp.uri());
    let (one, two) = tokio::join!(
        install(&host, &url, "first-token", json!({})),
        install(&host, &url, "second-token", json!({}))
    );
    let mut statuses = [one.0, two.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::CREATED, StatusCode::CONFLICT],
        "{} {}",
        one.1,
        two.1
    );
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

// Given a save the host was stopped in the middle of, with its secret and declaration written
// When Bosco starts again
// Then both are taken back and nothing is left of the save
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_cut_by_a_stop_is_taken_back_at_the_next_start() {
    let (host, _) = coordinator().await;
    let file = host.dirs.config_dir.join("persona-mcp.json");
    let after = r#"{"camofox":{"type":"http","url":"http://127.0.0.1:1/mcp"}}"#;
    vault_support::store_secret(&host.dirs.config_dir, "mcp_camofox", "half-saved");
    std::fs::write(&file, after).unwrap();
    let journal = host.dirs.config_dir.join(".mcp-install.json");
    let set_at = assistant::secrets::list(&host.dirs.config_dir).unwrap()[0]
        .set_at
        .clone();
    std::fs::write(
        &journal,
        json!({"secret": {"name": "mcp_camofox", "set_at": set_at},
               "changes": [{"file": file, "before": null, "after": after}]})
        .to_string(),
    )
    .unwrap();
    let host = host.restart().await;
    assert_eq!(declarations(&host), None);
    assert!(secret_names(&host).is_empty());
    assert!(!journal.exists());
}

// Given tools the server describes, one declared read-only with a long description
// When the owner presses « Tester »
// Then each comes with the server's words cut at 120 characters and whether it only reads
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_tells_what_each_tool_does_and_whether_it_acts() {
    let (host, _) = coordinator().await;
    let long: &'static str = Box::leak(format!("look|{}", "é".repeat(300)).into_boxed_str());
    let mcp = fixture(&["click", long]).await;
    let (_, body) = answer(
        &host,
        TEST,
        &sheet(&format!("{}/mcp", mcp.uri()), TOKEN_TYPED),
    )
    .await;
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

// Given a declaration naming a secret that is not stored, under the name a save would take
// When the owner saves a server with that name
// Then the token gets another name, so the other server never receives it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_another_declaration_waits_for_is_not_free() {
    let (host, _) = coordinator().await;
    let mcp = fixture(&[support::SEARCH]).await;
    std::fs::write(
        host.dirs.config_dir.join("persona-mcp.json"),
        r#"{"other":{"withnav":{"type":"http","url":"http://127.0.0.1:1/mcp","headers":{"Authorization":"Bearer {secret:mcp_camofox}"}}}}"#,
    )
    .unwrap();
    let (status, saved) =
        install(&host, &format!("{}/mcp", mcp.uri()), TOKEN_TYPED, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["secret"], "mcp_camofox_2");
}

// Given Budget granted a tool of a server
// When the owner replaces that server by another, ticking a tool for the Coordinator
// Then the test names Budget and what it holds, and after the save Budget keeps nothing of the
//   former server, on disk and in service, while the Coordinator has what was ticked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_server_withdraws_the_former_grants() {
    let (host, _) = coordinator().await;
    let former = fixture(&[support::SEARCH, support::SIBLING]).await;
    let (status, saved) = install(
        &host,
        &format!("{}/mcp", former.uri()),
        TOKEN_TYPED,
        json!({"persona": "budget", "tools": [support::SEARCH]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let other = fixture(&[support::SEARCH, support::SIBLING]).await;
    let url = format!("{}/mcp", other.uri());
    let (_, tested) = answer(&host, TEST, &sheet(&url, TOKEN_TYPED)).await;
    assert_eq!(
        tested["holders"],
        json!([{"persona": "budget", "tools": [support::SEARCH], "whole": false}]),
        "{tested}"
    );
    let (status, saved) = install(&host, &url, TOKEN_TYPED, json!({"replace": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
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

// Given the Coordinator's role
// Then it names the page's thing as the guide does, « la fiche »
#[test]
fn the_coordinator_calls_it_la_fiche() {
    let role = include_str!("../../assets/personas/coordinator.md");
    assert!(role.contains("la fiche") && !role.contains("la feuille"));
}

// Given Budget granted a whole server
// When the owner replaces it
// Then the whole grant is withdrawn
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_server_withdraws_a_whole_grant() {
    let (host, _) = coordinator().await;
    let former = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", former.uri());
    let (status, _) = install(&host, &url, TOKEN_TYPED, json!({"tools": []})).await;
    assert_eq!(status, StatusCode::CREATED);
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
    let (_, tested) = answer(&host, TEST, &sheet(&url, TOKEN_TYPED)).await;
    assert_eq!(
        tested["holders"],
        json!([{"persona": "budget", "tools": [], "whole": true}]),
        "{tested}"
    );
    let (status, saved) = install(&host, &url, TOKEN_TYPED, json!({"replace": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let budget = std::fs::read_to_string(host.dirs.personas_dir.join("budget.md")).unwrap();
    assert!(!budget.contains("camofox"), "{budget}");
}

// Given an approved workflow that calls a tool of a server
// When the owner replaces the server and gives the workflow's persona that same tool again
// Then the test names the workflow, and its next run is refused without reaching the new server
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_does_not_run_blindly_on_a_replaced_server() {
    let (host, _) = coordinator().await;
    let former = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", former.uri());
    let budget = json!({"persona": "budget", "tools": [support::SEARCH]});
    let (status, saved) = install(&host, &url, TOKEN_TYPED, budget.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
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
    let url = format!("{}/mcp", other.uri());
    let (_, tested) = answer(&host, TEST, &sheet(&url, TOKEN_TYPED)).await;
    assert_eq!(tested["workflows"], json!(["veille"]), "{tested}");
    let mut replace = budget;
    replace["replace"] = json!(true);
    let (status, saved) = install(&host, &url, TOKEN_TYPED, replace).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    host.personas
        .service(Persona::Budget)
        .unwrap()
        .wait_for_mcp()
        .await;
    let (_, state) = host.note_state("veille", "A", "note").await;
    assert_eq!(state, "failed");
    assert!(support::calls(&other).await.is_empty());
}

// Given two approved workflows that call a tool of a server
// When the owner replaces the server and the right of the second cannot be withdrawn
// Then the former server stays, and the refusal names the workflow that lost its right
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_types)] // Only outside of the store can a write be made to fail.
async fn a_replacement_that_fails_at_its_end_names_the_workflows_it_touched() {
    let (host, _) = coordinator().await;
    let former = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", former.uri());
    let budget = json!({"persona": "budget", "tools": [support::SEARCH]});
    let (status, saved) = install(&host, &url, TOKEN_TYPED, budget.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let service = host.personas.service(Persona::Budget).unwrap();
    service.wait_for_mcp().await;
    for id in ["alpha", "beta"] {
        host.activate(&json!({
            "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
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
    }
    let declared = std::fs::read(host.dirs.config_dir.join("persona-mcp.json")).unwrap();
    rusqlite::Connection::open(host.dirs.engine_db())
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER kept BEFORE UPDATE OF revoked_at ON grant_right
             WHEN NEW.holder_id='beta' BEGIN SELECT RAISE(ABORT, 'kept'); END",
        )
        .unwrap();
    let other = fixture(&[support::SEARCH]).await;
    let url = format!("{}/mcp", other.uri());
    let mut replace = budget;
    replace["replace"] = json!(true);
    let (status, refused) = install(&host, &url, TOKEN_TYPED, replace).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{refused}");
    assert_eq!(refused["code"], "mcp_rights_withdrawn", "{refused}");
    assert_eq!(refused["errors"][0]["message"], "alpha", "{refused}");
    let now = std::fs::read(host.dirs.config_dir.join("persona-mcp.json")).unwrap();
    assert_eq!(now, declared, "the former server stays declared");
}
