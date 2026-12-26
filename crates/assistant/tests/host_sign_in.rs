//! The optional password: turning it on from a connected browser, signing in with it, changing it,
//! turning it off, and what a home that never turned it on answers. Through the router, as a
//! browser or a script reaches it. Clocks are paused, so that waits are measured and not slept.

use std::net::SocketAddr;
use std::time::Duration;

use assistant::AssistantDirs;
use assistant::pairing::{PairingStore, SESSION_TTL};
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use tower::ServiceExt;

#[path = "support/logs.rs"]
mod logs;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const WAYS: &str = "/api/v1/sign-in";
const SIGN_IN: &str = "/api/v1/sign-in/password";
const ADMIN: &str = "/api/v1/admin/sign-in";
const ACCOUNT: &str = "/api/v1/admin/sign-in/password";
const OFF: &str = "/api/v1/admin/sign-in/password/off";
const EMAIL: &str = "Owner.Marker@example.org";
const PASSWORD: &str = "four marker words here";
const OTHER: &str = "another marker phrase";
/// The longest a try may be held back.
const CAP: Duration = Duration::from_secs(4);

/// The tables of `browser.db` as release 0.11.0 creates them, word for word.
const OLD_TABLES: [(&str, &str); 4] = [
    (
        "pairing_codes",
        "CREATE TABLE pairing_codes (hash TEXT PRIMARY KEY, expires_at INTEGER NOT NULL)",
    ),
    (
        "browser_sessions",
        "CREATE TABLE browser_sessions (hash TEXT PRIMARY KEY, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL)",
    ),
    (
        "browser_devices",
        "CREATE TABLE browser_devices (hash TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, name TEXT, last_used_at INTEGER)",
    ),
    (
        "pairing_links",
        "CREATE TABLE pairing_links (hash TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, minted_by TEXT)",
    ),
];

/// The directories of a test home whose database and settings sit at `root`.
fn host_dirs(root: &std::path::Path) -> AssistantDirs {
    let mut dirs = AssistantDirs::under(root).unwrap();
    dirs.data_dir = root.to_path_buf();
    dirs.config_dir = root.join("config");
    dirs
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn config(listen: &str, public_origin: Option<&str>) -> HostConfig {
    HostConfig {
        listen: listen.parse().unwrap(),
        public_origin: public_origin.map(str::to_owned),
    }
}

struct Home {
    dir: tempfile::TempDir,
    app: axum::Router,
    engine: Engine,
    origin: String,
}

impl Home {
    fn new() -> Self {
        Self::over(
            tempfile::tempdir().unwrap(),
            &config("127.0.0.1:8711", None),
        )
    }

    fn over(dir: tempfile::TempDir, config: &HostConfig) -> Self {
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        let state = HostState::new(
            engine.clone(),
            dir.path().join("browser.db"),
            TOKEN.into(),
            config,
        )
        .unwrap()
        .with_assistant_dirs(&host_dirs(dir.path()));
        Self {
            app: router(state),
            engine,
            origin: config.allowed_origins()[0].clone(),
            dir,
        }
    }

    /// The same home served again, at `config`.
    fn restarted(self, config: &HostConfig) -> Self {
        let Self {
            dir, app, engine, ..
        } = self;
        drop(app);
        engine.close();
        Self::over(dir, config)
    }

    /// A home with the password on, set up from a browser paired by the terminal's link.
    async fn with_password() -> (Self, String) {
        let home = Self::new();
        let owner = home.pair().await;
        let on = home
            .set(&owner, json!({"email": EMAIL, "password": PASSWORD}))
            .await;
        assert_eq!(on.status(), StatusCode::OK);
        (home, owner)
    }

    fn store(&self) -> PairingStore {
        PairingStore::open(&self.dir.path().join("browser.db")).unwrap()
    }

    async fn send(
        &self,
        from: [u8; 4],
        method: &str,
        path: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        // As a browser at the home's own address, unless the test names another one.
        if !headers.iter().any(|(name, _)| *name == "host") {
            request = request.header("host", self.origin.split_once("://").unwrap().1);
        }
        let mut request = request.body(Body::from(body.to_owned())).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((from, 40_000))));
        self.app.clone().oneshot(request).await.unwrap()
    }

    async fn owner(&self, cookie: &str, method: &str, path: &str, body: &str) -> Response {
        let headers = [
            ("cookie", cookie),
            ("origin", self.origin.as_str()),
            ("x-assistant-request", "1"),
        ];
        self.send([127, 0, 0, 1], method, path, body, &headers)
            .await
    }

    async fn set(&self, cookie: &str, account: Value) -> Response {
        self.owner(cookie, "PUT", ACCOUNT, &account.to_string())
            .await
    }

    async fn off(&self, cookie: &str, body: Value) -> Response {
        self.owner(cookie, "POST", OFF, &body.to_string()).await
    }

    async fn sign_in_from(&self, from: [u8; 4], email: &str, password: &str) -> Response {
        let body = json!({"email": email, "password": password}).to_string();
        let origin = [("origin", self.origin.as_str())];
        self.send(from, "POST", SIGN_IN, &body, &origin).await
    }

    async fn sign_in(&self, email: &str, password: &str) -> Response {
        self.sign_in_from([127, 0, 0, 1], email, password).await
    }

    async fn exchange(&self, code: &str) -> Response {
        let body = json!({ "code": code }).to_string();
        let origin = [("origin", self.origin.as_str())];
        self.send(
            [127, 0, 0, 1],
            "POST",
            "/api/v1/pair/exchange",
            &body,
            &origin,
        )
        .await
    }

    /// Pairs a browser with the terminal's link.
    async fn pair(&self) -> String {
        let code = self.store().mint_code(now_ms()).unwrap();
        cookie_of(&self.exchange(&code).await)
    }

    /// Pairs a browser with a link made by the browser holding `cookie`.
    async fn pair_from(&self, cookie: &str) -> String {
        let link = self
            .owner(cookie, "POST", "/api/v1/admin/devices/links", "")
            .await;
        assert_eq!(link.status(), StatusCode::CREATED);
        let code = body(link).await["code"].as_str().unwrap().to_owned();
        cookie_of(&self.exchange(&code).await)
    }

    async fn signed_in(&self, cookie: &str) -> bool {
        let headers = [("cookie", cookie)];
        match self
            .send([127, 0, 0, 1], "GET", "/api/v1/session", "", &headers)
            .await
            .status()
        {
            StatusCode::OK => true,
            StatusCode::UNAUTHORIZED => false,
            other => panic!("unexpected status {other}"),
        }
    }

    async fn devices(&self, cookie: &str) -> Vec<Value> {
        let listed = self.owner(cookie, "GET", "/api/v1/admin/devices", "").await;
        assert_eq!(listed.status(), StatusCode::OK);
        body(listed).await["devices"].as_array().unwrap().clone()
    }

    async fn ways(&self) -> Value {
        let ways = self.send([127, 0, 0, 1], "GET", WAYS, "", &[]).await;
        assert_eq!(ways.status(), StatusCode::OK);
        assert_eq!(ways.headers()[header::CACHE_CONTROL], "no-store");
        body(ways).await
    }

    async fn admin(&self, cookie: &str) -> Value {
        let state = self.owner(cookie, "GET", ADMIN, "").await;
        assert_eq!(state.status(), StatusCode::OK);
        body(state).await
    }
}

/// The `Cookie` header of a browser just signed in.
fn cookie_of(response: &Response) -> String {
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    cookie.split_once("; ").unwrap().0.to_owned()
}

async fn text(response: Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn body(response: Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap()
}

async fn assert_code(response: Response, status: StatusCode, code: &str) {
    assert_eq!(response.status(), status, "{code}");
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(body(response).await["code"], code);
}

fn only_link() -> Value {
    json!({"ways": [{"kind": "link"}]})
}

fn link_and_password() -> Value {
    json!({"ways": [{"kind": "link"}, {"kind": "password"}]})
}

// Given a home that never turned the password on
// When a browser asks which ways are open, or tries an e-mail and a password
// Then only the link is, and the try is answered like any unknown path
#[tokio::test(start_paused = true)]
async fn off_by_default_nobody_signs_in_with_a_password() {
    let home = Home::new();
    let owner = home.pair().await;
    assert_eq!(home.ways().await, only_link());
    assert_eq!(home.admin(&owner).await["password"]["on"], false);
    let refused = home.sign_in(EMAIL, PASSWORD).await;
    assert_code(refused, StatusCode::NOT_FOUND, "not_found").await;
    let empty = home.send([127, 0, 0, 1], "POST", SIGN_IN, "", &[]).await;
    assert_code(empty, StatusCode::NOT_FOUND, "not_found").await;
    assert_eq!(home.devices(&owner).await.len(), 1);
}

// Given a connected browser
// When it turns the password on and another browser signs in with it
// Then that browser holds the same kind of session as with a link, and the list says how each
//   browser was opened; the public route names the ways and nothing else
#[tokio::test(start_paused = true)]
async fn the_password_opens_a_session_listed_with_how_it_was_opened() {
    let (home, owner) = Home::with_password().await;
    assert_eq!(home.ways().await, link_and_password());
    // The case of an e-mail, and spaces around it, do not count.
    let signed = home.sign_in(" owner.marker@EXAMPLE.org ", PASSWORD).await;
    let set = signed.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_owned();
    for part in ["Path=/", "HttpOnly", "SameSite=Strict"] {
        assert!(set.contains(part), "{set}");
    }
    assert!(set.contains(&format!("Max-Age={}", SESSION_TTL / 1000)));
    let phone = cookie_of(&signed);
    assert!(home.signed_in(&phone).await);
    let tablet = home.pair_from(&owner).await;

    let listed = home.devices(&phone).await;
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0]["current"], true);
    assert_eq!(listed[0]["opened_with"], "password");
    assert_eq!(
        home.devices(&owner).await[0]["opened_with"],
        "terminal_link"
    );
    assert_eq!(
        home.devices(&tablet).await[0]["opened_with"],
        "browser_link"
    );
}

// Given the password on
// When the host restarts
// Then the account and the sessions are still there
#[tokio::test(start_paused = true)]
async fn the_account_survives_a_restart() {
    let (home, owner) = Home::with_password().await;
    let home = home.restarted(&config("127.0.0.1:8711", None));
    assert_eq!(home.ways().await, link_and_password());
    assert!(home.signed_in(&owner).await);
    cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
}

// Given browsers signed in with the password
// When they are disconnected one by one, all at once, by their own sign-out or by the terminal
// Then each is refused at its next request, and the password still opens a new session
#[tokio::test(start_paused = true)]
async fn a_password_session_is_disconnected_like_any_other() {
    let (home, owner) = Home::with_password().await;
    let sign_in = async || cookie_of(&home.sign_in(EMAIL, PASSWORD).await);

    let phone = sign_in().await;
    let id = home.devices(&phone).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let gone = home
        .owner(&owner, "DELETE", &format!("/api/v1/admin/devices/{id}"), "")
        .await;
    assert_eq!(gone.status(), StatusCode::NO_CONTENT);
    assert!(!home.signed_in(&phone).await);

    let phone = sign_in().await;
    home.owner(
        &owner,
        "POST",
        "/api/v1/admin/devices/disconnect-others",
        "",
    )
    .await;
    assert!(!home.signed_in(&phone).await);

    let phone = sign_in().await;
    home.owner(&phone, "POST", "/api/v1/logout", "").await;
    assert!(!home.signed_in(&phone).await);

    let phone = sign_in().await;
    home.store().clear().unwrap();
    assert!(!home.signed_in(&phone).await);
    assert!(home.signed_in(&sign_in().await).await);
}

// Given the password on
// When a wrong e-mail and a wrong password are tried
// Then nothing in the answers tells one from the other, and the password is checked against the
//   stored hash in both cases, so that a wrong e-mail takes as long
#[tokio::test(start_paused = true)]
async fn a_wrong_email_and_a_wrong_password_answer_alike() {
    let (home, owner) = Home::with_password().await;
    let mut answers = Vec::new();
    for round in 0..4 {
        for (which, (email, password)) in [("someone@example.org", PASSWORD), (EMAIL, OTHER)]
            .into_iter()
            .enumerate()
        {
            let from = [198, 51, 100, round * 2 + u8::try_from(which).unwrap()];
            let refused = home.sign_in_from(from, email, password).await;
            let status = refused.status();
            let headers = format!("{:?}", refused.headers());
            answers.push((status, headers, text(refused).await));
        }
    }
    assert_eq!(answers[0].0, StatusCode::UNAUTHORIZED);
    assert!(answers[0].2.contains("unauthenticated"));
    assert!(answers.iter().all(|answer| *answer == answers[0]));
    assert_eq!(home.devices(&owner).await.len(), 1);

    // Checking a password against a stored hash nobody can read is an internal error. A wrong
    // e-mail must meet it too: its password is checked like any other.
    let changed = Connection::open(home.dir.path().join("browser.db"))
        .unwrap()
        .execute("UPDATE password_account SET hash = 'unreadable'", [])
        .unwrap();
    assert_eq!(changed, 1);
    for (last, email) in [(98, "someone@example.org"), (99, EMAIL)] {
        let ended = home.sign_in_from([198, 51, 100, last], email, OTHER).await;
        assert_code(ended, StatusCode::INTERNAL_SERVER_ERROR, "internal").await;
    }
}

// Given repeated failures from one address
// When it tries again, and when another address tries
// Then its tries wait longer and longer up to four seconds, the other's do not, the right
//   password always gets in, and a success ends the waits
#[tokio::test(start_paused = true)]
async fn failures_slow_down_the_next_tries_of_the_same_address() {
    let (home, _) = Home::with_password().await;
    let (here, there) = ([198, 51, 100, 7], [198, 51, 100, 8]);
    let mut waits = Vec::new();
    for _ in 0..8 {
        let start = Instant::now();
        let refused = home.sign_in_from(here, EMAIL, OTHER).await;
        waits.push(start.elapsed().as_millis());
        assert_code(refused, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    }
    let expected = [0, 500, 1000, 2000, 4000, 4000, 4000, 4000];
    for (wait, expected) in waits.iter().zip(expected) {
        assert!((expected..expected + 100).contains(wait), "{waits:?}");
    }
    let wait = async |from, password| {
        let start = Instant::now();
        let answer = home.sign_in_from(from, EMAIL, password).await;
        (start.elapsed(), answer.status())
    };
    let (elsewhere, status) = wait(there, OTHER).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(elsewhere < Duration::from_millis(100));
    let (held, status) = wait(here, PASSWORD).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(held <= CAP + Duration::from_millis(100));
    let (after, _) = wait(here, OTHER).await;
    assert!(after < Duration::from_millis(100));
}

// Given one address sending many tries at once
// When they arrive before any was answered
// Then they do not all run: those that would wait too long are refused with a delay to respect
#[tokio::test(start_paused = true)]
async fn a_burst_from_one_address_is_not_tried_at_once() {
    let (home, _) = Home::with_password().await;
    let start = Instant::now();
    let tries = (0..20).map(|_| home.sign_in_from([198, 51, 100, 9], EMAIL, OTHER));
    let answers = futures_util::future::join_all(tries).await;
    assert!(start.elapsed() <= CAP + Duration::from_millis(100));
    let refused: Vec<_> = answers
        .into_iter()
        .filter(|answer| answer.status() == StatusCode::TOO_MANY_REQUESTS)
        .collect();
    assert!(refused.len() >= 15, "{} refused", refused.len());
    for answer in refused {
        let after: u64 = answer.headers()[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((1..=8).contains(&after));
        assert_code(answer, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
    }
}

// Given many addresses trying at once
// When more wait than the queue holds
// Then the rest are refused at once, and the password works afterwards
#[tokio::test(start_paused = true)]
async fn the_queue_of_hashes_is_bounded() {
    let (home, _) = Home::with_password().await;
    let tries = (0..24).map(|n| home.sign_in_from([203, 0, 113, n], EMAIL, OTHER));
    let answers = futures_util::future::join_all(tries).await;
    let (tried, refused): (Vec<_>, Vec<_>) = answers
        .into_iter()
        .partition(|answer| answer.status() == StatusCode::UNAUTHORIZED);
    assert!((1..=8).contains(&tried.len()), "{} tried", tried.len());
    for answer in refused {
        assert!(answer.headers().contains_key(header::RETRY_AFTER));
        assert_code(answer, StatusCode::SERVICE_UNAVAILABLE, "busy").await;
    }
    cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
}

// Given a connected browser
// When it sends an account outside the limits, or something else than an account
// Then each refusal names the field, and nothing is turned on
#[tokio::test(start_paused = true)]
async fn an_account_outside_the_limits_is_refused() {
    let home = Home::new();
    let owner = home.pair().await;
    let long = "x".repeat(1025);
    for (email, password, path, code) in [
        ("", PASSWORD, "/email", "email"),
        ("no-at-sign", PASSWORD, "/email", "email"),
        ("two words@example.org", PASSWORD, "/email", "email"),
        ("@example.org", PASSWORD, "/email", "email"),
        ("owner@", PASSWORD, "/email", "email"),
        (EMAIL, "eleven char", "/password", "too_short"),
        // Eleven characters, though more than twelve bytes.
        (EMAIL, "ééééééééééé", "/password", "too_short"),
        (EMAIL, long.as_str(), "/password", "too_long"),
    ] {
        let refused = home
            .set(&owner, json!({"email": email, "password": password}))
            .await;
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let problem = body(refused).await;
        assert_eq!(problem["code"], "invalid");
        assert_eq!(problem["errors"][0]["path"], path, "{email} {password:.20}");
        assert_eq!(problem["errors"][0]["code"], code, "{email} {password:.20}");
    }
    let no_email = home.set(&owner, json!({"password": PASSWORD})).await;
    assert_eq!(body(no_email).await["errors"][0]["path"], "/email");
    for malformed in ["", "[]", r#"{"email":"a@b","password":"x","more":1}"#] {
        let refused = home.owner(&owner, "PUT", ACCOUNT, malformed).await;
        assert_code(refused, StatusCode::BAD_REQUEST, "malformed").await;
    }
    assert_eq!(home.ways().await, only_link());
}

// Given passwords at the limits: twelve characters, spaces at both ends, 1,024 bytes
// When each is set and used
// Then it signs in exactly as typed, and not without its spaces
#[tokio::test(start_paused = true)]
async fn a_password_is_taken_exactly_as_typed() {
    let home = Home::new();
    let owner = home.pair().await;
    let long = "é".repeat(512);
    let mut current = None;
    for password in ["twelve chars", long.as_str(), " spaces around "] {
        let account = json!({"email": EMAIL, "password": password, "current_password": current});
        let set = home.set(&owner, account).await;
        assert_eq!(set.status(), StatusCode::OK);
        cookie_of(&home.sign_in(EMAIL, password).await);
        current = Some(password);
    }
    let trimmed = home.sign_in(EMAIL, "spaces around").await;
    assert_code(trimmed, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

// Given the password on and a browser that did not come through the terminal's link
// When it changes the password without the current one, with a wrong one, then with the right one
// Then the first two change nothing, and the last keeps the e-mail when none is given
#[tokio::test(start_paused = true)]
async fn changing_the_password_asks_for_the_current_one() {
    let (home, owner) = Home::with_password().await;
    let phone = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    let tablet = home.pair_from(&owner).await;
    for browser in [&phone, &tablet] {
        assert_eq!(
            home.admin(browser).await["password"],
            json!({
                "on": true, "allowed_here": true, "current_password_needed": true,
                "replace_seconds_left": null
            })
        );
        let missing = home.set(browser, json!({"password": OTHER})).await;
        assert_eq!(missing.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let problem = body(missing).await;
        assert_eq!(problem["errors"][0]["path"], "/current_password");
        let wrong = home
            .set(
                browser,
                json!({"password": OTHER, "current_password": "not the current one"}),
            )
            .await;
        assert_code(wrong, StatusCode::FORBIDDEN, "wrong_current_password").await;
    }
    assert!(home.signed_in(&owner).await);
    let done = home
        .set(
            &phone,
            json!({"password": OTHER, "current_password": PASSWORD}),
        )
        .await;
    assert_eq!(done.status(), StatusCode::OK);
    let old = home.sign_in(EMAIL, PASSWORD).await;
    assert_code(old, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    cookie_of(&home.sign_in(EMAIL, OTHER).await);
}

// Given a forgotten password
// When a link made in the terminal opens a browser, which sets another account
// Then the current password is not asked for, and only the new account signs in
#[tokio::test(start_paused = true)]
async fn the_terminals_link_replaces_a_forgotten_password() {
    let (home, _) = Home::with_password().await;
    let back = home.pair().await;
    assert_eq!(
        home.admin(&back).await["password"]["current_password_needed"],
        false
    );
    let done = home
        .set(
            &back,
            json!({"email": "new@example.org", "password": OTHER}),
        )
        .await;
    assert_eq!(done.status(), StatusCode::OK);
    let old = home.sign_in(EMAIL, OTHER).await;
    assert_code(old, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    cookie_of(&home.sign_in("new@example.org", OTHER).await);
}

// Given a session opened by the terminal's link
// When it replaces the password once, then tries again; or tries after ten minutes; or turns the
//   password off and on
// Then only one replacement goes without the current password, and only within ten minutes; the
//   current password still works, and so does a new link
#[tokio::test(start_paused = true)]
async fn the_terminals_right_serves_once_and_ends_after_ten_minutes() {
    let (home, owner) = Home::with_password().await;
    let aged = |cookie: &str, minutes: i64| {
        let hash = hex::encode(Sha256::digest(cookie.split_once('=').unwrap().1.as_bytes()));
        let changed = Connection::open(home.dir.path().join("browser.db"))
            .unwrap()
            .execute(
                "UPDATE browser_sessions SET created_at = ?1 WHERE hash = ?2",
                params![now_ms() - minutes * 60_000, hash],
            )
            .unwrap();
        assert_eq!(changed, 1);
    };
    let needs_current = async |cookie: &str| {
        let state = home.admin(cookie).await;
        assert_eq!(state["password"]["current_password_needed"], true);
        assert_eq!(state["password"]["replace_seconds_left"], Value::Null);
        for refused in [
            home.set(cookie, json!({"password": PASSWORD})).await,
            home.off(cookie, json!({})).await,
        ] {
            assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(
                body(refused).await["errors"][0]["path"],
                "/current_password"
            );
        }
    };
    // The first password was no replacement: the right is still there, then used up.
    let left = home.admin(&owner).await["password"]["replace_seconds_left"].clone();
    assert!((590..=600).contains(&left.as_i64().unwrap()), "{left}");
    assert_eq!(
        home.set(&owner, json!({"password": OTHER})).await.status(),
        StatusCode::OK
    );
    needs_current(&owner).await;
    let with_current = json!({"password": PASSWORD, "current_password": OTHER});
    assert_eq!(
        home.set(&owner, with_current).await.status(),
        StatusCode::OK
    );

    let late = home.pair().await;
    aged(&late, 9);
    let left = home.admin(&late).await["password"]["replace_seconds_left"].clone();
    assert!((50..=60).contains(&left.as_i64().unwrap()), "{left}");
    aged(&late, 10);
    needs_current(&late).await;

    // Turning it off uses the right too; the next password is a first one, from any browser.
    let back = home.pair().await;
    assert_eq!(
        home.off(&back, json!({})).await.status(),
        StatusCode::NO_CONTENT
    );
    let first = home
        .set(&late, json!({"email": EMAIL, "password": PASSWORD}))
        .await;
    assert_eq!(first.status(), StatusCode::OK);
    needs_current(&back).await;
}

// Given a home listening on every address, with a public HTTPS address and the password on
// When a browser comes straight to the machine: at its private address, under the public name on
//   the machine's own port, with no host or two
// Then it gets the link only and no password is taken, set or used there, whatever `Origin` says;
//   at the public address all of it works
#[tokio::test(start_paused = true)]
async fn a_direct_visit_gets_the_link_only() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::over(dir, &config("0.0.0.0:8711", Some("https://bosco.example")));
    let owner = home.pair().await;
    let account = json!({"email": EMAIL, "password": PASSWORD}).to_string();
    let from = [192, 168, 1, 20];
    let as_owner = [
        ("cookie", owner.as_str()),
        ("origin", "https://bosco.example"),
        ("x-assistant-request", "1"),
    ];
    let direct = [
        "192.168.1.5:8711",
        "127.0.0.1:8711",
        "bosco.example:8711",
        "x@bosco.example",
        "",
    ];
    for host in direct {
        let headers = [&as_owner[..], &[("host", host)]].concat();
        let state = body(home.send(from, "GET", ADMIN, "", &headers).await).await;
        assert_eq!(state["password"]["allowed_here"], false, "{host}");
        let refused = home.send(from, "PUT", ACCOUNT, &account, &headers).await;
        assert_code(refused, StatusCode::CONFLICT, "plain_http").await;
    }
    for host in ["bosco.example", "Bosco.Example:443"] {
        let headers = [&as_owner[..], &[("host", host)]].concat();
        let state = body(home.send(from, "GET", ADMIN, "", &headers).await).await;
        assert_eq!(state["password"]["allowed_here"], true, "{host}");
    }
    let on = home.send(from, "PUT", ACCOUNT, &account, &as_owner).await;
    assert_eq!(on.status(), StatusCode::OK);
    let phone = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    for host in direct {
        let host = ("host", host);
        let ways = home.send(from, "GET", WAYS, "", &[host]).await;
        assert_eq!(body(ways).await, only_link(), "{host:?}");
        for origin in ["http://192.168.1.5:8711", "https://bosco.example"] {
            let headers = [host, ("origin", origin)];
            let refused = home.send(from, "POST", SIGN_IN, &account, &headers).await;
            assert_code(refused, StatusCode::NOT_FOUND, "not_found").await;
        }
        let headers = [&as_owner[1..], &[host, ("cookie", phone.as_str())]].concat();
        let current = json!({"current_password": PASSWORD}).to_string();
        let refused = home.send(from, "POST", OFF, &current, &headers).await;
        assert_code(refused, StatusCode::CONFLICT, "plain_http").await;
    }
    let two = [("host", "bosco.example"), ("host", "192.168.1.5:8711")];
    let ways = home.send(from, "GET", WAYS, "", &two).await;
    assert_eq!(body(ways).await, only_link());
    assert_eq!(home.ways().await, link_and_password());
}

// Given a stranger who used up the tries of the address he shares with the owner
// When the owner opens a new link from there, and a stranger tries links until refused
// Then the page, the ways and the link still answer; and links in turn keep nobody else out
#[tokio::test(start_paused = true)]
async fn password_tries_never_use_up_the_links_budget() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    let config = config("127.0.0.1:8711", None);
    let state = HostState::new(
        engine.clone(),
        dir.path().join("browser.db"),
        TOKEN.into(),
        &config,
    )
    .unwrap()
    .with_assistant_dirs(&host_dirs(dir.path()))
    .with_public_budget(3, Duration::from_secs(60));
    let home = Home {
        app: router(state),
        engine,
        origin: ORIGIN.into(),
        dir,
    };
    for _ in 0..3 {
        let off = home.sign_in(EMAIL, OTHER).await;
        assert_eq!(off.status(), StatusCode::NOT_FOUND);
    }
    let over = home.sign_in(EMAIL, OTHER).await;
    assert_code(over, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
    let page = home.send([127, 0, 0, 1], "GET", "/", "", &[]).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(home.ways().await, only_link());
    home.pair().await;
    for _ in 0..2 {
        let wrong = home.exchange("wrong").await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    }
    let over = home.exchange("wrong").await;
    assert_code(over, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
    assert_eq!(home.ways().await, only_link());
}

// Given several browsers and a pending link
// When the password is turned on, then changed
// Then turning it on disconnects nobody, and changing it leaves only the browser that did
#[tokio::test(start_paused = true)]
async fn changing_the_password_disconnects_the_other_browsers() {
    let home = Home::new();
    let owner = home.pair().await;
    let phone = home.pair().await;
    let on = home
        .set(&owner, json!({"email": EMAIL, "password": PASSWORD}))
        .await;
    assert_eq!(
        body(on).await,
        json!({"disconnected": 0, "links_cancelled": 0})
    );
    assert!(home.signed_in(&phone).await);
    let laptop = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    let pending = home.store().mint_code(now_ms()).unwrap();
    let changed = home.set(&owner, json!({"password": OTHER})).await;
    assert_eq!(
        body(changed).await,
        json!({"disconnected": 2, "links_cancelled": 1})
    );
    assert!(home.signed_in(&owner).await);
    for gone in [&phone, &laptop] {
        assert!(!home.signed_in(gone).await);
    }
    assert_eq!(
        home.exchange(&pending).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

// Given the password on
// When a browser turns it off, without the current password, then with it
// Then the first is refused; after the second the password signs nobody in, connected browsers
//   stay, the link still works, and turning it off again finds nothing
#[tokio::test(start_paused = true)]
async fn turning_the_password_off_closes_that_way_only() {
    let (home, owner) = Home::with_password().await;
    let phone = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    // Otherwise turning it off and on again would change it without the current one.
    let missing = home.off(&phone, json!({})).await;
    assert_eq!(missing.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let wrong = home.off(&phone, json!({"current_password": OTHER})).await;
    assert_code(wrong, StatusCode::FORBIDDEN, "wrong_current_password").await;
    assert_eq!(home.ways().await, link_and_password());
    let done = home
        .off(&phone, json!({"current_password": PASSWORD}))
        .await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(home.ways().await, only_link());
    let refused = home.sign_in(EMAIL, PASSWORD).await;
    assert_code(refused, StatusCode::NOT_FOUND, "not_found").await;
    for kept in [&owner, &phone] {
        assert!(home.signed_in(kept).await);
    }
    home.pair().await;
    let again = home.off(&owner, json!({})).await;
    assert_code(again, StatusCode::NOT_FOUND, "not_found").await;
}

// Given a home reached at each kind of address
// When its owner turns the password on
// Then plain HTTP is refused at a public address or under a name, and allowed on the machine, on
//   private and Tailscale addresses, and over HTTPS
#[tokio::test(start_paused = true)]
async fn plain_http_at_a_public_address_refuses_the_password() {
    for (listen, origin, allowed) in [
        ("127.0.0.1:8711", None, true),
        ("[::1]:8711", None, true),
        ("10.1.2.3:8711", None, true),
        ("172.31.0.4:8711", None, true),
        ("192.168.1.4:8711", None, true),
        ("100.64.0.10:8711", None, true),
        ("[fd7a:115c:a1e0::1]:8711", None, true),
        ("127.0.0.1:8711", Some("https://bosco.example"), true),
        ("127.0.0.1:8711", Some("http://localhost:9000"), true),
        ("127.0.0.1:8711", Some("http://192.168.1.4:9000"), true),
        ("203.0.113.5:8711", None, false),
        ("172.32.0.4:8711", None, false),
        ("100.128.0.1:8711", None, false),
        ("[2001:db8::1]:8711", None, false),
        ("[::ffff:203.0.113.5]:8711", None, false),
        ("127.0.0.1:8711", Some("http://bosco.example"), false),
        ("127.0.0.1:8711", Some("http://10.0.0.1.example"), false),
    ] {
        let home = Home::over(tempfile::tempdir().unwrap(), &config(listen, origin));
        let owner = home.pair().await;
        let label = format!("{listen} {origin:?}");
        assert_eq!(
            home.admin(&owner).await["password"]["allowed_here"],
            allowed,
            "{label}"
        );
        let answer = home
            .set(&owner, json!({"email": EMAIL, "password": PASSWORD}))
            .await;
        if allowed {
            assert_eq!(answer.status(), StatusCode::OK, "{label}");
            assert_eq!(home.ways().await, link_and_password(), "{label}");
        } else {
            assert_code(answer, StatusCode::CONFLICT, "plain_http").await;
            assert_eq!(home.ways().await, only_link(), "{label}");
        }
    }
}

// Given a password turned on at a private address
// When the home is then served over plain HTTP at a public one
// Then the password is not offered and signs nobody in there, can still be turned off, and works
//   again at a private address
#[tokio::test(start_paused = true)]
async fn a_password_is_not_taken_over_plain_http_after_a_move() {
    let (home, owner) = Home::with_password().await;
    let phone = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    let home = home.restarted(&config("203.0.113.5:8711", None));
    assert_eq!(home.ways().await, only_link());
    let refused = home.sign_in(EMAIL, PASSWORD).await;
    assert_code(refused, StatusCode::NOT_FOUND, "not_found").await;
    // Turning it off would send the current password in clear, where one is asked for.
    let clear = home
        .off(&phone, json!({"current_password": PASSWORD}))
        .await;
    assert_code(clear, StatusCode::CONFLICT, "plain_http").await;
    let state = home.admin(&owner).await;
    assert_eq!(state["password"]["on"], true);
    assert_eq!(state["password"]["allowed_here"], false);
    let home = home.restarted(&config("192.168.1.4:8711", None));
    cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    let home = home.restarted(&config("203.0.113.5:8711", None));
    // The terminal link asks for none; one given all the same is not read either.
    let given = home
        .off(&owner, json!({"current_password": PASSWORD}))
        .await;
    assert_code(given, StatusCode::CONFLICT, "plain_http").await;
    let off = home.off(&owner, json!({})).await;
    assert_eq!(off.status(), StatusCode::NO_CONTENT);
}

// Given the read-only bearer, a browser without the request header, one at another origin, and
//   no credential
// When they reach the routes that manage the password, or a foreign page the public one
// Then each is refused and the account does not change
#[tokio::test(start_paused = true)]
async fn only_a_connected_browser_manages_the_password() {
    let (home, owner) = Home::with_password().await;
    let bearer = format!("Bearer {TOKEN}");
    let account = json!({"password": OTHER}).to_string();
    let from = [127, 0, 0, 1];
    for (method, path) in [("GET", ADMIN), ("PUT", ACCOUNT), ("POST", OFF)] {
        let as_bearer = home
            .send(
                from,
                method,
                path,
                &account,
                &[
                    ("authorization", bearer.as_str()),
                    ("origin", ORIGIN),
                    ("x-assistant-request", "1"),
                ],
            )
            .await;
        assert_code(as_bearer, StatusCode::FORBIDDEN, "owner_only").await;
        let nobody = home.send(from, method, path, &account, &[]).await;
        assert_code(nobody, StatusCode::UNAUTHORIZED, "unauthenticated").await;
        if method == "GET" {
            continue;
        }
        let cookie = ("cookie", owner.as_str());
        let marked = ("x-assistant-request", "1");
        for (headers, code) in [
            (vec![cookie, ("origin", ORIGIN)], "csrf"),
            (vec![cookie, marked], "origin"),
            (
                vec![cookie, marked, ("origin", "http://evil.example")],
                "origin",
            ),
        ] {
            let refused = home.send(from, method, path, &account, &headers).await;
            assert_code(refused, StatusCode::FORBIDDEN, code).await;
        }
    }
    let body = json!({"email": EMAIL, "password": PASSWORD}).to_string();
    let foreign = [("origin", "http://evil.example")];
    let refused = home.send(from, "POST", SIGN_IN, &body, &foreign).await;
    assert_code(refused, StatusCode::FORBIDDEN, "origin").await;
    // Unlike a link, a password is taken from a page only.
    let script = home.send(from, "POST", SIGN_IN, &body, &[]).await;
    assert_code(script, StatusCode::FORBIDDEN, "origin").await;
    let own = [("origin", ORIGIN)];
    let malformed = home.send(from, "POST", SIGN_IN, "{}", &own).await;
    assert_code(malformed, StatusCode::BAD_REQUEST, "malformed").await;
}

// Given a database with an account and a browser signed in with it
// When release 0.11.0 opens it with its own SQL, pairs, revokes everything, and this version
//   comes back
// Then the tables it knows are as it made them, both read each other's browsers, and the
//   account is still there
#[tokio::test(start_paused = true)]
async fn the_previous_release_can_use_a_database_with_an_account() {
    let (home, _) = Home::with_password().await;
    let phone = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    let old = Connection::open(home.dir.path().join("browser.db")).unwrap();
    for (table, created) in OLD_TABLES {
        let sql: String = old
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sql, created);
    }
    let sha = |secret: &str| hex::encode(Sha256::digest(secret.as_bytes()));
    let secret = phone.split_once('=').unwrap().1;
    let known: bool = old
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM browser_sessions WHERE hash = ?1 AND expires_at > ?2)",
            params![sha(secret), now_ms()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(known);
    old.execute(
        "INSERT INTO browser_sessions VALUES (?1, ?2, ?3)",
        params![sha("old-secret"), now_ms(), now_ms() + SESSION_TTL],
    )
    .unwrap();
    old.execute(
        "INSERT INTO browser_devices (hash, id, name, last_used_at) VALUES (?1, ?2, ?3, ?4)",
        params![sha("old-secret"), "old-id", None::<String>, now_ms()],
    )
    .unwrap();
    let by_old = "assistant_session=old-secret";
    assert_eq!(home.devices(by_old).await[0]["opened_with"], Value::Null);
    // How it was opened is not known, so it is not taken for the terminal's link.
    assert_eq!(
        home.admin(by_old).await["password"]["current_password_needed"],
        true
    );
    old.execute("DELETE FROM browser_sessions", []).unwrap();
    old.execute("DELETE FROM browser_devices", []).unwrap();
    assert!(!home.signed_in(&phone).await);
    assert!(
        home.signed_in(&cookie_of(&home.sign_in(EMAIL, PASSWORD).await))
            .await
    );
}

// Given a health report before and after the password is turned on
// When it is read
// Then it says whether the option is on, and nothing about the account
#[tokio::test(start_paused = true)]
async fn health_says_only_whether_the_password_is_on() {
    let home = Home::new();
    let bearer = format!("Bearer {TOKEN}");
    let detail = async || {
        let headers = [("authorization", bearer.as_str())];
        let read = home
            .send([127, 0, 0, 1], "GET", "/api/v1/health/detail", "", &headers)
            .await;
        body(read).await
    };
    assert_eq!(detail().await["password_sign_in"], false);
    let owner = home.pair().await;
    home.set(&owner, json!({"email": EMAIL, "password": PASSWORD}))
        .await;
    let report = detail().await;
    assert_eq!(report["password_sign_in"], true);
    let report = report.to_string().to_lowercase();
    for hidden in ["example.org", "marker words", "argon2"] {
        assert!(!report.contains(hidden), "{report}");
    }
}

// Given every route of the feature, used well and badly, with all logs kept
// When their answers, the logs and the stored file are searched
// Then the password is nowhere, and neither the e-mail nor the hash is answered or logged
#[tokio::test(start_paused = true)]
async fn the_account_is_never_answered_or_logged() {
    let logs = logs::Capture::start();
    let (home, owner) = Home::with_password().await;
    let phone = cookie_of(&home.sign_in(EMAIL, PASSWORD).await);
    let mut answered = String::new();
    for answer in [
        home.sign_in(EMAIL, OTHER).await,
        home.sign_in("marker@example.org", PASSWORD).await,
        home.set(&phone, json!({"password": OTHER})).await,
        home.set(
            &phone,
            json!({"password": "marker", "current_password": PASSWORD}),
        )
        .await,
        home.set(
            &phone,
            json!({"password": OTHER, "current_password": OTHER}),
        )
        .await,
        home.set(
            &owner,
            json!({"email": "marker without at", "password": OTHER}),
        )
        .await,
        home.set(&owner, json!({"password": OTHER})).await,
        home.owner(&owner, "GET", ADMIN, "").await,
        home.owner(&owner, "GET", "/api/v1/admin/devices", "").await,
        home.send([127, 0, 0, 1], "GET", WAYS, "", &[]).await,
        home.off(&owner, json!({"current_password": OTHER})).await,
    ] {
        answered.push_str(&format!("{:?}", answer.headers()));
        answered.push_str(&text(answer).await);
    }
    let logged = logs.text();
    for (what, said) in [("answers", &answered), ("logs", &logged)] {
        let said = said.to_lowercase();
        for hidden in ["marker", "argon2id"] {
            assert!(!said.contains(hidden), "{hidden} in the {what}");
        }
    }
    for entry in std::fs::read_dir(home.dir.path()).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        for password in [PASSWORD, OTHER] {
            assert!(
                !bytes
                    .windows(password.len())
                    .any(|window| window == password.as_bytes())
            );
        }
    }
}
