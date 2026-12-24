//! The running `bosco serve`, started on a home of its own and reached over HTTP.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};

pub const BIN: &str = env!("CARGO_BIN_EXE_bosco");
pub const TOKEN: &str = "0123456789abcdef0123456789abcdef";
pub const PUBLIC: &str = "https://bosco.example";
pub const ACCESS: &str = "/api/v1/admin/public-access";
/// Requests to public routes one client may make in a minute.
pub const BUDGET: usize = 120;

pub struct Server {
    pub child: Child,
    pub home: PathBuf,
    pub base: String,
    /// What `serve` printed until « pair a browser », which comes last.
    pub printed: Vec<String>,
    _lines: Receiver<String>,
    client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn command(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("--home")
        .arg(home)
        .env_remove("BOSCO_HOME")
        .env_remove(assistant::vault::KEY_FILE_ENV)
        .env_remove(assistant::vault::CREDENTIALS_ENV)
        .env("XDG_CONFIG_HOME", home.parent().unwrap().join("xdg"))
        .env("BOSCO_TOKEN", TOKEN);
    command
}

pub fn settings(home: &Path, value: &Value) {
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::write(home.join("config/bosco.json"), value.to_string()).unwrap();
}

pub fn stored(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(home.join("config/bosco.json")).unwrap()).unwrap()
}

/// Starts `serve` with `flags` on `home`.
pub fn serve(home: &Path, flags: &[&str]) -> Server {
    let mut child = command(home)
        .arg("serve")
        .args(if flags.contains(&"--listen") {
            &[][..]
        } else {
            &["--listen", "127.0.0.1:0"][..]
        })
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
        if let Some(address) = line.strip_prefix("Bosco listening on ") {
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
pub fn refused(home: &Path, flags: &[&str]) -> String {
    let mut child = command(home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .args(flags)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // One that starts all the same would be waited for without end.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            child.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(!said.contains("Bosco listening on"), "{said}");
    said
}

impl Server {
    pub async fn send(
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
    pub async fn public(&self, headers: &[(&str, &str)]) -> StatusCode {
        self.send(Method::GET, "/api/v1/health", headers, None)
            .await
            .status()
    }

    /// The same with `X-Forwarded-For` lines of any bytes.
    pub async fn public_raw(&self, lines: &[&[u8]]) -> StatusCode {
        let mut headers = reqwest::header::HeaderMap::new();
        for line in lines {
            let value = reqwest::header::HeaderValue::from_bytes(line).unwrap();
            headers.append("x-forwarded-for", value);
        }
        let request = self.client.get(format!("{}/api/v1/health", self.base));
        request.headers(headers).send().await.unwrap().status()
    }

    /// The browsers the holder of `cookie` sees.
    pub async fn devices(&self, cookie: &str) -> Value {
        let path = "/api/v1/admin/devices";
        let cookie = [("cookie", cookie)];
        let listed = self.send(Method::GET, path, &cookie, None).await;
        listed.json::<Value>().await.unwrap()["devices"].take()
    }

    /// Uses the whole budget of the client that `headers` name.
    pub async fn exhaust(&self, headers: &[(&str, &str)]) {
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
    pub async fn exchange(&self, headers: &[(&str, &str)]) -> Response {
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
    pub async fn pair(&self, origin: &str) -> String {
        let paired = self.exchange(&[("origin", origin)]).await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        set_cookie(&paired).split_once("; ").unwrap().0.to_owned()
    }

    pub async fn access(&self, cookie: &str) -> Value {
        let response = self
            .send(Method::GET, ACCESS, &[("cookie", cookie)], None)
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    pub async fn save(&self, cookie: &str, origin: &str, body: &Value) -> Response {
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

pub fn set_cookie(response: &Response) -> String {
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .to_owned()
}

pub fn home() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    (root, home)
}
