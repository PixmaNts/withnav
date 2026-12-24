//! A request of an extension's own, `send`: only what `[reach] act` declares leaves, only by a
//! press, after the owner read it, once. The server counts what reaches it.

use serde_json::{Value, json};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const TOML: &str = r#"
id = "notes"
title = "Notes"
api = 1
[reach]
fetch = ["{BASE}"]
act = ["POST {BASE}/items/*/close", "PUT {BASE}/echo", "POST {BASE}/moved", "POST {BASE}/gone", "POST {BASE}/huge", "POST {BASE}/accepted", "POST {BASE}/echoes", "POST {BASE}/leak", "POST {DEAD}/never", "POST {MUTE}/quiet"]
[reach.headers."{BASE}"]
X-Key = "Bearer {secret:meteo}"
[views.page]
place = "bar"
[views.peek]
input = { url = "string" }
[tools.ring]
label = "Sonner"
description = "Envoie."
input = { url = "string", method = "string", kind = "string" }
labels = { url = "Adresse", method = "Méthode", kind = "Façon" }
[meetings.digest]
title = "Veille"
at = "07:30"
before = "gather"
after = "publish"
[tools.load]
label = "Importer"
description = "Lit un fichier et l’envoie."
input = { file = "file", url = "string" }
labels = { file = "Fichier", url = "Adresse" }
"#;

const PROGRAM: &str = r#"
def note(text):
    sql("INSERT INTO note(text) VALUES (?)", text)

def page():
    rows = sql("SELECT text FROM note ORDER BY id")
    return {"title": "Notes", "summary": str(len(rows)),
            "blocks": [{"type": "list", "items": [{"title": r["text"]} for r in rows]}]}

def peek(url):
    try:
        send(url, "PUT")
        said = "sent"
    except PermissionError as e:
        said = str(e)
    return {"title": "Vue", "summary": said, "blocks": []}

def gather():
    try:
        send("{BASE}/echo", "PUT")
    except PermissionError as e:
        return str(e)

def publish(seen, answer, trouble):
    for said in seen:
        note(said)

def go(url, method, kind):
    if kind == "read":
        try:
            return fetch(url)
        except PermissionError as e:
            return str(e)
    if kind == "form":
        return send(url, method, form={"text": "é & b", "n": 2})
    if kind == "none":
        return send(url, method)
    if kind == "big":
        return send(url, method, json="x" * 1100000)
    if kind == "count":
        return send(url, method, json={"n": len(sql("SELECT text FROM note"))})
    if kind == "twice":
        first = send(url, method)
        return send(url, method)
    return send(url, method, json={"text": "Bonjour\u202e", "n": 1})

def ring(url, method, kind):
    if kind == "unshowable":
        go(url, method, "none")
        return {"nonsense": 1}
    try:
        answer = go(url, method, kind)
    except (OSError, PermissionError, ValueError, TypeError) as e:
        note(str(e))
        return str(e)
    note("sent")
    return str(answer)

def load(file, url):
    try:
        send(url, "PUT", json=file["text"])
    except PermissionError as e:
        return str(e)
    return "Envoyé"
"#;

/// An address nothing listens on, and one that reads a request and closes without a word.
async fn mute() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::Ordering;
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let heard = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = std::sync::Arc::clone(&heard);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await;
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    (address, heard)
}

struct Sending {
    home: Home,
    talk: Talk,
    server: MockServer,
    base: String,
    dead: String,
    mute: String,
    heard: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Sending {
    async fn new() -> Self {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(|request: &wiremock::Request| match request.url.path() {
                "/accepted" => ResponseTemplate::new(202).set_body_json(json!({"queued": true})),
                // A server that says back what it was shown, plainly and encoded.
                "/echoes" => {
                    let key = request.headers["x-key"].to_str().unwrap();
                    let secret = key.trim_start_matches("Bearer ");
                    use base64::Engine as _;
                    let coded = base64::engine::general_purpose::STANDARD.encode(secret);
                    let spelled: String = secret
                        .chars()
                        .map(|c| format!("\\u{:04x}", u32::from(c)))
                        .collect();
                    ResponseTemplate::new(200).set_body_raw(
                        format!(
                            r#"{{"key": "{key}", "coded": "{coded}", "spelled": "{spelled}"}}"#
                        ),
                        "application/json",
                    )
                }
                "/leak" => {
                    let key = request.headers["x-key"].to_str().unwrap();
                    let to = format!(
                        "http://elsewhere.invalid/?k={}",
                        key.replace(' ', "%20").replace('-', "%2D")
                    );
                    ResponseTemplate::new(302).insert_header("location", to.as_str())
                }
                "/moved" => ResponseTemplate::new(302).insert_header("location", "/elsewhere"),
                "/huge" => ResponseTemplate::new(200).set_body_bytes(vec![b'x'; (5 << 20) + 1]),
                "/gone" => ResponseTemplate::new(404).set_body_string("no"),
                _ => ResponseTemplate::new(200).set_body_json(json!({"ok": true})),
            })
            .mount(&server)
            .await;
        let base = server.uri();
        let dead = {
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", free.local_addr().unwrap())
        };
        let (mute, heard) = mute().await;
        let mcp = support::mcp_server().await;
        let (home, talk) = talking(&mcp, &[support::SEARCH]).await;
        let (status, said) = talk
            .bosco
            .put(
                "/api/v1/admin/secrets/meteo",
                &json!({"value": "s3cret-value"}),
            )
            .await;
        assert_eq!(status, 204, "{said}");
        let mut sending = Self {
            home,
            talk,
            server,
            base,
            dead,
            mute,
            heard,
        };
        sending.install(PROGRAM).await;
        sending
    }

    fn toml(&self) -> String {
        TOML.replace("{BASE}", &self.base)
            .replace("{DEAD}", &self.dead)
            .replace("{MUTE}", &self.mute)
    }

    async fn install(&mut self, program: &str) {
        let (toml, program) = (self.toml(), program.replace("{BASE}", &self.base));
        self.talk.write(&toml, &program, "page", json!({})).await;
        self.talk.approve().await;
    }

    /// Method, path with query, content type, body and the secret header of what arrived.
    async fn received(&self) -> Vec<(String, String, String, String, String)> {
        let all = self.server.received_requests().await.unwrap_or_default();
        all.iter()
            .map(|r| {
                let header = |name: &str| {
                    r.headers
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned()
                };
                (
                    r.method.to_string(),
                    r.url
                        .as_str()
                        .splitn(4, '/')
                        .nth(3)
                        .map_or_else(|| "/".to_owned(), |path| format!("/{path}")),
                    header("content-type"),
                    String::from_utf8_lossy(&r.body).into_owned(),
                    header("x-key"),
                )
            })
            .collect()
    }

    async fn press(&self, path: &str, method: &str, kind: &str, call: &str, agree: Value) -> Value {
        let url = if path.starts_with("http") || path.starts_with("HTTP") {
            path.to_owned()
        } else {
            format!("{}{path}", self.base)
        };
        let detail = self.talk.bosco.get("/api/v1/extensions/notes").await;
        let mut body = json!({"tool": "ring", "call": call,
            "with": {"url": url, "method": method, "kind": kind},
            "version": detail["item"]["version"]});
        if !agree.is_null() {
            body["agree"] = agree;
        }
        let (status, said) = self
            .talk
            .bosco
            .post("/api/v1/extensions/notes/press", body.to_string())
            .await;
        assert_eq!(status, 200, "{said}");
        said
    }

    async fn asked(&self, path: &str, method: &str, kind: &str, call: &str) -> Value {
        let said = self.press(path, method, kind, call, Value::Null).await;
        assert!(said["ask"].is_object(), "{said}");
        said["ask"].clone()
    }

    async fn send(&self, path: &str, method: &str, kind: &str, call: &str, never: bool) -> Value {
        let ask = self.asked(path, method, kind, call).await;
        let agree = json!({"question": ask["id"], "send": true, "never": never});
        self.press(path, method, kind, call, agree).await
    }

    async fn rights(&self) -> Vec<Value> {
        let rights = self.talk.bosco.get("/api/v1/admin/rights").await;
        rights["extensions"].as_array().cloned().unwrap_or_default()
    }
}

// Given an extension that declares where it may send
// When its program writes addresses that only look like a declared one
// Then each is refused and nothing leaves
#[tokio::test(flavor = "multi_thread")]
async fn only_what_is_declared_leaves() {
    let s = Sending::new().await;
    let base = s.base.clone();
    let host = base.strip_prefix("http://").unwrap();
    let port = host.rsplit_once(':').unwrap().1;
    let tricks = [
        format!("http://user@{host}/echo"),
        format!("http://{host}@evil.example/echo"),
        format!("{base}/items/../echo"),
        format!("{base}/items/%2e%2e/close"),
        format!("{base}/items/..%2Fecho/close"),
        format!("{base}/items/a%2Fb/close"),
        format!("{base}/items/%252e%252e/close"),
        format!("{base}/items/..;/close"),
        format!("{base}/items//close"),
        format!("{base}/items/1/2/close"),
        format!("{base}/items\\1\\close"),
        format!("{base}/echo#x"),
        format!("{base}/echo/"),
        format!("{base}/%65cho"),
        format!("HTTP://{host}/echo"),
        format!("http://127.0.0.1.:{port}/echo"),
        "http://127.0.0.1:1/echo".to_owned(),
        format!("https://{host}/echo"),
        format!("{base}/echo?a=b c"),
    ];
    for (at, url) in tricks.iter().enumerate() {
        // With the method its address is declared for: another would be refused for that alone.
        let method = if url.contains("/items") {
            "POST"
        } else {
            "PUT"
        };
        let said = s
            .press(
                url,
                method,
                "json",
                &format!("call-trick-{at}"),
                Value::Null,
            )
            .await;
        assert!(said["said"].as_str().is_some(), "{url}: {said}");
    }
    for (at, (path, method)) in [
        ("/echo", "POST"),
        ("/echo", "put"),
        ("/echo", "GET"),
        ("/items/1/close", "DELETE"),
    ]
    .into_iter()
    .enumerate()
    {
        let said = s
            .press(
                path,
                method,
                "json",
                &format!("call-method-{at}"),
                Value::Null,
            )
            .await;
        assert!(said["said"].as_str().is_some(), "{method} {path}: {said}");
    }
    assert_eq!(s.received().await, []);
    let ask = s
        .asked(
            "/items/a%20b/close?why=done&x=1",
            "POST",
            "none",
            "call-good",
        )
        .await;
    assert_eq!(
        ask["target"],
        format!("l’adresse POST {base}/items/a%20b/close?why=done&x=1")
    );
}

// Given a button that sends a request of its own
// When it is pressed, read and agreed to, and its press sent again
// Then he reads the method, the address, the whole body and which secret goes, never its value,
//   and exactly that leaves, once
#[tokio::test(flavor = "multi_thread")]
async fn a_request_is_read_before_it_leaves_and_leaves_once() {
    let s = Sending::new().await;
    let ask = s.asked("/items/7/close", "POST", "json", "call-json").await;
    assert_eq!(
        ask["target"],
        format!("l’adresse POST {}/items/7/close", s.base)
    );
    assert_eq!(
        ask["request"]["covers"],
        format!("POST {}/items/*/close", s.base)
    );
    assert_eq!(
        ask["request"]["secrets"],
        json!([{"header": "X-Key", "secret": "meteo", "before": "Bearer", "after": ""}])
    );
    assert!(!ask.to_string().contains("s3cret"), "{ask}");
    let shown = ask["fields"][0]["value"].as_str().unwrap();
    assert!(
        shown.contains("Bonjour⟨U+202E⟩") && shown.contains("\"n\": 1"),
        "{shown}"
    );
    assert_eq!(s.received().await, []);

    let agree = json!({"question": ask["id"], "send": true});
    let done = s
        .press("/items/7/close", "POST", "json", "call-json", agree.clone())
        .await;
    assert_eq!(done["said"], "{'ok': True}", "{done}");
    assert_eq!(
        done["sent"],
        format!(
            "Bosco : la demande a été reçue par l’adresse POST {}/items/7/close, qui a répondu par un succès (200).",
            s.base
        )
    );
    s.press("/items/7/close", "POST", "json", "call-json", agree)
        .await;
    s.press("/items/7/close", "POST", "json", "call-json", Value::Null)
        .await;
    let got = s.received().await;
    assert_eq!(got.len(), 1, "{got:?}");
    let (method, path, kind, body, key) = &got[0];
    assert_eq!(
        (method.as_str(), path.as_str(), kind.as_str()),
        ("POST", "/items/7/close", "application/json")
    );
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({"text": "Bonjour\u{202e}", "n": 1})
    );
    assert_eq!(key, "Bearer s3cret-value");

    let ask = s.asked("/echo", "PUT", "form", "call-form").await;
    let fields: Vec<(&str, &str)> = ask["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap(), f["value"].as_str().unwrap()))
        .collect();
    assert_eq!(fields, [("n", "2"), ("text", "é & b")]);
    let agree = json!({"question": ask["id"], "send": true});
    s.press("/echo", "PUT", "form", "call-form", agree).await;
    let got = s.received().await;
    assert_eq!(
        (got[1].2.as_str(), got[1].3.as_str()),
        ("application/x-www-form-urlencoded", "n=2&text=%C3%A9+%26+b")
    );

    let done = s.send("/echo", "PUT", "twice", "call-twice", false).await;
    assert!(
        done["said"]
            .as_str()
            .unwrap()
            .contains("one press sends one request"),
        "{done}"
    );
    assert_eq!(s.received().await.len(), 3);
}

// Given an address that sends elsewhere, one that answers an error, one that never answers and one
//   nobody listens on
// When each is sent to, then pressed again
// Then no redirect is followed, and what Bosco says of each is true
#[tokio::test(flavor = "multi_thread")]
async fn what_came_of_a_request_is_said_as_it_is() {
    let s = Sending::new().await;
    let done = s.send("/moved", "POST", "none", "call-moved", false).await;
    assert!(
        done["said"].as_str().unwrap().contains("'status': 302")
            && done["said"].as_str().unwrap().contains("/elsewhere"),
        "{done}"
    );
    assert!(
        done["sent"].as_str().unwrap().contains("redirection")
            && done["sent"].as_str().unwrap().contains("ne la suit pas"),
        "{done}"
    );
    let paths: Vec<String> = s.received().await.into_iter().map(|r| r.1).collect();
    assert_eq!(paths, ["/moved"]);

    let failed = s.send("/gone", "POST", "none", "call-gone", false).await;
    assert!(
        failed["warn"]
            .as_str()
            .unwrap()
            .contains("répondu par une erreur"),
        "{failed}"
    );
    assert_eq!(
        s.press("/gone", "POST", "none", "call-gone", Value::Null)
            .await,
        failed
    );
    assert_eq!(s.received().await.len(), 2);

    let huge = s.send("/huge", "POST", "none", "call-huge", false).await;
    assert!(
        huge["said"].as_str().unwrap().contains("plus de 5 Mio") && huge["sent"].is_string(),
        "{huge}"
    );
    let quiet = format!("{}/quiet", s.mute);
    let lost = s.send(&quiet, "POST", "none", "call-quiet", true).await;
    assert!(
        lost["warn"].as_str().unwrap().contains("Résultat inconnu"),
        "{lost}"
    );
    let again = s
        .press(&quiet, "POST", "none", "call-quiet", Value::Null)
        .await;
    assert!(
        again["warn"].as_str().unwrap().contains("Résultat inconnu"),
        "{again}"
    );
    assert_eq!(s.heard.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        s.rights().await,
        Vec::<Value>::new(),
        "no answer, no standing word"
    );

    let never = format!("{}/never", s.dead);
    let done = s.send(&never, "POST", "none", "call-dead", true).await;
    assert!(
        done["said"].as_str().unwrap().contains("nothing was sent"),
        "{done}"
    );
    assert!(
        done.get("sent").is_none() && done.get("warn").is_none(),
        "{done}"
    );
    assert_eq!(s.rights().await, Vec::<Value>::new());
    s.asked(&never, "POST", "none", "call-dead-2").await;
}

// Given a press that was given a file, a body too large, and a rendez-vous of the same program
// When each tries to send
// Then nothing leaves
#[tokio::test(flavor = "multi_thread")]
async fn a_file_or_too_much_never_leaves() {
    let s = Sending::new().await;
    let (status, token) = s
        .talk
        .bosco
        .post("/api/v1/extension-files?name=releve.csv", "a;b\n1;2\n")
        .await;
    assert_eq!(status, 200, "{token}");
    let detail = s.talk.bosco.get("/api/v1/extensions/notes").await;
    let body = json!({"tool": "load", "call": "call-file", "version": detail["item"]["version"],
        "with": {"file": token["token"], "url": format!("{}/echo", s.base)}});
    let (_, said) = s
        .talk
        .bosco
        .post("/api/v1/extensions/notes/press", body.to_string())
        .await;
    assert!(
        said["said"].as_str().unwrap().contains("given a file"),
        "{said}"
    );
    let said = s
        .press("/echo", "PUT", "big", "call-big", Value::Null)
        .await;
    assert!(said["said"].as_str().unwrap().contains("1 MiB"), "{said}");
    let run = json!({"name": "digest", "action": "run"}).to_string();
    let (status, said) = s
        .talk
        .bosco
        .post("/api/v1/extensions/notes/meeting", run)
        .await;
    assert_eq!(status, 204, "{said}");
    let mut published = false;
    for _ in 0..300 {
        let (_, page) = s
            .talk
            .bosco
            .post(
                "/api/v1/extensions/notes/view",
                json!({"view": "page"}).to_string(),
            )
            .await;
        published = page.to_string().contains("n’a pas été envoyée");
        if published {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(published, "the rendez-vous was refused and said so");
    assert_eq!(s.received().await, []);
}

// Given the card of a version that sends, a trial of it and the box ticked on its button
// When the card is read, the draft tried, and other addresses sent to
// Then the card says each address, the trial sends nothing and tells what would have left, and the
//   standing word covers that button, method and declared address alone
#[tokio::test(flavor = "multi_thread")]
async fn the_card_the_trial_and_the_standing_word_name_the_address() {
    let mut s = Sending::new().await;
    let detail = s.talk.bosco.get("/api/v1/extensions/notes").await;
    let abilities: Vec<&str> = detail["abilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["text"].as_str().unwrap())
        .collect();
    let said = format!(
        "Peut envoyer des données à {}/items/*/close (POST), quand un de ses boutons est pressé, et en vous montrant le contenu, sauf si vous cochez « Ne plus demander ». Chaque * désigne n’importe quel élément à cette place. Les paramètres après « ? » sont libres.",
        s.base
    );
    assert!(abilities.contains(&said.as_str()), "{abilities:#?}");
    assert!(
        !abilities
            .iter()
            .any(|a| a.contains("aucun accès à Internet") || a.contains("Ne commande")),
        "{abilities:#?}"
    );

    let program = format!("{PROGRAM}\n# again\n");
    let toml = s.toml();
    s.talk.write(&toml, &program, "page", json!({})).await;
    let url = format!("{}/items/9/close", s.base);
    let tried = s
        .talk
        .call(
            "extension_try",
            json!({"id": "notes", "call": "ring",
        "args": {"url": url, "method": "POST", "kind": "json"}}),
        )
        .await;
    assert!(
        tried.contains("a trial never sends") && tried.contains(&url) && tried.contains("Bonjour"),
        "{tried}"
    );
    assert!(!tried.contains("s3cret"), "{tried}");
    assert_eq!(s.received().await, []);

    let echo = format!("{}/echo", s.base);
    let (_, seen) = s
        .talk
        .bosco
        .post(
            "/api/v1/extensions/notes/view",
            json!({"view": "peek", "with": {"url": echo}}).to_string(),
        )
        .await;
    assert!(
        seen.to_string().contains("n’a pas été envoyée"),
        "a view: {seen}"
    );
    let used = s
        .talk
        .call(
            "extension_use",
            json!({"id": "notes", "call": "ring",
        "args": {"url": echo, "method": "PUT", "kind": "none"}}),
        )
        .await;
    assert!(
        used.contains("n’a pas été envoyée"),
        "a conversation: {used}"
    );
    assert_eq!(s.received().await, []);

    // A test of the draft answers `send` itself.
    let folder = s.home.folder();
    std::fs::write(folder.join("extension.toml"), s.toml()).unwrap();
    std::fs::write(folder.join("main.py"), PROGRAM).unwrap();
    let step = json!({"title": "Envoi", "steps": [{"call": "ring",
        "args": {"url": echo, "method": "PUT", "kind": "none"},
        "send": {format!("PUT {echo}"): {"fait": 1}}, "expect": {"says": "fait"}}]});
    std::fs::write(folder.join("tests/two.json"), step.to_string()).unwrap();
    let checked = s.home.ext("check", &[]);
    assert!(
        checked.status.success(),
        "{}{}",
        text(&checked.stdout),
        text(&checked.stderr)
    );
    assert_eq!(s.received().await, []);

    s.send("/items/1/close", "POST", "none", "call-first", true)
        .await;
    let rights = s.rights().await;
    assert_eq!(
        rights[0]["target"],
        format!("l’adresse POST {}/items/*/close", s.base),
        "{rights:?}"
    );
    let free = s
        .press(
            "/items/2/close",
            "POST",
            "none",
            "call-other-item",
            Value::Null,
        )
        .await;
    assert!(free.get("ask").is_none(), "{free}");
    assert_eq!(s.received().await.len(), 2);
    s.asked("/echo", "PUT", "none", "call-other-address").await;
    s.asked("/moved", "POST", "none", "call-other-path").await;
}

// Given a question about a request that carries a secret
// When the secret is changed before he answers
// Then nothing leaves and he is asked again
#[tokio::test(flavor = "multi_thread")]
async fn an_agreement_does_not_hold_for_another_secret() {
    let s = Sending::new().await;
    let ask = s.asked("/items/7/close", "POST", "none", "call-key").await;
    let (status, said) = s
        .talk
        .bosco
        .put(
            "/api/v1/admin/secrets/meteo",
            &json!({"value": "an0ther-value"}),
        )
        .await;
    assert_eq!(status, 204, "{said}");
    let agree = json!({"question": ask["id"], "send": true});
    let said = s
        .press("/items/7/close", "POST", "none", "call-key", agree)
        .await;
    assert_eq!(s.received().await, [], "{said}");
    assert_eq!(said["ask"]["changed"], true, "{said}");
    assert!(!said.to_string().contains("an0ther"), "{said}");
}

// Given a server that says back the secret it was shown, in its body or where it redirects
// When the program sends to it, or reads it
// Then the program never receives the secret, plain or encoded
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_never_comes_back_to_the_program() {
    let s = Sending::new().await;
    for (at, (path, kind)) in [
        ("/echoes", "none"),
        ("/echoes", "read"),
        ("/leak", "none"),
        ("/leak", "read"),
    ]
    .into_iter()
    .enumerate()
    {
        let call = format!("call-echo-{at}");
        let said = if kind == "read" {
            s.press(path, "POST", kind, &call, Value::Null).await
        } else {
            s.send(path, "POST", kind, &call, false).await
        };
        let text = said.to_string();
        // Plain, percent-encoded and base64.
        for never in ["s3cret", "s3cret%2Dvalue", "czNjcmV0LXZhbHVl", "u0073"] {
            assert!(!text.contains(never), "{path} {kind}: {text}");
        }
        assert!(text.contains("[secret]"), "{path} {kind}: {text}");
    }
}

// Given an address that accepts without doing yet, one that fails and one that redirects
// When the button's answer cannot be shown, or the address answered an error
// Then Bosco names the address, claims no more than it was told, and keeps what is true
#[tokio::test(flavor = "multi_thread")]
async fn what_bosco_says_of_an_address_claims_no_more_than_it_answered() {
    let s = Sending::new().await;
    let base = s.base.clone();
    let done = s.send("/accepted", "POST", "none", "call-202", false).await;
    assert_eq!(
        done["sent"],
        format!(
            "Bosco : la demande a été reçue par l’adresse POST {base}/accepted, qui a répondu par un succès (202)."
        ),
    );
    let shown = s
        .send("/accepted", "POST", "unshowable", "call-shown", false)
        .await;
    assert_eq!(
        shown["warn"],
        format!(
            "L’adresse POST {base}/accepted a reçu la demande et répondu par un succès (202). La réponse du bouton ne peut pas être affichée."
        ),
    );
    let moved = s
        .send("/moved", "POST", "unshowable", "call-moved-shown", false)
        .await;
    let warn = moved["warn"].as_str().unwrap();
    assert!(
        warn.contains("redirection")
            && !warn.contains("C’est fait")
            && warn.contains("ne peut pas être affichée"),
        "{warn}"
    );
    let failed = s.send("/gone", "POST", "none", "call-404", false).await;
    let warn = failed["warn"].as_str().unwrap();
    assert!(
        warn.starts_with(&format!("L’adresse POST {base}/gone a reçu la demande")),
        "{warn}"
    );
}
