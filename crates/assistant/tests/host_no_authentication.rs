//! A host whose owner turned authentication off in its file or for one run: who it lets in, the
//! names it answers to, what it says about it, and what comes back once it is on again. Through the
//! real program and its sockets, as a browser, a script or a hostile website reaches it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use assistant::web::{Class, ROUTES};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_assistant");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const OFF: &str = "off-anyone-can-take-control";
const FLAG: &str = "--dangerously-disable-authentication";
/// A website whose name was made to lead to this machine.
const HOSTILE: &str = "rebound.example";
const PASSWORD: &str = "four marker words here";

struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("home/config")).unwrap();
        Self { root }
    }

    /// A home whose file holds `authentication`.
    fn with(authentication: Value) -> Self {
        let home = Self::new();
        home.write(&json!({ "authentication": authentication }));
        home
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn file(&self) -> PathBuf {
        self.path().join("config/assistant.json")
    }

    fn write(&self, settings: &Value) {
        std::fs::write(self.file(), settings.to_string()).unwrap();
    }

    fn settings(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.file()).unwrap()).unwrap()
    }

    fn command(&self, home: &Path) -> Command {
        let mut command = Command::new(BIN);
        command
            .arg("--home")
            .arg(home)
            .env_remove("ASSISTANT_HOME")
            .env_remove("ASSISTANT_LOG")
            .env_remove(assistant::vault::KEY_FILE_ENV)
            .env_remove(assistant::vault::CREDENTIALS_ENV)
            // Keep key resolution away from the user's real configuration directory.
            .env("XDG_CONFIG_HOME", self.root.path().join("xdg-config"))
            .env("ASSISTANT_TOKEN", TOKEN)
            .env("ASSISTANT_TEST_MODEL_KEY", "test-key");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(&self.path()).args(args).output().unwrap()
    }

    /// What `serve` says when it refuses to start.
    fn refused_start(&self) -> String {
        let mut child = self
            .command(&self.path())
            .args(["serve", "--listen", "127.0.0.1:0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        for line in BufReader::new(child.stderr.take().unwrap()).lines() {
            let line = line.unwrap();
            if line.starts_with("assistant listening") {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("the server started: {said}");
            }
            said += &line;
        }
        assert!(!child.wait().unwrap().success());
        said
    }

    fn serve(&self) -> Server {
        self.serve_with("127.0.0.1:0", &[])
    }

    fn serve_with(&self, listen: &str, args: &[&str]) -> Server {
        let mut child = self
            .command(&self.path())
            .args(["serve", "--listen", listen])
            .args(args)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let mut said = String::new();
        let address: SocketAddr = loop {
            let Some(line) = lines.next() else {
                child.wait().unwrap();
                panic!("the server did not start: {said}");
            };
            let line = line.unwrap();
            said.push_str(&line);
            said.push('\n');
            if let Some(address) = line.strip_prefix("assistant listening on http://") {
                break address.parse().unwrap();
            }
        };
        // Keep reading: the server's next message on a closed pipe would panic and stop it.
        std::thread::spawn(move || lines.for_each(drop));
        Server {
            child,
            port: address.port(),
            said,
        }
    }
}

struct Server {
    child: Child,
    port: u16,
    /// Everything written before the server said where it listens.
    said: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.head))
    }

    fn code(&self) -> (u16, String) {
        let code = self.json()["code"].as_str().unwrap().to_owned();
        (self.status, code)
    }
}

impl Server {
    /// The address this machine reaches the server at.
    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn origin(&self) -> String {
        format!("http://{}", self.host())
    }

    /// One request written as it is, `hosts` being its `Host` headers. An event stream is read up to
    /// its first event and dropped.
    fn send(
        &self,
        hosts: &[&str],
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Answer {
        let mut socket = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut request = format!("{method} {path} HTTP/1.1\r\nconnection: close\r\n");
        for host in hosts {
            request += &format!("host: {host}\r\n");
        }
        for (name, value) in headers {
            request += &format!("{name}: {value}\r\n");
        }
        request += &format!("content-length: {}\r\n\r\n", body.len());
        socket.write_all(request.as_bytes()).unwrap();
        socket.write_all(body).unwrap();
        let mut reader = BufReader::new(socket);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut head).unwrap(), 0, "{head}");
        }
        head.make_ascii_lowercase();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let mut body = Vec::new();
        if head.contains("text/event-stream") {
            while !String::from_utf8_lossy(&body).contains("data:") {
                assert_ne!(reader.read_until(b'\n', &mut body).unwrap(), 0);
            }
        } else {
            reader.read_to_end(&mut body).unwrap();
        }
        Answer { status, head, body }
    }

    fn get(&self, path: &str) -> Answer {
        self.send(&[&self.host()], "GET", path, &[], b"")
    }

    fn get_as(&self, path: &str, header: (&str, &str)) -> Answer {
        self.send(&[&self.host()], "GET", path, &[header], b"")
    }

    /// A change as the page sends it, without any credential.
    fn change(&self, method: &str, path: &str, body: &Value) -> Answer {
        self.change_as("", method, path, body)
    }

    fn change_as(&self, cookie: &str, method: &str, path: &str, body: &Value) -> Answer {
        let headers = [
            ("origin", self.origin()),
            ("cookie", cookie.to_owned()),
            ("content-type", "application/json".to_owned()),
        ];
        let mut headers: Vec<_> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        headers.push(("x-assistant-request", "1"));
        let body = body.to_string();
        self.send(&[&self.host()], method, path, &headers, body.as_bytes())
    }

    fn exchange(&self, code: &str) -> Answer {
        self.change("POST", "/api/v1/pair/exchange", &json!({ "code": code }))
    }
}

fn cookie_of(answer: &Answer) -> String {
    assert_eq!(answer.status, 204, "{}", answer.head);
    let line = answer.head.split("set-cookie: ").nth(1).unwrap();
    line.split(';').next().unwrap().to_owned()
}

fn code_of(home: &Home) -> String {
    let printed = String::from_utf8(home.run(&["pair"]).stdout).unwrap();
    let code = printed.split("#pair=").nth(1).unwrap();
    code.lines().next().unwrap().to_owned()
}

fn refused_host() -> (u16, String) {
    (403, "host".to_owned())
}

fn conflict() -> (u16, String) {
    (409, "authentication_off".to_owned())
}

// Given authentication turned off in the file
// When a browser that never signed in opens the page, reads and creates a task
// Then it is let in at once, and told why
#[test]
fn anyone_who_reaches_the_address_is_the_owner() {
    let home = Home::with(json!(OFF));
    let server = home.serve();
    assert_eq!(server.get("/").status, 200);
    let session = server.get("/api/v1/session");
    assert_eq!(
        (session.status, session.json()),
        (
            200,
            json!({"via": "no_authentication", "timezone": "Europe/Paris"})
        )
    );
    // Also a browser that kept the cookie of a session.
    let kept = server.get_as("/api/v1/session", ("cookie", "assistant_session=old"));
    assert_eq!(kept.json()["via"], "no_authentication");
    let task = json!({"title": "marker", "category": "maison"});
    assert_eq!(server.change("POST", "/api/v1/tasks", &task).status, 201);
    let listed = server.get("/api/v1/tasks").json();
    assert_eq!(listed["items"][0]["title"], "marker");
    // There is no signing in to offer.
    assert_eq!(server.get("/api/v1/sign-in").json(), json!({"ways": []}));
}

// Given authentication off
// When a change comes without the page's header, or from another website, or from no origin
// Then it is refused as before, and nothing is written; the bearer stays read-only
#[test]
fn the_checks_of_a_change_and_the_bearers_limits_stay() {
    let home = Home::with(json!(OFF));
    let server = home.serve();
    let (host, origin) = (server.host(), server.origin());
    let task = json!({"title": "marker", "category": "maison"}).to_string();
    let create = |headers: &[(&str, &str)]| {
        server
            .send(&[&host], "POST", "/api/v1/tasks", headers, task.as_bytes())
            .code()
    };
    let header = ("x-assistant-request", "1");
    let forbidden = |code: &str| (403, code.to_owned());
    assert_eq!(create(&[("origin", &origin)]), forbidden("csrf"));
    assert_eq!(
        create(&[header, ("origin", "http://rebound.example")]),
        forbidden("origin")
    );
    assert_eq!(create(&[header]), forbidden("origin"));
    let bearer = format!("Bearer {TOKEN}");
    let bearer = ("authorization", bearer.as_str());
    assert_eq!(
        create(&[header, ("origin", &origin), bearer]),
        forbidden("owner_only")
    );
    assert_eq!(server.get("/api/v1/tasks").json()["items"], json!([]));
    assert_eq!(
        server.get_as("/api/v1/session", bearer).json(),
        json!({"via": "bearer"})
    );
    let wrong = server.get_as("/api/v1/session", ("authorization", "Bearer wrong"));
    assert_eq!(wrong.code(), (401, "unauthenticated".to_owned()));
    // The webhook asks for its own token, which nothing replaces.
    let source = json!({"workflow": "wake", "replace": false});
    let made = server.change("POST", "/api/v1/sources/webhook", &source);
    assert_eq!(made.status, 201);
    let event = server.change("POST", "/api/v1/events", &json!({}));
    assert_eq!(event.code(), (401, "unauthenticated".to_owned()));
}

/// A home whose Coordinator has a model, so that a conversation can be opened.
fn with_model(home: &Home) {
    let config = home.path().join("config");
    let models = json!({
        "providers": {"mock": {"base_url": "http://127.0.0.1:9/v1", "api_key_env": "ASSISTANT_TEST_MODEL_KEY", "headers": {}}},
        "models": {"mock/mock-model": {"provider": "mock", "model": "mock-model", "reasoning_history": "preserve", "context_window": 128000, "supports_tools": true}}
    });
    let assigned = json!({"default_agent": "assistant", "agents": {"assistant": {"model": "mock/mock-model"}}});
    std::fs::write(config.join("models.json"), models.to_string()).unwrap();
    std::fs::write(config.join("config.json"), assigned.to_string()).unwrap();
}

// Given authentication off, a conversation and an image in it
// When a website whose name leads to this machine reads the page, the tasks, the image or the
//   conversation's stream, or asks for a change
// Then it gets nothing but a refusal, while the same requests at the service's own address work
#[test]
fn a_website_whose_name_leads_here_reads_nothing() {
    let home = Home::with(json!(OFF));
    with_model(&home);
    let server = home.serve();
    let all = "/api/v1/personas/coordinator/conversations";
    let made = server.change("POST", all, &json!({}));
    assert!(made.status < 300, "{}", made.json());
    let id = made.json()["session_id"].as_str().unwrap().to_owned();
    let image = withnav_harness::session::attachments::fixtures::png(4, 3);
    let origin = server.origin();
    let stored = server.send(
        &[&server.host()],
        "POST",
        &format!("{all}/{id}/attachments"),
        &[("origin", &origin), ("x-assistant-request", "1")],
        &image,
    );
    let stored = stored.json();
    let attachment = stored["attachment_id"].as_str().unwrap();

    let download = format!("{all}/{id}/attachments/{attachment}");
    let stream = format!("{all}/{id}/events");
    let rebound = format!("{HOSTILE}:{}", server.port);
    for path in ["/", "/api/v1/tasks", &download, &stream] {
        let read = server.get(path);
        assert_eq!(read.status, 200, "{path}");
        let refused = server.send(&[&rebound], "GET", path, &[], b"");
        assert_eq!(refused.code(), refused_host(), "{path}");
        assert!(!refused.head.contains("text/event-stream"));
        assert!(!refused.head.contains("access-control"));
    }
    assert_eq!(server.get(&download).body, image);
    assert!(server.get(&stream).head.contains("text/event-stream"));
    let headers = [
        ("origin", format!("http://{rebound}")),
        ("x-assistant-request", "1".to_owned()),
    ];
    let headers: Vec<_> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let task = json!({"title": "marker", "category": "maison"}).to_string();
    let changed = server.send(
        &[&rebound],
        "POST",
        "/api/v1/tasks",
        &headers,
        task.as_bytes(),
    );
    assert_eq!(changed.code(), refused_host());
    assert_eq!(server.get("/api/v1/tasks").json()["items"], json!([]));
}

// Given authentication off
// When any route, or a path that does not exist, is asked for under another name, none or two
// Then every one is refused
#[test]
fn every_route_answers_only_to_its_own_names() {
    let home = Home::with(json!(OFF));
    let server = home.serve();
    let rebound = format!("{HOSTILE}:{}", server.port);
    for route in ROUTES {
        let refused = server.send(&[&rebound], route.method, route.path, &[], b"");
        assert_eq!(refused.code(), refused_host(), "{route:?}");
    }
    let (own, port) = (server.host(), server.port);
    let elsewhere = format!("127.0.0.1:{}", port ^ 1);
    let suffixed = format!("127.0.0.1.{HOSTILE}:{port}");
    let user = format!("{HOSTILE}@127.0.0.1:{port}");
    let refused: [&[&str]; 9] = [
        &[],
        &[""],
        &[&own, &rebound],
        &["127.0.0.1"],
        &[&elsewhere],
        &[&suffixed],
        &[&user],
        &["localhost"],
        &[HOSTILE],
    ];
    for hosts in refused {
        let answer = server.send(hosts, "GET", "/api/v1/health", &[], b"");
        assert!(matches!(answer.status, 400 | 403), "{hosts:?}");
    }
    let unknown = server.send(&[&rebound], "GET", "/nothing", &[], b"");
    assert_eq!(unknown.code(), refused_host());
    // The target of a request can name another site than its header does.
    let target = format!("http://{rebound}/api/v1/health");
    let absolute = server.send(&[&own], "GET", &target, &[], b"");
    assert_eq!(absolute.code(), refused_host());
    for name in [
        own,
        format!("localhost:{port}"),
        format!("LocalHost:{port}"),
    ] {
        let served = server.send(&[&name], "GET", "/api/v1/health", &[], b"");
        assert_eq!(served.status, 200, "{name}");
    }
}

// Given authentication off behind a public address
// When requests name it, with or without its usual port, or the address listened on
// Then they are served, and another name is not
#[test]
fn the_public_address_is_served_beside_the_one_listened_on() {
    let home = Home::with(json!(OFF));
    let public = ["--public-origin", "https://Assistant.example/"];
    let server = home.serve_with("127.0.0.1:0", &public);
    let read = |host: &str| server.send(&[host], "GET", "/api/v1/tasks", &[], b"");
    let own = server.host();
    for host in ["assistant.example", "assistant.example:443", &own] {
        assert_eq!(read(host).status, 200, "{host}");
    }
    for host in ["assistant.example:80", "other.example", HOSTILE] {
        assert_eq!(read(host).code(), refused_host(), "{host}");
    }
}

// Given authentication off on every interface
// When the update's health check asks at the loopback address, as it does after an install
// Then it is answered, or a good release would be taken for a broken one
#[test]
fn a_host_on_every_interface_still_answers_its_own_health_check() {
    let home = Home::with(json!(OFF));
    let server = home.serve_with("0.0.0.0:0", &[]);
    assert_eq!(server.get("/api/v1/health").status, 200);
    let rebound = format!("{HOSTILE}:{}", server.port);
    let refused = server.send(&[&rebound], "GET", "/api/v1/health", &[], b"");
    assert_eq!(refused.code(), refused_host());
}

/// The block between its two lines of stars.
fn warning(said: &str) -> String {
    let rule = "*".repeat(80);
    let block = said.split(&format!("{rule}\n")).nth(1);
    block.unwrap_or_else(|| panic!("no warning: {said}")).into()
}

// Given authentication off
// When the server starts, twice, on this machine alone
// Then each start says what is open, at which address, and how to turn it back on
#[test]
fn every_start_warns_on_several_lines() {
    let home = Home::with(json!(OFF));
    for _ in 0..2 {
        let server = home.serve();
        assert_eq!(
            warning(&server.said),
            format!(
                "WARNING: AUTHENTICATION IS OFF\n\
                 Whoever can reach http://127.0.0.1:{} controls this assistant, its tools, its files and its secrets.\n\
                 No link and no password is asked for.\n\
                 To turn it back on, remove \"authentication\" from {}, drop {FLAG} if you pass it, and start again.\n",
                server.port,
                home.file().display()
            )
        );
        // The log has it too, beside the other warnings.
        let logged = server.said.lines().find(|line| line.contains(" WARN "));
        assert!(logged.unwrap().contains("authentication is off"));
        // A link is of no use.
        assert!(!server.said.contains("pair a browser"));
    }
}

// Given authentication off at an address that is neither this machine nor a private network
// When the server starts
// Then the warning names the public address and says that the whole Internet may reach it
#[test]
fn a_start_at_an_address_that_may_be_public_warns_louder() {
    let home = Home::with(json!(OFF));
    let public = ["--public-origin", "https://assistant.example"];
    let louder = "DANGER: AUTHENTICATION IS OFF AT AN ADDRESS THAT MAY BE PUBLIC\n";
    let internet = "This address is neither this machine nor a private network: the whole Internet may reach it.\n\
         Stop now, unless something in front of it already asks for a login.\n";
    let server = home.serve_with("127.0.0.1:0", &public);
    let said = warning(&server.said);
    assert!(said.starts_with(louder), "{said}");
    let named = format!(
        "Whoever can reach https://assistant.example (or http://127.0.0.1:{}) controls",
        server.port
    );
    assert!(said.contains(&named), "{said}");
    assert!(said.contains(internet), "{said}");
    drop(server);
    let said = warning(&home.serve_with("0.0.0.0:0", &[]).said);
    assert!(
        said.starts_with(louder) && said.contains(internet),
        "{said}"
    );
}

// Given a home with a connected browser, a password and an unused link
// When one run turns authentication off with the flag, and someone tries to change any of them
// Then every try is refused and nothing moved; the next run without the flag asks again, and the
//   browser, the password and the link all work
#[test]
fn the_flag_lasts_one_run_and_keeps_every_way_in() {
    let home = Home::new();
    let server = home.serve();
    assert_eq!(server.get("/api/v1/tasks").status, 401);
    let browser = cookie_of(&server.exchange(&code_of(&home)));
    let account = json!({"email": "owner@example.org", "password": PASSWORD});
    let password = "/api/v1/admin/sign-in/password";
    assert_eq!(
        server.change_as(&browser, "PUT", password, &account).status,
        200
    );
    let link = code_of(&home);
    drop(server);

    let server = home.serve_with("127.0.0.1:0", &[FLAG]);
    warning(&server.said);
    assert_eq!(server.get("/api/v1/tasks").status, 200);
    for (method, path, body) in [
        ("POST", "/api/v1/logout", json!({})),
        ("GET", "/api/v1/admin/devices", json!({})),
        ("POST", "/api/v1/admin/devices/links", json!({})),
        ("POST", "/api/v1/admin/devices/disconnect-others", json!({})),
        ("DELETE", "/api/v1/admin/devices/some", json!({})),
        ("DELETE", "/api/v1/admin/devices/links/some", json!({})),
        ("GET", "/api/v1/admin/sign-in", json!({})),
        ("PUT", password, account.clone()),
        ("POST", "/api/v1/admin/sign-in/password/off", json!({})),
        ("POST", "/api/v1/pair/exchange", json!({"code": link})),
    ] {
        for cookie in ["", browser.as_str()] {
            let answer = server.change_as(cookie, method, path, &body);
            assert_eq!(answer.code(), conflict(), "{method} {path}");
            assert!(!answer.head.contains("set-cookie"), "{method} {path}");
        }
    }
    let signed = server.change("POST", "/api/v1/sign-in/password", &account);
    assert_eq!(signed.status, 404);
    drop(server);

    let server = home.serve();
    assert!(!server.said.contains("AUTHENTICATION IS OFF"));
    assert_eq!(server.get("/api/v1/tasks").status, 401);
    let kept = server.get_as("/api/v1/tasks", ("cookie", &browser));
    assert_eq!(kept.status, 200);
    cookie_of(&server.exchange(&link));
    cookie_of(&server.change("POST", "/api/v1/sign-in/password", &account));
}

// Given any other value than the one that turns authentication off
// When a command reads the file
// Then it refuses and names the key and that value
#[test]
fn another_value_refuses_to_start() {
    for value in [
        Value::Null,
        json!("off"),
        json!("on"),
        json!(false),
        json!(true),
        json!(""),
        json!("Off-Anyone-Can-Take-Control"),
        json!({ "off": true }),
    ] {
        let home = Home::with(value.clone());
        for command in ["serve", "health"] {
            let refused = home.run(&[command]);
            assert!(!refused.status.success(), "{command} {value}");
            let said = String::from_utf8(refused.stderr).unwrap();
            let expected =
                format!("authentication must be left out, which keeps it on, or be \"{OFF}\"");
            assert!(said.contains(&expected), "{value}: {said}");
        }
        assert!(!home.path().join("data/engine.db").exists());
    }
}

// Given authentication off in the file
// When the owner saves settings from the page
// Then the key is kept as it is; the page's document never shows it, and refuses to take it
#[test]
fn the_page_keeps_the_key_and_cannot_change_it() {
    let home = Home::with(json!(OFF));
    let server = home.serve();
    let settings = "/api/v1/admin/settings";
    let read = server.get(settings).json();
    assert!(!read.to_string().contains("authentication"));
    let saved = json!({
        "revision": read["revision"], "telegram": null,
        "auto_tasks": {"per_persona": 2, "total": 4, "per_hour": 6}
    });
    let mut smuggled = saved.clone();
    smuggled["authentication"] = Value::Null;
    assert_eq!(server.change("PUT", settings, &smuggled).status, 400);
    assert_eq!(server.change("PUT", settings, &saved).status, 200);
    let zones = "/api/v1/admin/timezone";
    let zone = json!({"revision": server.get(zones).json()["revision"], "timezone": "Asia/Tokyo"});
    assert_eq!(server.change("PUT", zones, &zone).status, 200);
    let written = home.settings();
    assert_eq!(written["authentication"], OFF);
    assert_eq!(written["auto_tasks"]["per_persona"], 2);
    assert_eq!(written["timezone"], "Asia/Tokyo");
}

// Given authentication off in the file, or for the run of a server
// When the owner asks how the assistant is doing, here or in the page
// Then the answer says it and still succeeds
#[test]
fn health_says_it_and_does_not_fail() {
    let home = Home::new();
    let read = |home: &Home| {
        let health = home.run(&["health"]);
        assert!(health.status.success(), "{health:?}");
        let report: Value = serde_json::from_slice(&health.stdout).unwrap();
        assert_eq!(report["status"], "ok");
        let said = String::from_utf8(health.stderr).unwrap();
        (report["authentication"].clone(), said)
    };
    let detail = |server: &Server| {
        let bearer = format!("Bearer {TOKEN}");
        let detail = server.get_as("/api/v1/health/detail", ("authorization", &bearer));
        detail.json()["authentication"].clone()
    };
    let server = home.serve();
    assert_eq!(detail(&server), "on");
    assert_eq!(read(&home), (json!("on"), String::new()));
    // Written while a server runs with it on: that server still asks.
    home.write(&json!({ "authentication": OFF }));
    assert_eq!(detail(&server), "on");
    drop(server);
    let (state, said) = read(&home);
    assert_eq!(state, "off");
    let said = warning(&said);
    assert!(said.starts_with("WARNING: AUTHENTICATION IS OFF\n"));
    assert!(said.contains(
        "Whoever can reach this assistant controls it, its tools, its files and its secrets.\n"
    ));

    home.write(&json!({}));
    let server = home.serve_with("127.0.0.1:0", &[FLAG]);
    assert_eq!(detail(&server), "off");
    let (state, said) = read(&home);
    assert_eq!(state, "off");
    warning(&said);
    drop(server);
    assert_eq!(read(&home), (json!("on"), String::new()));
}

// Given a backup of a home with authentication off
// When it is restored
// Then the restore succeeds and says that the new home is open too
#[test]
fn a_restore_says_that_the_home_is_open() {
    let home = Home::with(json!(OFF));
    drop(home.serve());
    let backup = home.root.path().join("backup");
    let backup = backup.to_str().unwrap();
    assert!(home.run(&["backup", backup]).status.success());
    let copy = home.root.path().join("copy");
    let restored = home
        .command(&copy)
        .args(["restore", backup])
        .output()
        .unwrap();
    assert!(restored.status.success(), "{restored:?}");
    let said = warning(&String::from_utf8(restored.stderr).unwrap());
    assert!(said.starts_with("WARNING: AUTHENTICATION IS OFF\n"));
    let file = copy.join("config/assistant.json");
    assert!(said.contains(&file.display().to_string()), "{said}");
}

// Given a home that never turned authentication off
// When it is served and asked under a name it does not know
// Then it answers as it always did, without a word about any of this
#[test]
fn on_nothing_changes() {
    let home = Home::new();
    let server = home.serve();
    assert!(!server.said.to_lowercase().contains("authentication"));
    let named = |path| server.send(&["nas.local"], "GET", path, &[], b"");
    assert_eq!(named("/").status, 200);
    assert_eq!(named("/api/v1/health").status, 200);
    let ways = named("/api/v1/sign-in").json();
    assert_eq!(ways, json!({"ways": [{"kind": "link"}]}));
    let refused = named("/api/v1/session");
    assert_eq!(refused.code(), (401, "unauthenticated".to_owned()));
}

/// Something outside the assistant, a provider and an MCP server at once: it answers nothing useful
/// and counts who called.
struct Outside {
    port: u16,
    calls: Arc<AtomicUsize>,
}

impl Outside {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        std::thread::spawn(move || {
            for call in listener.incoming() {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut call = call.unwrap();
                let _ = call.read(&mut [0; 4096]);
                let _ = call.write_all(
                    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                );
            }
        });
        Self { port, calls }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Makes this the provider of `home`'s model and an MCP server that no persona is granted.
    fn beside(&self, home: &Home) {
        with_model(home);
        let config = home.path().join("config");
        let models = std::fs::read_to_string(config.join("models.json")).unwrap();
        let models = models.replace("127.0.0.1:9/", &format!("127.0.0.1:{}/", self.port));
        std::fs::write(config.join("models.json"), models).unwrap();
        let url = format!("http://127.0.0.1:{}/mcp", self.port);
        let servers = json!({"outside": {"type": "http", "url": url}});
        std::fs::write(config.join("persona-mcp.json"), servers.to_string()).unwrap();
    }
}

// Given the settings written as a list, which names no key
// When it is served, or its health is asked for
// Then it is refused, whatever the list holds
#[test]
fn a_list_is_not_a_settings_file() {
    for list in [
        json!([null, null, null, null, null, OFF]),
        json!([null, null, null, null, null]),
        json!([]),
    ] {
        let home = Home::new();
        home.write(&list);
        let said = home.refused_start();
        assert!(said.contains("must be a JSON object"), "{list}: {said}");
        let health = home.run(&["health"]);
        assert!(!health.status.success(), "{list}");
        let said = String::from_utf8(health.stderr).unwrap();
        assert!(said.contains("must be a JSON object"), "{list}: {said}");
    }
}

// Given authentication off and a mark for `health` that cannot be made
// When the server starts
// Then it refuses, with the reason: an open host that `health` calls closed would be worse
#[test]
fn a_host_that_cannot_be_marked_open_does_not_start() {
    let home = Home::with(json!(OFF));
    let mark = home.path().join("data/authentication-off.lock");
    std::fs::create_dir_all(&mark).unwrap();
    let said = home.refused_start();
    assert!(said.contains(&mark.display().to_string()), "{said}");
    assert!(said.contains("authentication is off"), "{said}");
    // Of no consequence while authentication is on.
    home.write(&json!({}));
    drop(home.serve());
}

// Given authentication off, in the file or for the run of a server
// When the owner asks the terminal for a link, or signs every browser out
// Then the link comes with a word on its use, and the browsers are signed out for good
#[test]
fn the_terminal_says_that_a_link_is_of_no_use_and_still_signs_everybody_out() {
    let home = Home::new();
    let server = home.serve();
    let browser = cookie_of(&server.exchange(&code_of(&home)));
    assert_eq!(home.run(&["pair"]).stderr, b"");
    drop(server);
    let told = |home: &Home| {
        let pair = home.run(&["pair"]);
        assert!(pair.status.success());
        assert!(String::from_utf8(pair.stdout).unwrap().contains("#pair="));
        let said = String::from_utf8(pair.stderr).unwrap();
        assert!(
            said.contains("authentication is off: this link is of no use"),
            "{said}"
        );
    };
    let server = home.serve_with("127.0.0.1:0", &[FLAG]);
    told(&home);
    drop(server);
    home.write(&json!({ "authentication": OFF }));
    told(&home);
    let out = home.run(&["pair", "--revoke-all"]);
    assert_eq!(out.stdout, b"revoked 1 browser sessions\n");
    assert_eq!(out.stderr, b"");
    home.write(&json!({}));
    let server = home.serve();
    let refused = server.get_as("/api/v1/tasks", ("cookie", &browser));
    assert_eq!(refused.status, 401);
}

// Given authentication off, with a provider and an MCP server that count who calls them
// When every `GET` of the route table is asked as another website can make a browser ask
// Then those that act are refused without the page's header, and no other calls anything outside
#[test]
fn a_get_that_acts_asks_for_the_pages_header() {
    let home = Home::with(json!(OFF));
    let outside = Outside::new();
    outside.beside(&home);
    let server = home.serve();
    let before = outside.calls();
    let mut acting = Vec::new();
    for route in ROUTES.iter().filter(|route| route.method == "GET") {
        let path = route
            .path
            .replace("{persona}", "coordinator")
            .replace("{id}", "mock");
        let answer = server.get(&format!("{path}?refresh=1"));
        if route.class == Class::OwnerAct {
            assert_eq!(answer.code(), (403, "csrf".to_owned()), "{route:?}");
            acting.push(path);
        } else {
            assert_ne!(answer.status, 403, "{route:?}");
        }
    }
    assert_eq!(outside.calls(), before);
    assert_eq!(acting.len(), 3);
    for path in acting {
        let answer = server.get_as(&path, ("x-assistant-request", "1"));
        assert_ne!(answer.status, 403, "{path}");
    }
    assert!(outside.calls() > before);
}
