//! The engine host's web routes, through the router as a browser or a script reaches them.

use std::time::{Duration, SystemTime};

use assistant::AssistantDirs;
use assistant::pairing::{CODE_TTL, PairingStore, SESSION_TTL};
use assistant::web::{Class, HostConfig, HostState, ROUTES, Route, router};
use assistant_engine::{Engine, demo};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[path = "support/vault.rs"]
mod vault_support;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const PROBLEM: &str = "application/problem+json";

struct Host {
    dir: tempfile::TempDir,
    app: Router,
    engine: Engine,
}

/// The directories of a test host whose database and settings sit at `root`.
fn host_dirs(root: &std::path::Path) -> AssistantDirs {
    let mut dirs = AssistantDirs::under(root).unwrap();
    dirs.data_dir = root.to_path_buf();
    dirs.config_dir = root.join("config");
    dirs
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn config(public_origin: Option<&str>) -> HostConfig {
    HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: public_origin.map(str::to_owned),
    }
}

impl Host {
    async fn new() -> Self {
        Self::with(config(None), |state| state).await
    }

    async fn with(config: HostConfig, adjust: impl FnOnce(HostState) -> HostState) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        std::fs::write(demo::marker(&path), "demo\n").unwrap();
        demo::seed(&path, SystemTime::now()).await.unwrap();
        let engine = Engine::open(&path).unwrap();
        engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
        let state = HostState::new(
            engine.clone(),
            dir.path().join("browser.db"),
            TOKEN.into(),
            &config,
        )
        .unwrap()
        .with_assistant_dirs(&host_dirs(dir.path()));
        Self {
            app: router(adjust(state)),
            dir,
            engine,
        }
    }

    fn pairing(&self) -> PairingStore {
        PairingStore::open(&self.dir.path().join("browser.db")).unwrap()
    }

    fn code(&self) -> String {
        self.pairing().mint_code(now_ms()).unwrap()
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.app
            .clone()
            .oneshot(request.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap()
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Response {
        self.send("GET", path, "", headers).await
    }

    async fn exchange(&self, code: &str, origin: Option<&str>) -> Response {
        let body = json!({ "code": code }).to_string();
        match origin {
            Some(origin) => {
                self.send(
                    "POST",
                    "/api/v1/pair/exchange",
                    &body,
                    &[("origin", origin)],
                )
                .await
            }
            None => self.send("POST", "/api/v1/pair/exchange", &body, &[]).await,
        }
    }

    /// Propose the new workflow `id`, subscribed to the demonstration kind, and return its card.
    async fn propose(&self, id: &str, expression: &str) -> Value {
        let definition = json!({
            "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
            "sensitivity": "private", "inputs": [], "subscribe": [{"event": "demo.reading@1"}],
            "limits": {"allowance_s": 60}, "outputs": {"morning": {"type": "boolean"}},
            "steps": [{"id": "morning_check", "output": {"morning": expression}}]
        });
        match self
            .engine
            .propose_workflow(serde_json::to_vec(&definition).unwrap())
            .await
            .unwrap()
        {
            assistant_engine::Proposal::Proposed { card, .. } => {
                serde_json::to_value(card).unwrap()
            }
            other => panic!("refused: {other:?}"),
        }
    }

    /// Pair a browser and return its `Cookie` header.
    async fn pair(&self) -> String {
        let response = self.exchange(&self.code(), Some(ORIGIN)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        cookie.split_once("; ").unwrap().0.to_owned()
    }
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

const MCP_ADMIN: &str = "/api/v1/admin/mcp";

#[tokio::test]
async fn mcp_http_redacts_and_preserves_references_and_refuses_invalid_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("persona-mcp.json");
    let host = Host::with(config(None), |state| {
        state.with_config_dir(dir.path().into())
    })
    .await;
    let cookie = host.pair().await;
    let headers = [
        ("cookie", cookie.as_str()),
        ("origin", ORIGIN),
        ("x-assistant-request", "1"),
    ];
    let revision = json_body(host.get(MCP_ADMIN, &headers).await).await["revision"].clone();
    let draft = json!({"revision":revision,"id":"remote","url":"https://one.test/private-path","headers":{"Authorization":"Bearer {env:PRIVATE_REF}"}});
    let response = host
        .send("POST", MCP_ADMIN, &draft.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = json_body(response).await;
    for body in [
        created.clone(),
        json_body(host.get(MCP_ADMIN, &headers).await).await,
    ] {
        assert_eq!(
            body["servers"][0]["headers"],
            json!([{"name":"Authorization","set":true}])
        );
        assert!(!body.to_string().contains("PRIVATE_REF"));
        assert!(!body.to_string().contains("private-path"));
    }
    let saved = std::fs::read(&file).unwrap();
    let path = format!("{MCP_ADMIN}/remote");
    for (fields, status, code) in [
        (
            json!({"url":"https://two.test/new"}),
            StatusCode::CONFLICT,
            "mcp_origin_changed",
        ),
        (
            json!({"url":"https://user:planted-secret@two.test/new"}),
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
        ),
        (
            json!({"headers":{"Authorization":"planted-secret"}}),
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
        ),
    ] {
        let mut edit = fields;
        edit["revision"] = created["revision"].clone();
        let response = host.send("PUT", &path, &edit.to_string(), &headers).await;
        assert_eq!(response.status(), status);
        let body = json_body(response).await;
        assert_eq!(body["code"], code);
        assert!(!body.to_string().contains("planted-secret"));
        assert_eq!(std::fs::read(&file).unwrap(), saved);
    }
    let edit =
        json!({"revision":created["revision"],"url":"https://two.test/new","confirm_origin":true});
    let response = host.send("PUT", &path, &edit.to_string(), &headers).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        !json_body(response)
            .await
            .to_string()
            .contains("PRIVATE_REF")
    );
    let after: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(after["remote"]["withnav"]["headers"], draft["headers"]);
    let invalid = br#"{"planted-secret":{"type":"http","unknown":"private-value"}}"#;
    std::fs::write(&file, invalid).unwrap();
    for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
        let response = host
            .send(
                method,
                if matches!(method, "GET" | "POST") {
                    MCP_ADMIN
                } else {
                    &path
                },
                "{}",
                &headers,
            )
            .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = json_body(response).await;
        assert_eq!(body["code"], "mcp_unreadable");
        assert!(body.to_string().contains("field names omitted"));
        assert!(!body.to_string().contains("planted-secret"));
        assert!(!body.to_string().contains("private-value"));
        assert_eq!(std::fs::read(&file).unwrap(), invalid);
    }
}

#[tokio::test]
async fn mcp_command_confirmation_and_exact_argv() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("persona-mcp.json");
    let host = Host::with(config(None), |state| {
        state.with_config_dir(dir.path().into())
    })
    .await;
    let cookie = host.pair().await;
    let headers = [
        ("cookie", cookie.as_str()),
        ("origin", ORIGIN),
        ("x-assistant-request", "1"),
    ];
    let revision = json_body(host.get(MCP_ADMIN, &headers).await).await["revision"].clone();
    let argv = json!(["/bin/echo", "with spaces", "$NOT_EXPANDED"]);
    let mut command =
        json!({"revision":revision,"id":"local","type":"stdio","command":argv,"enabled":false});
    let response = host
        .send("POST", MCP_ADMIN, &command.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(response).await["code"], "mcp_confirm_command");
    assert!(!file.exists());
    command["confirm_command"] = json!(true);
    let response = host
        .send("POST", MCP_ADMIN, &command.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = json_body(response).await;
    assert_eq!(created["servers"][0]["command"], argv);
    let saved = std::fs::read(&file).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&saved).unwrap()["local"]["withnav"]["command"],
        argv
    );
    let bearer = format!("Bearer {TOKEN}");
    let refused = host.get(MCP_ADMIN, &[("authorization", &bearer)]).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(
        !json_body(refused)
            .await
            .to_string()
            .contains("NOT_EXPANDED")
    );
    let path = format!("{MCP_ADMIN}/local");
    let mut enable = json!({"revision":created["revision"],"enabled":true});
    let response = host
        .send("PATCH", &path, &enable.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(response).await["code"], "mcp_confirm_command");
    assert_eq!(std::fs::read(&file).unwrap(), saved);
    enable["confirm_command"] = json!(true);
    let response = host
        .send("PATCH", &path, &enable.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["servers"][0]["enabled"], true);
}

#[tokio::test]
async fn mcp_admin_owner_and_revision() {
    let config_dir = tempfile::tempdir().unwrap();
    let file = config_dir.path().join("persona-mcp.json");
    let host = Host::with(config(None), |state| {
        state.with_config_dir(config_dir.path().to_owned())
    })
    .await;
    let bearer = format!("Bearer {TOKEN}");
    let response = host.get(MCP_ADMIN, &[("authorization", &bearer)]).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(!file.exists());
    let cookie = host.pair().await;
    let headers = [
        ("cookie", cookie.as_str()),
        ("origin", ORIGIN),
        ("x-assistant-request", "1"),
    ];
    let response = host.get(MCP_ADMIN, &headers).await;
    assert_eq!(response.status(), StatusCode::OK);
    let first = json_body(response).await;
    assert_eq!(first["applies"], "next_message");
    assert_eq!(first["servers"], json!([]));
    let create =
        json!({"revision": first["revision"], "id": "example", "url": "https://example.test/mcp"});
    let response = host
        .send("POST", MCP_ADMIN, &create.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(json_body(response).await["servers"][0]["id"], "example");
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["example"],
        json!({"type":"http","url":"https://example.test/mcp"})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    let response = host
        .send("POST", MCP_ADMIN, &create.to_string(), &headers)
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(response).await["code"], "mcp_changed");
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
}

/// A host whose configuration folder is `dir`, with its paired owner's cookie.
async fn mcp_host(dir: &std::path::Path) -> (Host, String) {
    let host = Host::with(config(None), |state| state.with_config_dir(dir.into())).await;
    let cookie = host.pair().await;
    (host, cookie)
}

/// Sends an owner write of the MCP declarations at the revision the file has now.
async fn mcp_write(
    host: &Host,
    cookie: &str,
    method: &str,
    path: &str,
    mut body: Value,
) -> (StatusCode, Value) {
    let headers = [
        ("cookie", cookie),
        ("origin", ORIGIN),
        ("x-assistant-request", "1"),
    ];
    body["revision"] = json_body(host.get(MCP_ADMIN, &headers).await).await["revision"].clone();
    let response = host.send(method, path, &body.to_string(), &headers).await;
    (response.status(), json_body(response).await)
}

fn mcp_file(dir: &std::path::Path, declarations: &Value) -> std::path::PathBuf {
    let file = dir.join("persona-mcp.json");
    std::fs::write(&file, declarations.to_string()).unwrap();
    file
}

fn stored(file: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

// Given an HTTP server with two header references, and a program with two variables
// When references are removed, replaced under another case, or named wrongly
// Then what is not named is kept, a header never appears twice, a wrong name writes nothing,
//   and removing the last reference leaves no empty map
#[tokio::test]
async fn mcp_references_are_removed_by_name_and_the_others_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = mcp_file(
        dir.path(),
        &json!({
            "remote": {"withnav": {"type": "http", "url": "https://one.test/a?b=c",
                "headers": {"Authorization": "Bearer {env:ONE}", "X-Team": "{env:TWO}"}}},
            "local": {"withnav": {"type": "stdio", "command": ["/bin/echo"],
                "env": {"A": "{env:ONE}", "a": "{env:TWO}"}}}
        }),
    );
    let (host, cookie) = mcp_host(dir.path()).await;
    let remote = format!("{MCP_ADMIN}/remote");
    let local = format!("{MCP_ADMIN}/local");
    let before = std::fs::read(&file).unwrap();
    for (method, path, body, status, code) in [
        (
            "PUT",
            &remote,
            json!({"remove_headers": ["X-Absent"]}),
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
        ),
        (
            "PUT",
            &remote,
            json!({"headers": {"x-team": "{env:NEW}"}, "remove_headers": ["X-Team"]}),
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
        ),
        (
            "PUT",
            &remote,
            json!({"headers": {"X-New": "{env:NEW}", "x-new": "{env:NEW}"}}),
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
        ),
        (
            "PUT",
            &remote,
            json!({"remove_env": ["A"]}),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            "PUT",
            &local,
            json!({"remove_headers": ["A"]}),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            "PATCH",
            &remote,
            json!({"enabled": false, "remove_headers": ["X-Team"]}),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            "DELETE",
            &remote,
            json!({"remove_headers": ["X-Team"]}),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
    ] {
        let (got, answer) = mcp_write(&host, &cookie, method, path, body.clone()).await;
        assert_eq!((got, &answer["code"]), (status, &json!(code)), "{body}");
        assert_eq!(std::fs::read(&file).unwrap(), before, "{body}");
    }
    let (status, answer) = mcp_write(
        &host,
        &cookie,
        "PUT",
        &remote,
        json!({"headers": {"x-team": "{env:NEW}"}, "remove_headers": ["authorization"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["servers"][1]["headers"],
        json!([{"name": "x-team", "set": true}])
    );
    assert_eq!(
        stored(&file)["remote"]["withnav"],
        json!({"type": "http", "url": "https://one.test/a?b=c", "headers": {"x-team": "{env:NEW}"}})
    );
    // No header is left to send, so a new address needs no confirmation.
    let (status, answer) = mcp_write(
        &host,
        &cookie,
        "PUT",
        &remote,
        json!({"remove_headers": ["X-Team"], "url": "https://two.test/a"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        stored(&file)["remote"]["withnav"],
        json!({"type": "http", "url": "https://two.test/a"})
    );
    // Variable names are case-sensitive: `A` goes, `a` stays.
    let (status, answer) = mcp_write(
        &host,
        &cookie,
        "PUT",
        &local,
        json!({"remove_env": ["A"], "confirm_command": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        stored(&file)["local"]["withnav"]["env"],
        json!({"a": "{env:TWO}"})
    );
}

// Given a program that is enabled, and the same one disabled
// When an edit changes what it runs (its arguments or its variables) or lets it run
// Then every such way is refused without the confirmation and accepted with it, and an edit that
//   changes neither (a timeout, the same arguments again, disabling) asks nothing
#[tokio::test]
async fn mcp_every_way_to_change_or_start_a_command_is_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let path = format!("{MCP_ADMIN}/local");
    let declared = |enabled: bool| {
        json!({"local": {"withnav": {"type": "stdio", "command": ["/bin/echo", "a"],
            "env": {"K": "{env:ONE}"}, "enabled": enabled}}})
    };
    let file = mcp_file(dir.path(), &declared(true));
    let (host, cookie) = mcp_host(dir.path()).await;
    for (enabled, method, body, asks) in [
        (true, "PUT", json!({"env": {"MODE": "{env:X}"}}), true),
        (true, "PUT", json!({"env": {"K": "{env:OTHER}"}}), true),
        (true, "PUT", json!({"remove_env": ["K"]}), true),
        (true, "PUT", json!({"command": ["/bin/echo", "b"]}), true),
        (false, "PUT", json!({"env": {"K": "{env:OTHER}"}}), true),
        (false, "PUT", json!({"command": ["/bin/cat"]}), true),
        (false, "PUT", json!({"enabled": true}), true),
        (
            false,
            "PUT",
            json!({"enabled": true, "call_timeout_ms": 5}),
            true,
        ),
        (false, "PATCH", json!({"enabled": true}), true),
        (true, "PUT", json!({"call_timeout_ms": 5}), false),
        (true, "PUT", json!({"command": ["/bin/echo", "a"]}), false),
        (true, "PUT", json!({"env": {"K": "{env:ONE}"}}), false),
        (true, "PATCH", json!({"enabled": false}), false),
        (false, "PUT", json!({"call_timeout_ms": 5}), false),
    ] {
        mcp_file(dir.path(), &declared(enabled));
        let before = std::fs::read(&file).unwrap();
        let (status, answer) = mcp_write(&host, &cookie, method, &path, body.clone()).await;
        if asks {
            assert_eq!(status, StatusCode::CONFLICT, "{enabled} {body}: {answer}");
            assert_eq!(answer["code"], "mcp_confirm_command", "{body}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{body}");
            let mut confirmed = body.clone();
            confirmed["confirm_command"] = json!(true);
            let (status, answer) = mcp_write(&host, &cookie, method, &path, confirmed).await;
            assert_eq!(status, StatusCode::OK, "{body}: {answer}");
        } else {
            assert_eq!(status, StatusCode::OK, "{enabled} {body}: {answer}");
        }
    }
    // A toggle that does not say which way is no toggle, confirmed or not.
    mcp_file(dir.path(), &declared(false));
    let before = std::fs::read(&file).unwrap();
    for body in [
        json!({}),
        json!({"confirm_command": true}),
        json!({"enabled": null, "confirm_command": true}),
    ] {
        let (status, answer) = mcp_write(&host, &cookie, "PATCH", &path, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer["code"], "malformed");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
}

// Given a declared HTTP server whose address has a path and a query
// When it is edited without its address, then its timeouts are cleared with null
// Then the answer shows its origin alone while the file keeps the whole address, stays readable
//   by hand, and the cleared timeouts go back to the default
#[tokio::test]
async fn mcp_an_address_not_typed_again_is_kept_whole() {
    let dir = tempfile::tempdir().unwrap();
    let file = mcp_file(
        dir.path(),
        &json!({"remote": {"type": "http", "url": "https://one.test/private?k=planted"}}),
    );
    let (host, cookie) = mcp_host(dir.path()).await;
    let path = format!("{MCP_ADMIN}/remote");
    let (status, answer) = mcp_write(
        &host,
        &cookie,
        "PUT",
        &path,
        json!({"startup_timeout_ms": 5, "call_timeout_ms": 6}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["servers"][0]["origin"], "https://one.test");
    assert!(!answer.to_string().contains("planted"), "{answer}");
    assert_eq!(
        stored(&file)["remote"],
        json!({"type": "http", "url": "https://one.test/private?k=planted",
            "startup_timeout_ms": 5, "call_timeout_ms": 6})
    );
    assert!(std::fs::read_to_string(&file).unwrap().lines().count() > 3);
    let (status, answer) = mcp_write(
        &host,
        &cookie,
        "PUT",
        &path,
        json!({"startup_timeout_ms": null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        stored(&file)["remote"],
        json!({"type": "http", "url": "https://one.test/private?k=planted", "call_timeout_ms": 6})
    );
}

// Given declarations the loader refuses, each for one reason, and oversized or odd requests
// When they are sent
// Then the answer names the reason by a stable code and never repeats a value, and nothing is
//   written
#[tokio::test]
async fn mcp_refusals_name_their_reason_and_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    vault_support::install_key(dir.path(), &keys.path().join("vault/key"), 7);
    vault_support::store_secret(dir.path(), "other", "value");
    let file = dir.path().join("persona-mcp.json");
    let (host, cookie) = mcp_host(dir.path()).await;
    let url = "https://one.test/mcp";
    let local = |extra: Value| {
        let mut body = json!({"id": "x", "type": "stdio", "command": ["/bin/echo"],
            "confirm_command": true});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };
    for (body, reason) in [
        (json!({"id": "PLANTED/x", "url": url}), "server_id"),
        (json!({"id": "..", "url": url}), "server_id"),
        (json!({"id": "", "url": url}), "server_id"),
        (json!({"id": "a".repeat(25), "url": url}), "server_id"),
        (json!({"id": "x", "url": "ftp://PLANTED/"}), "url"),
        (json!({"id": "x", "url": "https://u:PLANTED@h/"}), "url"),
        (json!({"id": "x"}), "url"),
        (
            json!({"id": "x", "url": url, "headers": {"A": "PLANTED"}}),
            "value_form",
        ),
        (
            json!({"id": "x", "url": url, "headers": {"A": "PLANTED{env:"}}),
            "value_form",
        ),
        (
            json!({"id": "x", "url": url, "headers": {"A": "{secret:PLANTED}"}}),
            "value_form",
        ),
        (
            json!({"id": "x", "url": url, "headers": {"A": "{secret:absent}"}}),
            "secret_missing",
        ),
        (
            json!({"id": "x", "url": url, "headers": {"A B": "{env:A}"}}),
            "header_name",
        ),
        (
            json!({"id": "x", "url": url, "headers": {"Host": "{env:A}"}}),
            "header_name",
        ),
        (
            json!({"id": "x", "url": url, "call_timeout_ms": 0}),
            "timeout",
        ),
        (local(json!({"command": ["PLANTED"]})), "command"),
        (local(json!({"command": []})), "command"),
        (
            local(json!({"command": ["/bin/echo", "PLANTED{env:A}"]})),
            "command",
        ),
        (local(json!({"env": {"A=B": "{env:A}"}})), "env_name"),
    ] {
        let (status, answer) = mcp_write(&host, &cookie, "POST", MCP_ADMIN, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer["code"], "mcp_invalid", "{body}");
        assert_eq!(answer["errors"][0]["code"], reason, "{body}: {answer}");
        assert!(!answer.to_string().contains("PLANTED"), "{answer}");
        assert!(!file.exists(), "{body}");
    }
    for size in [70 * 1024, 3 * 1024 * 1024] {
        let body = json!({"id": "x", "url": format!("{url}?{}", "a".repeat(size))});
        let (status, answer) = mcp_write(&host, &cookie, "POST", MCP_ADMIN, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "malformed");
    }
    for id in ["%FF", "a%2Fb", "absent"] {
        let path = format!("{MCP_ADMIN}/{id}");
        let (status, answer) =
            mcp_write(&host, &cookie, "PATCH", &path, json!({"enabled": false})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
        assert_eq!(answer["code"], "not_found", "{id}");
    }
    assert!(!file.exists());
}

// Given hand-written entries whose values mix text and a reference
// When a value is typed for a header or a variable
// Then only one reference, alone or after Bearer, Basic or Token and one space, is accepted; the
//   refusal repeats nothing, and what the file already holds is kept
#[tokio::test]
async fn mcp_a_typed_value_is_one_reference_alone_or_after_a_scheme() {
    let dir = tempfile::tempdir().unwrap();
    let declared = json!({
        "remote": {"withnav": {"type": "http", "url": "https://one.test/",
            "headers": {"X-Old": "abc{env:X}"}}},
        "local": {"withnav": {"type": "stdio", "command": ["/bin/echo"], "env": {"OLD": "abc{env:X}"}}}
    });
    let file = mcp_file(dir.path(), &declared);
    let (host, cookie) = mcp_host(dir.path()).await;
    let before = std::fs::read(&file).unwrap();
    for value in [
        "PLANTED{env:X}",
        "{env:X}PLANTED",
        "{env:X}{env:Y}",
        "Bearer PLANTED{env:X}",
        "PLANTED {env:X}",
        "Bearer  {env:X}",
        "Bearer{env:X}",
        "bearer {env:X}",
        " {env:X}",
        "{env:X}\n",
        "{env:}",
        "{env:A-B}",
        "{secret:}",
        "{secret:Upper}",
        "Bearer ",
        "",
    ] {
        for (id, body) in [
            ("remote", json!({"headers": {"X-New": value}})),
            ("remote", json!({"headers": {"X-Old": value}})),
            (
                "local",
                json!({"env": {"NEW": value}, "confirm_command": true}),
            ),
        ] {
            let path = format!("{MCP_ADMIN}/{id}");
            let (status, answer) = mcp_write(&host, &cookie, "PUT", &path, body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
            assert_eq!(answer["errors"][0]["code"], "value_form", "{body}");
            assert!(!answer.to_string().contains("PLANTED"), "{answer}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{body}");
        }
    }
    for value in [
        "{env:X}",
        "Bearer {env:X}",
        "Basic {env:X}",
        "Token {env:x_1}",
    ] {
        let (status, answer) = mcp_write(
            &host,
            &cookie,
            "PUT",
            &format!("{MCP_ADMIN}/remote"),
            json!({"headers": {"X-New": value}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}: {answer}");
        assert_eq!(
            stored(&file)["remote"]["withnav"]["headers"],
            json!({"X-Old": "abc{env:X}", "X-New": value})
        );
    }
}

// Given a program, and one the owner wrote by hand with LD_PRELOAD
// When a variable that changes how a program is found or loaded is added or replaced
// Then it is refused by name whatever its case, confirmed or not; the hand-written one is listed,
//   disabled, enabled once confirmed and removed, and until then its command and its other
//   variables stay as they are, since a confirmation would not cover what it loads later
#[tokio::test]
async fn mcp_variables_that_change_how_a_program_loads_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = mcp_file(
        dir.path(),
        &json!({"local": {"withnav": {"type": "stdio", "command": ["/bin/echo"],
            "env": {"LD_PRELOAD": "{env:X}"}}}}),
    );
    let (host, cookie) = mcp_host(dir.path()).await;
    let path = format!("{MCP_ADMIN}/local");
    let before = std::fs::read(&file).unwrap();
    for name in [
        "PATH",
        "path",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_ANYTHING",
        "DYLD_INSERT_LIBRARIES",
        "NODE_OPTIONS",
        "NODE_PATH",
        "PYTHONPATH",
        "PYTHONSTARTUP",
        "PYTHONHOME",
        "PERL5OPT",
        "PERL5LIB",
        "RUBYOPT",
        "RUBYLIB",
        "BASH_ENV",
        "ENV",
        "JAVA_TOOL_OPTIONS",
    ] {
        let env = json!({name: "{env:X}"});
        for (method, path, body) in [
            ("PUT", path.as_str(), json!({"env": env})),
            (
                "PUT",
                path.as_str(),
                json!({"env": env, "confirm_command": true}),
            ),
            (
                "POST",
                MCP_ADMIN,
                json!({"id": "new", "type": "stdio", "command": ["/bin/echo"], "env": env,
                    "confirm_command": true}),
            ),
        ] {
            let (status, answer) = mcp_write(&host, &cookie, method, path, body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
            assert_eq!(answer["code"], "mcp_invalid", "{body}");
            assert_eq!(answer["errors"][0]["code"], "loader_name", "{body}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{body}");
        }
    }
    let confirmed = |mut body: Value| {
        body["confirm_command"] = json!(true);
        body
    };
    for body in [
        json!({"command": ["/bin/true"]}),
        json!({"env": {"PYTHONUNBUFFERED": "{env:X}"}}),
    ] {
        let body = confirmed(body);
        let (status, answer) = mcp_write(&host, &cookie, "PUT", &path, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer["errors"][0]["code"], "loader_name_kept", "{body}");
        assert_eq!(std::fs::read(&file).unwrap(), before, "{body}");
    }
    for (method, body, env) in [
        ("PATCH", json!({"enabled": false}), json!(["LD_PRELOAD"])),
        (
            "PATCH",
            confirmed(json!({"enabled": true})),
            json!(["LD_PRELOAD"]),
        ),
        (
            "PUT",
            json!({"call_timeout_ms": 5000}),
            json!(["LD_PRELOAD"]),
        ),
        (
            "PUT",
            confirmed(
                json!({"command": ["/bin/true"], "remove_env": ["LD_PRELOAD"],
                "env": {"PYTHONUNBUFFERED": "{env:X}"}}),
            ),
            json!(["PYTHONUNBUFFERED"]),
        ),
    ] {
        let (status, answer) = mcp_write(&host, &cookie, method, &path, body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}: {answer}");
        let names: Vec<_> = answer["servers"][0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].clone())
            .collect();
        assert_eq!(json!(names), env, "{body}");
    }
}

// Given a well-formed file where two servers name a secret that is not stored and one does not
// When the owner reads it and acts on each server
// Then every server is listed with the unresolved ones marked; those alone can be disabled and
//   removed as they are, or given another reference; any other write still needs the whole file to
//   resolve, and so does a start. A locked vault and an unusable value are marked too, while a
//   malformed reference still refuses the file
#[tokio::test]
async fn mcp_a_server_with_an_unresolved_reference_can_be_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key = keys.path().join("vault/key");
    vault_support::install_key(dir.path(), &key, 7);
    vault_support::store_secret(dir.path(), "known", "value");
    vault_support::store_secret(dir.path(), "broken", "PLANTED\nvalue");
    let with = |reference: &str| {
        json!({"withnav": {"type": "http", "url": "https://one.test/",
            "headers": {"Authorization": format!("Bearer {reference}")}}})
    };
    let file = mcp_file(
        dir.path(),
        &json!({"gone": with("{secret:absent}"), "odd": with("{secret:other}"),
            "well": with("{secret:known}")}),
    );
    let (host, cookie) = mcp_host(dir.path()).await;
    let listed = || async {
        let response = host.get(MCP_ADMIN, &[("cookie", &cookie)]).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        let marks: Vec<_> = body["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|server| json!([server["id"], server["unresolved"]]))
            .collect();
        assert!(!body.to_string().contains("PLANTED"), "{body}");
        json!(marks)
    };
    let missing = |name: &str| json!({"code": "secret_missing", "secret": name});
    assert_eq!(
        listed().await,
        json!([
            ["gone", missing("absent")],
            ["odd", missing("other")],
            ["well", null]
        ])
    );
    let offered = || {
        let (scope, _) = assistant::persona_mcp::catalog_scope(dir.path()).unwrap();
        let mut ids: Vec<String> = scope.ids().into_iter().map(str::to_owned).collect();
        ids.sort();
        ids
    };
    assert_eq!(offered(), ["well"]);
    let before = std::fs::read(&file).unwrap();
    for (method, id, body) in [
        ("PATCH", "gone", json!({"enabled": true})),
        ("PUT", "gone", json!({"call_timeout_ms": 5})),
        ("PUT", "gone", json!({"enabled": false})),
    ] {
        let path = format!("{MCP_ADMIN}/{id}");
        let (status, answer) = mcp_write(&host, &cookie, method, &path, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{method} {id} {body}: {answer}"
        );
        assert_eq!(answer["code"], "mcp_invalid");
        assert_eq!(answer["errors"][0]["code"], "secret_missing");
        assert_eq!(answer["errors"][0]["path"], "/gone");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
    // A server that resolves is edited whatever another one lacks.
    for enabled in [false, true] {
        let path = format!("{MCP_ADMIN}/well");
        let (status, answer) =
            mcp_write(&host, &cookie, "PATCH", &path, json!({"enabled": enabled})).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
    let gone = format!("{MCP_ADMIN}/gone");
    let odd = format!("{MCP_ADMIN}/odd");
    let (status, answer) =
        mcp_write(&host, &cookie, "PATCH", &gone, json!({"enabled": false})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["servers"][0]["enabled"], false);
    assert_eq!(
        answer["servers"][0]["unresolved"],
        missing("absent"),
        "a disabled server's reference is still told"
    );
    assert_eq!(offered(), ["well"]);
    let (status, answer) = mcp_write(&host, &cookie, "DELETE", &gone, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = mcp_write(
        &host,
        &cookie,
        "PUT",
        &odd,
        json!({"headers": {"Authorization": "Bearer {secret:known}"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(listed().await, json!([["odd", null], ["well", null]]));
    assert!(assistant::persona_mcp::catalog_scope(dir.path()).is_ok());

    mcp_file(dir.path(), &json!({"odd": with("{secret:broken}")}));
    assert_eq!(
        listed().await,
        json!([["odd", {"code": "secret_invalid", "secret": null}]])
    );
    mcp_file(
        dir.path(),
        &json!({"odd": with("{secret:known}"), "plain": {"type": "http", "url": "https://two.test/"}}),
    );
    std::fs::remove_file(&key).unwrap();
    assert_eq!(
        listed().await,
        json!([["odd", {"code": "secret_unreadable", "secret": "known"}], ["plain", null]])
    );
    let (status, answer) = mcp_write(&host, &cookie, "DELETE", &odd, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    for malformed in ["{secret:BAD NAME}", "{secret:known"] {
        mcp_file(dir.path(), &json!({"odd": with(malformed)}));
        let response = host.get(MCP_ADMIN, &[("cookie", &cookie)]).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{malformed}");
        let body = json_body(response).await;
        assert_eq!(body["code"], "mcp_unreadable");
        assert_eq!(body["errors"][0]["code"], "reference");
    }
}

// Given persona-mcp.json as a link to a file kept elsewhere, a dangling link, then a folder
// When the owner reads and changes the servers
// Then the link's servers are listed, but no write replaces the link or touches its target, and
//   what is not a file is reported
#[cfg(unix)]
#[tokio::test]
async fn mcp_a_linked_file_is_listed_but_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let target = mcp_file(
        elsewhere.path(),
        &json!({"remote": {"type": "http", "url": "https://one.test/mcp"}}),
    );
    let link = dir.path().join("persona-mcp.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (host, cookie) = mcp_host(dir.path()).await;
    let before = std::fs::read(&target).unwrap();
    let path = format!("{MCP_ADMIN}/remote");
    let (status, answer) =
        mcp_write(&host, &cookie, "PATCH", &path, json!({"enabled": false})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], "mcp_linked");
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert_eq!(std::fs::read(&target).unwrap(), before);
    let listed = json_body(host.get(MCP_ADMIN, &[("cookie", &cookie)]).await).await;
    assert_eq!(listed["servers"][0]["id"], "remote");

    std::fs::remove_file(&target).unwrap();
    let new = json!({"id": "x", "url": "https://one.test/mcp"});
    let (status, answer) = mcp_write(&host, &cookie, "POST", MCP_ADMIN, new).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], "mcp_linked");
    assert!(!target.exists());

    std::fs::remove_file(&link).unwrap();
    std::fs::create_dir(&link).unwrap();
    let response = host.get(MCP_ADMIN, &[("cookie", &cookie)]).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(response).await["code"], "mcp_unreadable");
}

/// Assert a problem response: status, content type, no caching and its code.
async fn assert_problem(response: Response, status: StatusCode, code: &str) -> Value {
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[header::CONTENT_TYPE], PROBLEM);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body = json_body(response).await;
    assert_eq!(body["code"], code);
    assert_eq!(body["status"], status.as_u16());
    assert!(body["title"].is_string());
    body
}

#[tokio::test]
async fn the_route_table_is_exact_and_every_other_route_is_not_found() {
    let expected = [
        ("GET", "/", Class::Public),
        ("GET", "/assets/{*path}", Class::Public),
        ("GET", "/api/v1/health", Class::Public),
        ("GET", "/api/v1/health/detail", Class::Read),
        ("POST", "/api/v1/pair/exchange", Class::Public),
        ("GET", "/api/v1/sign-in", Class::Public),
        ("POST", "/api/v1/sign-in/password", Class::Public),
        ("POST", "/api/v1/sign-in/oidc", Class::Public),
        ("GET", "/api/v1/sign-in/oidc/callback", Class::Public),
        ("GET", "/api/v1/session", Class::Read),
        ("POST", "/api/v1/logout", Class::Owner),
        ("GET", "/api/v1/tasks", Class::Read),
        ("POST", "/api/v1/tasks", Class::Owner),
        ("GET", "/api/v1/tasks/{id}", Class::Read),
        ("GET", "/api/v1/auto-tasks", Class::Read),
        ("PATCH", "/api/v1/tasks/{id}", Class::Owner),
        ("POST", "/api/v1/tasks/{id}/done", Class::Owner),
        ("POST", "/api/v1/tasks/{id}/start", Class::Owner),
        ("POST", "/api/v1/tasks/{id}/relaunch", Class::Owner),
        ("POST", "/api/v1/tasks/{id}/stop", Class::Owner),
        ("GET", "/api/v1/agent-asks", Class::Read),
        ("POST", "/api/v1/agent-asks/{id}/answer", Class::Owner),
        ("GET", "/api/v1/cards", Class::Read),
        ("GET", "/api/v1/cards/{id}", Class::Read),
        ("POST", "/api/v1/cards/{id}/answer", Class::Owner),
        ("POST", "/api/v1/cards/{id}/preview", Class::Owner),
        ("POST", "/api/v1/cards/{id}/test-cases", Class::Owner),
        ("POST", "/api/v1/demo/invoices", Class::Owner),
        ("GET", "/api/v1/timers", Class::Read),
        ("POST", "/api/v1/timers", Class::Owner),
        ("POST", "/api/v1/timers/{id}/cancel", Class::Owner),
        ("GET", "/api/v1/notices", Class::Read),
        ("POST", "/api/v1/notices/{id}/ack", Class::Owner),
        ("GET", "/api/v1/missions", Class::Read),
        ("POST", "/api/v1/missions", Class::Owner),
        ("POST", "/api/v1/missions/{id}/stop", Class::Owner),
        ("GET", "/api/v1/displays", Class::Read),
        ("POST", "/api/v1/displays", Class::Owner),
        ("GET", "/api/v1/displays/offer", Class::Owner),
        ("PATCH", "/api/v1/displays/{id}", Class::Owner),
        ("DELETE", "/api/v1/displays/{id}", Class::Owner),
        ("POST", "/api/v1/displays/{id}/refresh", Class::Owner),
        ("GET", "/api/v1/workflows", Class::Read),
        ("GET", "/api/v1/workflows/{id}", Class::Read),
        ("GET", "/api/v1/workflows/{id}/definition", Class::Owner),
        ("GET", "/api/v1/workflows/{id}/pause", Class::Owner),
        ("POST", "/api/v1/workflows/{id}/pause", Class::Owner),
        ("POST", "/api/v1/workflows/{id}/resume", Class::Owner),
        ("GET", "/api/v1/workflows/{id}/retirement", Class::Owner),
        ("POST", "/api/v1/workflows/{id}/retire", Class::Owner),
        ("POST", "/api/v1/workflows/{id}/restore", Class::Owner),
        ("POST", "/api/v1/workflows/{id}/run", Class::Owner),
        ("GET", "/api/v1/workflows/{id}/versions", Class::Read),
        ("GET", "/api/v1/admin", Class::Read),
        ("POST", "/api/v1/admin/catalogue", Class::Owner),
        ("POST", "/api/v1/admin/assignments", Class::Owner),
        ("POST", "/api/v1/admin/providers/{id}/key", Class::Owner),
        (
            "POST",
            "/api/v1/admin/providers/{id}/key/clear",
            Class::Owner,
        ),
        ("GET", "/api/v1/admin/restart", Class::Owner),
        ("POST", "/api/v1/admin/restart", Class::Owner),
        ("DELETE", "/api/v1/admin/restart", Class::Owner),
        ("GET", "/api/v1/admin/secrets", Class::Owner),
        ("PUT", "/api/v1/admin/secrets/{name}", Class::Owner),
        ("DELETE", "/api/v1/admin/secrets/{name}", Class::Owner),
        ("GET", "/api/v1/admin/settings", Class::Owner),
        ("PUT", "/api/v1/admin/settings", Class::Owner),
        ("GET", "/api/v1/admin/backups", Class::Owner),
        ("POST", "/api/v1/admin/backups", Class::Owner),
        ("PUT", "/api/v1/admin/backups", Class::Owner),
        ("DELETE", "/api/v1/admin/backups/{name}", Class::Owner),
        ("GET", "/api/v1/admin/devices", Class::Owner),
        ("DELETE", "/api/v1/admin/devices/{id}", Class::Owner),
        ("POST", "/api/v1/admin/devices/links", Class::Owner),
        ("DELETE", "/api/v1/admin/devices/links/{id}", Class::Owner),
        (
            "POST",
            "/api/v1/admin/devices/disconnect-others",
            Class::Owner,
        ),
        ("GET", "/api/v1/admin/sign-in", Class::Owner),
        ("PUT", "/api/v1/admin/sign-in/password", Class::Owner),
        ("POST", "/api/v1/admin/sign-in/password/off", Class::Owner),
        ("PUT", "/api/v1/admin/sign-in/oidc", Class::Owner),
        ("POST", "/api/v1/admin/sign-in/oidc/check", Class::Owner),
        ("POST", "/api/v1/admin/sign-in/oidc/link", Class::Owner),
        ("POST", "/api/v1/admin/sign-in/oidc/off", Class::Owner),
        ("GET", "/api/v1/admin/conversations", Class::Owner),
        ("PUT", "/api/v1/admin/conversations", Class::Owner),
        ("GET", "/api/v1/admin/public-access", Class::Owner),
        ("PUT", "/api/v1/admin/public-access", Class::Owner),
        ("GET", "/api/v1/admin/timezone", Class::Owner),
        ("PUT", "/api/v1/admin/timezone", Class::Owner),
        ("GET", "/api/v1/admin/retention", Class::Owner),
        ("PUT", "/api/v1/admin/retention", Class::Owner),
        ("POST", "/api/v1/admin/retention/resume", Class::Owner),
        ("GET", "/api/v1/admin/acp-agents", Class::Owner),
        ("POST", "/api/v1/admin/acp-agents", Class::Owner),
        ("POST", "/api/v1/admin/acp-agents-test", Class::Owner),
        ("PUT", "/api/v1/admin/acp-agents/{id}", Class::Owner),
        ("PATCH", "/api/v1/admin/acp-agents/{id}", Class::Owner),
        ("DELETE", "/api/v1/admin/acp-agents/{id}", Class::Owner),
        ("GET", MCP_ADMIN, Class::Owner),
        ("POST", MCP_ADMIN, Class::Owner),
        ("POST", "/api/v1/admin/mcp-test", Class::Owner),
        ("POST", "/api/v1/admin/mcp-install", Class::Owner),
        ("PUT", "/api/v1/admin/mcp/{id}", Class::Owner),
        ("PATCH", "/api/v1/admin/mcp/{id}", Class::Owner),
        ("DELETE", "/api/v1/admin/mcp/{id}", Class::Owner),
        ("GET", "/api/v1/admin/telegram", Class::Owner),
        ("PUT", "/api/v1/admin/telegram", Class::Owner),
        ("PUT", "/api/v1/admin/telegram/token", Class::Owner),
        ("DELETE", "/api/v1/admin/telegram/token", Class::Owner),
        ("POST", "/api/v1/admin/telegram/test", Class::Owner),
        ("POST", "/api/v1/admin/telegram/detect", Class::Owner),
        (
            "GET",
            "/api/v1/admin/providers/{id}/models",
            Class::OwnerAct,
        ),
        ("GET", "/api/v1/admin/presets", Class::Owner),
        (
            "POST",
            "/api/v1/admin/models/{alias}/capability-suggestion",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/admin/models/{alias}/replace-preview",
            Class::Owner,
        ),
        ("POST", "/api/v1/admin/models/{alias}/replace", Class::Owner),
        (
            "POST",
            "/api/v1/admin/models/{alias}/decision-test",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/admin/models/replace/{token}/undo",
            Class::Owner,
        ),
        ("POST", "/api/v1/admin/providers/{id}/test", Class::Owner),
        ("GET", "/api/v1/admin/models/usage", Class::Read),
        ("GET", "/api/v1/admin/update", Class::OwnerAct),
        ("POST", "/api/v1/admin/update/install", Class::Owner),
        ("GET", "/api/v1/admin/update/status", Class::Owner),
        ("POST", "/api/v1/workflows/{id}/rollback", Class::Owner),
        ("GET", "/api/v1/admin/rights", Class::Owner),
        ("DELETE", "/api/v1/admin/rights/rules/{id}", Class::Owner),
        (
            "DELETE",
            "/api/v1/admin/rights/extensions/{id}",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/admin/rights/workflows/{id}/withdraw",
            Class::Owner,
        ),
        ("GET", "/api/v1/runs", Class::Read),
        ("GET", "/api/v1/runs/{id}", Class::Read),
        ("GET", "/api/v1/runs/{id}/cancellation", Class::Owner),
        ("POST", "/api/v1/runs/{id}/cancel", Class::Owner),
        ("POST", "/api/v1/events", Class::Source),
        ("GET", "/api/v1/outages", Class::Read),
        ("GET", "/api/v1/sources", Class::Read),
        ("POST", "/api/v1/sources/{id}/stop", Class::Owner),
        ("GET", "/api/v1/sources/webhook", Class::Read),
        ("POST", "/api/v1/sources/webhook", Class::Owner),
        ("POST", "/api/v1/sources/webhook/stop", Class::Owner),
        ("GET", "/api/v1/apps", Class::Owner),
        ("PUT", "/api/v1/apps", Class::Owner),
        ("GET", "/api/v1/apps/badges", Class::Owner),
        ("POST", "/api/v1/apps/seen", Class::Owner),
        ("GET", "/api/v1/cards/{id}/extension", Class::Owner),
        ("GET", "/api/v1/extensions", Class::Owner),
        ("GET", "/api/v1/extensions/{id}", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/view", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/press", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/retry", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/meeting", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/messages", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/back", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/removal", Class::Owner),
        ("GET", "/api/v1/extensions/{id}/export", Class::Owner),
        (
            "GET",
            "/api/v1/extensions/{id}/export/{table}",
            Class::Owner,
        ),
        ("GET", "/api/v1/extensions-aside", Class::Owner),
        (
            "GET",
            "/api/v1/extensions-aside/{folder}/export",
            Class::Owner,
        ),
        (
            "GET",
            "/api/v1/extensions-aside/{folder}/export/{table}",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/extensions-aside/{folder}/erase",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/extensions-aside/{folder}/restore",
            Class::Owner,
        ),
        ("POST", "/api/v1/extension-files", Class::Owner),
        ("GET", "/api/v1/extension-media/{key}", Class::Owner),
        ("POST", "/api/v1/extensions/{id}/page", Class::Owner),
        ("GET", "/api/v1/extension-page/{token}", Class::Owner),
        ("GET", "/api/v1/personas", Class::Read),
        ("GET", "/api/v1/personas/{persona}/tools", Class::Read),
        (
            "GET",
            "/api/v1/personas/{persona}/workflow-tools",
            Class::Owner,
        ),
        ("GET", "/api/v1/personas/{persona}/models", Class::Read),
        (
            "GET",
            "/api/v1/personas/{persona}/definition",
            Class::OwnerAct,
        ),
        ("PUT", "/api/v1/personas/{persona}/definition", Class::Owner),
        ("POST", "/api/v1/personas/{persona}/pause", Class::Owner),
        ("POST", "/api/v1/personas/{persona}/resume", Class::Owner),
        ("GET", "/api/v1/personas/{persona}/deletion", Class::Owner),
        ("POST", "/api/v1/personas/{persona}/deletion", Class::Owner),
        (
            "DELETE",
            "/api/v1/personas/{persona}/deletion",
            Class::Owner,
        ),
        ("POST", "/api/v1/personas/{persona}/restore", Class::Owner),
        ("GET", "/api/v1/persona-changes", Class::Owner),
        ("GET", "/api/v1/persona-updates", Class::Owner),
        ("POST", "/api/v1/personas/{persona}/update", Class::Owner),
        ("GET", "/api/v1/personas/{persona}/memory", Class::Owner),
        ("POST", "/api/v1/personas/{persona}/memory", Class::Owner),
        (
            "DELETE",
            "/api/v1/personas/{persona}/memory/{id}",
            Class::Owner,
        ),
        ("GET", "/api/v1/memory", Class::Owner),
        ("POST", "/api/v1/memory", Class::Owner),
        ("PUT", "/api/v1/memory/{id}", Class::Owner),
        ("DELETE", "/api/v1/memory/{id}", Class::Owner),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/lessons",
            Class::Owner,
        ),
        ("PUT", "/api/v1/admin/memory", Class::Owner),
        ("GET", "/api/v1/personas/{persona}/files", Class::Owner),
        ("GET", "/api/v1/conversations/search", Class::Owner),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations",
            Class::Read,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations",
            Class::Owner,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}",
            Class::Read,
        ),
        (
            "DELETE",
            "/api/v1/personas/{persona}/conversations/{id}",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/messages",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/attachments",
            Class::Owner,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/attachments/{attachment}",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/files",
            Class::Owner,
        ),
        (
            "DELETE",
            "/api/v1/personas/{persona}/conversations/{id}/files",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/stop",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/model",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/permissions/{request_id}",
            Class::Owner,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/events",
            Class::Read,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/skills",
            Class::Read,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/context",
            Class::Read,
        ),
    ]
    .map(|(method, path, class)| Route {
        method,
        path,
        class,
    });
    assert_eq!(ROUTES, expected);
    let host = Host::new().await;
    let cookie = host.pair().await;
    // Unknown paths, the replaced prototype routes and unmounted methods.
    for (method, path) in [
        ("GET", "/api/v1/unknown"),
        ("GET", "/api/v1"),
        ("GET", "/api/v1/settings"),
        ("GET", "/api/v1/simulations/demo"),
        ("POST", "/api/v1/workflows/demo-releve-matin/simulations"),
        (
            "POST",
            "/api/v1/workflows/demo-releve-matin/simulations/estimate",
        ),
        ("GET", "/api/v1/workflows/demo-releve-matin/versions/1"),
        ("POST", "/api/v1/workflows/demo-releve-matin/disable"),
        ("DELETE", "/api/v1/workflows/demo-releve-matin"),
        ("POST", "/api/v1/pair"),
        ("GET", "/api/v1/pair/exchange"),
        ("DELETE", "/api/v1/session"),
        ("GET", "/v1/today"),
        ("POST", "/v1/pair/exchange"),
        ("GET", "/today"),
        ("POST", "/"),
        // nav's session routes the conversations do not mirror: no generic command, no
        // bypass, no raw MCP, no attachment, no prototype connect route.
        ("GET", "/api/v1/commands"),
        (
            "POST",
            "/api/v1/personas/coordinator/conversations/01J00000000000000000000000/commands",
        ),
        (
            "POST",
            "/api/v1/conversations/01J00000000000000000000000/bypass",
        ),
        (
            "POST",
            "/api/v1/conversations/01J00000000000000000000000/attachments",
        ),
        ("POST", "/api/v1/mcp/any/call"),
        ("GET", "/api/coordinator/connect"),
        ("GET", "/v1/sessions"),
        ("PUT", "/api/v1/conversations/01J00000000000000000000000"),
        // The conversations live under their persona; the unscoped routes are gone.
        ("GET", "/api/v1/conversations"),
        ("POST", "/api/v1/conversations"),
        ("GET", "/api/v1/conversations/01J00000000000000000000000"),
        ("GET", "/api/v1/models"),
        (
            "POST",
            "/api/v1/personas/coordinator/conversations/01J00000000000000000000000/bypass",
        ),
        ("POST", "/api/v1/personas/coordinator/tools"),
    ] {
        let response = host.send(method, path, "", &[("cookie", &cookie)]).await;
        assert_problem(response, StatusCode::NOT_FOUND, "not_found").await;
    }
    // GET routes declare GET only: HEAD is an unclassified method on a known path, before any
    // credential check, for Public and Read routes alike, with or without a credential.
    let bearer = format!("Bearer {TOKEN}");
    for (path, credential) in [
        ("/", None),
        ("/api/v1/health", None),
        ("/api/v1/tasks", None),
        ("/api/v1/tasks", Some(("cookie", cookie.as_str()))),
        ("/api/v1/session", Some(("authorization", bearer.as_str()))),
        (
            "/api/v1/cards/demo-card-edf",
            Some(("cookie", cookie.as_str())),
        ),
    ] {
        let headers: Vec<(&str, &str)> = credential.into_iter().collect();
        let response = host.send("HEAD", path, "", &headers).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "HEAD {path}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            PROBLEM,
            "HEAD {path}"
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        // A HEAD answer never has a body (RFC 9110), so the problem's code is not sent; the GET
        // checks above prove the same refusal carries `not_found`.
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(body.is_empty(), "HEAD {path}");
    }
    let missing = host.get("/assets/missing.js", &[]).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()[header::CONTENT_TYPE], PROBLEM);
}

#[tokio::test]
async fn an_unpaired_browser_gets_the_page_and_no_data() {
    let host = Host::new().await;
    let tasks = host.get("/api/v1/tasks", &[]).await;
    assert_problem(tasks, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    let unknown = host
        .get("/api/v1/tasks", &[("cookie", "assistant_session=00")])
        .await;
    assert_problem(unknown, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    let page = host.get("/", &[]).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(
        page.headers()[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    assert_eq!(page.headers()[header::REFERRER_POLICY], "no-referrer");
    let policy = page.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .to_owned();
    let script_src = policy
        .split(';')
        .find(|d| d.trim().starts_with("script-src"))
        .unwrap();
    assert!(!script_src.contains("unsafe-inline"), "{policy}");
    assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
    let html = page.into_body().collect().await.unwrap().to_bytes();
    assert!(html.starts_with(b"<!doctype html>") || html.starts_with(b"<!DOCTYPE html>"));
    let health = host.get("/api/v1/health", &[]).await;
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(json_body(health).await, json!({"status": "ok"}));
}

#[tokio::test]
async fn a_pairing_code_is_exchanged_once_for_a_strict_cookie() {
    let host = Host::new().await;
    let code = host.code();
    // A foreign page cannot spend the code, and the refusal leaves it usable.
    let foreign = host.exchange(&code, Some("http://evil.example")).await;
    assert_problem(foreign, StatusCode::FORBIDDEN, "origin").await;
    let paired = host.exchange(&code, Some(ORIGIN)).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    assert_eq!(paired.headers()[header::CACHE_CONTROL], "no-store");
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap();
    let (pair, attributes) = cookie.split_once("; ").unwrap();
    assert!(pair.starts_with("assistant_session=") && pair.len() > 20);
    assert_eq!(
        attributes,
        format!(
            "Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
            SESSION_TTL / 1000
        )
    );
    let replay = host.exchange(&code, Some(ORIGIN)).await;
    assert_problem(replay, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    // A script without Origin can pair with a fresh code.
    let scripted = host.exchange(&host.code(), None).await;
    assert_eq!(scripted.status(), StatusCode::NO_CONTENT);
    let expired = host.pairing().mint_code(now_ms() - CODE_TTL - 1).unwrap();
    let late = host.exchange(&expired, Some(ORIGIN)).await;
    assert_problem(late, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    for body in ["{", r#"{"code":"c","colour":"red"}"#, r#"{"code":1}"#] {
        let response = host
            .send("POST", "/api/v1/pair/exchange", body, &[("origin", ORIGIN)])
            .await;
        assert_problem(response, StatusCode::BAD_REQUEST, "malformed").await;
    }
}

#[tokio::test]
async fn the_cookie_is_secure_behind_a_trusted_https_origin() {
    let host = Host::with(config(Some("https://bosco.example")), |s| s).await;
    let code = host.code();
    let local = host.exchange(&code, Some(ORIGIN)).await;
    assert_problem(local, StatusCode::FORBIDDEN, "origin").await;
    let paired = host.exchange(&code, Some("https://bosco.example")).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.ends_with("; Secure"), "{cookie}");
    assert!(cookie.contains("; HttpOnly; SameSite=Strict;"), "{cookie}");
}

#[tokio::test]
async fn a_paired_browser_reads_tasks_and_cards() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let with = [("cookie", cookie.as_str())];
    let session = host.get("/api/v1/session", &with).await;
    assert_eq!(session.status(), StatusCode::OK);
    let session = json_body(session).await;
    assert_eq!(session["via"], "cookie");
    assert_eq!(session["timezone"], "Europe/Paris");
    assert!(session["expires_at"].as_str().unwrap().ends_with('Z'));

    let tasks = host.get("/api/v1/tasks", &with).await;
    assert_eq!(tasks.status(), StatusCode::OK);
    assert_eq!(tasks.headers()[header::CONTENT_TYPE], "application/json");
    assert_eq!(tasks.headers()[header::CACHE_CONTROL], "no-store");
    let tasks = json_body(tasks).await;
    let ids: Vec<_> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ids,
        ["demo-task-parcel", "demo-task-insurance", "demo-task-edf"]
    );
    assert_eq!(tasks["watermark"], 0);
    assert!(tasks.get("next_cursor").is_none());
    assert_eq!(tasks["items"][2]["source_label"], demo::DEMO_LABEL);

    let owner = json_body(
        host.get("/api/v1/tasks?assignee=owner&limit=1", &with)
            .await,
    )
    .await;
    assert_eq!(owner["items"].as_array().unwrap().len(), 1);
    assert_eq!(owner["items"][0]["id"], "demo-task-insurance");
    let next = owner["next_cursor"].as_str().unwrap();
    let rest = json_body(
        host.get(
            &format!("/api/v1/tasks?assignee=owner&limit=1&cursor={next}"),
            &with,
        )
        .await,
    )
    .await;
    assert_eq!(rest["items"][0]["id"], "demo-task-edf");
    assert!(rest.get("next_cursor").is_none());

    let detail = host.get("/api/v1/tasks/demo-task-edf", &with).await;
    assert_eq!(detail.status(), StatusCode::OK);
    assert_eq!(detail.headers()[header::ETAG], "\"0\"");
    let detail = json_body(detail).await;
    assert_eq!(detail["data"], json!({"demo": true}));
    assert_eq!(detail["revision"], 0);

    let proposed = host.propose("matin", "dates.hour(now) < 12").await;
    let cards = json_body(host.get("/api/v1/cards?state=pending", &with).await).await;
    assert_eq!(cards["items"].as_array().unwrap().len(), 1);
    assert_eq!(cards["items"][0]["id"], proposed["id"]);
    assert_eq!(cards["items"][0]["subject"]["kind"], "change");
    assert_eq!(cards["items"][0]["change"]["target_id"], "matin");
    assert_eq!(cards["items"][0]["change"]["version"], 1);
    let path = format!("/api/v1/cards/{}", proposed["id"].as_str().unwrap());
    let card = host.get(&path, &with).await;
    assert_eq!(card.status(), StatusCode::OK);
    assert!(card.headers().get(header::ETAG).is_none());
    assert_eq!(json_body(card).await, cards["items"][0]);

    let missing = host.get("/api/v1/tasks/nope", &with).await;
    assert_problem(missing, StatusCode::NOT_FOUND, "not_found").await;
    let missing = host.get("/api/v1/cards/nope", &with).await;
    assert_problem(missing, StatusCode::NOT_FOUND, "not_found").await;
    let invalid = host.get("/api/v1/tasks?state=open&limit=500", &with).await;
    let invalid = assert_problem(invalid, StatusCode::UNPROCESSABLE_ENTITY, "invalid").await;
    let paths: Vec<_> = invalid["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["state", "limit"]);
    for query in ["colour=red", "limit=many"] {
        let response = host.get(&format!("/api/v1/cards?{query}"), &with).await;
        assert_problem(response, StatusCode::BAD_REQUEST, "malformed").await;
    }
}

#[tokio::test]
async fn the_bearer_reads_but_never_acts_as_the_owner() {
    let host = Host::new().await;
    let bearer = format!("Bearer {TOKEN}");
    let with = [("authorization", bearer.as_str())];
    let tasks = host.get("/api/v1/tasks", &with).await;
    assert_eq!(tasks.status(), StatusCode::OK);
    assert_eq!(json_body(tasks).await["items"].as_array().unwrap().len(), 3);
    let session = json_body(host.get("/api/v1/session", &with).await).await;
    assert_eq!(session, json!({"via": "bearer"}));
    let logout = host
        .send(
            "POST",
            "/api/v1/logout",
            "",
            &[
                ("authorization", bearer.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_problem(logout, StatusCode::FORBIDDEN, "owner_only").await;
    let wrong = host
        .get(
            "/api/v1/tasks",
            &[("authorization", "Bearer 0123456789abcdef0123456789abcdeX")],
        )
        .await;
    assert_problem(wrong, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

#[tokio::test]
async fn logout_needs_the_csrf_header_and_the_allowed_origin_then_ends_the_session() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let logout = |headers: Vec<(&'static str, String)>| {
        let host = &host;
        let mut all = vec![("cookie", cookie.clone())];
        all.extend(headers);
        async move {
            let refs: Vec<(&str, &str)> = all.iter().map(|(n, v)| (*n, v.as_str())).collect();
            host.send("POST", "/api/v1/logout", "", &refs).await
        }
    };
    let no_csrf = logout(vec![("origin", ORIGIN.into())]).await;
    assert_problem(no_csrf, StatusCode::FORBIDDEN, "csrf").await;
    let no_origin = logout(vec![("x-assistant-request", "1".into())]).await;
    assert_problem(no_origin, StatusCode::FORBIDDEN, "origin").await;
    let foreign = logout(vec![
        ("x-assistant-request", "1".into()),
        ("origin", "http://127.0.0.1:9999".into()),
    ])
    .await;
    assert_problem(foreign, StatusCode::FORBIDDEN, "origin").await;
    // Still signed in after the refusals.
    let tasks = host.get("/api/v1/tasks", &[("cookie", &cookie)]).await;
    assert_eq!(tasks.status(), StatusCode::OK);
    let done = logout(vec![
        ("x-assistant-request", "1".into()),
        ("origin", "http://localhost:8711".into()),
    ])
    .await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(done.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        done.headers()[header::SET_COOKIE],
        "assistant_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0"
    );
    let after = host.get("/api/v1/tasks", &[("cookie", &cookie)]).await;
    assert_problem(after, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    let logged_out = host.send("POST", "/api/v1/logout", "", &[]).await;
    assert_problem(logged_out, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

#[tokio::test]
async fn an_expired_session_is_unauthenticated() {
    let host = Host::new().await;
    let past = now_ms() - SESSION_TTL - 10_000;
    let mut pairing = host.pairing();
    let code = pairing.mint_code(past).unwrap();
    let (secret, expires_at) = pairing.exchange(&code, past + 1).unwrap().unwrap();
    assert!(expires_at < now_ms());
    let cookie = format!("assistant_session={secret}");
    let response = host.get("/api/v1/session", &[("cookie", &cookie)]).await;
    assert_problem(response, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

#[tokio::test]
async fn public_routes_are_rate_limited() {
    let host = Host::with(config(None), |state| {
        state.with_public_budget(2, Duration::from_secs(60))
    })
    .await;
    assert_eq!(
        host.get("/api/v1/health", &[]).await.status(),
        StatusCode::OK
    );
    assert_eq!(host.get("/", &[]).await.status(), StatusCode::OK);
    let page = host.get("/api/v1/health", &[]).await;
    // Links have a budget of their own.
    for _ in 0..2 {
        let guess = host.exchange("guess", Some(ORIGIN)).await;
        assert_problem(guess, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    }
    let link = host.exchange("guess", Some(ORIGIN)).await;
    for limited in [page, link] {
        let retry = limited.headers()[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .to_owned();
        assert!(retry.parse::<u64>().unwrap() > 0);
        assert_problem(limited, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
    }
    // Authenticated reads have no public budget.
    let bearer = format!("Bearer {TOKEN}");
    let tasks = host
        .get("/api/v1/tasks", &[("authorization", &bearer)])
        .await;
    assert_eq!(tasks.status(), StatusCode::OK);
}

#[tokio::test]
async fn framework_rejections_are_problems_with_the_specified_codes() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let with = [("cookie", cookie.as_str())];
    // An oversized pairing body is malformed input, refused before any code is spent.
    let code = host.code();
    let oversized = format!(
        r#"{{"code":"{code}","pad":"{}"}}"#,
        "x".repeat(3 * 1024 * 1024)
    );
    let response = host
        .send(
            "POST",
            "/api/v1/pair/exchange",
            &oversized,
            &[("origin", ORIGIN)],
        )
        .await;
    assert_problem(response, StatusCode::BAD_REQUEST, "malformed").await;
    let paired = host.exchange(&code, Some(ORIGIN)).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    // An id that is not UTF-8 names no resource.
    for path in ["/api/v1/tasks/%FF", "/api/v1/cards/%FF%FE"] {
        let response = host.get(path, &with).await;
        assert_problem(response, StatusCode::NOT_FOUND, "not_found").await;
    }
}

const WORKFLOW_ROUTES: [&str; 4] = [
    "/api/v1/workflows",
    "/api/v1/workflows/demo-releve-matin",
    "/api/v1/runs?workflow=demo-releve-matin",
    "/api/v1/runs/event%3A1%3Ademo-releve-matin",
];

#[tokio::test]
async fn workflows_and_runs_are_read_routes_for_a_paired_browser_or_the_bearer() {
    let host = Host::new().await;
    for path in WORKFLOW_ROUTES {
        let unpaired = host.get(path, &[]).await;
        assert_problem(unpaired, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    }
    let bearer = format!("Bearer {TOKEN}");
    let cookie = host.pair().await;
    for credential in [
        ("authorization", bearer.as_str()),
        ("cookie", cookie.as_str()),
    ] {
        let mut bodies = Vec::new();
        for path in WORKFLOW_ROUTES {
            let response = host.get(path, &[credential]).await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            bodies.push(json_body(response).await);
        }
        let [list, detail, runs, run] = <[Value; 4]>::try_from(bodies).unwrap();
        let ids: Vec<_> = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["demo-releve-weekend", "demo-releve-matin"]);
        assert_eq!(list["watermark"], 0);
        assert_eq!(
            list["items"][1]["sentence"],
            "Quand un événement demo.reading@1 arrive : note le résultat morning."
        );
        assert_eq!(detail["id"], "demo-releve-matin");
        assert_eq!(detail["active_version"], 1);
        assert_eq!(
            detail["graph"]["edges"],
            json!([{"from": "event", "to": "morning_check"}])
        );
        assert_eq!(
            detail["outputs"],
            json!([{"name": "morning", "type": "boolean"}])
        );
        assert_eq!(runs["items"].as_array().unwrap().len(), 1);
        assert_eq!(runs["items"][0]["id"], "event:1:demo-releve-matin");
        assert_eq!(run["state"], "succeeded");
        assert_eq!(run["path"][0]["node_id"], "morning_check");
        assert_eq!(
            run["outputs"],
            json!([{"name": "morning", "value": true, "triggering_time": "2026-12-07T08:30:00Z", "provenance": "external"}])
        );
        assert_eq!(run["effects"], json!([]));
        // Structure only: no node result, input or event payload reaches the wire.
        let text = run.to_string();
        assert!(!text.contains("kwh") && !text.contains("result"), "{text}");
    }
    let with = [("cookie", cookie.as_str())];
    let unescaped = json_body(
        host.get("/api/v1/runs/event:1:demo-releve-weekend", &with)
            .await,
    )
    .await;
    assert_eq!(unescaped["outputs"][0]["value"], false);
    for path in ["/api/v1/workflows/nope", "/api/v1/runs/nope"] {
        assert_problem(
            host.get(path, &with).await,
            StatusCode::NOT_FOUND,
            "not_found",
        )
        .await;
    }
    let invalid = host.get("/api/v1/runs?state=open&workflow=", &with).await;
    let invalid = assert_problem(invalid, StatusCode::UNPROCESSABLE_ENTITY, "invalid").await;
    let paths: Vec<_> = invalid["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["workflow", "state"]);
    for query in ["/api/v1/workflows?state=enabled", "/api/v1/runs?limit=many"] {
        assert_problem(
            host.get(query, &with).await,
            StatusCode::BAD_REQUEST,
            "malformed",
        )
        .await;
    }
}

// Given the seeded demo workflows and one the owner approved from its card
// When the owner, the bearer and an unpaired caller read a workflow's stored definition, and
//   the list and detail are read
// Then the owner gets the stored JSON object, its persona and active version for both; the
//   bearer gets 403 owner_only and the unpaired caller 401; an unknown workflow is 404; the list
//   and detail carry the persona but never the definition
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_reads_a_workflows_stored_definition() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let card = host.propose("matin", "dates.hour(now) < 12").await;
    let approve = json!({"option": "approve", "binding": card["binding"]}).to_string();
    let answered = host
        .send(
            "POST",
            &format!("/api/v1/cards/{}/answer", card["id"].as_str().unwrap()),
            &approve,
            &owner,
        )
        .await;
    assert_eq!(answered.status(), StatusCode::OK);
    let with = [("cookie", cookie.as_str())];
    for id in ["demo-releve-matin", "matin"] {
        let path = format!("/api/v1/workflows/{id}/definition");
        let response = host.get(&path, &with).await;
        assert_eq!(response.status(), StatusCode::OK, "{id}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let read = json_body(response).await;
        let mut keys: Vec<&String> = read.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["definition", "persona", "version"]);
        assert!(read["definition"].is_object(), "{read}");
        assert_eq!(read["definition"]["id"], id);
        assert_eq!(read["definition"]["steps"][0]["id"], "morning_check");
        assert_eq!(
            (&read["persona"], &read["version"]),
            (&json!("budget"), &json!(1))
        );
        let bearer = format!("Bearer {TOKEN}");
        assert_problem(
            host.get(&path, &[("authorization", bearer.as_str())]).await,
            StatusCode::FORBIDDEN,
            "owner_only",
        )
        .await;
        assert_problem(
            host.get(&path, &[]).await,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        )
        .await;
        let detail = json_body(host.get(&format!("/api/v1/workflows/{id}"), &with).await).await;
        assert_eq!(detail["persona"], "budget");
        assert!(detail.get("definition").is_none(), "{detail}");
    }
    let list = json_body(host.get("/api/v1/workflows", &with).await).await;
    for item in list["items"].as_array().unwrap() {
        assert_eq!(item["persona"], "budget", "{item}");
        assert!(item.get("definition").is_none(), "{item}");
    }
    assert_problem(
        host.get("/api/v1/workflows/nope/definition", &with).await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}

// Given a callable workflow proposed with no event subscription, allowed to coordinator and budget
//   and pinned for coordinator
// When the owner reads its card, approves it, then reads the definition and the workflow detail
// Then the card carries both execute rights and the callable contract; the definition endpoint
//   returns the callable contract at version 1; the detail sentence names the callable personas;
//   coordinator reads it pinned, budget searchable, ops absent; no subscription or run exists
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_reads_and_activates_a_callable_workflow_contract() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let definition = json!({
        "lang": 1, "kind": "workflow", "id": "classeur", "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [],
        "limits": {"allowance_s": 60}, "outputs": {"matched": {"type": "boolean"}},
        "callable": {
            "description": "Classe un document et renvoie sa décision.",
            "input": {"type": "object", "properties": {"reference": {"type": "string"}}, "required": ["reference"]},
            "allow": ["coordinator", "budget"],
            "pin": ["coordinator"]
        },
        "steps": [{"id": "yes", "output": {"matched": "True"}}]
    });
    let proposal = host
        .engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap();
    let assistant_engine::Proposal::Proposed { card, version, .. } = proposal else {
        panic!("refused: {proposal:?}");
    };
    assert_eq!(version, 1);
    let with = [("cookie", cookie.as_str())];
    let read = json_body(host.get(&format!("/api/v1/cards/{}", card.id), &with).await).await;
    assert_eq!(
        read["change"]["rights_delta"],
        json!({"added": ["execute:budget", "execute:coordinator"], "removed": []})
    );
    let proposed: Value = serde_json::from_str(
        read["change"]["definition"]
            .as_str()
            .expect("rendered definition"),
    )
    .unwrap();
    assert_eq!(proposed["callable"], definition["callable"]);
    let approve = json!({"option": "approve", "binding": read["binding"]}).to_string();
    let answered = host
        .send(
            "POST",
            &format!("/api/v1/cards/{}/answer", card.id),
            &approve,
            &owner,
        )
        .await;
    assert_eq!(answered.status(), StatusCode::OK);
    let detail = json_body(host.get("/api/v1/workflows/classeur", &with).await).await;
    assert!(detail["subscriptions"].as_array().unwrap().is_empty());
    assert_eq!(
        detail["sentence"],
        "Appelable par coordinator, budget (épinglé pour coordinator) : note matched : vrai."
    );
    let stored = json_body(
        host.get("/api/v1/workflows/classeur/definition", &with)
            .await,
    )
    .await;
    assert_eq!(stored["version"], 1);
    assert_eq!(stored["persona"], "budget");
    assert_eq!(stored["definition"]["callable"], definition["callable"]);
    let coordinator = host.engine.callable_workflows("coordinator").unwrap();
    assert_eq!(coordinator.len(), 1);
    assert!(coordinator[0].pinned);
    let budget = host.engine.callable_workflows("budget").unwrap();
    assert_eq!(budget.len(), 1);
    assert!(!budget[0].pinned);
    assert!(host.engine.callable_workflows("ops").unwrap().is_empty());
    let view = host.engine.workflow_callable("classeur").unwrap().unwrap();
    assert_eq!(view.effective, ["coordinator", "budget"]);
    assert_eq!(view.persona.as_deref(), Some("budget"));
    let runs = json_body(host.get("/api/v1/runs?workflow=classeur", &with).await).await;
    assert!(runs["items"].as_array().unwrap().is_empty());
}

// Given an approved workflow that adds each sample invoice's reference to its `offers` set
// When a sample invoice runs, and before it ran
// Then the workflow detail's `seen` carries no set before, and after the run the set's count and
//   last key
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_detail_carries_its_seen_summary_after_a_run() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let definition = json!({
        "lang": 1, "kind": "workflow", "id": "memoire-factures", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "demo.invoice@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "retiens", "seen": {
            "set": "offers", "key": "event.payload.reference", "mode": "add"
        }}]
    });
    let card = match host
        .engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap()
    {
        assistant_engine::Proposal::Proposed { card, .. } => card,
        other => panic!("refused: {other:?}"),
    };
    let approve = json!({"option": "approve", "binding": card.binding}).to_string();
    let path = format!("/api/v1/cards/{}/answer", card.id);
    assert_eq!(
        host.send("POST", &path, &approve, &owner).await.status(),
        StatusCode::OK
    );
    let with = [("cookie", cookie.as_str())];
    let before = json_body(host.get("/api/v1/workflows/memoire-factures", &with).await).await;
    assert_eq!(before["seen"], json!([]));
    let invoice = json!({
        "reference": "F-MEM-1", "supplier": "EDF", "amount_cents": 8200, "issued_on": "2026-12-01"
    })
    .to_string();
    let response = host
        .send("POST", "/api/v1/demo/invoices", &invoice, &owner)
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(json_body(response).await["runs_finished"], json!(1));
    let after = json_body(host.get("/api/v1/workflows/memoire-factures", &with).await).await;
    assert_eq!(
        after["seen"],
        json!([{"set": "offers", "count": 1, "last_key": "F-MEM-1"}])
    );
}

// Given a workflow approved at version 1 and modified to version 2
// When the history is read with the cookie, the bearer and no credential
// Then the owner and the bearer get the versions newest first with the active one, hash, base and
//   card state and never a definition; an unpaired caller gets 401 and an unknown workflow 404
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflows_versions_are_listed_to_every_reader_as_metadata() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    for expression in ["dates.hour(now) < 12", "dates.hour(now) < 11"] {
        approve(&host, &owner, &host.propose("matin", expression).await).await;
    }
    let path = "/api/v1/workflows/matin/versions";
    let bearer = format!("Bearer {TOKEN}");
    for headers in [
        vec![("cookie", cookie.as_str())],
        vec![("authorization", bearer.as_str())],
    ] {
        let response = host.get(path, &headers).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = json_body(response).await;
        assert_eq!(body["active_version"], 2);
        let items = body["items"].as_array().unwrap();
        let summary: Vec<_> = items
            .iter()
            .map(|v| {
                (
                    v["version"].as_u64(),
                    v["active"].as_bool(),
                    v["state"].as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (Some(2), Some(true), Some("approved")),
                (Some(1), Some(false), Some("approved"))
            ]
        );
        assert_eq!(items[0]["base_version"], 1);
        assert!(items[1].get("base_version").is_none(), "{}", items[1]);
        assert_eq!(items[0]["hash"].as_str().unwrap().len(), 64);
        assert!(items[0]["sentence"].as_str().unwrap().contains("morning"));
        assert!(items[0]["card_id"].is_string() && items[0]["created_at"].is_string());
        assert!(!body.to_string().contains("\"steps\""), "{body}");
    }
    assert_problem(
        host.get(path, &[]).await,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
    )
    .await;
    assert_problem(
        host.get(
            "/api/v1/workflows/nope/versions",
            &[("cookie", cookie.as_str())],
        )
        .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}

/// The versions of workflow `matin`, read with `cookie`.
async fn versions(host: &Host, cookie: &str) -> Value {
    json_body(
        host.get("/api/v1/workflows/matin/versions", &[("cookie", cookie)])
            .await,
    )
    .await
}

/// Answer `card` with its approval over the owner's cookie.
async fn approve(host: &Host, owner: &[(&str, &str)], card: &Value) {
    let approve = json!({"option": "approve", "binding": card["binding"]}).to_string();
    let answered = host
        .send(
            "POST",
            &format!("/api/v1/cards/{}/answer", card["id"].as_str().unwrap()),
            &approve,
            owner,
        )
        .await;
    assert_eq!(answered.status(), StatusCode::OK);
}

// Given a workflow at version 2 with version 1 stored
// When the owner asks to return to versions that do not exist, to the active one, with malformed
//   bodies, without the owner's credentials, and then to version 1
// Then 404 (workflow or version), 409 already_active and 400 malformed change nothing, the
//   bearer, a missing CSRF header and a foreign origin are refused, and version 1 answers 200 with
//   a pending card of version 3 based on 2 that activates nothing until approved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_proposes_a_return_to_an_earlier_version_as_a_pending_card() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    for expression in ["dates.hour(now) < 12", "dates.hour(now) < 11"] {
        approve(&host, &owner, &host.propose("matin", expression).await).await;
    }
    let path = "/api/v1/workflows/matin/rollback";
    let before = versions(&host, &cookie).await;

    assert_problem(
        host.send(
            "POST",
            "/api/v1/workflows/nope/rollback",
            r#"{"version":1}"#,
            &owner,
        )
        .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    assert_problem(
        host.send("POST", path, r#"{"version":9}"#, &owner).await,
        StatusCode::NOT_FOUND,
        "unknown_version",
    )
    .await;
    assert_problem(
        host.send("POST", path, r#"{"version":2}"#, &owner).await,
        StatusCode::CONFLICT,
        "already_active",
    )
    .await;
    for body in [
        "",
        "[1]",
        "{}",
        r#"{"version":0}"#,
        r#"{"version":-1}"#,
        r#"{"version":"1"}"#,
        r#"{"version":1.5}"#,
        r#"{"version":1,"extra":true}"#,
        r#"{"version":1,"version":1}"#,
        r#"{"version":18446744073709551616}"#,
    ] {
        assert_problem(
            host.send("POST", path, body, &owner).await,
            StatusCode::BAD_REQUEST,
            "malformed",
        )
        .await;
    }
    let bearer = format!("Bearer {TOKEN}");
    let body = r#"{"version":1}"#;
    assert_problem(
        host.send("POST", path, body, &[("authorization", bearer.as_str())])
            .await,
        StatusCode::FORBIDDEN,
        "owner_only",
    )
    .await;
    assert_problem(
        host.send("POST", path, body, &[]).await,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
    )
    .await;
    assert_problem(
        host.send(
            "POST",
            path,
            body,
            &[("cookie", cookie.as_str()), ("origin", ORIGIN)],
        )
        .await,
        StatusCode::FORBIDDEN,
        "csrf",
    )
    .await;
    assert_problem(
        host.send(
            "POST",
            path,
            body,
            &[
                ("cookie", cookie.as_str()),
                ("x-assistant-request", "1"),
                ("origin", "http://evil.example"),
            ],
        )
        .await,
        StatusCode::FORBIDDEN,
        "origin",
    )
    .await;
    assert_eq!(
        versions(&host, &cookie).await,
        before,
        "no refusal stored anything"
    );

    let response = host.send("POST", path, body, &owner).await;
    assert_eq!(response.status(), StatusCode::OK);
    let card = json_body(response).await;
    assert_eq!(card["state"], "pending");
    assert_eq!(card["change"]["version"], 3);
    assert_eq!(card["change"]["base_version"], 2);
    assert!(
        card["change"]["definition"]
            .as_str()
            .unwrap()
            .contains("< 12")
    );
    assert!(
        card["change"]["base_definition"]
            .as_str()
            .unwrap()
            .contains("< 11")
    );
    let listed = versions(&host, &cookie).await;
    assert_eq!(
        listed["active_version"], 2,
        "nothing activates before the answer"
    );
    assert_eq!(listed["items"][0]["state"], "pending");
    approve(&host, &owner, &card).await;
    let listed = versions(&host, &cookie).await;
    assert_eq!(listed["active_version"], 3);
    assert_eq!(listed["items"][0]["hash"], listed["items"][2]["hash"]);
}

// Given a stored version whose persona the host no longer runs
// When the owner returns to it
// Then the answer is 422 invalid with the validator's diagnostics and no version is added
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_to_a_version_the_catalogue_no_longer_accepts_is_unprocessable() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    for expression in ["dates.hour(now) < 12", "dates.hour(now) < 11"] {
        approve(&host, &owner, &host.propose("matin", expression).await).await;
    }
    host.engine.set_personas(["coordinator"]);
    let answer = assert_problem(
        host.send(
            "POST",
            "/api/v1/workflows/matin/rollback",
            r#"{"version":1}"#,
            &owner,
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
    )
    .await;
    assert_eq!(answer["errors"][0]["code"], "unknown_persona");
    let listed = json_body(
        host.get(
            "/api/v1/workflows/matin/versions",
            &[("cookie", cookie.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(listed["items"].as_array().unwrap().len(), 2);
}

/// The `state` and `revision` of task `id` in engine.db, read with a connection of its own.
fn task_row(host: &Host, id: &str) -> Option<(String, i64)> {
    let db = rusqlite::Connection::open_with_flags(
        host.dir.path().join("engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row(
        "SELECT state, revision FROM task WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .ok()
}

// Given a demo task at revision 0 and a paired browser
// When the owner marks it done without the owner's credentials, CSRF header or Origin,
//   without If-Match, with a malformed or stale one, with a body, then at its revision, then
//   again, and marks a missing task done
// Then only the paired owner's request at the current revision changes the row, once, to done
//   at revision 1 (its ETag); every other request is refused with its problem and leaves the
//   row as it was
#[tokio::test]
async fn the_owner_marks_a_task_done_at_its_revision() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let path = "/api/v1/tasks/demo-task-edf/done";
    let bearer = format!("Bearer {TOKEN}");
    let owner = |extra: &'static [(&'static str, &'static str)]| {
        let mut headers = vec![
            ("cookie", cookie.as_str()),
            ("x-assistant-request", "1"),
            ("origin", ORIGIN),
        ];
        headers.extend_from_slice(extra);
        headers
    };
    let before = task_row(&host, "demo-task-edf");
    assert_eq!(before, Some(("todo".into(), 0)));
    type Refusal<'a> = (Vec<(&'a str, &'a str)>, &'a str, StatusCode, &'a str);
    let refusals: Vec<Refusal> = vec![
        (
            vec![("if-match", "\"0\"")],
            "",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            vec![
                ("authorization", bearer.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("if-match", "\"0\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "owner_only",
        ),
        (
            vec![
                ("cookie", cookie.as_str()),
                ("origin", ORIGIN),
                ("if-match", "\"0\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "csrf",
        ),
        (
            vec![
                ("cookie", cookie.as_str()),
                ("x-assistant-request", "1"),
                ("if-match", "\"0\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "origin",
        ),
        (
            owner(&[]),
            "",
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
        ),
        (
            owner(&[("if-match", "0x")]),
            "",
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner(&[("if-match", "*")]),
            "",
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner(&[("if-match", "\"0\"")]),
            r#"{"state":"done"}"#,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner(&[("if-match", "\"3\"")]),
            "",
            StatusCode::PRECONDITION_FAILED,
            "task_changed",
        ),
    ];
    for (headers, body, status, code) in refusals {
        assert_problem(host.send("POST", path, body, &headers).await, status, code).await;
        assert_eq!(task_row(&host, "demo-task-edf"), before, "{code}");
    }
    let done = host
        .send("POST", path, "", &owner(&[("if-match", "\"0\"")]))
        .await;
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(done.headers()[header::ETAG], "\"1\"");
    let body = json_body(done).await;
    assert_eq!(
        (body["state"].as_str(), body["revision"].as_u64()),
        (Some("done"), Some(1))
    );
    assert_eq!(task_row(&host, "demo-task-edf"), Some(("done".into(), 1)));
    assert_problem(
        host.send("POST", path, "", &owner(&[("if-match", "\"1\"")]))
            .await,
        StatusCode::CONFLICT,
        "transition_refused",
    )
    .await;
    assert_eq!(task_row(&host, "demo-task-edf"), Some(("done".into(), 1)));
    assert_problem(
        host.send(
            "POST",
            "/api/v1/tasks/missing/done",
            "",
            &owner(&[("if-match", "\"0\"")]),
        )
        .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}

// Given failed tasks in several configurations and a paired browser
// When the owner calls POST .../relaunch with each refusal and with an eligible task
// Then relaunch is owner-only at the revision, checks failure state, rights, dependencies and
//   kind before claiming, is unavailable without conversations, and leaves /start and PATCH
//   reopening as they were
#[tokio::test]
async fn a_failed_task_relaunch_is_one_explicit_owner_write_with_its_own_preconditions() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        r#"INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,result,ever_terminal,revision,last_lock_generation) VALUES
               ('relaunch-failed','Essayée','', 'task','test','failure','persona','budget','owner','[]','[]','{"error":"previous failure"}',1,2,0),
               ('relaunch-rights','Droits','', 'task','test','failure','persona','budget','owner','["send_mail"]','[]','{"error":"previous failure"}',1,2,0),
               ('relaunch-owner','À moi','', 'task','test','failure','owner',NULL,'owner','[]','[]','{"error":"previous failure"}',1,2,0),
               ('relaunch-todo','À faire','', 'task','test','todo','persona','budget','owner','[]','[]',NULL,0,2,0),
               ('relaunch-suggestion','Suggestion','', 'suggestion','test','failure','persona','budget','owner','[]','[]','{"error":"previous failure"}',1,2,0),
               ('relaunch-source','Source','', 'task','test','todo','owner',NULL,'owner','[]','[]',NULL,0,1,1),
               ('relaunch-dep','Dépend','', 'task','test','failure','persona','budget','owner','[]','[]','{"error":"previous failure"}',1,2,0),
               ('relaunch-pre','Prédécesseur','', 'task','test','todo','owner',NULL,'owner','[]','[]',NULL,0,0,0);
           INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,result,ever_terminal,revision,last_lock_generation,interrupted_task_id,interrupted_generation)
               VALUES ('relaunch-incident','Incident','', 'incident','test','failure','persona','budget','watchdog','[]','[]','{"error":"previous failure"}',1,2,1,'relaunch-source',1);
           INSERT INTO task_dependency(task_id,depends_on) VALUES ('relaunch-dep','relaunch-pre');"#,
    )
    .unwrap();
    drop(db);
    let path = "/api/v1/tasks/relaunch-failed/relaunch";
    let bearer = format!("Bearer {TOKEN}");
    for (headers, body, status, code) in [
        (
            vec![("if-match", "\"2\"")],
            "",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            vec![
                ("authorization", bearer.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("if-match", "\"2\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "owner_only",
        ),
        (
            vec![
                ("cookie", cookie.as_str()),
                ("origin", ORIGIN),
                ("if-match", "\"2\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "csrf",
        ),
        (
            vec![
                ("cookie", cookie.as_str()),
                ("x-assistant-request", "1"),
                ("if-match", "\"2\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "origin",
        ),
        (
            vec![owner[0], owner[1], owner[2]],
            "",
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
        ),
        (
            vec![owner[0], owner[1], owner[2], ("if-match", "2")],
            "",
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            vec![owner[0], owner[1], owner[2], ("if-match", "\"2\"")],
            r#"{"state":"todo"}"#,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            vec![owner[0], owner[1], owner[2], ("if-match", "\"1\"")],
            "",
            StatusCode::PRECONDITION_FAILED,
            "task_changed",
        ),
    ] {
        assert_problem(host.send("POST", path, body, &headers).await, status, code).await;
        assert_eq!(
            task_row(&host, "relaunch-failed"),
            Some(("failure".into(), 2)),
            "{code}"
        );
    }
    let at = |tag| [owner[0], owner[1], owner[2], ("if-match", tag)];
    for (id, expected_status, expected_code) in [
        ("relaunch-todo", StatusCode::CONFLICT, "transition_refused"),
        (
            "relaunch-rights",
            StatusCode::CONFLICT,
            "transition_refused",
        ),
        ("relaunch-owner", StatusCode::CONFLICT, "transition_refused"),
        (
            "relaunch-suggestion",
            StatusCode::CONFLICT,
            "transition_refused",
        ),
        (
            "relaunch-incident",
            StatusCode::CONFLICT,
            "transition_refused",
        ),
        ("relaunch-dep", StatusCode::CONFLICT, "waiting_dependency"),
    ] {
        let response = host
            .send(
                "POST",
                &format!("/api/v1/tasks/{id}/relaunch"),
                "",
                &at("\"2\""),
            )
            .await;
        let problem = assert_problem(response, expected_status, expected_code).await;
        if expected_code == "waiting_dependency" {
            assert_eq!(problem["errors"][0]["path"], "after");
            assert!(
                problem["errors"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("relaunch-pre")
                    || problem["errors"][0]["message"]
                        .as_str()
                        .unwrap()
                        .contains("Prédécesseur"),
                "{problem}"
            );
        }
    }
    // The failed task keeps its reason and revision; chat start does not accept a failure.
    let detail = json_body(
        host.get(
            "/api/v1/tasks/relaunch-failed",
            &[("cookie", cookie.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(detail["state"], "failure");
    assert_eq!(detail["revision"], 2);
    assert_eq!(detail["result"], json!({"error": "previous failure"}));
    assert_problem(
        host.send(
            "POST",
            "/api/v1/tasks/relaunch-failed/start",
            "",
            &at("\"2\""),
        )
        .await,
        StatusCode::CONFLICT,
        "transition_refused",
    )
    .await;
    // Eligible without conversations: refused before any claim and nothing written.
    let unavailable = host.send("POST", path, "", &at("\"2\"")).await;
    assert_problem(
        unavailable,
        StatusCode::SERVICE_UNAVAILABLE,
        "conversations_unavailable",
    )
    .await;
    assert_eq!(
        task_row(&host, "relaunch-failed"),
        Some(("failure".into(), 2))
    );
    // A failed persona task is relaunched, never reopened to todo with PATCH.
    let reopened = host
        .send(
            "PATCH",
            "/api/v1/tasks/relaunch-failed",
            r#"{"state":"todo"}"#,
            &at("\"2\""),
        )
        .await;
    assert_problem(reopened, StatusCode::CONFLICT, "transition_refused").await;
    assert_eq!(
        task_row(&host, "relaunch-failed"),
        Some(("failure".into(), 2))
    );
    assert_problem(
        host.send("POST", "/api/v1/tasks/missing/relaunch", "", &at("\"0\""))
            .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}

#[tokio::test]
async fn the_owner_manages_a_manual_wait_without_dispatching_the_task() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let created = host
        .send(
            "POST",
            "/api/v1/tasks",
            r#"{"title":"Check delivery","category":"home","assignee":"persona:shopper"}"#,
            &owner,
        )
        .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let item = json_body(created).await;
    let id = item["id"].as_str().unwrap();
    let path = format!("/api/v1/tasks/{id}");
    let at = |tag| [owner[0], owner[1], owner[2], ("if-match", tag)];
    let enter = r#"{"state":"waiting","waiting_for":"  Delivery confirmation  "}"#;
    let bearer = format!("Bearer {TOKEN}");
    assert_problem(
        host.send(
            "PATCH",
            &path,
            enter,
            &[("authorization", &bearer), ("if-match", "\"0\"")],
        )
        .await,
        StatusCode::FORBIDDEN,
        "owner_only",
    )
    .await;
    for body in [
        r#"{"state":"waiting","waiting_for":"   "}"#,
        r#"{"state":"waiting"}"#,
        r#"{"state":"todo","waiting_for":"Not legal here"}"#,
    ] {
        let problem = assert_problem(
            host.send("PATCH", &path, body, &at("\"0\"")).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
        )
        .await;
        assert_eq!(problem["errors"][0]["path"], "waiting_for");
    }
    let entered = host.send("PATCH", &path, enter, &at("\"0\"")).await;
    assert_eq!(entered.status(), StatusCode::OK);
    assert_eq!(entered.headers()[header::ETAG], "\"1\"");
    let waiting = json_body(entered).await;
    assert_eq!(waiting["state"], "waiting");
    assert_eq!(
        waiting["waiting_for"],
        json!({"kind":"owner", "reason":"Delivery confirmation"})
    );
    assert_eq!(
        waiting["assignee"],
        json!({"kind":"persona","id":"shopper"})
    );
    assert_problem(
        host.send("PATCH", &path, enter, &at("\"0\"")).await,
        StatusCode::PRECONDITION_FAILED,
        "task_changed",
    )
    .await;
    let edited = host
        .send(
            "PATCH",
            &path,
            r#"{"state":"waiting","waiting_for":"Tracking number"}"#,
            &at("\"1\""),
        )
        .await;
    assert_eq!(edited.status(), StatusCode::OK);
    assert_eq!(edited.headers()[header::ETAG], "\"2\"");
    let list = json_body(host.get("/api/v1/tasks?state=waiting", &owner).await).await;
    let listed = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap();
    assert_eq!(listed["wait_reason"], "Tracking number");
    assert!(listed.get("waiting_for").is_none());
    assert!(listed.get("waiting_pairs").is_none());

    let Host { dir, app, engine } = host;
    drop(app);
    engine.close();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    let state = HostState::new(
        engine.clone(),
        dir.path().join("browser.db"),
        TOKEN.into(),
        &config(None),
    )
    .unwrap()
    .with_assistant_dirs(&host_dirs(dir.path()));
    let host = Host {
        app: router(state),
        dir,
        engine,
    };
    let detail = json_body(host.get(&path, &owner).await).await;
    assert_eq!(
        detail["waiting_for"],
        json!({"kind":"owner", "reason":"Tracking number"})
    );
    assert_eq!(detail["revision"], 2);
    let resumed = host
        .send("PATCH", &path, r#"{"state":"todo"}"#, &at("\"2\""))
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);
    let resumed = json_body(resumed).await;
    assert_eq!(resumed["state"], "todo");
    assert!(resumed.get("wait_reason").is_none() && resumed.get("waiting_for").is_none());

    for (from, wait, end, method, suffix, body, target) in [
        ("\"3\"", "\"4\"", 5, "POST", "/done", "", "done"),
        (
            "\"6\"",
            "\"7\"",
            8,
            "PATCH",
            "",
            r#"{"state":"cancelled"}"#,
            "cancelled",
        ),
    ] {
        if target == "cancelled" {
            assert_eq!(
                host.send("PATCH", &path, r#"{"state":"todo"}"#, &at("\"5\""))
                    .await
                    .status(),
                StatusCode::OK
            );
        }
        assert_eq!(
            host.send("PATCH", &path, enter, &at(from)).await.status(),
            StatusCode::OK
        );
        let finished = host
            .send(method, &format!("{path}{suffix}"), body, &at(wait))
            .await;
        assert_eq!(finished.status(), StatusCode::OK);
        let detail = json_body(finished).await;
        assert_eq!(detail["state"], target);
        assert_eq!(detail["revision"], end);
        assert!(detail.get("wait_reason").is_none() && detail.get("waiting_for").is_none());
    }
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    // The earlier reservation table is not written by any code now, so its count would always
    // be zero; only the lock generation and the waiting-index cleanup remain to check.
    let effects: (i64, i64) = db
        .query_row(
            "SELECT last_lock_generation, (SELECT count(*) FROM waiting_task_key WHERE task_id=?1)
             FROM task WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(effects, (0, 0));
}

// Given a waiting task created by a workflow, with its structured pairs in the stored wait
// When the owner reads the waiting task list over HTTP
// Then that item carries its pairs as `waiting_pairs` and neither `wait_reason` nor `waiting_for`
#[tokio::test]
async fn the_task_list_shows_a_workflow_wait_as_structured_pairs() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        r#"INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,creator_id,required_rights,evidence,waiting_for)
               VALUES ('wf-wait','Facture F-1','','task','factures','waiting','owner','workflow','budget','[]','[]','{"reference":"F-1","supplier":"EDF"}');
           INSERT INTO waiting_task_key(task_id,key,value) VALUES ('wf-wait','reference','F-1'),('wf-wait','supplier','EDF');"#,
    )
    .unwrap();
    let list = json_body(host.get("/api/v1/tasks?state=waiting", &owner).await).await;
    let waiting = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "wf-wait")
        .unwrap();
    assert_eq!(
        waiting["waiting_pairs"],
        json!({"reference": "F-1", "supplier": "EDF"})
    );
    assert!(waiting.get("wait_reason").is_none());
    assert!(waiting.get("waiting_for").is_none());
}

// Given two waiting tasks created by a workflow, with their structured pairs indexed
// When the owner moves one to done and tries to edit the title of the other over HTTP
// Then the move answers 200 with the next ETag, removes it from the waiting list and its index
//   rows, and the title edit answers 409 transition_refused with nothing written
#[tokio::test]
async fn the_owner_moves_a_workflow_wait_to_done_but_cannot_edit_its_fields() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        r#"INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,creator_id,required_rights,evidence,waiting_for) VALUES
               ('wf-close','Facture F-1','','task','factures','waiting','owner','workflow','budget','[]','[]','{"reference":"F-1","supplier":"EDF"}'),
               ('wf-edit','Facture F-2','','task','factures','waiting','owner','workflow','budget','[]','[]','{"reference":"F-2"}');
           INSERT INTO waiting_task_key(task_id,key,value) VALUES
               ('wf-close','reference','F-1'),('wf-close','supplier','EDF'),('wf-edit','reference','F-2');"#,
    )
    .unwrap();
    let at = |tag| [owner[0], owner[1], owner[2], ("if-match", tag)];
    let done = host
        .send(
            "PATCH",
            "/api/v1/tasks/wf-close",
            r#"{"state":"done"}"#,
            &at("\"0\""),
        )
        .await;
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(done.headers()[header::ETAG], "\"1\"");
    let done = json_body(done).await;
    assert_eq!(
        (done["state"].as_str(), done["revision"].as_u64()),
        (Some("done"), Some(1))
    );
    assert!(done.get("waiting_pairs").is_none() && done.get("wait_reason").is_none());
    let waiting = json_body(host.get("/api/v1/tasks?state=waiting", &owner).await).await;
    let items = waiting["items"].as_array().unwrap();
    assert!(items.iter().all(|item| item["id"] != "wf-close"));
    let kept = items.iter().find(|item| item["id"] == "wf-edit").unwrap();
    assert_eq!(kept["waiting_pairs"], json!({"reference": "F-2"}));

    let refused = assert_problem(
        host.send(
            "PATCH",
            "/api/v1/tasks/wf-edit",
            r#"{"title":"Autre titre"}"#,
            &at("\"0\""),
        )
        .await,
        StatusCode::CONFLICT,
        "transition_refused",
    )
    .await;
    assert_eq!(refused["code"], "transition_refused");
    let kept = json_body(host.get("/api/v1/tasks/wf-edit", &owner).await).await;
    assert_eq!(
        (
            kept["title"].as_str(),
            kept["state"].as_str(),
            kept["revision"].as_u64()
        ),
        (Some("Facture F-2"), Some("waiting"), Some(0))
    );
    assert_eq!(kept["waiting_pairs"], json!({"reference": "F-2"}));
    let rows: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM waiting_task_key WHERE task_id='wf-close'),
                    (SELECT count(*) FROM waiting_task_key WHERE task_id='wf-edit')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows, (0, 1));
}

// Given a waiting task created by a workflow, with its structured pairs indexed
// When the owner marks it done over HTTP with POST .../done
// Then it answers 200 with the next ETag, leaves the waiting list and removes its index rows
#[tokio::test]
async fn the_owner_finishes_a_workflow_wait_by_post_done() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        r#"INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,creator_id,required_rights,evidence,waiting_for) VALUES
               ('wf-done','Facture F-3','','task','factures','waiting','owner','workflow','budget','[]','[]','{"reference":"F-3"}');
           INSERT INTO waiting_task_key(task_id,key,value) VALUES ('wf-done','reference','F-3');"#,
    )
    .unwrap();
    let at = |tag| [owner[0], owner[1], owner[2], ("if-match", tag)];
    let done = host
        .send("POST", "/api/v1/tasks/wf-done/done", "", &at("\"0\""))
        .await;
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(done.headers()[header::ETAG], "\"1\"");
    let done = json_body(done).await;
    assert_eq!(
        (done["state"].as_str(), done["revision"].as_u64()),
        (Some("done"), Some(1))
    );
    assert!(done.get("waiting_pairs").is_none() && done.get("wait_reason").is_none());
    let waiting = json_body(host.get("/api/v1/tasks?state=waiting", &owner).await).await;
    assert!(
        waiting["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["id"] != "wf-done")
    );
    let rows: i64 = db
        .query_row(
            "SELECT count(*) FROM waiting_task_key WHERE task_id='wf-done'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
}

// Given a paired browser
// When the owner creates a task (with a creator, a state or an unknown persona, by bearer and
//   without CSRF), reads it, edits its fields, cancels it, reopens it, and edits it on an old
//   revision, to running, and a demo task that is not ordinary-editable
// Then only the paired owner creates, a task to do with the owner as creator; a forged creator
//   or state is malformed; each edit bumps the ETag once; a stale edit is 412, running is 422,
//   and nothing else changes the row
#[tokio::test]
async fn the_owner_creates_and_edits_a_task() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = |extra: &[(&'static str, String)]| {
        let mut headers: Vec<(&str, String)> = vec![
            ("cookie", cookie.clone()),
            ("x-assistant-request", "1".into()),
            ("origin", ORIGIN.into()),
            ("content-type", "application/json".into()),
        ];
        headers.extend_from_slice(extra);
        headers
    };
    let send =
        |method: &'static str, path: String, body: Value, headers: Vec<(&'static str, String)>| {
            let host = &host;
            async move {
                let headers: Vec<(&str, &str)> =
                    headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
                host.send(method, &path, &body.to_string(), &headers).await
            }
        };
    let new = json!({"title": "Acheter du lait", "category": "courses",
                     "assignee": "persona:shopper", "due_at": "2099-01-02"});
    let bearer = format!("Bearer {TOKEN}");
    assert_problem(
        send(
            "POST",
            "/api/v1/tasks".into(),
            new.clone(),
            vec![
                ("authorization", bearer.clone()),
                ("x-assistant-request", "1".into()),
                ("origin", ORIGIN.into()),
            ],
        )
        .await,
        StatusCode::FORBIDDEN,
        "owner_only",
    )
    .await;
    assert_problem(
        send(
            "POST",
            "/api/v1/tasks".into(),
            new.clone(),
            vec![("cookie", cookie.clone()), ("origin", ORIGIN.into())],
        )
        .await,
        StatusCode::FORBIDDEN,
        "csrf",
    )
    .await;
    for forged in [
        json!({"title": "x", "category": "c", "creator": "persona:coordinator"}),
        json!({"title": "x", "category": "c", "state": "running"}),
    ] {
        assert_problem(
            send("POST", "/api/v1/tasks".into(), forged, owner(&[])).await,
            StatusCode::BAD_REQUEST,
            "malformed",
        )
        .await;
    }
    let body = assert_problem(
        send(
            "POST",
            "/api/v1/tasks".into(),
            json!({"title": "x", "category": "c", "assignee": "persona:nobody"}),
            owner(&[]),
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
    )
    .await;
    assert_eq!(body["errors"][0]["path"], "assignee");
    let created = send("POST", "/api/v1/tasks".into(), new, owner(&[])).await;
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(created.headers()[header::ETAG], "\"0\"");
    let created = json_body(created).await;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["creator"], json!({"kind": "owner"}));
    assert_eq!(
        created["assignee"],
        json!({"kind": "persona", "id": "shopper"})
    );
    assert_eq!(
        (created["state"].as_str(), created["provenance"].as_str()),
        (Some("todo"), Some("owner"))
    );
    assert!(
        created["due_at"]
            .as_str()
            .unwrap()
            .starts_with("2099-01-02")
    );
    let read = host
        .send(
            "GET",
            &format!("/api/v1/tasks/{id}"),
            "",
            &[("authorization", &bearer)],
        )
        .await;
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(json_body(read).await["title"], "Acheter du lait");

    let path = format!("/api/v1/tasks/{id}");
    let at = |revision: u64| vec![("if-match", format!("\"{revision}\""))];
    assert_problem(
        send("PATCH", path.clone(), json!({"title": "y"}), owner(&[])).await,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    )
    .await;
    let edited = send(
        "PATCH",
        path.clone(),
        json!({"title": "Acheter du lait bio", "description": "2 L", "category": "maison",
               "due_at": null, "assignee": "owner"}),
        owner(&at(0)),
    )
    .await;
    assert_eq!(edited.status(), StatusCode::OK);
    assert_eq!(edited.headers()[header::ETAG], "\"1\"");
    let edited = json_body(edited).await;
    assert_eq!(
        (
            edited["title"].as_str(),
            edited["description"].as_str(),
            edited["category"].as_str()
        ),
        (Some("Acheter du lait bio"), Some("2 L"), Some("maison"))
    );
    assert!(edited.get("due_at").is_none(), "{edited}");
    assert_eq!(edited["assignee"], json!({"kind": "owner"}));
    assert_eq!(edited["creator"], json!({"kind": "owner"}));
    for (body, revision, status, code) in [
        (
            json!({"title": "z"}),
            0,
            StatusCode::PRECONDITION_FAILED,
            "task_changed",
        ),
        (
            json!({"state": "running"}),
            1,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
        ),
        (json!({}), 1, StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
        (
            json!({"creator": "owner"}),
            1,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
    ] {
        assert_problem(
            send("PATCH", path.clone(), body, owner(&at(revision))).await,
            status,
            code,
        )
        .await;
    }
    for (state, revision) in [("cancelled", 1), ("todo", 2), ("done", 3)] {
        let moved = send(
            "PATCH",
            path.clone(),
            json!({"state": state}),
            owner(&at(revision)),
        )
        .await;
        assert_eq!(moved.status(), StatusCode::OK, "{state}");
        let moved = json_body(moved).await;
        assert_eq!(
            (moved["state"].as_str(), moved["revision"].as_u64()),
            (Some(state), Some(revision + 1))
        );
    }
    assert_eq!(task_row(&host, &id), Some(("done".into(), 4)));
    assert_problem(
        send(
            "PATCH",
            "/api/v1/tasks/missing".into(),
            json!({"title": "y"}),
            owner(&at(0)),
        )
        .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}

/// Card `id`'s state, answer, surface and whether it was applied, read with its own connection.
fn card_row(host: &Host, id: &str) -> (String, Option<String>, Option<String>, bool) {
    let db = rusqlite::Connection::open_with_flags(
        host.dir.path().join("engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row(
        "SELECT state, answer, surface, applied_at IS NOT NULL FROM card WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .unwrap()
}

fn enabled_workflow(host: &Host, id: &str) -> Option<i64> {
    let db = rusqlite::Connection::open_with_flags(
        host.dir.path().join("engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row(
        "SELECT active_version FROM workflow WHERE id=?1 AND state='enabled'",
        [id],
        |row| row.get(0),
    )
    .ok()
}

fn pending() -> (String, Option<String>, Option<String>, bool) {
    ("pending".into(), None, None, false)
}

// Given a pending proposal card and a paired browser
// When the owner answers without the owner's credentials (a bearer beside a valid cookie
//   included), the CSRF header or one allowed Origin, with a malformed, unknown-field,
//   duplicate-field or short binding body, an option the card does not offer, or a full but
//   wrong binding, then with Activer, then again
// Then only the paired owner's approval with the shown binding changes the row, once, to
//   approved on the web and applied, with the workflow enabled at the proposed version; every
//   other request is refused with its problem and leaves the card pending
#[tokio::test]
async fn the_owner_activates_a_proposal_from_its_card() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let card = host.propose("matin", "dates.hour(now) < 12").await;
    let id = card["id"].as_str().unwrap().to_owned();
    let binding = card["binding"].as_str().unwrap().to_owned();
    let path = format!("/api/v1/cards/{id}/answer");
    let bearer = format!("Bearer {TOKEN}");
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let approve = json!({"option": "approve", "binding": binding}).to_string();
    let with_bearer = vec![
        ("authorization", bearer.as_str()),
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let no_csrf = vec![("cookie", cookie.as_str()), ("origin", ORIGIN)];
    let wrong_csrf = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "yes"),
        ("origin", ORIGIN),
    ];
    let no_origin = vec![("cookie", cookie.as_str()), ("x-assistant-request", "1")];
    let two_origins = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
        ("origin", ORIGIN),
    ];
    let unknown_field =
        json!({"option": "approve", "binding": binding, "surface": "telegram"}).to_string();
    let duplicate = format!(r#"{{"option":"refuse","option":"approve","binding":"{binding}"}}"#);
    let short = json!({"option": "approve", "binding": &binding[..8]}).to_string();
    let positional = json!(["approve", binding]).to_string();
    let upper = json!({"option": "approve", "binding": binding.to_uppercase()}).to_string();
    let huge = json!({"option": "x".repeat(2000), "binding": binding}).to_string();
    let other_option = json!({"option": "Activer", "binding": binding}).to_string();
    let wrong = json!({"option": "approve", "binding": "0".repeat(64)}).to_string();
    type Refusal<'a> = (Vec<(&'a str, &'a str)>, &'a str, StatusCode, &'a str);
    let refusals: Vec<Refusal> = vec![
        (
            vec![],
            &approve,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (with_bearer, &approve, StatusCode::FORBIDDEN, "owner_only"),
        (no_csrf, &approve, StatusCode::FORBIDDEN, "csrf"),
        (wrong_csrf, &approve, StatusCode::FORBIDDEN, "csrf"),
        (no_origin, &approve, StatusCode::FORBIDDEN, "origin"),
        (two_origins, &approve, StatusCode::FORBIDDEN, "origin"),
        (owner.clone(), "", StatusCode::BAD_REQUEST, "malformed"),
        (owner.clone(), "{", StatusCode::BAD_REQUEST, "malformed"),
        (
            owner.clone(),
            &unknown_field,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner.clone(),
            &duplicate,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (owner.clone(), &short, StatusCode::BAD_REQUEST, "malformed"),
        (
            owner.clone(),
            &positional,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (owner.clone(), &upper, StatusCode::BAD_REQUEST, "malformed"),
        (owner.clone(), &huge, StatusCode::BAD_REQUEST, "malformed"),
        (
            owner.clone(),
            &other_option,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
        ),
        (owner.clone(), &wrong, StatusCode::CONFLICT, "card_changed"),
    ];
    for (headers, body, status, code) in refusals {
        assert_problem(host.send("POST", &path, body, &headers).await, status, code).await;
        assert_eq!(card_row(&host, &id), pending(), "{code}");
        assert_eq!(enabled_workflow(&host, "matin"), None, "{code}");
    }
    let done = host.send("POST", &path, &approve, &owner).await;
    assert_eq!(done.status(), StatusCode::OK);
    let body = json_body(done).await;
    assert_eq!(
        (
            body["state"].as_str(),
            body["answer"].as_str(),
            body["surface"].as_str()
        ),
        (Some("approved"), Some("approve"), Some("web"))
    );
    let approved = (
        "approved".to_owned(),
        Some("approve".to_owned()),
        Some("web".to_owned()),
        true,
    );
    assert_eq!(card_row(&host, &id), approved);
    assert_eq!(enabled_workflow(&host, "matin"), Some(1));
    // A second click: who answered and how, nothing applied twice.
    let again = assert_problem(
        host.send("POST", &path, &approve, &owner).await,
        StatusCode::CONFLICT,
        "card_not_pending",
    )
    .await;
    assert_eq!(
        (
            again["card"]["answer"].as_str(),
            again["card"]["surface"].as_str()
        ),
        (Some("approve"), Some("web"))
    );
    assert_eq!(card_row(&host, &id), approved);
    assert_problem(
        host.send("POST", "/api/v1/cards/missing/answer", &approve, &owner)
            .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}

// Given pending proposal cards
// When the owner refuses one, answers a card a newer proposal replaced, and approves one whose
//   workflow appeared since the proposal
// Then the refusal is recorded with nothing activated, the replaced card names its replacement,
//   and the stale card ends withdrawn with nothing applied
#[tokio::test]
async fn a_refusal_a_replaced_card_and_a_moved_base_apply_nothing() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let answer = |card: &Value, option: &str| {
        (
            format!("/api/v1/cards/{}/answer", card["id"].as_str().unwrap()),
            json!({"option": option, "binding": card["binding"]}).to_string(),
        )
    };

    let soir = host.propose("soir", "dates.hour(now) >= 18").await;
    let (path, body) = answer(&soir, "refuse");
    let refused = host.send("POST", &path, &body, &owner).await;
    assert_eq!(refused.status(), StatusCode::OK);
    assert_eq!(json_body(refused).await["state"], "refused");
    let id = soir["id"].as_str().unwrap();
    assert_eq!(
        card_row(&host, id),
        ("refused".into(), None, Some("web".into()), false)
    );
    assert_eq!(enabled_workflow(&host, "soir"), None);

    let first = host.propose("midi", "dates.hour(now) < 12").await;
    let second = host.propose("midi", "dates.hour(now) < 13").await;
    let (path, body) = answer(&first, "approve");
    let withdrawn = assert_problem(
        host.send("POST", &path, &body, &owner).await,
        StatusCode::CONFLICT,
        "card_withdrawn",
    )
    .await;
    assert_eq!(withdrawn["card"]["replaced_by"], second["id"]);
    assert_eq!(enabled_workflow(&host, "midi"), None);

    let stale = host.propose("nuit", "dates.hour(now) < 6").await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute(
        "INSERT INTO workflow(id,mode,state,active_version) VALUES ('nuit','parallel','disabled',1)",
        [],
    )
    .unwrap();
    drop(db);
    let (path, body) = answer(&stale, "approve");
    assert_problem(
        host.send("POST", &path, &body, &owner).await,
        StatusCode::CONFLICT,
        "stale_base",
    )
    .await;
    let id = stale["id"].as_str().unwrap();
    assert_eq!(card_row(&host, id), ("withdrawn".into(), None, None, false));
    assert_eq!(enabled_workflow(&host, "nuit"), None);
}

// Given an approved proposal
// When the host restarts before anything reads it
// Then exactly one workflow is listed, enabled at the approved version
#[tokio::test]
async fn an_activation_survives_a_restart() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let card = host.propose("matin", "dates.hour(now) < 12").await;
    let path = format!("/api/v1/cards/{}/answer", card["id"].as_str().unwrap());
    let body = json!({"option": "approve", "binding": card["binding"]}).to_string();
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    assert_eq!(
        host.send("POST", &path, &body, &owner).await.status(),
        StatusCode::OK
    );
    let Host { dir, app, engine } = host;
    drop(app);
    engine.close();
    let reopened = Engine::open(dir.path().join("engine.db")).unwrap();
    let workflows = reopened
        .workflows(&assistant_api::web::WorkflowQuery::default())
        .unwrap();
    let matin: Vec<_> = workflows.items.iter().filter(|w| w.id == "matin").collect();
    assert_eq!(matin.len(), 1);
    assert_eq!(
        (matin[0].state.as_str(), matin[0].active_version),
        ("enabled", Some(1))
    );
}

// Given a run of the demo home waiting on a step card
// When the owner answers it with one of its options
// Then the answer is recorded on the web and nothing else happens: no application, the run as it
//   was; Activer's option is not one of a step card's
#[tokio::test]
async fn a_step_card_answer_is_recorded_only() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let binding = "ab".repeat(32);
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    let run: String = db
        .query_row("SELECT id FROM run ORDER BY id LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let state = |db: &rusqlite::Connection| -> String {
        db.query_row("SELECT state FROM run WHERE id=?1", [&run], |r| r.get(0))
            .unwrap()
    };
    let before = state(&db);
    db.execute(
        "INSERT INTO card (id, request_id, run_id, node_id, iteration, binding, request, options, urgent, state, created_at, expires_at)
         VALUES ('step', 'step-request', ?1, 'confirm', 0, ?2, '{\"shown\":\"Payer ?\"}', '[\"pay\",\"later\"]', 0, 'pending', 1, 9999999999999)",
        rusqlite::params![run, binding],
    )
    .unwrap();
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let path = "/api/v1/cards/step/answer";
    let approve = json!({"option": "approve", "binding": binding}).to_string();
    assert_problem(
        host.send("POST", path, &approve, &owner).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
    )
    .await;
    assert_eq!(card_row(&host, "step"), pending());
    let pay = json!({"option": "pay", "binding": binding}).to_string();
    let answered = host.send("POST", path, &pay, &owner).await;
    assert_eq!(answered.status(), StatusCode::OK);
    assert_eq!(
        card_row(&host, "step"),
        (
            "approved".into(),
            Some("pay".into()),
            Some("web".into()),
            false
        )
    );
    assert_eq!(state(&db), before);
}

/// « Une tâche pour chaque facture », as the Coordinator proposes it.
fn invoice_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "tache-par-facture", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "demo.invoice@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "invoice_task", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "factures",
            "data": {"reference": "event.payload.reference"}
        }}}]
    })
}

/// Propose « une tâche pour chaque facture » and approve its card as the paired owner.
async fn activate_invoice_workflow(host: &Host, owner: &[(&str, &str)]) {
    let card = match host
        .engine
        .propose_workflow(serde_json::to_vec(&invoice_workflow()).unwrap())
        .await
        .unwrap()
    {
        assistant_engine::Proposal::Proposed { card, .. } => card,
        other => panic!("refused: {other:?}"),
    };
    let approve = json!({"option": "approve", "binding": card.binding}).to_string();
    let path = format!("/api/v1/cards/{}/answer", card.id);
    assert_eq!(
        host.send("POST", &path, &approve, owner).await.status(),
        StatusCode::OK
    );
}

// Given a demo home whose owner activated « une tâche pour chaque facture » from its card
// When the owner sends two sample invoices, the first again, then its reference with another
//   amount, a malformed one and one out of bounds, and a bearer and a request without the CSRF
//   header try
// Then 201 twice with one finished run each and two owner tasks, 200 duplicate, 409
//   event_conflict, 400, 422 with the field, 403 owner_only and csrf; nothing new after the
//   first two
#[tokio::test]
async fn the_owner_sends_sample_invoices_that_become_tasks() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    activate_invoice_workflow(&host, &owner).await;
    let send = |reference: &str, amount: i64| {
        json!({"reference": reference, "supplier": "EDF", "amount_cents": amount, "issued_on": "2026-12-01"})
            .to_string()
    };
    let invoices = "/api/v1/demo/invoices";
    for reference in ["F-1", "F-2"] {
        let response = host
            .send("POST", invoices, &send(reference, 8200), &owner)
            .await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = json_body(response).await;
        assert_eq!(
            (body["outcome"].as_str(), body["runs_finished"].as_u64()),
            (Some("admitted"), Some(1))
        );
    }
    let tasks = || {
        host.engine
            .tasks(&assistant_api::web::TaskQuery::default())
            .unwrap()
            .items
            .into_iter()
            .filter(|t| t.id.starts_with("run:"))
            .map(|t| (t.title, t.source_label, t.assignee.kind))
            .collect::<Vec<_>>()
    };
    let label = Some("facture d’exemple (synthétique)".to_owned());
    let two = vec![
        (
            "Facture F-2 — EDF, 82,00 €".to_owned(),
            label.clone(),
            "owner".to_owned(),
        ),
        (
            "Facture F-1 — EDF, 82,00 €".to_owned(),
            label,
            "owner".to_owned(),
        ),
    ];
    assert_eq!(tasks(), two);
    let again = host
        .send("POST", invoices, &send("F-1", 8200), &owner)
        .await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(json_body(again).await["outcome"], "duplicate");
    assert_problem(
        host.send("POST", invoices, &send("F-1", 9900), &owner)
            .await,
        StatusCode::CONFLICT,
        "event_conflict",
    )
    .await;
    let mut extra: Value = serde_json::from_str(&send("F-3", 1)).unwrap();
    extra["synthetic"] = json!(false);
    assert_problem(
        host.send("POST", invoices, &extra.to_string(), &owner)
            .await,
        StatusCode::BAD_REQUEST,
        "malformed",
    )
    .await;
    let invalid = assert_problem(
        host.send("POST", invoices, &send("F-3", 0), &owner).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
    )
    .await;
    assert_eq!(invalid["errors"][0]["path"], "amount_cents");
    let bearer = format!("Bearer {TOKEN}");
    assert_problem(
        host.send(
            "POST",
            invoices,
            &send("F-4", 1),
            &[("authorization", bearer.as_str())],
        )
        .await,
        StatusCode::FORBIDDEN,
        "owner_only",
    )
    .await;
    assert_problem(
        host.send(
            "POST",
            invoices,
            &send("F-4", 1),
            &[("cookie", cookie.as_str()), ("origin", ORIGIN)],
        )
        .await,
        StatusCode::FORBIDDEN,
        "csrf",
    )
    .await;
    assert_eq!(tasks(), two);
}

// Given a demo home with « une tâche pour chaque facture » active, whose runs cannot be claimed
//   (a trigger, written from another connection, refuses the queued -> running step)
// When the owner sends a sample invoice, the trigger is dropped, and the owner sends it again
// Then the first answer is 201 admitted with no finished run and no task; the second is 200
//   duplicate, drives the run left queued, and gives exactly one task
#[tokio::test]
async fn an_invoice_whose_drain_fails_is_admitted_and_driven_by_its_duplicate() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    activate_invoice_workflow(&host, &owner).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_claim BEFORE UPDATE OF state ON run
           WHEN OLD.state='queued' AND NEW.state='running'
           BEGIN SELECT RAISE(ABORT, 'claim refused'); END;",
    )
    .unwrap();
    let body = json!({"reference": "F-1", "supplier": "EDF", "amount_cents": 8200, "issued_on": "2026-12-01"})
        .to_string();
    let invoices = "/api/v1/demo/invoices";
    let first = host.send("POST", invoices, &body, &owner).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first = json_body(first).await;
    assert_eq!(
        (first["outcome"].as_str(), first["runs_finished"].as_u64()),
        (Some("admitted"), Some(0))
    );
    let tasks = || {
        host.engine
            .tasks(&assistant_api::web::TaskQuery::default())
            .unwrap()
            .items
            .into_iter()
            .filter(|t| t.id.starts_with("run:"))
            .count()
    };
    assert_eq!(tasks(), 0);
    db.execute_batch("DROP TRIGGER refuse_claim").unwrap();
    let again = host.send("POST", invoices, &body, &owner).await;
    assert_eq!(again.status(), StatusCode::OK);
    let again = json_body(again).await;
    assert_eq!(
        (again["outcome"].as_str(), again["runs_finished"].as_u64()),
        (Some("duplicate"), Some(1))
    );
    assert_eq!(again["admission_id"], first["admission_id"]);
    assert_eq!(tasks(), 1);
}

// Given a home that is not a demo home
// When the paired owner sends a sample invoice
// Then the route answers 404 and nothing is admitted
#[tokio::test]
async fn sample_invoices_do_not_exist_outside_a_demo_home() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    let state = HostState::new(
        engine.clone(),
        dir.path().join("browser.db"),
        TOKEN.into(),
        &config(None),
    )
    .unwrap()
    .with_assistant_dirs(&host_dirs(dir.path()));
    let host = Host {
        app: router(state),
        dir,
        engine,
    };
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let body = json!({"reference": "F-1", "supplier": "EDF", "amount_cents": 1, "issued_on": "2026-12-01"}).to_string();
    assert_problem(
        host.send("POST", "/api/v1/demo/invoices", &body, &owner)
            .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    assert!(
        host.engine
            .runs(&assistant_api::web::RunQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

/// An approved source or workflow, as the owner does it.
async fn approve_document(engine: &Engine, document: &Value) {
    let bytes = serde_json::to_vec(document).unwrap();
    let proposal = if document["kind"] == "source" {
        engine.propose_source(bytes).await.unwrap()
    } else {
        engine.propose_workflow(bytes).await.unwrap()
    };
    let assistant_engine::Proposal::Proposed { card, .. } = proposal else {
        panic!("refused: {proposal:?}");
    };
    let answered = engine
        .answer_card(
            &card.id,
            &card.binding,
            "approve",
            assistant_engine::cards::Surface::Web,
        )
        .await
        .unwrap();
    assert!(
        matches!(answered, assistant_engine::CardAnswered::Answered(_)),
        "{answered:?}"
    );
}

fn price_source(description: &str) -> Value {
    json!({
        "lang": 1, "kind": "source", "id": "prices", "description": description,
        "schedule": {"expression": "0 8 * * *", "timezone": "Europe/Paris"},
        "fetch": {"url": "https://example.test/feed"},
        "program": "source['body']",
        "event": {
            "payload": {"type": "object", "properties": {"id": {"type": "string"}},
                "required": ["id"]},
            "id_field": "id"
        }
    })
}

/// A workflow of Budget's on `event`, with these steps after which it writes `ok`.
fn budget_workflow(id: &str, event: &str, mut steps: Vec<Value>) -> Value {
    steps.push(json!({"id": "fin", "output": {"ok": "True"}}));
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": event}],
        "limits": {"allowance_s": 60}, "outputs": {"ok": {"type": "boolean"}}, "steps": steps
    })
}

/// Personas whose model cannot be reached.
struct Unreachable;

impl assistant_engine::ports::agents::PersonaAgents for Unreachable {
    fn serves(&self, _: &str) -> bool {
        true
    }

    fn run(
        &self,
        _: assistant_engine::ports::agents::AgentRequest,
    ) -> assistant_engine::ports::agents::AgentFuture<'_> {
        Box::pin(async { Err(assistant_engine::ports::agents::AgentFailure::Unavailable) })
    }
}

// Given a workflow asking a persona whose model cannot be reached, and a source
// When the workflow meets that outage three times, as its source fails three checks, then the
//   workflow is retired and brought back, its last run ends otherwise, and a new version of the
//   source is approved
// Then GET /api/v1/outages names the workflow from its first run, since that run, and the source
//   from its third check; not the retired workflow, nor one whose last run ended otherwise, nor
//   the source until its new version has failed three times itself
#[tokio::test]
async fn the_outages_are_read_through_the_web_api() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let headers = [("cookie", cookie.as_str())];
    let read = async || json_body(host.get("/api/v1/outages", &headers).await).await;
    assert_eq!(read().await, json!({"workflows": [], "sources": []}));
    host.engine.set_agents(std::sync::Arc::new(Unreachable));
    let agent = json!({"id": "demander", "agent": {"goal": "Classer.", "arguments": {},
        "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}});
    approve_document(
        &host.engine,
        &budget_workflow("tri", "owner.note@1", vec![agent]),
    )
    .await;
    approve_document(&host.engine, &price_source("Lit les prix")).await;
    let fail = async |generation| {
        host.engine
            .record_source_unhealthy("source.prices", generation, "fetch:timeout")
            .await
            .unwrap();
    };
    for n in 0..3 {
        let shown = read().await;
        assert_eq!(
            shown["workflows"].as_array().unwrap().len(),
            n.min(1),
            "{n}"
        );
        assert_eq!(shown["sources"], json!([]), "{n}");
        host.engine
            .run_owner_note("tri", &format!("N-{n}"), "note", None)
            .await
            .unwrap();
        fail(1).await;
    }
    let outages = read().await;
    let first = &host
        .engine
        .runs(&assistant_api::web::RunQuery {
            workflow: Some("tri".into()),
            ..Default::default()
        })
        .unwrap()
        .items[2];
    assert_eq!(
        outages["workflows"],
        json!([{"workflow_id": "tri", "step": "demander", "since": first.finished_at}])
    );
    assert_eq!(outages["sources"][0]["source_id"], "source.prices");
    assert_eq!(outages["sources"][0]["reason"], "fetch:timeout");
    assert!(outages["sources"][0]["since"].is_string());

    for (path, state) in [("retire", "enabled"), ("restore", "disabled")] {
        let body = json!({"state": state, "active_version": 1}).to_string();
        let answered = host
            .send(
                "POST",
                &format!("/api/v1/workflows/tri/{path}"),
                &body,
                &[
                    ("cookie", cookie.as_str()),
                    ("x-assistant-request", "1"),
                    ("origin", ORIGIN),
                    ("content-type", "application/json"),
                ],
            )
            .await;
        assert_eq!(answered.status(), StatusCode::OK, "{path}");
        let listed = read().await["workflows"].as_array().unwrap().len();
        assert_eq!(listed, usize::from(path == "restore"), "{path}");
    }
    // Same state and same finish order as a run that failed on its own.
    rusqlite::Connection::open(host.dir.path().join("engine.db"))
        .unwrap()
        .execute(
            "UPDATE run SET failure_cause='failure'
             WHERE finished_sequence=(SELECT MAX(finished_sequence) FROM run)",
            [],
        )
        .unwrap();
    assert_eq!(read().await["workflows"], json!([]));
    approve_document(&host.engine, &price_source("Lit les prix du jour")).await;
    for _ in 0..2 {
        assert_eq!(read().await["sources"], json!([]));
        fail(2).await;
    }
    assert_eq!(read().await["sources"], json!([]));
    fail(2).await;
    assert_eq!(read().await["sources"].as_array().unwrap().len(), 1);
}

// Given a callable workflow, one calling it inside a branch, one giving it to a persona step as a
//   tool, one that is retired and calls it, and one started by a source's event
// When a new version of the callable, of a workflow nobody calls, and of the source are proposed,
//   then the callers change while the cards wait, then a stored definition is damaged or missing
// Then each card names, when it is read, the other workflows in service its change affects, an
//   empty list when there are none, and no list at all when it could not be read
#[tokio::test]
async fn a_change_card_names_the_workflows_it_affects() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let headers = [("cookie", cookie.as_str())];
    let callee = |text: &str| {
        let mut callee = budget_workflow("total", "owner.note@1", vec![]);
        callee["subscribe"] = json!([]);
        callee["callable"] = json!({"description": text,
            "input": {"type": "object", "properties": {}, "required": []},
            "allow": ["budget"], "pin": []});
        callee
    };
    let call = json!({"id": "appel", "call": {"workflow": "total", "arguments": {}}});
    let nested = json!({"id": "si", "if": "True", "then": [call.clone()],
        "else": [{"id": "autre", "call": {"workflow": "total", "arguments": {}}}]});
    approve_document(&host.engine, &callee("Un total")).await;
    approve_document(
        &host.engine,
        &budget_workflow("appelant", "owner.note@1", vec![nested]),
    )
    .await;
    host.engine.set_agents(std::sync::Arc::new(Unreachable));
    let agent = json!({"id": "demander", "agent": {"goal": "Totaliser.", "arguments": {},
        "tools": ["workflow:total"], "max_turns": 2, "max_output_tokens": 64, "timeout_s": 15}});
    approve_document(
        &host.engine,
        &budget_workflow("delegue", "owner.note@1", vec![agent]),
    )
    .await;
    approve_document(
        &host.engine,
        &budget_workflow("retire", "owner.note@1", vec![call.clone()]),
    )
    .await;
    approve_document(&host.engine, &price_source("Lit les prix")).await;
    approve_document(
        &host.engine,
        &budget_workflow("abonne", "source.prices@1", vec![]),
    )
    .await;
    let retire = json!({"state": "enabled", "active_version": 1}).to_string();
    let retired = host
        .send(
            "POST",
            "/api/v1/workflows/retire/retire",
            &retire,
            &[
                ("cookie", cookie.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("content-type", "application/json"),
            ],
        )
        .await;
    assert_eq!(retired.status(), StatusCode::OK);

    let mut unread = budget_workflow("abonne", "source.prices@1", vec![]);
    unread["limits"]["allowance_s"] = json!(30);
    let mut cards = Vec::new();
    for document in [callee("Un autre total"), unread, price_source("Autrement")] {
        let bytes = serde_json::to_vec(&document).unwrap();
        let proposal = if document["kind"] == "source" {
            host.engine.propose_source(bytes).await.unwrap()
        } else {
            host.engine.propose_workflow(bytes).await.unwrap()
        };
        let assistant_engine::Proposal::Proposed { card, .. } = proposal else {
            panic!("refused: {proposal:?}");
        };
        cards.push(card.id);
    }
    let affected = async |card: &str| {
        let one = json_body(host.get(&format!("/api/v1/cards/{card}"), &headers).await).await;
        let list = json_body(host.get("/api/v1/cards?state=pending", &headers).await).await;
        let listed = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == card)
            .unwrap();
        assert_eq!(listed["change"], one["change"]);
        one["change"]["affected_readers"].clone()
    };
    assert_eq!(affected(&cards[0]).await, json!(["appelant", "delegue"]));
    assert_eq!(affected(&cards[1]).await, json!([]));
    assert_eq!(affected(&cards[2]).await, json!(["abonne"]));

    approve_document(
        &host.engine,
        &budget_workflow("nouveau", "owner.note@1", vec![call]),
    )
    .await;
    assert_eq!(
        affected(&cards[0]).await,
        json!(["appelant", "delegue", "nouveau"])
    );

    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    let stored: String = db
        .query_row(
            "SELECT definition FROM definition_version WHERE target_id='nouveau'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    // Not JSON, JSON that says nothing, and a definition that is not the one approved.
    let other = stored.replace("\"total\"", "\"autre\"");
    assert_ne!(other, stored);
    for damaged in ["?", "{}", &other] {
        db.execute(
            "UPDATE definition_version SET definition=?1 WHERE target_id='nouveau'",
            [damaged],
        )
        .unwrap();
        for card in &cards {
            assert_eq!(affected(card).await, Value::Null, "{damaged}");
        }
    }
    db.execute(
        "UPDATE definition_version SET definition=?1 WHERE target_id='nouveau'",
        [&stored],
    )
    .unwrap();
    assert_eq!(affected(&cards[1]).await, json!([]));
    db.execute_batch("DELETE FROM definition_version WHERE target_id='nouveau'")
        .unwrap();
    for card in &cards {
        assert_eq!(affected(card).await, Value::Null, "the version is missing");
    }
}

// Given an approved HTTP input source
// When its health is checked and then fails through the engine
// Then GET /api/v1/sources shows its active version, generation, state and health with the time
//   of the last success and the short failure reason
#[tokio::test]
async fn the_sources_list_shows_http_input_health_through_the_web_api() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let headers = [("cookie", cookie.as_str())];
    let document = json!({
        "lang": 1, "kind": "source", "id": "prices",
        "description": "Lit le flux des prix",
        "schedule": {"expression": "0 8 * * *", "timezone": "Europe/Paris"},
        "fetch": {"url": "https://example.test/feed"},
        "program": "source['body']",
        "event": {
            "payload": {
                "type": "object",
                "properties": {"id": {"type": "string"}, "amount": {"type": "integer"}},
                "required": ["id", "amount"]
            },
            "id_field": "id"
        }
    });
    let assistant_engine::Proposal::Proposed { card, .. } = host
        .engine
        .propose_source(serde_json::to_vec(&document).unwrap())
        .await
        .unwrap()
    else {
        panic!("the source was refused");
    };
    let assistant_engine::CardAnswered::Answered(_) = host
        .engine
        .answer_card(
            &card.id,
            &card.binding,
            "approve",
            assistant_engine::cards::Surface::Web,
        )
        .await
        .unwrap()
    else {
        panic!("the source was not approved");
    };
    let listed = json_body(host.get("/api/v1/sources", &headers).await).await;
    assert_eq!(listed["sources"][0]["id"], "source.prices");
    assert_eq!(listed["sources"][0]["active_version"], 1);
    assert_eq!(listed["sources"][0]["generation"], 1);
    assert_eq!(listed["sources"][0]["state"], "active");
    assert_eq!(listed["sources"][0]["health"], "unknown");

    host.engine
        .admit_source_event("source.prices", 1, json!({"id": "i1", "amount": 2}), "i1")
        .await
        .unwrap();
    let listed = json_body(host.get("/api/v1/sources", &headers).await).await;
    assert_eq!(listed["sources"][0]["health"], "checked");
    assert!(
        listed["sources"][0]["last_success"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert!(listed["sources"][0].get("last_error").is_none());

    host.engine
        .record_source_unhealthy("source.prices", 1, "program_failed")
        .await
        .unwrap();
    let listed = json_body(host.get("/api/v1/sources", &headers).await).await;
    assert_eq!(listed["sources"][0]["id"], "source.prices");
    assert_eq!(listed["sources"][0]["health"], "could_not_check");
    assert_eq!(listed["sources"][0]["last_error"], "program_failed");
    assert!(
        listed["sources"][0]["last_error_at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    host.engine
        .admit_source_event("source.prices", 1, json!({"id": "i2", "amount": 3}), "i2")
        .await
        .unwrap();
    let listed = json_body(host.get("/api/v1/sources", &headers).await).await;
    assert_eq!(listed["sources"][0]["health"], "checked");
    assert!(listed["sources"][0].get("last_error").is_none());
    assert!(listed["sources"][0].get("last_error_at").is_none());
}

// Given an approved HTTP input source
// When the owner stops it at its generation, then with a stale generation, a malformed body or an
// unknown source
// Then the source is stopped at that generation, the stale stop is a conflict, the malformed body
// is refused and the unknown source is not found
#[tokio::test]
async fn the_owner_stops_a_source_at_its_generation_and_a_stale_generation_conflicts() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let headers = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let document = json!({
        "lang": 1, "kind": "source", "id": "prices",
        "description": "Lit le flux des prix",
        "schedule": {"expression": "*/5 * * * *", "timezone": "UTC"},
        "fetch": {"url": "https://example.test/feed"},
        "program": "source['body']",
        "event": {
            "payload": {
                "type": "object",
                "properties": {"id": {"type": "string"}},
                "required": ["id"]
            },
            "id_field": "id"
        }
    });
    let assistant_engine::Proposal::Proposed { card, .. } = host
        .engine
        .propose_source(serde_json::to_vec(&document).unwrap())
        .await
        .unwrap()
    else {
        panic!("the source was refused");
    };
    let assistant_engine::CardAnswered::Answered(_) = host
        .engine
        .answer_card(
            &card.id,
            &card.binding,
            "approve",
            assistant_engine::cards::Surface::Web,
        )
        .await
        .unwrap()
    else {
        panic!("the source was not approved");
    };
    let stopped = host
        .send(
            "POST",
            "/api/v1/sources/source.prices/stop",
            r#"{"generation":1}"#,
            &headers,
        )
        .await;
    assert_eq!(stopped.status(), StatusCode::OK);
    let body = json_body(stopped).await;
    assert_eq!(body["id"], "source.prices");
    assert_eq!(body["state"], "stopped");
    assert_eq!(body["generation"], 1);
    let listed = json_body(host.get("/api/v1/sources", &headers).await).await;
    assert_eq!(listed["sources"][0]["state"], "stopped");

    let stale = host
        .send(
            "POST",
            "/api/v1/sources/source.prices/stop",
            r#"{"generation":0}"#,
            &headers,
        )
        .await;
    assert_problem(stale, StatusCode::CONFLICT, "generation_changed").await;
    let extra = host
        .send(
            "POST",
            "/api/v1/sources/source.prices/stop",
            r#"{"generation":1,"extra":true}"#,
            &headers,
        )
        .await;
    assert_problem(extra, StatusCode::BAD_REQUEST, "malformed").await;
    let missing = host
        .send(
            "POST",
            "/api/v1/sources/source.unknown/stop",
            r#"{"generation":1}"#,
            &headers,
        )
        .await;
    assert_problem(missing, StatusCode::NOT_FOUND, "not_found").await;
}

/// A note workflow with the given outputs and steps, for the preview route tests.
fn note_preview_workflow(id: &str, outputs: Value, steps: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60}, "outputs": outputs, "steps": steps
    })
}

/// Propose `definition` through the engine and return its pending card.
async fn propose_engine_workflow(host: &Host, definition: &Value) -> assistant_api::web::CardItem {
    match host
        .engine
        .propose_workflow(serde_json::to_vec(definition).unwrap())
        .await
        .unwrap()
    {
        assistant_engine::Proposal::Proposed { card, .. } => *card,
        other => panic!("refused: {other:?}"),
    }
}

/// Propose `definition` and approve its card as the owner, activating version 1.
async fn activate_engine_workflow(host: &Host, definition: &Value) -> assistant_api::web::CardItem {
    let card = propose_engine_workflow(host, definition).await;
    match host
        .engine
        .answer_card(
            &card.id,
            &card.binding,
            "approve",
            assistant_engine::cards::Surface::Web,
        )
        .await
        .unwrap()
    {
        assistant_engine::CardAnswered::Answered(_) => card,
        other => panic!("not approved: {other:?}"),
    }
}

// Given a pending workflow modification and two retained owner notes for its active version
// When the paired owner asks for a preview, then repeats it, then limits it to one event
// Then 200 lists the bound workflow, base and proposed versions and hashes, the snapshot time,
//   one entry per event in admission order with its outputs, task effects and seen effects, and
//   no event payload text or task title or data; live state is unchanged, the repeat answers the
//   same report, and the limited preview keeps only the latest event and flags truncated history
#[tokio::test]
async fn the_owner_previews_a_pending_modification_without_raw_payloads() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let active = note_preview_workflow(
        "notes",
        json!({"text": {"type": "string"}}),
        json!([{"id": "emit", "output": {"text": "'ok'"}}]),
    );
    activate_engine_workflow(&host, &active).await;
    for reference in ["R-1", "R-2"] {
        let assistant_engine::NoteSubmitted::Started(run) = host
            .engine
            .run_owner_note("notes", reference, "private-note-text-42", None)
            .await
            .unwrap()
        else {
            panic!("note refused");
        };
        assert_eq!(run.state.as_deref(), Some("succeeded"));
    }
    let candidate = note_preview_workflow(
        "notes",
        json!({"saved": {"type": "string"}}),
        json!([
            {"id": "made", "task": {"create": {
                "assignee": "owner", "title": "event.payload.text", "category": "notes",
                "data": {"text": "event.payload.text"}
            }}},
            {"id": "add", "seen": {"set": "notes", "key": "event.payload.text", "mode": "add"}},
            {"id": "out", "output": {"saved": "'ok'"}}
        ]),
    );
    let card = propose_engine_workflow(&host, &candidate).await;
    let path = format!("/api/v1/cards/{}/preview", card.id);
    let body = json!({"binding": card.binding}).to_string();
    let tasks_before: Vec<String> = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.id)
        .collect();
    let response = host.send("POST", &path, &body, &owner).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let preview: Value = serde_json::from_str(&text).unwrap();
    let change = card.change.as_ref().unwrap();
    let active_hash = host
        .engine
        .workflow("notes")
        .unwrap()
        .unwrap()
        .definition_hash
        .unwrap();
    assert_eq!(preview["card_id"], card.id.as_str());
    assert_eq!(preview["binding"], card.binding.as_str());
    assert_eq!(preview["workflow"], "notes");
    assert_eq!(preview["base_version"], 1);
    assert_eq!(preview["base_hash"], active_hash.as_str());
    assert_eq!(preview["proposed_version"], 2);
    assert_eq!(preview["proposed_hash"], change.proposed_hash.as_str());
    let snapshot_at = preview["snapshot_at"].as_str().unwrap();
    assert!(
        snapshot_at.contains('T') && snapshot_at.ends_with('Z'),
        "{snapshot_at}"
    );
    assert_eq!(preview["history_truncated"], false);
    assert_eq!(preview["partial"], false);
    assert_eq!(preview["truncated"], false);
    let events = preview["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert!(
        events[0]["admission_sequence"].as_i64().unwrap()
            < events[1]["admission_sequence"].as_i64().unwrap()
    );
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["kind"], "owner.note");
        assert_eq!(event["outcome"], json!({"state": "completed"}));
        assert_eq!(event["outputs"], json!([{"name": "saved", "value": "ok"}]));
        assert_eq!(event["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(event["tasks"][0]["action"], "created");
        assert_eq!(event["tasks"][0]["state"], "todo");
        assert!(
            event["tasks"][0]["id"]
                .as_str()
                .unwrap()
                .starts_with("run:")
        );
        assert_eq!(
            event["seen"],
            json!([{"set": "notes", "mode": "add", "result": index == 0}])
        );
        assert_eq!(event["truncated"], false);
        assert!(event["occurred"].as_str().unwrap().ends_with('Z'));
    }
    assert!(!text.contains("private-note-text-42"), "{text}");
    assert!(!text.contains("\"title\""), "{text}");
    assert!(!text.contains("\"data\""), "{text}");
    let tasks_after: Vec<String> = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.id)
        .collect();
    assert_eq!(tasks_after, tasks_before);
    assert_eq!(card_row(&host, &card.id), pending());
    let again = host.send("POST", &path, &body, &owner).await;
    assert_eq!(again.status(), StatusCode::OK);
    let mut repeat = json_body(again).await;
    assert!(repeat["snapshot_at"].as_str().unwrap().ends_with('Z'));
    let mut first = preview.clone();
    first.as_object_mut().unwrap().remove("snapshot_at");
    repeat.as_object_mut().unwrap().remove("snapshot_at");
    assert_eq!(repeat, first);
    let limited = host
        .send(
            "POST",
            &path,
            &json!({"binding": card.binding, "limit": 1}).to_string(),
            &owner,
        )
        .await;
    assert_eq!(limited.status(), StatusCode::OK);
    let limited = json_body(limited).await;
    assert_eq!(limited["events"].as_array().unwrap().len(), 1);
    assert_eq!(
        limited["events"][0]["admission_sequence"],
        events[1]["admission_sequence"]
    );
    assert_eq!(limited["history_truncated"], true);
    assert_eq!(limited["truncated"], false);
}

// Given an active note workflow and a pending modification whose task step creates a task from
//   planted title and data text while a retained note payload carries a third planted string
// When the paired owner previews the modification
// Then the response omits all three planted strings and carries no task title, data or
//   description fields, while tasks, runs, the workflow's active version and the card stay as
//   they were; approving the card afterwards still activates the proposed version
#[tokio::test]
async fn preview_hides_planted_private_text_and_leaves_live_state_until_approval() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let active = note_preview_workflow(
        "notes",
        json!({"text": {"type": "string"}}),
        json!([{"id": "emit", "output": {"text": "'ok'"}}]),
    );
    activate_engine_workflow(&host, &active).await;
    const PAYLOAD_MARKER: &str = "ZZQ-payload-marker-7391";
    const TITLE_MARKER: &str = "ZZQ-title-marker-8842";
    const DATA_MARKER: &str = "ZZQ-data-marker-5517";
    host.engine
        .run_owner_note("notes", "R-1", PAYLOAD_MARKER, None)
        .await
        .unwrap();
    let candidate = note_preview_workflow(
        "notes",
        json!({"saved": {"type": "string"}}),
        json!([
            {"id": "made", "task": {"create": {
                "assignee": "owner", "title": format!("'{TITLE_MARKER}'"), "category": "notes",
                "data": {"text": format!("'{DATA_MARKER}'")}
            }}},
            {"id": "out", "output": {"saved": "'ok'"}}
        ]),
    );
    let card = propose_engine_workflow(&host, &candidate).await;
    let tasks_before: Vec<String> = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.id)
        .collect();
    let runs_before: Vec<String> = host
        .engine
        .runs(&assistant_api::web::RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|run| run.id)
        .collect();
    let workflow_before = host.engine.workflow("notes").unwrap().unwrap();
    let response = host
        .send(
            "POST",
            &format!("/api/v1/cards/{}/preview", card.id),
            &json!({"binding": card.binding}).to_string(),
            &owner,
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    for marker in [PAYLOAD_MARKER, TITLE_MARKER, DATA_MARKER] {
        assert!(!text.contains(marker), "leaked {marker}: {text}");
    }
    for field in ["\"title\"", "\"data\"", "\"description\""] {
        assert!(!text.contains(field), "leaked {field}: {text}");
    }
    let preview: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(preview["events"].as_array().unwrap().len(), 1);
    let tasks_after: Vec<String> = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.id)
        .collect();
    let runs_after: Vec<String> = host
        .engine
        .runs(&assistant_api::web::RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|run| run.id)
        .collect();
    assert_eq!(tasks_after, tasks_before);
    assert_eq!(runs_after, runs_before);
    let workflow_after = host.engine.workflow("notes").unwrap().unwrap();
    assert_eq!(
        workflow_after.item.active_version,
        workflow_before.item.active_version
    );
    assert_eq!(
        workflow_after.definition_hash,
        workflow_before.definition_hash
    );
    assert_eq!(card_row(&host, &card.id), pending());
    let approved = host
        .send(
            "POST",
            &format!("/api/v1/cards/{}/answer", card.id),
            &json!({"option": "approve", "binding": card.binding}).to_string(),
            &owner,
        )
        .await;
    assert_eq!(approved.status(), StatusCode::OK);
    assert_eq!(json_body(approved).await["state"], "approved");
    assert_eq!(
        host.engine
            .workflow("notes")
            .unwrap()
            .unwrap()
            .item
            .active_version,
        Some(2)
    );
}

// Given a pending workflow modification, a creation card, an answered card and an expired card
// When the paired owner previews them with wrong credentials, a missing CSRF header or Origin,
//   a malformed body, an unknown field or duplicate field, a short or uppercase binding, a wrong
//   binding, an out-of-bounds limit or an unknown card
// Then each refusal has its status and stable code, the owner-only checks hold, and every card
//   stays in its state
#[tokio::test]
async fn preview_refuses_non_owners_bad_bodies_and_stale_or_unpreviewable_cards() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = vec![
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let definition = |value: &str| {
        note_preview_workflow(
            "notes",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": value}}]),
        )
    };
    activate_engine_workflow(&host, &definition("True")).await;
    host.engine
        .run_owner_note("notes", "R-1", "hello", None)
        .await
        .unwrap();
    let card = propose_engine_workflow(&host, &definition("False")).await;
    let path = format!("/api/v1/cards/{}/preview", card.id);
    let body = json!({"binding": card.binding}).to_string();
    let bearer = format!("Bearer {TOKEN}");
    let with_bearer = vec![
        ("authorization", bearer.as_str()),
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let no_csrf = vec![("cookie", cookie.as_str()), ("origin", ORIGIN)];
    let no_origin = vec![("cookie", cookie.as_str()), ("x-assistant-request", "1")];
    let unknown = json!({"binding": card.binding, "surface": "web"}).to_string();
    let duplicate = format!(
        r#"{{"binding":"{}","binding":"{}"}}"#,
        card.binding, card.binding
    );
    let positional = json!([card.binding]).to_string();
    let short = json!({"binding": &card.binding[..8]}).to_string();
    let upper = json!({"binding": card.binding.to_uppercase()}).to_string();
    let huge = json!({"binding": card.binding, "pad": "x".repeat(2000)}).to_string();
    let wrong = json!({"binding": "0".repeat(64)}).to_string();
    let negative = json!({"binding": card.binding, "limit": -1}).to_string();
    let fractional = json!({"binding": card.binding, "limit": 1.5}).to_string();
    type Refusal<'a> = (Vec<(&'a str, &'a str)>, &'a str, StatusCode, &'a str);
    let refusals: Vec<Refusal> = vec![
        (vec![], &body, StatusCode::UNAUTHORIZED, "unauthenticated"),
        (with_bearer, &body, StatusCode::FORBIDDEN, "owner_only"),
        (no_csrf, &body, StatusCode::FORBIDDEN, "csrf"),
        (no_origin, &body, StatusCode::FORBIDDEN, "origin"),
        (owner.clone(), "", StatusCode::BAD_REQUEST, "malformed"),
        (owner.clone(), "{", StatusCode::BAD_REQUEST, "malformed"),
        (
            owner.clone(),
            &unknown,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner.clone(),
            &duplicate,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner.clone(),
            &positional,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (owner.clone(), &short, StatusCode::BAD_REQUEST, "malformed"),
        (owner.clone(), &upper, StatusCode::BAD_REQUEST, "malformed"),
        (owner.clone(), &huge, StatusCode::BAD_REQUEST, "malformed"),
        (
            owner.clone(),
            &negative,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner.clone(),
            &fractional,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (owner.clone(), &wrong, StatusCode::CONFLICT, "card_changed"),
    ];
    for (headers, payload, status, code) in refusals {
        assert_problem(
            host.send("POST", &path, payload, &headers).await,
            status,
            code,
        )
        .await;
        assert_eq!(card_row(&host, &card.id), pending(), "{code}");
    }
    for limit in [0, 51] {
        let invalid = assert_problem(
            host.send(
                "POST",
                &path,
                &json!({"binding": card.binding, "limit": limit}).to_string(),
                &owner,
            )
            .await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
        )
        .await;
        assert_eq!(invalid["errors"][0]["path"], "limit");
        assert_eq!(card_row(&host, &card.id), pending());
    }
    assert_problem(
        host.send("POST", "/api/v1/cards/missing/preview", &body, &owner)
            .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;

    let creation = propose_engine_workflow(
        &host,
        &note_preview_workflow(
            "fresh",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": "True"}}]),
        ),
    )
    .await;
    assert_problem(
        host.send(
            "POST",
            &format!("/api/v1/cards/{}/preview", creation.id),
            &json!({"binding": creation.binding}).to_string(),
            &owner,
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "not_modification",
    )
    .await;

    // An answered card is no longer pending.
    activate_engine_workflow(&host, &definition("True")).await;
    let answered = propose_engine_workflow(&host, &definition("False")).await;
    let assistant_engine::CardAnswered::Answered(_) = host
        .engine
        .answer_card(
            &answered.id,
            &answered.binding,
            "refuse",
            assistant_engine::cards::Surface::Web,
        )
        .await
        .unwrap()
    else {
        panic!("the card was not refused");
    };
    assert_problem(
        host.send(
            "POST",
            &format!("/api/v1/cards/{}/preview", answered.id),
            &json!({"binding": answered.binding}).to_string(),
            &owner,
        )
        .await,
        StatusCode::CONFLICT,
        "card_not_pending",
    )
    .await;

    // A pending card past its deadline is refused as expired without being expired.
    activate_engine_workflow(&host, &definition("True")).await;
    let late = propose_engine_workflow(&host, &definition("False")).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute(
        "UPDATE card SET created_at=0, expires_at=1 WHERE id=?1",
        [&late.id],
    )
    .unwrap();
    drop(db);
    assert_problem(
        host.send(
            "POST",
            &format!("/api/v1/cards/{}/preview", late.id),
            &json!({"binding": late.binding}).to_string(),
            &owner,
        )
        .await,
        StatusCode::CONFLICT,
        "card_expired",
    )
    .await;
    assert_eq!(card_row(&host, &late.id), pending());
}

// Given a pending workflow modification and a paired browser
// When preview and answer receive no credential, a non-owner bearer, no CSRF header or no Origin
// Then both routes refuse with the same status and stable code and the card stays pending
#[tokio::test]
async fn preview_refusals_match_the_answer_route() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let definition = |value: &str| {
        note_preview_workflow(
            "notes",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": value}}]),
        )
    };
    activate_engine_workflow(&host, &definition("True")).await;
    host.engine
        .run_owner_note("notes", "R-1", "hello", None)
        .await
        .unwrap();
    let card = propose_engine_workflow(&host, &definition("False")).await;
    let preview_path = format!("/api/v1/cards/{}/preview", card.id);
    let answer_path = format!("/api/v1/cards/{}/answer", card.id);
    let preview_body = json!({"binding": card.binding}).to_string();
    let answer_body = json!({"option": "refuse", "binding": card.binding}).to_string();
    let bearer = format!("Bearer {TOKEN}");
    let with_bearer = vec![
        ("authorization", bearer.as_str()),
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let no_csrf = vec![("cookie", cookie.as_str()), ("origin", ORIGIN)];
    let no_origin = vec![("cookie", cookie.as_str()), ("x-assistant-request", "1")];
    let cases = [
        (vec![], StatusCode::UNAUTHORIZED, "unauthenticated"),
        (with_bearer, StatusCode::FORBIDDEN, "owner_only"),
        (no_csrf, StatusCode::FORBIDDEN, "csrf"),
        (no_origin, StatusCode::FORBIDDEN, "origin"),
    ];
    for (headers, status, code) in &cases {
        assert_problem(
            host.send("POST", &preview_path, &preview_body, headers)
                .await,
            *status,
            code,
        )
        .await;
        assert_problem(
            host.send("POST", &answer_path, &answer_body, headers).await,
            *status,
            code,
        )
        .await;
        assert_eq!(card_row(&host, &card.id), pending(), "{code}");
    }
}

// Given a pending modification whose base moved, then another whose proposed version was
//   altered, then one whose selected event lost its payload, then one over oversized task state,
//   and a modification with no retained event at all
// When each is previewed
// Then stale_base and change_invalid are 409, unavailable input is 422 input_unavailable naming
//   its closed reason, oversized state is 422 state_too_large, and no history answers 200 with
//   no events and no flags
#[tokio::test]
async fn preview_maps_stale_altered_unavailable_and_oversized_previews() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let definition = |id: &str, value: &str| {
        note_preview_workflow(
            id,
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": value}}]),
        )
    };
    let preview = |id: String, binding: String| {
        (
            format!("/api/v1/cards/{id}/preview"),
            json!({"binding": binding}).to_string(),
        )
    };

    activate_engine_workflow(&host, &definition("quiet", "True")).await;
    let quiet = propose_engine_workflow(&host, &definition("quiet", "False")).await;
    let (path, body) = preview(quiet.id.clone(), quiet.binding.clone());
    let response = host.send("POST", &path, &body, &owner).await;
    assert_eq!(response.status(), StatusCode::OK);
    let no_history = json_body(response).await;
    assert_eq!(no_history["workflow"], "quiet");
    assert_eq!(no_history["events"], json!([]));
    assert_eq!(no_history["history_truncated"], false);
    assert_eq!(no_history["partial"], false);
    assert_eq!(no_history["truncated"], false);

    // A moved base: another version became active.
    activate_engine_workflow(&host, &definition("moved", "True")).await;
    host.engine
        .run_owner_note("moved", "R-1", "hello", None)
        .await
        .unwrap();
    let moved = propose_engine_workflow(&host, &definition("moved", "False")).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow','moved',3,'h3','{}');
         UPDATE workflow SET active_version=3 WHERE id='moved';",
    )
    .unwrap();
    drop(db);
    let (path, body) = preview(moved.id.clone(), moved.binding.clone());
    assert_problem(
        host.send("POST", &path, &body, &owner).await,
        StatusCode::CONFLICT,
        "stale_base",
    )
    .await;

    // The stored proposed version no longer matches its card.
    activate_engine_workflow(&host, &definition("altered", "True")).await;
    let altered = propose_engine_workflow(&host, &definition("altered", "False")).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute(
        "UPDATE definition_version SET definition=replace(definition, 'False', 'True')
         WHERE target_kind='workflow' AND target_id='altered' AND version=2",
        [],
    )
    .unwrap();
    drop(db);
    let (path, body) = preview(altered.id.clone(), altered.binding.clone());
    assert_problem(
        host.send("POST", &path, &body, &owner).await,
        StatusCode::CONFLICT,
        "change_invalid",
    )
    .await;

    // The retained event's payload was removed.
    activate_engine_workflow(&host, &definition("lossy", "True")).await;
    host.engine
        .run_owner_note("lossy", "R-1", "hello", None)
        .await
        .unwrap();
    let lossy = propose_engine_workflow(&host, &definition("lossy", "False")).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute("UPDATE event SET payload=NULL WHERE kind='owner.note'", [])
        .unwrap();
    drop(db);
    let (path, body) = preview(lossy.id.clone(), lossy.binding.clone());
    let unavailable = assert_problem(
        host.send("POST", &path, &body, &owner).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "input_unavailable",
    )
    .await;
    assert_eq!(unavailable["errors"][0]["code"], "missing_payload");

    // A candidate that reads tasks when the live task state is above the replay bound.
    activate_engine_workflow(&host, &definition("bulky", "True")).await;
    host.engine
        .run_owner_note("bulky", "R-1", "hello", None)
        .await
        .unwrap();
    let bulky_candidate = note_preview_workflow(
        "bulky",
        json!({"ok": {"type": "boolean"}}),
        json!([{"id": "match", "find_tasks": {
            "category": "'factures'",
            "waiting_for": {"reference": "event.payload.text"},
            "none": [{"id": "none_out", "output": {"ok": "True"}}],
            "one": [{"id": "one_out", "output": {"ok": "False"}}],
            "several": [{"id": "several_out", "output": {"ok": "False"}}]
        }}]),
    );
    let bulky = propose_engine_workflow(&host, &bulky_candidate).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x <= 20001)
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,
                          required_rights,evidence)
         SELECT 'bulk-'||x,'t','d','task','c','todo','owner','owner','[]','[]' FROM n;",
    )
    .unwrap();
    drop(db);
    let (path, body) = preview(bulky.id.clone(), bulky.binding.clone());
    assert_problem(
        host.send("POST", &path, &body, &owner).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "state_too_large",
    )
    .await;
}

// Given a pending workflow modification whose retained note lost its payload
// When the owner requests its preview twice and both are refused as unavailable input
// Then restoring the payload lets the next preview answer 200, so an error has not kept the
//   host permit
#[tokio::test]
async fn preview_error_releases_the_permit_for_the_next_preview() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let definition = |value: &str| {
        note_preview_workflow(
            "notes",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": value}}]),
        )
    };
    activate_engine_workflow(&host, &definition("True")).await;
    host.engine
        .run_owner_note("notes", "R-1", "hello", None)
        .await
        .unwrap();
    let card = propose_engine_workflow(&host, &definition("False")).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute("UPDATE event SET payload=NULL WHERE kind='owner.note'", [])
        .unwrap();
    drop(db);
    let path = format!("/api/v1/cards/{}/preview", card.id);
    let body = json!({"binding": card.binding}).to_string();
    for _ in 0..2 {
        assert_problem(
            host.send("POST", &path, &body, &owner).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "input_unavailable",
        )
        .await;
    }
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.execute(
        "UPDATE event SET payload=?1 WHERE kind='owner.note'",
        [serde_json::to_string(&json!({"text": "hello", "reference": "R-1"})).unwrap()],
    )
    .unwrap();
    drop(db);
    let response = host.send("POST", &path, &body, &owner).await;
    assert_eq!(response.status(), StatusCode::OK);
    let preview = json_body(response).await;
    assert_eq!(preview["events"].as_array().unwrap().len(), 1);
    assert_eq!(card_row(&host, &card.id), pending());
}

// Given a pending modification with enough retained events and effects that one preview keeps the
//   host busy for a while
// When others for the same host arrive while the first is still running, then another after it
//   finished
// Then the first answers 200, the others are refused with 409 preview_in_progress, the later
//   preview answers 200, and the card stays pending with no live effects
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_concurrent_preview_is_refused() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let active = note_preview_workflow(
        "busy",
        json!({"text": {"type": "string"}}),
        json!([{"id": "emit", "output": {"text": "'ok'"}}]),
    );
    activate_engine_workflow(&host, &active).await;
    let items: Vec<String> = (0..20).map(|i| format!("line{i}")).collect();
    for index in 0..50 {
        host.engine
            .run_owner_note("busy", &format!("R-{index}"), "order", Some(items.clone()))
            .await
            .unwrap();
    }
    let candidate = note_preview_workflow(
        "busy",
        json!({"ok": {"type": "boolean"}}),
        json!([
            {"id": "guard", "if": "is_set(event.payload.items)", "then": [
                {"id": "each", "loop": {
                    "over": "event.payload.items", "as": "item", "max": 20, "do": [
                        {"id": "made", "task": {"create": {
                            "assignee": "owner", "title": "item", "category": "memo", "data": {}
                        }}},
                        {"id": "marked", "seen": {"set": "notes", "key": "item", "mode": "add"}}
                    ]
                }}
            ], "else": []},
            {"id": "out", "output": {"ok": "True"}}
        ]),
    );
    let card = propose_engine_workflow(&host, &candidate).await;
    let path = format!("/api/v1/cards/{}/preview", card.id);
    let body = json!({"binding": card.binding, "limit": 50}).to_string();
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let one = || {
        let mut request = Request::builder().method("POST").uri(&path);
        for (name, value) in owner {
            request = request.header(name, value);
        }
        let request = request.body(Body::from(body.clone())).unwrap();
        tokio::spawn(host.app.clone().oneshot(request))
    };
    // Whatever is answered before the first preview ends was refused. Sent again when the first
    // is the one refused, or ended before two answers: one alone may only have crossed it.
    let mut refused = Vec::new();
    for _ in 0..20 {
        refused.clear();
        let first = one();
        loop {
            let other = host.send("POST", &path, &body, &owner).await;
            if first.is_finished() {
                break;
            }
            refused.push(other);
        }
        if refused.len() > 1 {
            assert_eq!(first.await.unwrap().unwrap().status(), StatusCode::OK);
            break;
        }
    }
    assert!(refused.len() > 1, "a preview under way refuses the others");
    for other in refused {
        assert_problem(other, StatusCode::CONFLICT, "preview_in_progress").await;
    }
    assert_eq!(card_row(&host, &card.id), pending());
    // The first is finished, so the permit was released and a later preview succeeds.
    let third = host.send("POST", &path, &body, &owner).await;
    assert_eq!(third.status(), StatusCode::OK);
    assert_eq!(card_row(&host, &card.id), pending());
}

// Given a pending workflow proposal
// When the paired owner posts test cases, a bearer, an unpaired caller and a caller without the
//   CSRF header try the same, and the owner sends malformed bodies, too many cases or an unknown card
// Then only the owner gets 200 with one verdict per case (a wrong expectation fails with expected
//   and got), the others are refused before any run, bad bodies are 400 or 422, an unknown card
//   is 404, and the card read afterwards carries the report
#[tokio::test]
async fn test_cases_route_is_owner_only_and_reports_each_case() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let bearer = format!("Bearer {TOKEN}");
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let card = propose_engine_workflow(
        &host,
        &note_preview_workflow(
            "echo",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": "event.payload.text == 'hello'"}}]),
        ),
    )
    .await;
    let path = format!("/api/v1/cards/{}/test-cases", card.id);
    let case = |text: &str, ok: bool| {
        json!({
            "name": text,
            "event": {"payload": {"reference": "R-1", "text": text}},
            "expect": {"outputs": {"ok": ok}}
        })
    };
    let body = json!({"cases": [case("hello", true), case("other", true)]}).to_string();

    let refused = [
        (vec![], StatusCode::UNAUTHORIZED, "unauthenticated"),
        (
            vec![("authorization", bearer.as_str())],
            StatusCode::FORBIDDEN,
            "owner_only",
        ),
        (
            vec![("cookie", cookie.as_str()), ("origin", ORIGIN)],
            StatusCode::FORBIDDEN,
            "csrf",
        ),
    ];
    for (headers, status, code) in &refused {
        assert_problem(
            host.send("POST", &path, &body, headers).await,
            *status,
            code,
        )
        .await;
    }

    let response = host.send("POST", &path, &body, &owner).await;
    assert_eq!(response.status(), StatusCode::OK);
    let report = json_body(response).await;
    assert_eq!(report["workflow"], "echo");
    assert_eq!(
        (report["passed"].as_u64(), report["failed"].as_u64()),
        (Some(1), Some(1))
    );
    assert_eq!(report["cases"][0]["verdict"], "pass");
    let wrong = &report["cases"][1]["mismatches"][0];
    assert_eq!(
        (&wrong["code"], &wrong["expected"], &wrong["got"]),
        (&json!("output"), &json!("true"), &json!("false"))
    );
    let shown = json_body(
        host.send("GET", &format!("/api/v1/cards/{}", card.id), "", &owner)
            .await,
    )
    .await;
    assert_eq!(shown["change"]["test_report"]["failed"], 1);

    for malformed in ["[]", "{}", r#"{"cases":[],"extra":1}"#, "not json"] {
        assert_problem(
            host.send("POST", &path, malformed, &owner).await,
            StatusCode::BAD_REQUEST,
            "malformed",
        )
        .await;
    }
    for cases in [vec![], vec![case("hello", true); 21]] {
        let body = json!({"cases": cases}).to_string();
        assert_problem(
            host.send("POST", &path, &body, &owner).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
        )
        .await;
    }
    assert_problem(
        host.send("POST", "/api/v1/cards/nope/test-cases", &body, &owner)
            .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;

    let mut long_name = case("hello", true);
    long_name["name"] = json!("é".repeat(121));
    let mut odd_state = case("hello", true);
    odd_state["expect"]["state"] = json!("done");
    for bad in [long_name, odd_state] {
        let body = json!({"cases": [bad]}).to_string();
        assert_problem(
            host.send("POST", &path, &body, &owner).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
        )
        .await;
    }

    // The card keeps the cases of the last run: a re-run takes no cases and repeats them.
    let rerun = host.send("POST", &path, r#"{"rerun":true}"#, &owner).await;
    assert_eq!(rerun.status(), StatusCode::OK);
    let again = json_body(rerun).await;
    assert_eq!(again["cases"], report["cases"]);
    for malformed in [r#"{"rerun":true,"cases":[]}"#, r#"{"rerun":false}"#] {
        assert_problem(
            host.send("POST", &path, malformed, &owner).await,
            StatusCode::BAD_REQUEST,
            "malformed",
        )
        .await;
    }
}

// Given a pending workflow proposal with no case run yet, and a test run holding the engine slot
// When the owner asks to re-run, and posts cases while the slot is held
// Then a re-run with nothing kept is 409 no_kept_cases, a held slot is 409 preview_in_progress
//   for both, and the cases run once the slot is free
#[tokio::test]
async fn test_cases_share_the_engine_slot_and_need_kept_cases_to_rerun() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    let card = propose_engine_workflow(
        &host,
        &note_preview_workflow(
            "echo",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "out", "output": {"ok": "event.payload.text == 'x'"}}]),
        ),
    )
    .await;
    let path = format!("/api/v1/cards/{}/test-cases", card.id);
    let cases = json!({"cases": [{
        "event": {"payload": {"reference": "R-1", "text": "x"}},
        "expect": {"outputs": {"ok": true}}
    }]})
    .to_string();
    assert_problem(
        host.send("POST", &path, r#"{"rerun":true}"#, &owner).await,
        StatusCode::CONFLICT,
        "no_kept_cases",
    )
    .await;
    let slot = host.engine.hold_test_slot();
    for body in [cases.as_str(), r#"{"rerun":true}"#] {
        assert_problem(
            host.send("POST", &path, body, &owner).await,
            StatusCode::CONFLICT,
            "preview_in_progress",
        )
        .await;
    }
    drop(slot);
    assert_eq!(
        host.send("POST", &path, &cases, &owner).await.status(),
        StatusCode::OK
    );
}

/// Starts nothing; records what it was asked to start.
#[derive(Default)]
struct RecordingLauncher(std::sync::Mutex<Vec<String>>);

impl assistant::update::check::Launcher for RecordingLauncher {
    fn launch(&self, request: &assistant::update::check::LaunchRequest) -> Result<(), String> {
        self.0.lock().unwrap().push(request.version.clone());
        Ok(())
    }

    /// A launched helper runs until the test ends.
    fn helper_active(&self) -> bool {
        !self.0.lock().unwrap().is_empty()
    }
}

// Given the host of a dev build (every test binary is one)
// When the owner, the bearer and an unpaired caller read Administration › Mises à jour, and the
//   owner asks to install a release
// Then the owner reads the disabled channel with its reason and no offer; the bearer gets 403
//   owner_only, the unpaired caller 401; the install is refused 409 update_unavailable (after the
//   CSRF header and origin checks), and the status stays idle
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dev_build_reports_updates_disabled_and_refuses_an_install() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let with = [("cookie", cookie.as_str())];

    let page = [with[0], ("x-assistant-request", "1")];
    let response = host.get("/api/v1/admin/update", &page).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        json_body(response).await,
        json!({
            "current": "dev",
            "channel": {"state": "disabled", "reason": "dev_build", "detail": "a build made outside the release workflow is never updated"},
            "latest": null, "available": false, "checked_at": null, "error": null
        })
    );
    let bearer = format!("Bearer {TOKEN}");
    assert_problem(
        host.get(
            "/api/v1/admin/update",
            &[("authorization", bearer.as_str())],
        )
        .await,
        StatusCode::FORBIDDEN,
        "owner_only",
    )
    .await;
    assert_problem(
        host.get("/api/v1/admin/update/status", &[]).await,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
    )
    .await;

    let body = json!({"version": "0.2.0"}).to_string();
    let no_csrf = [("cookie", cookie.as_str()), ("origin", ORIGIN)];
    assert_problem(
        host.send("POST", "/api/v1/admin/update/install", &body, &no_csrf)
            .await,
        StatusCode::FORBIDDEN,
        "csrf",
    )
    .await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];
    assert_problem(
        host.send(
            "POST",
            "/api/v1/admin/update/install",
            "{\"version\": 2}",
            &owner,
        )
        .await,
        StatusCode::BAD_REQUEST,
        "malformed",
    )
    .await;
    assert_problem(
        host.send("POST", "/api/v1/admin/update/install", &body, &owner)
            .await,
        StatusCode::CONFLICT,
        "update_unavailable",
    )
    .await;
    let status = host.get("/api/v1/admin/update/status", &with).await;
    assert_eq!(status.status(), StatusCode::OK);
    assert_eq!(json_body(status).await, json!({"step": "idle"}));
}

// Given a host whose updater is enabled and offered 0.2.0 by a local releases fixture
// When the owner installs 0.1.5, then 0.2.0, then 0.2.0 again
// Then 0.1.5 is 409 update_not_offered; 0.2.0 is 202 with the first step and starts the helper
//   once; the status route reports the download step; the second install is 409 update_running
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_installs_the_release_offered_once() {
    use assistant::update::check::{ServiceProbe, Updater, UpdaterConfig};
    let server = wiremock::MockServer::start().await;
    let target = "x86_64-unknown-linux-musl";
    let archive = format!("bosco-0.2.0-{target}.tar.gz");
    wiremock::Mock::given(wiremock::matchers::path("/releases"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!([{
            "tag_name": "v0.2.0", "draft": false, "prerelease": false, "body": "## 0.2.0",
            "published_at": "2026-12-18T10:00:00Z",
            "assets": [
                {"name": archive, "browser_download_url": "https://example/a", "size": 10},
                {"name": format!("{archive}.minisig"), "browser_download_url": "https://example/s", "size": 1}
            ]
        }])))
        .mount(&server)
        .await;
    let launcher = std::sync::Arc::new(RecordingLauncher::default());
    let data = tempfile::tempdir().unwrap();
    let updater = std::sync::Arc::new(Updater::new(UpdaterConfig {
        current: "0.1.0".to_owned(),
        package: None,
        target: target.to_owned(),
        key_present: true,
        service: ServiceProbe {
            under_unit: true,
            unit_uses_pointer: true,
            reinstall_command: String::new(),
        },
        releases_url: format!("{}/releases", server.uri()),
        home: Some(data.path().to_path_buf()),
        status_path: Some(assistant::update::status::path(data.path())),
        health_url: "http://127.0.0.1:8711/api/v1/health".to_owned(),
        launcher: launcher.clone(),
    }));
    let host = Host::with(config(None), |state| state.with_updates(updater)).await;
    let cookie = host.pair().await;
    let owner = [
        ("cookie", cookie.as_str()),
        ("x-assistant-request", "1"),
        ("origin", ORIGIN),
    ];

    let view = json_body(host.get("/api/v1/admin/update", &owner[..2]).await).await;
    assert_eq!(view["available"], true);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    // `refresh=1` is one query parameter among others: it asks the releases API again.
    host.get("/api/v1/admin/update?tab=maj&refresh=1", &owner[..2])
        .await;
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    host.get("/api/v1/admin/update?refresh=0", &owner[..1])
        .await;
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    assert_eq!(view["latest"]["version"], "0.2.0");
    assert_problem(
        host.send(
            "POST",
            "/api/v1/admin/update/install",
            "{\"version\":\"0.1.5\"}",
            &owner,
        )
        .await,
        StatusCode::CONFLICT,
        "update_not_offered",
    )
    .await;
    let started = host
        .send(
            "POST",
            "/api/v1/admin/update/install",
            "{\"version\":\"0.2.0\"}",
            &owner,
        )
        .await;
    assert_eq!(started.status(), StatusCode::ACCEPTED);
    assert_eq!(
        json_body(started).await,
        json!({"step": "download", "version": "0.2.0", "from": "0.1.0"})
    );
    assert_eq!(*launcher.0.lock().unwrap(), ["0.2.0"]);
    let status = json_body(host.get("/api/v1/admin/update/status", &owner[..1]).await).await;
    assert_eq!(status["step"], "download");
    assert!(status["updated_at"].is_string());
    assert_problem(
        host.send(
            "POST",
            "/api/v1/admin/update/install",
            "{\"version\":\"0.2.0\"}",
            &owner,
        )
        .await,
        StatusCode::CONFLICT,
        "update_running",
    )
    .await;
    assert_eq!(launcher.0.lock().unwrap().len(), 1);
}
