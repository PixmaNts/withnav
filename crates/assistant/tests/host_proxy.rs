//! `serve` behind a reverse proxy: the public address and the trusted proxies, from the settings
//! file and from the command line, seen from the outside of the running binary.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_assistant");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const PUBLIC: &str = "https://assistant.example";
const ACCESS: &str = "/api/v1/admin/public-access";
/// Requests to public routes one client may make in a minute.
const BUDGET: usize = 120;

struct Server {
    child: Child,
    home: PathBuf,
    base: String,
    /// What `serve` printed until « pair a browser », which comes last.
    printed: Vec<String>,
    _lines: Receiver<String>,
    client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn command(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("--home")
        .arg(home)
        .env_remove("ASSISTANT_HOME")
        .env_remove(assistant::vault::KEY_FILE_ENV)
        .env_remove(assistant::vault::CREDENTIALS_ENV)
        .env("XDG_CONFIG_HOME", home.parent().unwrap().join("xdg"))
        .env("ASSISTANT_TOKEN", TOKEN);
    command
}

fn settings(home: &Path, value: &Value) {
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::write(home.join("config/assistant.json"), value.to_string()).unwrap();
}

fn stored(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(home.join("config/assistant.json")).unwrap()).unwrap()
}

/// Starts `serve` with `flags` on `home`.
fn serve(home: &Path, flags: &[&str]) -> Server {
    let mut child = command(home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .args(flags)
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (sender, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut printed = Vec::new();
    let mut base = String::new();
    loop {
        let line = lines
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("serve did not start: {printed:?}"));
        if let Some(address) = line.strip_prefix("assistant listening on ") {
            base = address.trim().to_owned();
        }
        let last = line.starts_with("pair a browser");
        printed.push(line);
        if last {
            break;
        }
    }
    Server {
        child,
        home: home.to_owned(),
        base,
        printed,
        _lines: lines,
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
    }
}

/// `serve` that must refuse to start: what it says.
fn refused(home: &Path, flags: &[&str]) -> String {
    let output = command(home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .args(flags)
        .output()
        .unwrap();
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

impl Server {
    async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Response {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        request.send().await.unwrap()
    }

    /// The status of a public request sent with `headers`.
    async fn public(&self, headers: &[(&str, &str)]) -> StatusCode {
        self.send(Method::GET, "/api/v1/health", headers, None)
            .await
            .status()
    }

    /// Uses the whole budget of the client that `headers` name.
    async fn exhaust(&self, headers: &[(&str, &str)]) {
        for _ in 0..BUDGET {
            assert_eq!(self.public(headers).await, StatusCode::OK);
        }
        assert_eq!(
            self.public(headers).await,
            StatusCode::TOO_MANY_REQUESTS,
            "{headers:?}"
        );
    }

    /// The answer to the exchange of a fresh pairing code.
    async fn exchange(&self, headers: &[(&str, &str)]) -> Response {
        let output = command(&self.home).arg("pair").output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        let code = printed
            .lines()
            .find_map(|line| line.split_once("#pair="))
            .unwrap()
            .1;
        self.send(
            Method::POST,
            "/api/v1/pair/exchange",
            headers,
            Some(&json!({ "code": code })),
        )
        .await
    }

    /// Pairs a browser open at `origin` and returns its cookie.
    async fn pair(&self, origin: &str) -> String {
        let paired = self.exchange(&[("origin", origin)]).await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        set_cookie(&paired).split_once("; ").unwrap().0.to_owned()
    }

    async fn access(&self, cookie: &str) -> Value {
        let response = self
            .send(Method::GET, ACCESS, &[("cookie", cookie)], None)
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    async fn save(&self, cookie: &str, origin: &str, body: &Value) -> Response {
        self.send(
            Method::PUT,
            ACCESS,
            &[
                ("cookie", cookie),
                ("origin", origin),
                ("x-assistant-request", "1"),
            ],
            Some(body),
        )
        .await
    }
}

fn set_cookie(response: &Response) -> String {
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .to_owned()
}

fn home() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    (root, home)
}

const FORWARDED_FOR: &str = "x-forwarded-for";

// Given a server that trusts the proxy it is reached through, and one more in front of it
// When requests come with the headers proxies write, in their usual forms
// Then each client has its own budget, found from the right past the trusted addresses; what a
//   client wrote before the proxies changes nothing
#[tokio::test]
async fn clients_behind_a_trusted_proxy_are_counted_apart() {
    let (_root, home) = home();
    let server = serve(
        &home,
        &[
            "--trusted-proxy",
            "127.0.0.1",
            "--trusted-proxy",
            "10.9.0.0/16",
        ],
    );
    let first = [(FORWARDED_FOR, "203.0.113.7")];
    server.exhaust(&first).await;
    assert_eq!(
        server.public(&[(FORWARDED_FOR, "203.0.113.8")]).await,
        StatusCode::OK
    );
    for same in [
        "198.51.100.1, 203.0.113.7",
        "203.0.113.7, 10.9.0.4",
        "nonsense, 203.0.113.7:51234, 10.9.0.4",
        "::ffff:203.0.113.7",
    ] {
        assert_eq!(
            server.public(&[(FORWARDED_FOR, same)]).await,
            StatusCode::TOO_MANY_REQUESTS,
            "{same}"
        );
    }
    // Several lines are one list.
    assert_eq!(
        server
            .public(&[(FORWARDED_FOR, "203.0.113.7"), (FORWARDED_FOR, "10.9.0.4")])
            .await,
        StatusCode::TOO_MANY_REQUESTS
    );
    for same in [
        "for=203.0.113.7",
        "for=198.51.100.1;proto=http, For=\"203.0.113.7:4711\";proto=https;by=10.9.0.4",
    ] {
        assert_eq!(
            server.public(&[("forwarded", same)]).await,
            StatusCode::TOO_MANY_REQUESTS,
            "{same}"
        );
    }
    let v6 = [("forwarded", "for=\"[2001:db8::7]:4711\"")];
    server.exhaust(&v6).await;
    assert_eq!(
        server.public(&[(FORWARDED_FOR, "2001:db8::7")]).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

// Given a trusted proxy that writes one of the two headers and passes the other as the client
//   sent it, or a header nothing can be read from
// When such requests come
// Then they are counted at the proxy's address: no client takes another one's place
#[tokio::test]
async fn a_forged_or_unreadable_header_is_counted_at_the_proxy() {
    let (_root, home) = home();
    let server = serve(&home, &["--trusted-proxy", "127.0.0.1"]);
    server.exhaust(&[]).await;
    for headers in [
        &[
            (FORWARDED_FOR, "203.0.113.7"),
            ("forwarded", "for=203.0.113.9"),
        ][..],
        &[(FORWARDED_FOR, "unknown")],
        &[(FORWARDED_FOR, "203.0.113.9,")],
        &[("forwarded", "for=_hidden")],
        &[("forwarded", "for=\", for=203.0.113.9")],
        &[("forwarded", "proto=https")],
    ] {
        assert_eq!(
            server.public(headers).await,
            StatusCode::TOO_MANY_REQUESTS,
            "{headers:?}"
        );
    }
    assert_eq!(
        server
            .public(&[
                (FORWARDED_FOR, "203.0.113.7"),
                ("forwarded", "for=203.0.113.7")
            ])
            .await,
        StatusCode::OK
    );
}

// Given a server that trusts no proxy, then one that trusts another address
// When a client sends forwarded headers itself
// Then they are ignored: its budget is the one of its own address, and its cookie is as before
#[tokio::test]
async fn forwarded_headers_from_anyone_else_are_ignored() {
    for flags in [&[][..], &["--trusted-proxy", "192.0.2.1"]] {
        let (_root, home) = home();
        let server = serve(&home, flags);
        let origin = server.base.clone();
        let paired = server
            .exchange(&[("origin", &origin), ("x-forwarded-proto", "https")])
            .await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        assert!(!set_cookie(&paired).contains("Secure"));
        for n in 1..BUDGET {
            let client = format!("203.0.113.{n}");
            assert_eq!(
                server
                    .public(&[(FORWARDED_FOR, &client), ("forwarded", "for=192.0.2.9")])
                    .await,
                StatusCode::OK
            );
        }
        assert_eq!(server.public(&[]).await, StatusCode::TOO_MANY_REQUESTS);
    }
}

// Given a trusted proxy and no public address
// When a browser is paired over HTTPS, then over HTTP, as the proxy says
// Then the cookie is `Secure` in the first case only
#[tokio::test]
async fn the_scheme_a_trusted_proxy_gives_marks_the_cookie() {
    let (_root, home) = home();
    let server = serve(&home, &["--trusted-proxy", "127.0.0.1"]);
    for (headers, secure) in [
        (&[("x-forwarded-proto", "https")][..], true),
        (&[("x-forwarded-proto", "http")], false),
        (&[("x-forwarded-proto", "https, http")], false),
        (&[("forwarded", "for=203.0.113.7;proto=https")], true),
        (&[], false),
    ] {
        let paired = server.exchange(headers).await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            set_cookie(&paired).contains("; Secure"),
            secure,
            "{headers:?}"
        );
    }
}

// Given a trusted proxy that says who is signed in, by the usual headers
// When a request comes without a session
// Then nobody is signed in
#[tokio::test]
async fn no_header_signs_anyone_in() {
    let (_root, home) = home();
    let server = serve(&home, &["--trusted-proxy", "127.0.0.1"]);
    let response = server
        .send(
            Method::GET,
            "/api/v1/session",
            &[
                ("remote-user", "owner"),
                ("x-forwarded-user", "owner"),
                ("x-auth-request-email", "owner@example.test"),
                (FORWARDED_FOR, "127.0.0.1"),
            ],
            None,
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

// Given a public address in the settings file
// When browsers come from it, from the listen address, and without any origin
// Then only the first may change something; the others are told which setting to look at and the
//   address they came from
#[tokio::test]
async fn a_refused_origin_names_the_setting_and_the_address_received() {
    let (_root, home) = home();
    settings(&home, &json!({"public_access": {"public_origin": PUBLIC}}));
    let server = serve(&home, &[]);
    let local = server.base.clone();
    let paired = server.exchange(&[("origin", PUBLIC)]).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    let cookie = set_cookie(&paired);
    assert!(cookie.contains("; Secure"), "{cookie}");
    let cookie = cookie.split_once("; ").unwrap().0.to_owned();

    let message = |response: Response| async {
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["code"], "origin");
        assert_eq!(body["errors"][0]["code"], "origin");
        body["errors"][0]["message"].as_str().unwrap().to_owned()
    };
    let refused = message(server.exchange(&[("origin", &local)]).await).await;
    assert!(refused.contains(&local), "{refused}");
    for setting in ["public_access.public_origin", "--public-origin"] {
        assert!(refused.contains(setting), "{refused}");
    }
    let headers = [("cookie", cookie.as_str()), ("x-assistant-request", "1")];
    let absent = message(
        server
            .send(Method::POST, "/api/v1/logout", &headers, None)
            .await,
    )
    .await;
    assert!(absent.contains("no Origin"), "{absent}");
    assert!(absent.contains("--public-origin"), "{absent}");
    // Still signed in.
    assert_eq!(server.access(&cookie).await["public_origin"], PUBLIC);
}

// Given the settings file, the command line, both or neither
// When the server starts
// Then it prints what it uses, the command line winning for each setting on its own, and warns
//   about a public address without a trusted proxy
#[test]
fn serve_prints_the_public_address_and_the_trusted_proxies() {
    let (_root, home) = home();
    let plain = serve(&home, &[]).printed.join("\n");
    for absent in ["public address", "trusted prox", "warning"] {
        assert!(!plain.contains(absent), "{plain}");
    }

    settings(
        &home,
        &json!({"public_access": {"public_origin": PUBLIC, "trusted_proxies": ["10.9.0.0/16"]}}),
    );
    let server = serve(&home, &[]);
    let printed = server.printed.join("\n");
    assert!(
        printed.contains("public address: https://assistant.example (config/assistant.json)"),
        "{printed}"
    );
    assert!(
        printed.contains("trusted proxies: 10.9.0.0/16 (config/assistant.json)"),
        "{printed}"
    );
    assert!(!printed.contains("warning"), "{printed}");
    assert!(
        printed.ends_with("pair --url https://assistant.example"),
        "{printed}"
    );
    drop(server);

    let printed = serve(&home, &["--public-origin", "https://Other.Example:443/"])
        .printed
        .join("\n");
    assert!(
        printed.contains("public address: https://other.example (--public-origin)"),
        "{printed}"
    );
    assert!(
        printed.contains("trusted proxies: 10.9.0.0/16 (config/assistant.json)"),
        "{printed}"
    );

    settings(&home, &json!({"public_access": {"public_origin": PUBLIC}}));
    let printed = serve(&home, &[]).printed.join("\n");
    assert!(
        printed.contains("warning: a public address is set without a trusted proxy"),
        "{printed}"
    );
    assert!(printed.contains("--trusted-proxy"), "{printed}");
}

// Given wrong values, on the command line then in the settings file
// When the server starts
// Then it refuses and names the setting; the option on the command line repairs a wrong file
#[test]
fn wrong_values_are_refused_and_repaired_from_the_command_line() {
    let (_root, home) = home();
    for origin in [
        "assistant.example",
        "ftp://assistant.example",
        "https://assistant.example/app",
        "https://assistant.example?x=1",
        "https://assistant.example#x",
        "https://owner:secret@assistant.example",
        "https://*.example",
        "https:assistant.example",
        "https://",
        "",
    ] {
        let said = refused(&home, &["--public-origin", origin]);
        assert!(said.contains("--public-origin"), "{origin}: {said}");
        assert!(!said.contains("listening"), "{said}");
    }
    for proxy in [
        "0.0.0.0/0",
        "::/0",
        "10.0.0.0/0",
        "::ffff:0.0.0.0/96",
        "10.0.0.0/33",
        "10.0.0.0/",
        "10.0.0.0/+8",
        "proxy.example",
        "",
    ] {
        let said = refused(&home, &["--trusted-proxy", proxy]);
        assert!(said.contains("--trusted-proxy"), "{proxy}: {said}");
    }
    for (value, name, flag) in [
        (
            json!({"public_origin": "https://assistant.example/app"}),
            "public_access.public_origin",
            ["--public-origin", "http://127.0.0.1:8711"],
        ),
        (
            json!({"public_origin": 7}),
            "public_access.public_origin",
            ["--public-origin", "http://127.0.0.1:8711"],
        ),
        (
            json!({"trusted_proxies": ["10.9.0.1", "0.0.0.0/0"]}),
            "public_access.trusted_proxies",
            ["--trusted-proxy", "127.0.0.1"],
        ),
    ] {
        settings(&home, &json!({"public_access": value}));
        let said = refused(&home, &[]);
        assert!(said.contains("config/assistant.json"), "{said}");
        assert!(said.contains(name), "{said}");
        assert!(said.contains(flag[0]), "{said}");
        serve(&home, &flag);
    }
}

// Given a home reached at its listen address
// When the owner reads the setting, saves an address and proxies, then restarts
// Then the file holds them normalised with the other keys kept, nothing changes until the
//   restart, and both apply after it
#[tokio::test]
async fn the_page_sets_the_address_and_the_proxies_for_the_next_start() {
    let (_root, home) = home();
    settings(&home, &json!({"timezone": "Asia/Tokyo"}));
    let server = serve(&home, &[]);
    let origin = server.base.clone();
    let cookie = server.pair(&origin).await;
    let port = origin.rsplit(':').next().unwrap().to_owned();
    let read = server.access(&cookie).await;
    assert_eq!(
        read,
        json!({
            "revision": read["revision"], "public_origin": null, "trusted_proxies": [],
            "problem": null, "running": {"public_origin": null, "trusted_proxies": []},
            "from_command": [], "listen": format!("127.0.0.1:{port}"),
            "direct_origins": [origin, format!("http://localhost:{port}")],
            "restart_needed": false, "applies": "restart",
        })
    );
    let body = json!({
        "revision": read["revision"], "public_origin": "https://Assistant.example/",
        "trusted_proxies": ["127.0.0.1", "10.9.8.7/16", "2001:db8::1/32"],
    });
    let saved = server.save(&cookie, &origin, &body).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved: Value = saved.json().await.unwrap();
    assert_eq!(saved["public_origin"], PUBLIC);
    assert_eq!(
        saved["trusted_proxies"],
        json!(["127.0.0.1", "10.9.0.0/16", "2001:db8::/32"])
    );
    assert_eq!(saved["restart_needed"], true);
    assert_eq!(saved["running"]["public_origin"], Value::Null);
    assert_eq!(
        stored(&home),
        json!({"timezone": "Asia/Tokyo", "public_access": {
            "public_origin": PUBLIC, "trusted_proxies": ["127.0.0.1", "10.9.0.0/16", "2001:db8::/32"],
        }})
    );
    // The same revision again is a stale form.
    let stale = server.save(&cookie, &origin, &body).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(
        stale.json::<Value>().await.unwrap()["code"],
        "settings_changed"
    );
    drop(server);

    let server = serve(&home, &[]);
    let now = server.access(&cookie).await;
    assert_eq!(now["running"]["public_origin"], PUBLIC);
    assert_eq!(now["restart_needed"], false);
    // Cleared, the key leaves the file: a release that does not know it can start again.
    let cleared =
        json!({"revision": now["revision"], "public_origin": null, "trusted_proxies": []});
    let cleared = server.save(&cookie, PUBLIC, &cleared).await;
    assert_eq!(cleared.status(), StatusCode::OK);
    assert_eq!(stored(&home), json!({"timezone": "Asia/Tokyo"}));
}

// Given wrong values from the page
// When they are saved
// Then each is named at its place and the file is not written
#[tokio::test]
async fn the_page_is_told_which_value_is_wrong() {
    let (_root, home) = home();
    let server = serve(&home, &[]);
    let origin = server.base.clone();
    let cookie = server.pair(&origin).await;
    let revision = server.access(&cookie).await["revision"].clone();
    let body = json!({
        "revision": revision, "public_origin": "https://assistant.example/app",
        "trusted_proxies": ["127.0.0.1", "0.0.0.0/0", "proxy"],
    });
    let refused = server.save(&cookie, &origin, &body).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let refused: Value = refused.json().await.unwrap();
    let paths: Vec<_> = refused["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["/public_origin", "/trusted_proxies/1", "/trusted_proxies/2"]
    );
    assert!(!home.join("config/assistant.json").exists());
    // The bearer reads nothing of it.
    let bearer = format!("Bearer {TOKEN}");
    let bearer = server
        .send(Method::GET, ACCESS, &[("authorization", &bearer)], None)
        .await;
    assert_eq!(bearer.status(), StatusCode::FORBIDDEN);
}

// Given a wrong value in the file and the options that repair it on the command line
// When the owner opens the setting and saves
// Then the page says what is wrong and which settings the command line holds, and the save works
#[tokio::test]
async fn the_page_repairs_a_wrong_file_while_the_command_line_holds() {
    let (_root, home) = home();
    settings(
        &home,
        &json!({"public_access": {"public_origin": "nonsense"}}),
    );
    let server = serve(&home, &["--public-origin", PUBLIC]);
    let cookie = server.pair(PUBLIC).await;
    let read = server.access(&cookie).await;
    assert!(
        read["problem"]
            .as_str()
            .unwrap()
            .contains("public_access.public_origin"),
        "{read}"
    );
    assert_eq!(read["from_command"], json!(["public_origin"]));
    assert_eq!(read["running"]["public_origin"], PUBLIC);
    let body = json!({
        "revision": read["revision"], "public_origin": "https://later.example",
        "trusted_proxies": [],
    });
    let saved = server.save(&cookie, PUBLIC, &body).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved: Value = saved.json().await.unwrap();
    assert_eq!(saved["problem"], Value::Null);
    // The command line still wins: a restart would change nothing.
    assert_eq!(saved["restart_needed"], false);
}

// Given a public address set in the file, on a loopback listener
// When the webhook route and its status are asked
// Then the route is closed
#[tokio::test]
async fn the_webhook_stays_closed_behind_a_public_address_from_the_file() {
    let (_root, home) = home();
    settings(&home, &json!({"public_access": {"public_origin": PUBLIC}}));
    let server = serve(&home, &[]);
    let cookie = server.pair(PUBLIC).await;
    let status = server
        .send(
            Method::GET,
            "/api/v1/sources/webhook",
            &[("cookie", &cookie)],
            None,
        )
        .await;
    let status: Value = status.json().await.unwrap();
    assert_eq!(status["listener_eligible"], false);
}
