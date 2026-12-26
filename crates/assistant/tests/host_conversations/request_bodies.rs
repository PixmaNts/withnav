//! What each route that takes a JSON body refuses: its shape, its size, and in which order.

use super::*;
use axum::extract::ConnectInfo;
use std::net::SocketAddr;

/// One route's body, filled both ways: an object, and the array that fills the same fields in
/// order. `limit` is the route's own size limit, when it has one.
pub(super) struct Case {
    pub(super) method: &'static str,
    pub(super) path: &'static str,
    pub(super) object: Value,
    pub(super) array: Value,
    pub(super) limit: Option<usize>,
}

fn case(method: &'static str, path: &'static str, object: Value, array: Value) -> Case {
    Case {
        method,
        path,
        object,
        array,
        limit: None,
    }
}

impl Case {
    fn within(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }
}

const COORDINATOR: &str = "/api/v1/personas/coordinator";
const HEX: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The routes that refuse a JSON array where an object is due.
pub(super) fn object_only() -> Vec<Case> {
    let auto = json!({"per_persona": 1, "total": 2, "per_hour": 6});
    let agent = json!({"id": "a", "name": "A", "command": ["a"], "folder": "/tmp"});
    vec![
        case(
            "POST",
            "/api/v1/admin/catalogue",
            json!({"revision": 0, "catalogue": {}}),
            json!([0, {}]),
        )
        .within(512 * 1024),
        case(
            "POST",
            "/api/v1/admin/assignments",
            json!({"revision": 0, "assignments": {}}),
            json!([0, {}]),
        )
        .within(512 * 1024),
        case(
            "POST",
            "/api/v1/admin/providers/mock/key",
            json!({"api_key": "k"}),
            json!(["k"]),
        )
        .within(8 * 1024),
        case(
            "POST",
            "/api/v1/admin/providers/mock/key/clear",
            json!({"api_key": "other"}),
            json!(["other"]),
        )
        .within(8 * 1024),
        case(
            "PUT",
            "/api/v1/admin/secrets/pinned",
            json!({"value": "v"}),
            json!(["v"]),
        )
        .within(32 * 1024),
        case(
            "POST",
            "/api/v1/workflows/x/pause",
            json!({"preview_token": HEX, "acknowledge": "pause_does_not_stop_started_runs"}),
            json!([HEX, "pause_does_not_stop_started_runs"]),
        ),
        case(
            "POST",
            "/api/v1/workflows/x/resume",
            json!({"preview_token": HEX, "acknowledge": "resume_may_start_calls_and_costs"}),
            json!([HEX, "resume_may_start_calls_and_costs"]),
        ),
        case(
            "POST",
            "/api/v1/workflows/x/retire",
            json!({"state": "enabled", "active_version": 1}),
            json!(["enabled", 1]),
        ),
        case(
            "POST",
            "/api/v1/workflows/x/restore",
            json!({"state": "retired", "active_version": 1}),
            json!(["retired", 1]),
        ),
        case(
            "POST",
            "/api/v1/workflows/x/rollback",
            json!({"version": 1}),
            json!([1]),
        )
        .within(256),
        case(
            "POST",
            "/api/v1/admin/rights/workflows/x/withdraw",
            json!({"kind": "tool", "target": "t"}),
            json!(["tool", "t"]),
        ),
        case(
            "PUT",
            "/api/v1/admin/settings",
            json!({"revision": "r", "telegram": null, "auto_tasks": auto}),
            json!(["r", null, auto]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/timezone",
            json!({"revision": "r", "timezone": "Europe/Paris"}),
            json!(["r", "Europe/Paris"]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/backups",
            json!({"revision": "r", "enabled": true, "at": "03:00", "keep": 7}),
            json!(["r", true, "03:00", 7]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/public-access",
            json!({"revision": "r", "public_origin": null, "trusted_proxies": []}),
            json!(["r", null, []]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/conversations",
            json!({"revision": "r", "review": null, "compaction_writer": null,
                    "chunk_tokens": null}),
            json!(["r", null, null, null]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/retention",
            json!({"revision": 9, "enabled": false, "days": 30}),
            json!([9, false, 30]),
        )
        .within(64 * 1024),
        case(
            "POST",
            "/api/v1/admin/retention/resume",
            json!({"clock_at": "2026-01-01T00:00:00Z"}),
            json!(["2026-01-01T00:00:00Z"]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/telegram",
            json!({"revision": "r", "enabled": false, "owner_user_id": 1, "chat_id": null,
                    "forum": null}),
            json!(["r", false, 1, null, null]),
        )
        .within(16 * 1024),
        case(
            "PUT",
            "/api/v1/admin/telegram/token",
            json!({"token": "t"}),
            json!(["t"]),
        )
        .within(16 * 1024),
        case(
            "POST",
            "/api/v1/admin/telegram/detect",
            json!({"code": "c"}),
            json!(["c"]),
        )
        .within(16 * 1024),
        case(
            "POST",
            "/api/v1/admin/update/install",
            json!({"version": "9.9.9"}),
            json!(["9.9.9"]),
        )
        .within(1024),
        case(
            "POST",
            "/api/v1/sources/webhook",
            json!({"workflow": "bad id"}),
            json!(["bad id"]),
        )
        .within(1024),
        case(
            "POST",
            "/api/v1/admin/restart",
            json!({"when": "now"}),
            json!(["now"]),
        )
        .within(256),
        case(
            "POST",
            "/api/v1/admin/mcp",
            json!({"revision": "r"}),
            json!(["r"]),
        )
        .within(64 * 1024),
        case(
            "POST",
            "/api/v1/admin/mcp-test",
            json!({"id": "a", "url": "nope"}),
            json!(["a", "nope"]),
        )
        .within(64 * 1024),
        case(
            "POST",
            "/api/v1/admin/acp-agents",
            json!({"revision": "r", "agent": agent}),
            json!(["r", agent]),
        )
        .within(64 * 1024),
        case(
            "PUT",
            "/api/v1/admin/acp-agents/a",
            json!({"revision": "r", "agent": agent}),
            json!(["r", agent]),
        )
        .within(64 * 1024),
        case(
            "PATCH",
            "/api/v1/admin/acp-agents/a",
            json!({"revision": "r", "enabled": true}),
            json!(["r", true]),
        )
        .within(64 * 1024),
        case(
            "DELETE",
            "/api/v1/admin/acp-agents/a",
            json!({"revision": "r"}),
            json!(["r"]),
        )
        .within(64 * 1024),
        case(
            "POST",
            "/api/v1/admin/acp-agents-test",
            json!({"command": [], "folder": "x"}),
            json!([[], "x"]),
        )
        .within(64 * 1024),
        case(
            "POST",
            "/api/v1/cards/x/answer",
            json!({"option": "approve", "binding": HEX}),
            json!(["approve", HEX]),
        )
        .within(1024),
        case(
            "POST",
            "/api/v1/cards/x/preview",
            json!({"binding": HEX}),
            json!([HEX]),
        )
        .within(1024),
        case(
            "POST",
            "/api/v1/cards/x/test-cases",
            json!({"rerun": true}),
            json!([null, true]),
        )
        .within(256 * 1024),
        case(
            "POST",
            "/api/v1/demo/invoices",
            json!({"reference": "r", "supplier": "s", "amount_cents": 1,
                    "issued_on": "2026-01-01"}),
            json!(["r", "s", 1, "2026-01-01"]),
        )
        .within(1024),
    ]
}

/// The routes that also take the array, with what it then answers.
pub(super) fn object_or_array(conversation: &str) -> Vec<(Case, u16, &'static str)> {
    let talk = |rest: &str| -> &'static str {
        Box::leak(format!("{COORDINATOR}/conversations/{conversation}{rest}").into_boxed_str())
    };
    let answer_ref = json!(["coordinator", conversation, "call"]);
    let on = |method, path, array| case(method, path, Value::Null, array);
    vec![
        (
            on("POST", "/api/v1/agent-asks/x/answer", json!(["t", true])),
            409,
            "ask_gone",
        ),
        (
            on("PUT", "/api/v1/apps", json!(["0", [], {}])).within(256 * 1024),
            409,
            "apps_changed",
        ),
        (
            on("POST", "/api/v1/apps/seen", json!(["p", [], "i"])).within(256 * 1024),
            204,
            "",
        ),
        (
            on(
                "POST",
                "/api/v1/personas/coordinator/conversations",
                json!([false, null, null, "x"]),
            ),
            400,
            "malformed",
        ),
        (
            on("POST", talk("/messages"), json!([null, "nope", []])),
            400,
            "malformed",
        ),
        (
            on("POST", talk("/model"), json!([null, "x", false])),
            409,
            "selection_refused",
        ),
        (
            on(
                "POST",
                talk("/permissions/01ARZ3NDEKTSV4RRFFQ69G5FAV"),
                json!(["deny"]),
            ),
            409,
            "permission_stale",
        ),
        (
            on(
                "POST",
                "/api/v1/displays",
                json!([answer_ref, "n", "p", "as_is"]),
            ),
            404,
            "not_found",
        ),
        (
            on("PATCH", "/api/v1/displays/x", json!(["n", null])),
            404,
            "not_found",
        ),
        (
            on("POST", "/api/v1/sources/x/stop", json!([1])),
            404,
            "not_found",
        ),
        (
            on("POST", "/api/v1/sources/webhook/stop", json!([1])),
            404,
            "not_found",
        ),
        (
            on("POST", "/api/v1/extensions/x/page", json!(["v", 1])),
            422,
            "extension_refused",
        ),
        (
            on("POST", "/api/v1/extensions/x/view", json!(["v"])),
            422,
            "extension_refused",
        ),
        (
            on(
                "POST",
                "/api/v1/extensions/x/press",
                json!(["t", {}, 1, "12345678"]),
            ),
            422,
            "extension_refused",
        ),
        (
            on("POST", "/api/v1/extensions/x/messages", json!([true])),
            422,
            "extension_refused",
        ),
        (
            on("POST", "/api/v1/extensions/x/meeting", json!(["n", "run"])),
            422,
            "extension_refused",
        ),
        (
            on("POST", "/api/v1/extensions/x/back", json!([1])),
            422,
            "extension_refused",
        ),
        (
            on("POST", "/api/v1/pair/exchange", json!(["nope"])),
            401,
            "unauthenticated",
        ),
        (
            on("POST", "/api/v1/tasks", json!(["t", null, "nope"])).within(64 * 1024),
            201,
            "",
        ),
        (
            on("PATCH", "/api/v1/tasks/x", json!(["t"])).within(64 * 1024),
            404,
            "not_found",
        ),
        (
            on("POST", "/api/v1/memory", json!(["a fact of the pins"])),
            201,
            "",
        ),
        (
            on("PUT", "/api/v1/memory/x", json!(["t", 1])),
            404,
            "not_found",
        ),
        (
            on("PUT", "/api/v1/admin/memory", json!(["r", false, false])),
            409,
            "settings_changed",
        ),
        (
            on("POST", "/api/v1/missions", json!(["coordinator", "goal"])),
            422,
            "invalid",
        ),
        (
            on(
                "PUT",
                "/api/v1/personas/coordinator/definition",
                json!(["r", "n", "d", "r", null, "read", null, [], []]),
            ),
            409,
            "definition_changed",
        ),
        (
            on(
                "POST",
                "/api/v1/personas/coordinator/update",
                json!(["r", false]),
            ),
            409,
            "definition_changed",
        ),
        (
            on(
                "POST",
                "/api/v1/personas/coordinator/deletion",
                json!(["nope", null]),
            ),
            409,
            "persona_protected",
        ),
        (
            on(
                "POST",
                "/api/v1/personas/coordinator/memory",
                json!(["a persona's pin"]),
            ),
            201,
            "",
        ),
        (
            on(
                "PUT",
                "/api/v1/admin/sign-in/password",
                json!(["owner@b.example", "a long enough password", null]),
            )
            .within(16 * 1024),
            200,
            "",
        ),
        (
            on(
                "POST",
                "/api/v1/sign-in/password",
                json!(["a@b.example", "p"]),
            )
            .within(16 * 1024),
            401,
            "unauthenticated",
        ),
        (
            on("POST", "/api/v1/admin/sign-in/password/off", json!(["p"])).within(16 * 1024),
            403,
            "wrong_current_password",
        ),
        (
            on(
                "PUT",
                "/api/v1/admin/sign-in/oidc",
                json!(["nope", "c", null, null, null]),
            )
            .within(16 * 1024),
            422,
            "invalid",
        ),
        (
            on("POST", "/api/v1/admin/sign-in/oidc/check", json!(["nope"])).within(16 * 1024),
            200,
            "",
        ),
        (
            on("POST", "/api/v1/admin/sign-in/oidc/link", json!(["p"])).within(16 * 1024),
            404,
            "not_found",
        ),
        (
            on("POST", "/api/v1/admin/sign-in/oidc/off", json!(["p"])).within(16 * 1024),
            404,
            "not_found",
        ),
        (
            on("POST", "/api/v1/timers", json!(["label"])),
            422,
            "invalid",
        ),
        (
            on(
                "POST",
                "/api/v1/admin/models/x/replace-preview",
                json!(["to", null]),
            ),
            422,
            "invalid",
        ),
        (
            on(
                "POST",
                "/api/v1/admin/models/x/replace",
                json!(["to", null, 1]),
            ),
            409,
            "settings_changed",
        ),
    ]
}

/// A host every route can reach its body on: conversations, a Telegram channel and a paired
/// browser at the home's own address.
struct Reading {
    host: Host,
    app: Router,
}

/// An answer's status and body.
struct Answer {
    status: u16,
    headers: axum::http::HeaderMap,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }

    /// The refusal of a body that was never read as a request.
    fn is_bare_malformed(&self) -> bool {
        self.status == 400
            && self.headers[header::CONTENT_TYPE] == PROBLEM
            && self.headers[header::CACHE_CONTROL] == "no-store"
            && self.body == r#"{"status":400,"title":"Bad Request","code":"malformed"}"#
    }
}

impl Reading {
    async fn new() -> Self {
        let host = Host::new().await;
        let telegram = assistant::telegram::TelegramRuntime::new(Ok(None), None, false);
        let app = router(
            host.state
                .clone()
                .with_telegram(std::sync::Arc::new(telegram)),
        );
        Self { host, app }
    }

    async fn ask(&self, method: &str, path: &str, body: &str, extra: &[(&str, &str)]) -> Answer {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .header("host", "127.0.0.1:8711")
            .header("cookie", &self.host.cookie)
            .header("x-assistant-request", "1")
            .header("origin", ORIGIN)
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40_000))));
        for (name, value) in extra {
            request = request.header(*name, *value);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        Answer {
            status,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    async fn send(&self, case: &Case, body: &str) -> Answer {
        let if_match = [("if-match", "\"1\"")];
        self.ask(case.method, case.path, body, &if_match).await
    }
}

/// `body` followed by blanks, `length` bytes in all.
fn padded(body: &Value, length: usize) -> String {
    let body = body.to_string();
    format!("{body}{}", " ".repeat(length - body.len()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_route_that_takes_an_object_refuses_the_array_and_a_body_over_its_limit() {
    let reading = Reading::new().await;
    for case in object_only() {
        let at = format!("{} {}", case.method, case.path);
        let array = reading.send(&case, &case.array.to_string()).await;
        assert!(array.is_bare_malformed(), "{at}: {}", array.body);
        let object = reading.send(&case, &case.object.to_string()).await;
        // A home without an administration environment answers this one `malformed` whatever
        // the body says.
        if !case.path.ends_with("/key/clear") {
            assert!(!object.is_bare_malformed(), "{at}: the object is not read");
        }
        if let Some(limit) = case.limit {
            let full = reading.send(&case, &padded(&case.object, limit)).await;
            assert_eq!(
                full.is_bare_malformed(),
                object.is_bare_malformed(),
                "{at}: at its limit: {}",
                full.body
            );
            let over = reading.send(&case, &padded(&case.object, limit + 1)).await;
            assert!(
                over.is_bare_malformed(),
                "{at}: over its limit: {}",
                over.body
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_route_that_takes_an_array_too_still_does() {
    let reading = Reading::new().await;
    let conversation = reading.host.create(json!({})).await;
    for (case, status, code) in object_or_array(&conversation) {
        let at = format!("{} {}", case.method, case.path);
        let array = reading.send(&case, &case.array.to_string()).await;
        assert!(!array.is_bare_malformed(), "{at}: the array is refused");
        assert_eq!(
            (array.status, array.json()["code"].as_str().unwrap_or("")),
            (status, code),
            "{at}: {}",
            array.body
        );
        if let Some(limit) = case.limit {
            let full = reading.send(&case, &padded(&case.array, limit)).await;
            assert!(!full.is_bare_malformed(), "{at}: at its limit");
            let over = reading.send(&case, &padded(&case.array, limit + 1)).await;
            assert!(
                over.is_bare_malformed(),
                "{at}: over its limit: {}",
                over.body
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_stale_write_says_which_setting_moved() {
    let reading = Reading::new().await;
    let bosco = (
        "bosco.json is at revision ",
        "; read it again before writing",
    );
    let settings = (
        "settings are at revision ",
        "; read them again before writing",
    );
    let said = [
        ("/api/v1/admin/settings", settings),
        ("/api/v1/admin/timezone", bosco),
        ("/api/v1/admin/backups", bosco),
        ("/api/v1/admin/public-access", bosco),
        ("/api/v1/admin/memory", bosco),
        (
            "/api/v1/admin/conversations",
            ("config.json is at revision ", "; read it again"),
        ),
        (
            "/api/v1/admin/retention",
            (
                "the retention setting is at revision ",
                "; read it again before writing",
            ),
        ),
        (
            "/api/v1/admin/telegram",
            (
                "the Telegram setup is at revision ",
                "; read it again before writing",
            ),
        ),
    ];
    let memory = case(
        "PUT",
        "/api/v1/admin/memory",
        json!({"revision": "r", "learn": false, "read": false}),
        Value::Null,
    );
    let writes: Vec<Case> = object_only().into_iter().chain([memory]).collect();
    for (path, (starts, ends)) in said {
        let write = writes
            .iter()
            .find(|case| case.method == "PUT" && case.path == path)
            .unwrap();
        let answer = reading.send(write, &write.object.to_string()).await;
        let told = answer.json();
        assert_eq!(
            (answer.status, told["code"].as_str()),
            (409, Some("settings_changed")),
            "{path}: {}",
            answer.body
        );
        let message = told["errors"][0]["message"].as_str().unwrap();
        assert!(
            message.starts_with(starts) && message.ends_with(ends),
            "{path}: {message}"
        );
        assert_eq!(told["errors"][0]["path"], "", "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revision_or_a_binding_of_another_form_is_refused_before_anything_is_looked_up() {
    let reading = Reading::new().await;
    for (method, path, body) in [
        ("PATCH", "/api/v1/tasks/x", r#"{"title":"t"}"#),
        ("POST", "/api/v1/tasks/x/done", ""),
        ("POST", "/api/v1/tasks/x/start", ""),
        ("POST", "/api/v1/tasks/x/stop", ""),
    ] {
        let absent = reading.ask(method, path, body, &[]).await;
        assert_eq!(
            (absent.status, absent.json()["code"].as_str()),
            (428, Some("precondition_required")),
            "{path}"
        );
        for tag in ["1", "\"\"", "\"+1\"", "W/\"1\"", "\"99999999999999999999\""] {
            let answer = reading.ask(method, path, body, &[("if-match", tag)]).await;
            assert!(answer.is_bare_malformed(), "{path} {tag}: {}", answer.body);
        }
    }
    let other = [
        &HEX[1..],
        &format!("{HEX}0"),
        &HEX.replacen('0', "A", 1),
        &HEX.replacen('0', "g", 1),
    ]
    .map(str::to_owned);
    for (path, wrap) in [
        ("/api/v1/cards/x/answer", r#""option":"approve","#),
        ("/api/v1/cards/x/preview", ""),
    ] {
        let body = |binding: &str| format!(r#"{{{wrap}"binding":"{binding}"}}"#);
        for binding in &other {
            let answer = reading.ask("POST", path, &body(binding), &[]).await;
            assert!(answer.is_bare_malformed(), "{path} {binding}");
        }
        let well_formed = reading.ask("POST", path, &body(HEX), &[]).await;
        assert_eq!(well_formed.status, 404, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_without_conversations_says_so_the_same_way_everywhere() {
    let reading = Reading::new().await;
    let config = HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: None,
    };
    let host = &reading.host;
    let state = HostState::new(
        host.engine.clone(),
        host.dirs.browser_db(),
        TOKEN.into(),
        &config,
    )
    .unwrap()
    .with_assistant_dirs(&host.dirs);
    let without = Reading {
        app: router(state),
        ..reading
    };
    let offer = "/api/v1/displays/offer?persona=coordinator&conversation=c&call=c";
    for path in ["/api/v1/personas", "/api/v1/auto-tasks", offer] {
        let answer = without.ask("GET", path, "", &[]).await;
        assert_eq!(answer.status, 503, "{path}: {}", answer.body);
        assert_eq!(
            answer.body,
            r#"{"status":503,"title":"Service Unavailable","code":"conversations_unavailable"}"#,
            "{path}"
        );
    }
}
