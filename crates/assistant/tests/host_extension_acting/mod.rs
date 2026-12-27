//! A button that acts outside, through the real program and an MCP server that counts its calls:
//! what is asked before anything leaves, what a stop leaves known, and what "Ne plus demander"
//! covers.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;

const TOML: &str = r#"
id = "notes"
title = "Notes"
api = 1
[reach]
read = ["maison__send", "maison__other", "maison__slow"]
act = ["POST http://127.0.0.1:1/x"]
files = ["maison__slow"]
[views.page]
place = "bar"
[tools.ring]
label = "Sonner"
description = "Fait sonner."
input = { text = "string", mode = "string" }
labels = { text = "Message", mode = "Façon" }
[tools.knock]
label = "Frapper"
description = "Frappe."
[tools.add]
label = "Ajouter"
description = "Une note de plus."
[tools.scan]
label = "Scanner"
description = "Envoie le nom d’un fichier."
input = { file = "file" }
labels = { file = "Fichier" }
[tools.look]
label = "Regarder"
description = "Ne fait rien dehors."
"#;

const PROGRAM: &str = r#"
def note(text):
    sql("INSERT INTO note(text) VALUES (?)", text)

def page():
    rows = sql("SELECT text FROM note ORDER BY id")
    return {"title": "Notes", "summary": str(len(rows)), "do": [{"tool": "knock"}],
            "blocks": [{"type": "list", "items": [{"title": r["text"]} for r in rows]}]}

def ring(text, mode):
    if mode == "before":
        tool("maison__slow", text="x")
    if mode == "count":
        text = str(len(sql("SELECT text FROM note")))
    if mode == "now":
        text = now()
    if mode == "quiet" and len(sql("SELECT text FROM note WHERE text = 'added'")) > 1:
        note("quiet")
        return "Rien à envoyer."
    try:
        tool("maison__other" if mode == "other" else "maison__send", text=text)
    except (OSError, PermissionError) as e:
        note("caught " + str(e))
    if mode == "twice":
        try:
            tool("maison__send", text="again")
        except (OSError, PermissionError) as e:
            note("second " + str(e))
    if mode == "both":
        try:
            send("http://127.0.0.1:1/x")
        except PermissionError as e:
            note("second " + str(e))
    if mode == "after":
        tool("maison__slow", text="x")
    if mode == "fail":
        raise ValueError("boum")
    note("sent")
    return "Envoyé"

def scan(file):
    tool("maison__send", text=file["name"])
    return "Envoyé"

def knock():
    tool("maison__send", text="knock")
    return "Frappé"

def add():
    note("added")
    return "Noté"

def look():
    note("looked")
    return "Vu"
"#;

/// How the server answers from now on.
#[derive(Default)]
struct Mood {
    send: u64,
    slow: u64,
    fails: bool,
    about: String,
}

struct Acting {
    home: Home,
    talk: Talk,
    mcp: wiremock::MockServer,
    mood: Arc<Mutex<Mood>>,
}

async fn server(mood: Arc<Mutex<Mood>>) -> wiremock::MockServer {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(move |request: &wiremock::Request| {
            if request.method.as_str() != "POST" {
                return wiremock::ResponseTemplate::new(405);
            }
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let Some(id) = body.get("id") else {
                return wiremock::ResponseTemplate::new(202);
            };
            let mood = mood.lock().unwrap();
            let mut delay = 0;
            let schema = json!({"type": "object", "properties": {"text": {"type": "string"}}});
            let result = match body["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": body["params"]["protocolVersion"],
                    "capabilities": {"tools": {}}, "serverInfo": {"name": "maison", "version": "1"}
                }),
                Some("tools/list") => json!({"tools": [
                    {"name": "send", "description": format!("send{}", mood.about), "inputSchema": schema},
                    {"name": "other", "description": "other", "inputSchema": schema},
                    {"name": "slow", "description": "slow", "inputSchema": schema,
                     "annotations": {"readOnlyHint": true}},
                ]}),
                _ => {
                    let send = body["params"]["name"] == "send";
                    delay = if send { mood.send } else { mood.slow };
                    json!({"content": [{"type": "text", "text": "ok"}], "isError": send && mood.fails})
                }
            };
            let answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
            wiremock::ResponseTemplate::new(200)
                .set_body_json(answer)
                .set_delay(Duration::from_millis(delay))
        })
        .mount(&server)
        .await;
    server
}

impl Acting {
    /// The extension in service, with the owner's word for the tool that acts.
    async fn new() -> Self {
        let mood = Arc::new(Mutex::new(Mood::default()));
        let mcp = server(Arc::clone(&mood)).await;
        let declared = json!({"maison": {"type": "http", "url": format!("{}/mcp", mcp.uri()),
            "call_timeout_ms": 4000}});
        let (home, talk) = talking_to(
            declared,
            &[("maison", "send"), ("maison", "other"), ("maison", "slow")],
        )
        .await;
        let mut acting = Self {
            home,
            talk,
            mcp,
            mood,
        };
        acting.install(PROGRAM).await;
        acting
    }

    async fn install(&mut self, program: &str) {
        let mocked = json!({"maison__send": "ok", "maison__other": "ok", "maison__slow": "ok"});
        self.talk.write(TOML, program, "page", mocked).await;
        for name in ["send", "other"] {
            let question = format!(
                "L’outil « {name} » du serveur maison peut agir ou modifier à l’extérieur. Si vous approuvez l’extension « notes », elle ne pourra s’en servir que lorsque vous presserez un de ses boutons."
            );
            let tool = format!("maison__{name}");
            self.talk
                .allow(json!({"id": "notes", "tool": tool, "question": question}))
                .await;
        }
        self.talk.approve().await;
    }

    async fn sent(&self) -> Vec<String> {
        let asked = self.mcp.received_requests().await.unwrap_or_default();
        asked
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .filter(|b| b["method"] == "tools/call" && b["params"]["name"] == "send")
            .map(|b| {
                b["params"]["arguments"]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    async fn press_as(&self, tool: &str, with: Value, call: &str) -> (u16, Value) {
        let detail = self.talk.bosco.get("/api/v1/extensions/notes").await;
        let body = json!({"tool": tool, "with": with, "call": call,
            "version": detail["item"]["version"]});
        self.talk
            .bosco
            .post("/api/v1/extensions/notes/press", body.to_string())
            .await
    }

    async fn ring(&self, text: &str, mode: &str, call: &str) -> (u16, Value) {
        let with = json!({"text": text, "mode": mode});
        self.press_as("ring", with, call).await
    }

    /// The question of a press that asks; nothing has left.
    async fn asked(&self, mode: &str, call: &str) -> Value {
        let (status, said) = self.ring("Bonjour", mode, call).await;
        assert!(
            status == 200 && said["question"].is_object(),
            "{status} {said}"
        );
        said["question"]["detail"].clone()
    }

    async fn answer(&self, ask: &Value, send: bool, never: bool) -> (u16, Value) {
        let body = match send {
            true => json!({"reply": "allow", "always": never}),
            false => json!({"reply": "refuse"}),
        };
        self.talk
            .bosco
            .post(&of_question(ask), body.to_string())
            .await
    }

    async fn waiting(&self) -> Vec<Value> {
        let waiting = self.talk.bosco.get("/api/v1/questions").await;
        let items = waiting["items"].as_array().into_iter().flatten();
        items.map(|question| question["detail"].clone()).collect()
    }

    /// Asked, then sent.
    async fn send(&self, mode: &str, call: &str) -> (u16, Value) {
        let ask = self.asked(mode, call).await;
        self.answer(&ask, true, false).await
    }

    async fn notes(&self) -> Vec<String> {
        let (_, page) = self
            .talk
            .bosco
            .post(
                "/api/v1/extensions/notes/view",
                json!({"view": "page"}).to_string(),
            )
            .await;
        let items = page["display"]["blocks"][0]["items"].as_array();
        items
            .into_iter()
            .flatten()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The calls of `name` the server has in hand or answered.
    async fn calls_of(&self, name: &str) -> usize {
        let asked = self.mcp.received_requests().await.unwrap_or_default();
        let part = format!("\"name\":\"{name}\"");
        asked
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains(&part))
            .count()
    }

    /// Posts `body`, and stops Bosco once the server has one more call of `name`; then starts it
    /// again.
    async fn stop_during(&mut self, name: &str, path: &str, body: Value) {
        let had = self.calls_of(name).await;
        let url = format!("{}{path}", self.talk.bosco.address);
        let request = self
            .talk
            .bosco
            .client
            .post(url)
            .header("origin", &self.talk.bosco.address)
            .header("x-assistant-request", "1")
            .header("content-type", "application/json")
            .body(body.to_string());
        let press = tokio::spawn(request.send());
        for _ in 0..300 {
            if self.calls_of(name).await > had {
                self.restart();
                let _ = press.await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{name} was never called: {:?}", press.await);
    }

    fn restart(&mut self) {
        let _ = self.talk.bosco.child.kill();
        let _ = self.talk.bosco.child.wait();
        self.talk.bosco = self.home.serve();
    }

    async fn rights(&self) -> Vec<Value> {
        let rights = self.talk.bosco.get("/api/v1/admin/rights").await;
        rights["extensions"].as_array().cloned().unwrap_or_default()
    }
}

fn of_question(ask: &Value) -> String {
    format!("/api/v1/questions/app:{}", ask["id"].as_str().unwrap())
}

const PRESS: &str = "/api/v1/extensions/notes/press";

/// The answer of a press whose request left, with Bosco's own sentence beside the extension's.
fn sent_and(said: &str) -> (u16, Value) {
    let sent = "Bosco : L’outil « send » du serveur maison a reçu la demande et répondu.";
    (200, json!({"said": said, "sent": sent}))
}

fn warned(said: &(u16, Value), part: &str) {
    let text = said.1["warn"].as_str().unwrap_or_default();
    assert!(said.0 == 200 && text.contains(part), "{said:?}");
}

// Given a button that acts
// When it is pressed, its press is sent again, then the owner declines, presses again and agrees,
//   and both of those are sent twice
// Then nothing leaves nor is kept before he agrees, he reads all of it, and it leaves once
#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_before_the_owner_agrees_and_then_once() {
    let a = Acting::new().await;
    let ask = a.asked("now", "call-0001").await;
    assert_eq!(
        (&ask["extension"], &ask["button"], &ask["target"]),
        (
            &json!("Notes"),
            &json!("Sonner"),
            &json!("l’outil « send » du serveur maison")
        ),
    );
    assert_eq!(ask["fields"][0]["name"], "text");
    let shown = ask["fields"][0]["value"].as_str().unwrap().to_owned();
    assert_eq!(
        a.asked("now", "call-0001").await,
        ask,
        "the page's second sending"
    );
    assert_eq!((a.sent().await, a.notes().await), (vec![], vec![]));

    let (status, said) = a.answer(&ask, false, false).await;
    assert_eq!((status, said), (200, json!({"said": "Rien n’est parti."})));
    assert_eq!(a.waiting().await, Vec::<Value>::new());
    assert_eq!((a.sent().await, a.notes().await), (vec![], vec![]));

    let ask = a.asked("now", "call-0002").await;
    let shown_again = ask["fields"][0]["value"].as_str().unwrap().to_owned();
    assert!(shown.len() > 10 && shown_again.len() > 10);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let done = a.answer(&ask, true, false).await;
    assert_eq!(done, sent_and("Envoyé"), "the same now() as when asked");
    assert_eq!(a.answer(&ask, true, false).await, done);
    assert_eq!(a.ring("Bonjour", "now", "call-0002").await, done);
    assert_eq!(a.sent().await, [shown_again]);
    assert_eq!(a.notes().await, ["sent"]);
    assert!(a.rights().await.is_empty(), "he did not tick the box");
    a.asked("now", "call-0003").await;
}

// Given a button that acts
// When Bosco stops before anything left, during the call, and after the tool answered
// Then only the first press can still be sent; the others say what is known, however often asked
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_bosco_never_makes_an_action_twice() {
    let mut a = Acting::new().await;
    let press = |mode: &str, call: &str, detail: &Value| {
        json!({"tool": "ring", "with": {"text": "Bonjour", "mode": mode}, "call": call,
            "version": detail["item"]["version"]})
    };
    let detail = a.talk.bosco.get("/api/v1/extensions/notes").await;

    a.mood.lock().unwrap().slow = 30_000;
    a.stop_during("slow", PRESS, press("before", "call-before", &detail))
        .await;
    a.mood.lock().unwrap().slow = 0;
    assert_eq!(a.sent().await, [""; 0]);
    let done = a.send("before", "call-before").await;
    assert_eq!(done, sent_and("Envoyé"));
    assert_eq!(a.sent().await, ["Bonjour"]);

    // During the call: the question is agreed to, and Bosco stops while the tool acts.
    let ask = a.asked("plain", "call-during").await;
    a.mood.lock().unwrap().send = 30_000;
    assert_eq!(a.sent().await, ["Bonjour"]);
    a.stop_during("send", &of_question(&ask), json!({"reply": "allow"}))
        .await;
    a.mood.lock().unwrap().send = 0;
    // What was about to leave was on disk before the stop.
    let db = rusqlite::Connection::open(a.home.data().join("engine.db")).unwrap();
    let written: String = db
        .query_row(
            "SELECT content FROM extension_action WHERE call = 'press:call-during'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(written, r#"{"text":"Bonjour"}"#);
    drop(db);
    let over = a.waiting().await[0]["over"].to_string();
    assert!(over.contains("Résultat inconnu"), "{over}");
    for _ in 0..2 {
        warned(&a.answer(&ask, true, false).await, "Résultat inconnu");
        warned(
            &a.ring("Bonjour", "plain", "call-during").await,
            "Résultat inconnu",
        );
    }
    assert_eq!(a.sent().await, ["Bonjour", "Bonjour"]);
    assert_eq!(a.notes().await, ["sent"], "nothing of the unfinished press");
    assert_eq!(a.waiting().await, Vec::<Value>::new());

    // After « Envoyer », before anything left: the question still waits, and serves once.
    let ask = a.asked("before", "call-early").await;
    a.mood.lock().unwrap().slow = 30_000;
    a.stop_during("slow", &of_question(&ask), json!({"reply": "allow"}))
        .await;
    a.mood.lock().unwrap().slow = 0;
    assert_eq!(a.waiting().await, std::slice::from_ref(&ask));
    assert_eq!(a.sent().await.len(), 2);
    assert_eq!(a.answer(&ask, true, false).await, sent_and("Envoyé"));
    assert_eq!(a.sent().await, ["Bonjour", "Bonjour", "Bonjour"]);

    // A new press is a new question.
    let ask = a.asked("after", "call-after").await;
    a.mood.lock().unwrap().slow = 30_000;
    let done_before = a.sent().await.len();
    a.stop_during("slow", &of_question(&ask), json!({"reply": "allow"}))
        .await;
    a.mood.lock().unwrap().slow = 0;
    warned(
        &a.ring("Bonjour", "after", "call-after").await,
        "a reçu la demande et répondu.",
    );
    assert_eq!(a.sent().await.len(), done_before + 1);
}

// Given a button that catches the error of its request, goes on, and tries a second one
// When the tool does not answer, answers an error, answers well, and when the program then fails
// Then one request leaves per press, what the program wrote after it is kept, and the owner is
//   told what is known, never that nothing was done
#[tokio::test(flavor = "multi_thread")]
async fn one_press_sends_one_request_and_says_what_is_known_of_it() {
    let a = Acting::new().await;
    assert_eq!(a.send("twice", "call-twice").await, sent_and("Envoyé"));
    assert_eq!(a.sent().await, ["Bonjour"]);
    let notes = a.notes().await;
    assert!(
        notes[0].starts_with("second nothing was sent: one press sends one request"),
        "{notes:?}"
    );
    assert_eq!(notes[1], "sent");

    a.mood.lock().unwrap().send = 30_000;
    let unknown = a.send("twice", "call-lost").await;
    warned(&unknown, "Résultat inconnu");
    assert!(
        !unknown.1.to_string().contains("pas été mises à jour"),
        "{unknown:?}"
    );
    a.mood.lock().unwrap().send = 0;
    assert_eq!(a.sent().await.len(), 2);
    let notes = a.notes().await;
    assert!(
        notes.iter().any(|n| n.starts_with("caught pas de réponse")),
        "{notes:?}"
    );
    warned(
        &a.ring("Bonjour", "twice", "call-lost").await,
        "Résultat inconnu",
    );

    a.mood.lock().unwrap().fails = true;
    warned(
        &a.send("plain", "call-error").await,
        "répondu par une erreur",
    );
    warned(
        &a.ring("Bonjour", "plain", "call-error").await,
        "répondu par une erreur",
    );
    a.mood.lock().unwrap().fails = false;

    let had = a.notes().await;
    let failed = a.send("fail", "call-fail").await;
    warned(&failed, "a reçu la demande et répondu.");
    warned(&failed, "n’ont peut-être pas été mises à jour");
    warned(
        &a.ring("Bonjour", "fail", "call-fail").await,
        "a reçu la demande et répondu.",
    );
    assert_eq!(a.notes().await, had);
    assert_eq!(a.sent().await.len(), 4);
}

// Given a question that waits for the owner
// When the data it was made from changes, the button no longer wants to send, two pages ask, and
//   another version is approved
// Then nothing leaves but what he read and agreed to, once, and he is asked again otherwise
#[tokio::test(flavor = "multi_thread")]
async fn an_agreement_holds_only_for_what_was_read() {
    let mut a = Acting::new().await;
    let add = async |a: &Acting, call: &str| {
        let said = a.press_as("add", json!({}), call).await;
        assert_eq!(said, (200, json!({"said": "Noté"})));
    };
    let ask = a.asked("count", "call-data").await;
    assert_eq!(ask["fields"][0]["value"], "0");
    add(&a, "call-add-1").await;
    let (_, said) = a.answer(&ask, true, false).await;
    let again = said["question"]["detail"].clone();
    assert_eq!(
        (&again["changed"], &again["fields"][0]["value"]),
        (&json!(true), &json!("1"))
    );
    assert_ne!(again["id"], ask["id"]);
    assert_eq!(a.sent().await, [""; 0]);
    assert_eq!(a.notes().await, ["added"], "nothing of the asking runs");
    // The question he no longer reads sends nothing.
    let (status, said) = a.answer(&ask, true, true).await;
    assert_eq!(status, 422, "{said}");
    assert_eq!((a.sent().await, a.rights().await), (vec![], vec![]));
    let (_, said) = a.answer(&again, true, false).await;
    assert_eq!(said, sent_and("Envoyé").1);
    assert_eq!(a.sent().await, ["1"]);

    // Two contents: each has its own question, and one answer ends its own alone.
    let one = a.asked("plain", "call-page-1").await;
    let (_, two) = a.ring("Autre", "plain", "call-page-2").await;
    a.answer(&one, false, false).await;
    assert_eq!(
        a.waiting().await,
        std::slice::from_ref(&two["question"]["detail"])
    );
    a.answer(&two["question"]["detail"], false, false).await;

    let ask = a.asked("quiet", "call-quiet").await;
    let had = a.notes().await;
    add(&a, "call-add-2").await;
    // `quiet` sends nothing once there is a note: what he read is not wanted any more.
    let had = [had, vec!["added".to_owned()]].concat();
    let (status, said) = a.answer(&ask, true, true).await;
    assert!(
        said.to_string()
            .contains("Rien n’a été envoyé ni enregistré"),
        "{said}"
    );
    assert_eq!((status, a.notes().await), (422, had));
    assert_eq!((a.sent().await.len(), a.rights().await), (1, vec![]));

    let ask = a.asked("plain", "call-version").await;
    a.install(&format!("{PROGRAM}\n# another\n")).await;
    assert_eq!(a.waiting().await, Vec::<Value>::new());
    let (_, said) = a.answer(&ask, true, false).await;
    assert_eq!(
        said,
        json!({"said": "Cette demande n’attend plus votre réponse. Rien n’est parti."})
    );
    assert_eq!(a.sent().await.len(), 1);
    // Sent again as the page first sent it, under the version before: answered, not sent again.
    let body = json!({"tool": "ring", "with": {"text": "Bonjour", "mode": "count"},
        "call": "call-data", "version": 1});
    let (_, said) = a.talk.bosco.post(PRESS, body.to_string()).await;
    assert_eq!((said, a.sent().await.len()), (sent_and("Envoyé").1, 1));
}

// Given a question that waits for the owner
// When Bosco restarts, he reads what waits and answers it twice
// Then it is there with all that leaves, and one request leaves
#[tokio::test(flavor = "multi_thread")]
async fn a_question_survives_a_restart_and_leaves_once() {
    let mut a = Acting::new().await;
    let ask = a.asked("plain", "call-kept").await;
    a.restart();
    assert_eq!(a.waiting().await, std::slice::from_ref(&ask));
    assert_eq!(a.sent().await, [""; 0]);
    let done = a.answer(&ask, true, false).await;
    assert_eq!(done, sent_and("Envoyé"));
    assert_eq!(a.answer(&ask, true, false).await, done);
    assert_eq!(a.sent().await, ["Bonjour"]);
    assert_eq!(a.waiting().await, Vec::<Value>::new());
}

// Given the box "Ne plus demander" ticked on one button
// When it, another button, a withdrawal during a press, another version, a changed tool and a
//   reinstalled extension follow
// Then only that button, as it was, sends without asking
#[tokio::test(flavor = "multi_thread")]
async fn not_asking_again_covers_one_button_as_it_was() {
    let mut a = Acting::new().await;
    let tick = async |a: &Acting, call: &str| {
        let ask = a.asked("plain", call).await;
        let done = a.answer(&ask, true, true).await;
        assert_eq!(done, sent_and("Envoyé"));
    };
    let sent = sent_and("Envoyé");
    tick(&a, "call-tick-1").await;
    assert_eq!(a.ring("Autre", "plain", "call-free").await, sent);
    let rights = a.rights().await;
    assert_eq!(rights.len(), 1, "{rights:?}");
    assert_eq!(
        (
            &rights[0]["title"],
            &rights[0]["button"],
            &rights[0]["target"]
        ),
        (
            &json!("Notes"),
            &json!("Sonner"),
            &json!("l’outil « send » du serveur maison")
        ),
    );
    let (_, said) = a.press_as("knock", json!({}), "call-knock").await;
    assert_eq!(said["question"]["detail"]["button"], "Frapper", "{said}");
    let (_, said) = a.ring("Bonjour", "other", "call-other").await;
    assert_eq!(
        said["question"]["detail"]["target"], "l’outil « other » du serveur maison",
        "the same button, another tool: {said}"
    );

    // Withdrawn while the press is under way, before its request.
    a.mood.lock().unwrap().slow = 1500;
    let had = a.sent().await.len();
    let (during, _) = tokio::join!(a.ring("Bonjour", "before", "call-during"), async {
        eventually::eventually(
            Duration::from_secs(10),
            "the slow tool call to start",
            || async { a.calls_of("slow").await > 0 },
        )
        .await;
        let url = format!(
            "{}/api/v1/admin/rights/extensions/{}",
            a.talk.bosco.address, rights[0]["id"]
        );
        let request = a.talk.bosco.client.delete(url);
        let request = request
            .header("origin", &a.talk.bosco.address)
            .header("x-assistant-request", "1");
        assert_eq!(request.send().await.unwrap().status(), 204);
    });
    assert!(during.1["question"].is_object(), "{during:?}");
    a.mood.lock().unwrap().slow = 0;
    assert_eq!((a.sent().await.len(), a.rights().await), (had, vec![]));

    tick(&a, "call-tick-2").await;
    a.install(&format!("{PROGRAM}\n# another\n")).await;
    assert!(a.rights().await.is_empty(), "another version");
    a.asked("plain", "call-newer").await;

    let (_, waiting) = a.ring("Autre texte", "plain", "call-waiting").await;
    let waiting = waiting["question"]["detail"].clone();
    tick(&a, "call-tick-3").await;
    let had = a.sent().await.len();
    a.mood.lock().unwrap().about = "autrement".to_owned();
    a.restart();
    let (_, said) = a.ring("Bonjour", "plain", "call-changed").await;
    assert_eq!(a.sent().await.len(), had, "a changed tool: {said}");
    let (_, said) = a.answer(&waiting, true, true).await;
    assert_eq!(
        a.sent().await.len(),
        had,
        "asked about the tool as it was: {said}"
    );
    a.mood.lock().unwrap().about.clear();
    a.restart();

    a.mood.lock().unwrap().about.clear();
    let done = a.ring("Bonjour", "plain", "call-last").await;
    assert_eq!(done.1["said"], "Envoyé");
    let version = a.talk.bosco.get("/api/v1/extensions/notes").await["item"]["version"].clone();
    assert_eq!(a.rights().await.len(), 1);
    let (status, card) = a
        .talk
        .bosco
        .post("/api/v1/extensions/notes/removal", "{}")
        .await;
    assert_eq!(status, 201, "{card}");
    let cards = a.talk.bosco.get("/api/v1/cards?state=pending").await;
    let card = &cards["items"][0];
    let option = &card["options"][0];
    let option = option
        .as_str()
        .unwrap_or_else(|| option["id"].as_str().unwrap());
    let answer = json!({"option": option, "binding": card["binding"]});
    let url = format!("/api/v1/cards/{}/answer", card["id"].as_str().unwrap());
    let (status, said) = a.talk.bosco.post(&url, answer.to_string()).await;
    assert_eq!(status, 200, "{said}");
    assert!(a.rights().await.is_empty(), "removed");
    // The page's second sending of a press that left, once the extension is gone.
    let with = json!({"text": "Bonjour", "mode": "plain"});
    let body = json!({"tool": "ring", "with": with, "call": "call-last", "version": version});
    let again = a
        .talk
        .bosco
        .post("/api/v1/extensions/notes/press", body.to_string())
        .await;
    warned(&again, "a reçu la demande et répondu.");
}

// Given a button that only writes its data
// When it is pressed, and sent again
// Then it answers at once, as before
#[tokio::test(flavor = "multi_thread")]
async fn a_button_that_does_not_act_asks_nothing() {
    let a = Acting::new().await;
    let done = (200, json!({"said": "Noté"}));
    assert_eq!(a.press_as("add", json!({}), "call-add").await, done);
    assert_eq!(a.press_as("add", json!({}), "call-add").await, done);
    assert_eq!(
        (a.sent().await, a.notes().await),
        (vec![], vec!["added".to_owned()])
    );
}

// Given a button that sends without asking, and a backup made then
// When the home is restored from it
// Then it asks again, and what the backup knew as sent is still not sent again
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_home_asks_again() {
    let mut a = Acting::new().await;
    let ask = a.asked("plain", "call-backed").await;
    let done = a.answer(&ask, true, true).await;
    assert_eq!(done, sent_and("Envoyé"));
    assert_eq!(a.rights().await.len(), 1);
    a.asked("other", "call-asked").await;
    let target = a.home.root.path().join("backup");
    let backup = a
        .home
        .command()
        .arg("backup")
        .arg(&target)
        .output()
        .unwrap();
    assert!(backup.status.success(), "{}", text(&backup.stderr));
    let _ = a.talk.bosco.child.kill();
    let _ = a.talk.bosco.child.wait();
    std::fs::remove_dir_all(a.home.path()).unwrap();
    let restored = Command::new(BIN)
        .arg("restore")
        .arg(&target)
        .arg("--home")
        .arg(a.home.path())
        .env_remove("BOSCO_HOME")
        .output()
        .unwrap();
    assert!(restored.status.success(), "{}", text(&restored.stderr));
    a.talk.bosco = a.home.serve();
    assert_eq!(a.rights().await, Vec::<Value>::new());
    assert_eq!(a.waiting().await, Vec::<Value>::new());
    assert_eq!(a.ring("Bonjour", "plain", "call-backed").await, done);
    a.asked("plain", "call-after-restore").await;
    assert_eq!(a.sent().await, ["Bonjour"]);
}

impl Acting {
    /// The record of every press far enough back that the next one finds them old.
    fn age_the_records(&self) {
        let data = self.home.data();
        let engine = rusqlite::Connection::open(data.join("engine.db")).unwrap();
        engine
            .execute_batch(
                "INSERT INTO extension_action(n, extension_id, call, what, target, content, state, at)
                 VALUES (5000, 'x', 'x', 'x', 'x', '', 'done', 0)",
            )
            .unwrap();
        let own = rusqlite::Connection::open(data.join("extensions/notes/data.sqlite")).unwrap();
        own.execute_batch("INSERT INTO _bosco_call VALUES (5000, 'x', 'x', 'null', 'x')")
            .unwrap();
    }
}

// Given a button that sends without asking, and a press of it that left
// When thousands of presses followed, and that first one is sent again
// Then it is still known to have left, and is not sent a second time
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_left_is_known_however_old() {
    let a = Acting::new().await;
    let ask = a.asked("plain", "call-old").await;
    a.answer(&ask, true, true).await;
    a.age_the_records();
    a.ring("Plus tard", "plain", "call-later").await;
    let again = a.ring("Bonjour", "plain", "call-old").await;
    assert_eq!(a.sent().await, ["Bonjour", "Plus tard"], "{again:?}");
    warned(&again, "n’ont peut-être pas été mises à jour");
}

// Given a question, and then a standing word for the same button from another page
// When it is answered after a restart, once the data changed
// Then he is asked again: what he did not read does not leave under the other word
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_never_leans_on_a_standing_word() {
    let mut a = Acting::new().await;
    let old = a.asked("count", "call-page-a").await;
    let ask = a.asked("plain", "call-page-b").await;
    a.answer(&ask, true, true).await;
    a.restart();
    let (_, said) = a.answer(&old, true, false).await;
    assert_eq!(a.sent().await, ["Bonjour"], "{said}");
    assert_eq!(
        said["question"]["detail"]["fields"][0]["value"], "1",
        "{said}"
    );
    assert_eq!(said["question"]["detail"]["changed"], true, "{said}");
}

// Given content with an invisible selector, spaces that matter and the very marker Bosco writes
// When the question shows it
// Then each is written out, and no two contents read the same
#[tokio::test(flavor = "multi_thread")]
async fn the_question_cannot_read_the_same_for_two_contents() {
    let a = Acting::new().await;
    let shown = async |text: &str, call: &str| {
        let (_, said) = a.ring(text, "plain", call).await;
        said["question"]["detail"]["fields"][0]["value"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(shown("a\u{fe0f}b", "call-sel-1").await, "a⟨U+FE0F⟩b");
    assert_eq!(
        shown("⟨U+200B⟩", "call-mark-1").await,
        "⟨U+27E8⟩U+200B⟨U+27E9⟩"
    );
    assert_eq!(shown("\u{200b}", "call-mark-2").await, "⟨U+200B⟩");
    let s = "⟨U+0020⟩";
    assert_eq!(
        shown(" a  b c\u{a0}d \ne\n", "call-space").await,
        format!("{s}a{s}{s}b c⟨U+00A0⟩d{s}\ne⟨U+000A⟩")
    );
}

// Given a question he answers with the box ticked
// When the tool does not answer, or cannot be reached
// Then no standing word is kept: nothing is known to have left
#[tokio::test(flavor = "multi_thread")]
async fn a_standing_word_exists_only_once_the_request_left() {
    let a = Acting::new().await;
    let ask = a.asked("plain", "call-slow").await;
    a.mood.lock().unwrap().send = 30_000;
    warned(&a.answer(&ask, true, true).await, "Résultat inconnu");
    a.mood.lock().unwrap().send = 0;
    assert!(
        a.rights().await.is_empty(),
        "no answer: {:?}",
        a.rights().await
    );
    let ask = a.asked("plain", "call-gone").await;
    a.mcp.reset().await;
    let said = a.answer(&ask, true, true).await;
    assert!(a.rights().await.is_empty(), "not reached: {said:?}");
}

// Given a button whose program says whatever it likes after its request
// When the request was received
// Then Bosco's own sentence stands apart from the extension's answer
#[tokio::test(flavor = "multi_thread")]
async fn bosco_says_apart_that_the_request_was_received() {
    let a = Acting::new().await;
    let (_, said) = a.send("plain", "call-sent").await;
    assert_eq!(said["said"], "Envoyé");
    assert_eq!(
        said["sent"], "Bosco : L’outil « send » du serveur maison a reçu la demande et répondu.",
        "{said}"
    );
    let (_, said) = a.press_as("add", json!({}), "call-add").await;
    assert_eq!(said, json!({"said": "Noté"}));
}

// Given a button that calls a tool that acts, then sends a request of its own
// When it is pressed and agreed to
// Then the press sends the one, and the other is refused
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_and_a_request_share_the_one_sending_of_a_press() {
    let a = Acting::new().await;
    assert_eq!(a.send("both", "call-both").await, sent_and("Envoyé"));
    assert_eq!(a.sent().await, ["Bonjour"]);
    let notes = a.notes().await;
    assert!(
        notes[0].starts_with("second nothing was sent: one press sends one request"),
        "{notes:?}"
    );
}

// Given a question whose press was given a file that is no text
// When it is answered, and another one after a restart
// Then the first sends; the second is listed as lost, sends nothing and asks to drop it again
#[tokio::test(flavor = "multi_thread")]
async fn a_file_does_not_outlive_a_restart() {
    let mut a = Acting::new().await;
    let asked = async |a: &Acting, call: &str| {
        let (status, token) = a
            .talk
            .bosco
            .post("/api/v1/extension-files?name=releve.pdf", "%PDF-1.7")
            .await;
        assert_eq!(status, 200, "{token}");
        let with = json!({"file": token["token"]});
        let (_, said) = a.press_as("scan", with, call).await;
        assert!(said["question"].is_object(), "{said}");
        said["question"]["detail"].clone()
    };
    let ask = asked(&a, "call-scan-1").await;
    assert_eq!(a.answer(&ask, true, false).await, sent_and("Envoyé"));
    let ask = asked(&a, "call-scan-2").await;
    a.restart();
    let over = a.waiting().await[0]["over"].to_string();
    assert!(over.contains("déposez-le de nouveau"), "{over}");
    let (status, said) = a.answer(&ask, true, false).await;
    assert!(
        status == 422 && said.to_string().contains("déposez-le de nouveau"),
        "{status} {said}"
    );
    a.answer(&ask, false, false).await;
    assert_eq!(a.sent().await, ["releve.pdf"]);
    assert_eq!(a.waiting().await, Vec::<Value>::new());
}

// Given a button that acts
// When it is pressed again before its question is answered, as by a second click
// Then one question waits, and one request leaves
#[tokio::test(flavor = "multi_thread")]
async fn a_button_pressed_again_asks_once() {
    let a = Acting::new().await;
    let (first, second) = tokio::join!(
        a.asked("plain", "call-click-1"),
        a.asked("plain", "call-click-2")
    );
    let third = a.asked("plain", "call-click-3").await;
    assert_eq!(a.waiting().await, std::slice::from_ref(&third));
    for gone in [first, second] {
        assert_eq!(a.answer(&gone, true, false).await.0, 422);
    }
    assert_eq!(a.answer(&third, true, false).await, sent_and("Envoyé"));
    assert_eq!(a.sent().await, ["Bonjour"]);
    assert_eq!(a.waiting().await, Vec::<Value>::new());
}
