//! Real binary acceptance path with only local, synthetic services and a private home.
//! A definitely rejected send can be retried across restarts; an uncertain in-flight send is
//! deliberately not retried, so this does not claim exactly-once delivery in that case.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use assistant::domain::{DecisionStatus, DomainStore, ReminderStatus};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

#[path = "../../../tests/common/python.rs"]
mod python;

const BIN: &str = env!("CARGO_BIN_EXE_assistant");
const OWNER_TOKEN: &str = "local-owner-token-0123456789abcdef";
const BOT_TOKEN: &str = "123:fake";

#[derive(Default)]
struct BotState {
    updates: Vec<Value>,
    calls: Vec<(String, Value)>,
    next_message: i64,
    reject_next_send: bool,
    hold_next_send: bool,
    release_send: bool,
    fail_next_poll: bool,
}

type SharedBot = Arc<(Mutex<BotState>, Condvar)>;

struct Bot(SharedBot);

impl Respond for Bot {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let name = request.url.path().rsplit('/').next().unwrap().to_owned();
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let (lock, gate) = &*self.0;
        let mut state = lock.lock().unwrap();
        state.calls.push((name.clone(), body.clone()));
        if name == "getUpdates" && state.fail_next_poll {
            state.fail_next_poll = false;
            return ResponseTemplate::new(503).set_body_json(json!({"ok":false}));
        }
        if name == "sendMessage" && state.reject_next_send {
            state.reject_next_send = false;
            return ResponseTemplate::new(429)
                .set_body_json(json!({"ok":false,"parameters":{"retry_after":16}}));
        }
        let result = match name.as_str() {
            "getUpdates" => {
                let offset = body["offset"].as_i64().unwrap_or(0);
                json!(
                    state
                        .updates
                        .iter()
                        .filter(|u| u["update_id"].as_i64().unwrap() >= offset)
                        .cloned()
                        .collect::<Vec<_>>()
                )
            }
            "sendMessage" => {
                state.next_message += 1;
                if state.hold_next_send {
                    state.hold_next_send = false;
                    while !state.release_send {
                        state = gate.wait(state).unwrap();
                    }
                }
                json!({"message_id": state.next_message, "date": 1, "chat": {"id": -1001, "type": "supergroup"}})
            }
            "editMessageText" => {
                json!({"message_id": body["message_id"], "date": 1, "chat": {"id": -1001, "type": "supergroup"}})
            }
            "answerCallbackQuery" => json!(true),
            other => panic!("unexpected Telegram method: {other}"),
        };
        ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": result}))
    }
}

struct Chat;
impl Respond for Chat {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let text = body.to_string();
        let extraction = text.contains("Extract facts only");
        let answer = if extraction && text.contains("BILL-ONE") {
            json!({"kind":"invoice", "payee":"School", "amount_minor":8250, "currency":"EUR", "reference":"NOV", "due_at":"2026-12-15"})
        } else if extraction && text.contains("BILL-TWO") {
            json!({"kind":"invoice", "payee":"School", "amount_minor":8250, "currency":"EUR", "reference":"DEC", "due_at":"2027-01-15"})
        } else if extraction && text.contains("RECEIPT-EXACT") {
            json!({"kind":"receipt", "payee":"School", "amount_minor":8250, "currency":"EUR", "reference":"NOV", "paid_at":null})
        } else if extraction && text.contains("RECEIPT-AMBIGUOUS") {
            json!({"kind":"receipt", "payee":"School", "amount_minor":8250, "currency":"EUR", "reference":null, "paid_at":null})
        } else if extraction {
            panic!("unexpected extraction request: {text}")
        } else {
            json!({"category":"bill", "summary":"School mail", "action_needed":true, "due":"2026-12-15"})
        };
        let chunk = json!({"choices":[{"index":0,"finish_reason":"stop","delta":{"content":answer.to_string()}}]});
        ResponseTemplate::new(200).set_body_raw(
            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            "text/event-stream",
        )
    }
}

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    messages: PathBuf,
}

impl Home {
    fn new(server: &MockServer) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let home = root.join("assistant");
        let config = home.join("config");
        std::fs::create_dir_all(&config).unwrap();
        let messages = root.join("mail.json");
        std::fs::write(&messages, "[]").unwrap();
        std::fs::write(config.join("models.json"), json!({
            "providers":{"fake":{"base_url":format!("{}/v1", server.uri()), "headers":{}, "connect_timeout_ms":2000, "request_timeout_ms":20000}},
            "models":{"fake/chat":{"provider":"fake", "model":"chat", "context_window":128000, "supports_tools":true},
                      "fake/judge":{"provider":"fake", "model":"judge", "api":"systemone"}}
        }).to_string()).unwrap();
        std::fs::write(config.join("config.json"), json!({"default_agent":"assistant", "agents":{"assistant":{"model":"fake/chat"}}, "layers":{"instinct":"fake/judge"}}).to_string()).unwrap();
        withnav_harness::provider::auth::set_key(&config, "fake", "fake-key").unwrap();
        std::fs::write(config.join("assistant.json"), json!({
            "mailbox":{"name":"tb-test", "thunderbird":{"mcp":{"command":[python::python(), concat!(env!("CARGO_MANIFEST_DIR"), "/tests/invoice_journey_fake.py"), messages, root.join("mcp.log")], "startup_timeout_ms":3000, "call_timeout_ms":3000}, "account_id":"fake-account", "folder_path":"fake://inbox"}},
            "digest":{"at":"23:59", "time_zone":"Europe/Paris"}, "outbox":root.join("outbox"),
            "telegram":{"owner_id":7, "group_id":-1001, "topics":{"9":"budget"}}, "telegram_api_base":server.uri()
        }).to_string()).unwrap();
        Self {
            _dir: dir,
            root,
            home,
            messages,
        }
    }

    fn add_mail(&self, id: &str, subject: &str, date: &str) {
        let mut rows: Vec<Value> =
            serde_json::from_slice(&std::fs::read(&self.messages).unwrap()).unwrap();
        rows.push(json!({"id":id, "folderPath":"fake://inbox", "date":date, "author":"school@example.test", "subject":subject, "body":subject}));
        std::fs::write(&self.messages, serde_json::to_vec(&rows).unwrap()).unwrap();
    }

    fn command(&self, telegram: bool) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("user"))
            .env("XDG_CONFIG_HOME", self.root.join("user/.config"))
            .env("XDG_DATA_HOME", self.root.join("user/.local/share"))
            .env("ASSISTANT_TOKEN", OWNER_TOKEN)
            .arg("--home")
            .arg(&self.home);
        if telegram {
            cmd.env("ASSISTANT_TELEGRAM_BOT_TOKEN", BOT_TOKEN);
        }
        cmd
    }

    async fn tick(&self, now: &str) -> Value {
        let mut command = self.command(true);
        command.args(["tick", "--now", now, "--timeout-secs", "20"]);
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        assert!(output.status.success(), "tick: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["source_status"], "ok", "{report}");
        assert_eq!(report["workflow"]["failures"], json!([]), "{report}");
        report
    }

    fn db(&self) -> DomainStore {
        DomainStore::open(&self.home.join("data/work.db")).unwrap()
    }

    async fn serve(&self) -> (Server, String) {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        drop(socket);
        let child = self
            .command(false)
            .args([
                "legacy-serve",
                "--listen",
                &addr.to_string(),
                "--interval-secs",
                "3600",
                "--timeout-secs",
                "20",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let server = Server(child);
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();
        for _ in 0..100 {
            if client
                .get(format!("{base}/v1/session"))
                .bearer_auth(OWNER_TOKEN)
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                return (server, base);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("assistant API did not start at {base}");
    }

    async fn browser_cookie(&self, base: &str, client: &reqwest::Client) -> String {
        let mut command = self.command(false);
        command.args(["pair", "--url", base]);
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        assert!(output.status.success(), "pair: {output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let code = text
            .lines()
            .find_map(|line| line.strip_prefix("code "))
            .and_then(|line| line.split_whitespace().next())
            .expect("pairing code");
        let response = client
            .post(format!("{base}/v1/pair/exchange"))
            .header("origin", base)
            .json(&json!({"code":code}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
        response
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct ReleaseHeldSend(SharedBot);
impl Drop for ReleaseHeldSend {
    fn drop(&mut self) {
        let (lock, gate) = &*self.0;
        lock.lock().unwrap().release_send = true;
        gate.notify_all();
    }
}

fn sent(bot: &SharedBot, method: &str) -> Vec<Value> {
    bot.0
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(name, _)| name == method)
        .map(|(_, body)| body.clone())
        .collect()
}

fn check_file_is_private(path: &Path) {
    assert!(path.starts_with(std::env::temp_dir()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invoice_reminder_paid_and_receipts_through_local_services() {
    let server = MockServer::start().await;
    let bot = Arc::new((Mutex::new(BotState::default()), Condvar::new()));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(Chat)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"answers":{"assess":{"type":"noul","noul":0.98}}})),
        )
        .mount(&server)
        .await;
    for method_name in [
        "getUpdates",
        "sendMessage",
        "editMessageText",
        "answerCallbackQuery",
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/bot{BOT_TOKEN}/{method_name}")))
            .respond_with(Bot(bot.clone()))
            .mount(&server)
            .await;
    }
    let home = Home::new(&server);
    check_file_is_private(&home.home);

    // Approval is made through the actual server, not by writing a grant to SQLite.
    let (api, base) = home.serve().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/v1/workflows/invoice-setup");
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    let review: Value = client
        .get(&url)
        .bearer_auth(OWNER_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let approval = json!({"proposal":review["proposal"], "version_permissions":review["version_permissions"], "standing_mandate":review["standing_mandate"]});
    let response = client
        .post(&url)
        .bearer_auth(OWNER_TOKEN)
        .json(&approval)
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    drop(api);

    home.add_mail("invoice1@example.test", "BILL-ONE", "2026-12-03T06:00:00Z");
    let first = home.tick("2026-12-03T07:00:00Z").await;
    assert_eq!(first["admitted"], 1, "{first}");
    assert_eq!(first["workflow"]["observed"], 1, "{first}");
    let store = home.db();
    let items = store.items().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.persona_id, "budget");
    assert_eq!(item.kind.as_deref(), Some("bill"));
    assert_eq!(item.due_at, Some(1797289200000)); // 15 December midnight in Paris
    assert_eq!(item.facts["due_date"], "2026-12-15");
    let item_id = item.id.clone();
    let reminder = store.reminders().unwrap().pop().unwrap();
    assert_eq!(reminder.status, ReminderStatus::Pending);
    drop(store);

    bot.0.lock().unwrap().reject_next_send = true;
    home.tick("2026-12-12T23:00:00Z").await;
    assert_eq!(
        sent(&bot, "sendMessage").len(),
        1,
        "first send is definitely rejected"
    );
    assert_eq!(bot.0.lock().unwrap().next_message, 0);
    home.tick("2026-12-12T23:00:17Z").await;
    let deliveries = sent(&bot, "sendMessage");
    assert_eq!(deliveries.len(), 2, "{deliveries:?}");
    assert_eq!(deliveries[1]["message_thread_id"], 9);
    assert_eq!(deliveries[1]["chat_id"], -1001);
    assert_eq!(bot.0.lock().unwrap().next_message, 1);
    home.tick("2026-12-12T23:01:00Z").await;
    assert_eq!(
        sent(&bot, "sendMessage").len(),
        2,
        "confirmed delivery duplicated on restart"
    );

    bot.0.lock().unwrap().updates.push(json!({"update_id":1,"message":{"from":{"id":7,"is_bot":false},"chat":{"id":-1001,"type":"supergroup"},"message_thread_id":9,"message_id":17,"date":1797116460,"text":"paid"}}));
    home.tick("2026-12-12T23:02:00Z").await;
    let detail = home.db().detail(&item_id).unwrap();
    assert!(detail.item.is_closed(), "{detail:?}");
    assert!(
        detail
            .reminders
            .iter()
            .all(|r| r.status != ReminderStatus::Pending)
    );
    assert!(
        detail
            .handoffs
            .iter()
            .any(|h| h.description.contains("telegram")),
        "{detail:?}"
    );

    // The owner's conversational acknowledgement is a separate notification.
    home.tick("2026-12-12T23:03:00Z").await;

    home.add_mail(
        "receipt1@example.test",
        "RECEIPT-EXACT",
        "2026-12-12T23:03:30Z",
    );
    let before = sent(&bot, "sendMessage").len();
    home.tick("2026-12-12T23:04:00Z").await;
    let detail = home.db().detail(&item_id).unwrap();
    assert!(detail.item.is_closed());
    assert_eq!(
        detail
            .evidence
            .iter()
            .filter(|e| e.kind == "receipt")
            .count(),
        1,
        "{detail:?}"
    );
    assert_eq!(
        sent(&bot, "sendMessage").len(),
        before,
        "late receipt sent a notification"
    );

    home.add_mail("invoice2@example.test", "BILL-TWO", "2026-12-12T23:05:00Z");
    home.tick("2026-12-12T23:06:00Z").await;
    home.add_mail(
        "receipt2@example.test",
        "RECEIPT-AMBIGUOUS",
        "2026-12-12T23:07:00Z",
    );
    home.tick("2026-12-12T23:08:00Z").await;
    let pending: Vec<_> = home
        .db()
        .decisions()
        .unwrap()
        .into_iter()
        .filter(|d| d.status == DecisionStatus::Pending)
        .collect();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].persona_id, "budget");
    let decision = &pending[0];
    let card = sent(&bot, "sendMessage").last().unwrap().clone();
    assert_eq!(card["message_thread_id"], 9);
    let card_message_id = bot.0.lock().unwrap().next_message;
    let (api, base) = home.serve().await;
    let cookie = home.browser_cookie(&base, &client).await;
    let answer = client
        .post(format!("{base}/v1/decisions/{}/answer", decision.id))
        .header("cookie", cookie)
        .header("origin", &base)
        .header("x-assistant-request", "1")
        .json(&json!({"answer":decision.options[0]}))
        .send()
        .await
        .unwrap();
    assert!(
        answer.status().is_success(),
        "{}",
        answer.text().await.unwrap()
    );
    drop(api);
    home.tick("2026-12-12T23:09:00Z").await;
    let edits = sent(&bot, "editMessageText");
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(edits[0]["chat_id"], -1001);
    assert_eq!(edits[0]["message_id"], card_message_id);
    assert_eq!(
        home.db()
            .decision(&decision.id)
            .unwrap()
            .unwrap()
            .answered_via
            .as_deref(),
        Some("web")
    );
}

// An owner update already waiting at the Bot API when the reminder becomes due must be
// applied before a reminder is delivered. The tick starts the real process with a fixed clock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_paid_waiting_at_telegram_suppresses_due_reminder() {
    let server = MockServer::start().await;
    let bot = Arc::new((Mutex::new(BotState::default()), Condvar::new()));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(Chat)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"answers":{"assess":{"type":"noul","noul":0.98}}})),
        )
        .mount(&server)
        .await;
    for name in [
        "getUpdates",
        "sendMessage",
        "editMessageText",
        "answerCallbackQuery",
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/bot{BOT_TOKEN}/{name}")))
            .respond_with(Bot(bot.clone()))
            .mount(&server)
            .await;
    }
    let home = Home::new(&server);
    let (api, base) = home.serve().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/v1/workflows/invoice-setup");
    let review: Value = client
        .get(&url)
        .bearer_auth(OWNER_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let response = client
        .post(&url)
        .bearer_auth(OWNER_TOKEN)
        .json(&json!({
            "proposal":review["proposal"], "version_permissions":review["version_permissions"],
            "standing_mandate":review["standing_mandate"]
        }))
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    drop(api);

    home.add_mail("invoice1@example.test", "BILL-ONE", "2026-12-03T06:00:00Z");
    home.tick("2026-12-03T07:00:00Z").await;
    let item_id = home.db().items().unwrap().pop().unwrap().id;
    assert_eq!(
        home.db().reminders().unwrap()[0].status,
        ReminderStatus::Pending
    );
    bot.0.lock().unwrap().updates.push(json!({"update_id":1,"message":{"from":{"id":7,"is_bot":false},"chat":{"id":-1001,"type":"supergroup"},"message_thread_id":9,"message_id":17,"date":1797116399,"text":"paid"}}));

    home.tick("2026-12-12T23:00:00Z").await;
    let detail = home.db().detail(&item_id).unwrap();
    assert!(detail.item.is_closed(), "{detail:?}");
    assert_eq!(
        detail.reminders[0].status,
        ReminderStatus::Cancelled,
        "{detail:?}"
    );
    let sends = sent(&bot, "sendMessage");
    assert!(
        sends.iter().all(|message| !message["text"]
            .as_str()
            .unwrap_or_default()
            .contains("is due")),
        "reminder delivered before the waiting owner instruction: {sends:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_restart_admits_waiting_paid_before_due_reminder() {
    let server = MockServer::start().await;
    let bot = Arc::new((Mutex::new(BotState::default()), Condvar::new()));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(Chat)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"answers":{"assess":{"type":"noul","noul":0.98}}})),
        )
        .mount(&server)
        .await;
    for name in [
        "getUpdates",
        "sendMessage",
        "editMessageText",
        "answerCallbackQuery",
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/bot{BOT_TOKEN}/{name}")))
            .respond_with(Bot(bot.clone()))
            .mount(&server)
            .await;
    }
    let home = Home::new(&server);
    let (api, base) = home.serve().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/v1/workflows/invoice-setup");
    let review: Value = client
        .get(&url)
        .bearer_auth(OWNER_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(client.post(&url).bearer_auth(OWNER_TOKEN).json(&json!({"proposal":review["proposal"],"version_permissions":review["version_permissions"],"standing_mandate":review["standing_mandate"]})).send().await.unwrap().status().is_success());
    drop(api);
    home.add_mail("invoice1@example.test", "BILL-ONE", "2026-12-03T06:00:00Z");
    home.tick("2026-12-03T07:00:00Z").await;
    let item_id = home.db().items().unwrap().pop().unwrap().id;
    bot.0.lock().unwrap().updates.push(json!({"update_id":1,"message":{"from":{"id":7,"is_bot":false},"chat":{"id":-1001,"type":"supergroup"},"message_thread_id":9,"message_id":17,"date":1797116399,"text":"paid"}}));
    let output = tokio::task::spawn_blocking({
        let mut command = home.command(true);
        move || {
            command
                .args([
                    "legacy-serve",
                    "--ticks",
                    "1",
                    "--listen",
                    "127.0.0.1:0",
                    "--timeout-secs",
                    "20",
                ])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let detail = home.db().detail(&item_id).unwrap();
    assert!(detail.item.is_closed());
    assert_eq!(detail.reminders[0].status, ReminderStatus::Cancelled);
    assert!(
        sent(&bot, "sendMessage")
            .iter()
            .all(|m| !m["text"].as_str().unwrap_or_default().contains("is due"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_telegram_input_check_defers_due_reminder() {
    let server = MockServer::start().await;
    let bot = Arc::new((Mutex::new(BotState::default()), Condvar::new()));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(Chat)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"answers":{"assess":{"type":"noul","noul":0.98}}})),
        )
        .mount(&server)
        .await;
    for name in [
        "getUpdates",
        "sendMessage",
        "editMessageText",
        "answerCallbackQuery",
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/bot{BOT_TOKEN}/{name}")))
            .respond_with(Bot(bot.clone()))
            .mount(&server)
            .await;
    }
    let home = Home::new(&server);
    let (api, base) = home.serve().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/v1/workflows/invoice-setup");
    let review: Value = client
        .get(&url)
        .bearer_auth(OWNER_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(client.post(&url).bearer_auth(OWNER_TOKEN).json(&json!({"proposal":review["proposal"],"version_permissions":review["version_permissions"],"standing_mandate":review["standing_mandate"]})).send().await.unwrap().status().is_success());
    drop(api);
    home.add_mail("invoice1@example.test", "BILL-ONE", "2026-12-03T06:00:00Z");
    home.tick("2026-12-03T07:00:00Z").await;
    bot.0.lock().unwrap().fail_next_poll = true;
    let output = tokio::task::spawn_blocking({
        let mut command = home.command(true);
        move || {
            command
                .args([
                    "legacy-serve",
                    "--ticks",
                    "1",
                    "--listen",
                    "127.0.0.1:0",
                    "--timeout-secs",
                    "20",
                ])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(
        home.db().reminders().unwrap()[0].status,
        ReminderStatus::Pending
    );
    assert!(sent(&bot, "sendMessage").is_empty());
}

// If Telegram accepts the send but the process dies before reading its response, retrying could
// duplicate a reminder. The gateway must preserve this uncertainty across process restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn accepted_but_unacknowledged_reminder_is_not_sent_again_after_crash() {
    let server = MockServer::start().await;
    let bot = Arc::new((Mutex::new(BotState::default()), Condvar::new()));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(Chat)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"answers":{"assess":{"type":"noul","noul":0.98}}})),
        )
        .mount(&server)
        .await;
    for name in [
        "getUpdates",
        "sendMessage",
        "editMessageText",
        "answerCallbackQuery",
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/bot{BOT_TOKEN}/{name}")))
            .respond_with(Bot(bot.clone()))
            .mount(&server)
            .await;
    }
    let home = Home::new(&server);
    let (api, base) = home.serve().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/v1/workflows/invoice-setup");
    let review: Value = client
        .get(&url)
        .bearer_auth(OWNER_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let response = client
        .post(&url)
        .bearer_auth(OWNER_TOKEN)
        .json(&json!({
            "proposal":review["proposal"], "version_permissions":review["version_permissions"],
            "standing_mandate":review["standing_mandate"]
        }))
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    drop(api);

    home.add_mail("invoice1@example.test", "BILL-ONE", "2026-12-03T06:00:00Z");
    home.tick("2026-12-03T07:00:00Z").await;
    bot.0.lock().unwrap().hold_next_send = true;
    let release = ReleaseHeldSend(bot.clone());
    let mut command = home.command(true);
    command
        .args([
            "tick",
            "--now",
            "2026-12-12T23:00:00Z",
            "--timeout-secs",
            "20",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut in_flight = Server(command.spawn().unwrap());
    let mut accepted = false;
    for _ in 0..200 {
        if bot.0.lock().unwrap().next_message == 1 {
            accepted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(accepted, "fake Telegram never accepted the reminder");
    let requests = sent(&bot, "sendMessage");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["message_thread_id"], 9);
    in_flight.0.kill().unwrap();
    in_flight.0.wait().unwrap();
    drop(release);

    let report = home.tick("2026-12-12T23:01:00Z").await;
    assert_eq!(
        sent(&bot, "sendMessage").len(),
        1,
        "uncertain send was retried"
    );
    assert_eq!(report["telegram"]["ambiguous_sends"], 1, "{report}");
}
