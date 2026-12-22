//! The paired browsers seen and managed from the owner's page: minting, cancelling and using a
//! pairing link, listing the browsers, disconnecting one or all the others, and sharing
//! `browser.db` with a release that knows none of this.

use std::path::PathBuf;

use assistant::pairing::{CODE_TTL, PairingStore, SESSION_TTL};
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const DEVICES: &str = "/api/v1/admin/devices";
const LINKS: &str = "/api/v1/admin/devices/links";
const OTHERS: &str = "/api/v1/admin/devices/disconnect-others";
const ANDROID: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

/// The schema and statements of `browser.db` as release 0.11.0 has them, word for word.
const OLD_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pairing_codes (hash TEXT PRIMARY KEY, expires_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS browser_sessions (hash TEXT PRIMARY KEY, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL);";
const OLD_INSERT_SESSION: &str = "INSERT INTO browser_sessions VALUES (?1, ?2, ?3)";
const OLD_INSERT_CODE: &str = "INSERT INTO pairing_codes VALUES (?1, ?2)";
const OLD_EXPIRY: &str =
    "SELECT expires_at FROM browser_sessions WHERE hash = ?1 AND expires_at > ?2";

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn sha(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

fn secret_of(cookie: &str) -> &str {
    cookie.split_once('=').unwrap().1
}

struct Home {
    dir: tempfile::TempDir,
    app: axum::Router,
}

impl Home {
    fn new() -> Self {
        Self::over(tempfile::tempdir().unwrap())
    }

    fn over(dir: tempfile::TempDir) -> Self {
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state =
            HostState::new(engine, dir.path().join("browser.db"), TOKEN.into(), &config).unwrap();
        Self {
            app: router(state),
            dir,
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("browser.db")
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

    async fn owner(&self, cookie: &str, method: &str, path: &str) -> Response {
        self.send(
            method,
            path,
            "",
            &[
                ("cookie", cookie),
                ("origin", ORIGIN),
                ("x-assistant-request", "1"),
            ],
        )
        .await
    }

    async fn exchange(&self, code: &str, agent: Option<&str>) -> Response {
        let mut headers = vec![("origin", ORIGIN)];
        headers.extend(agent.map(|agent| ("user-agent", agent)));
        let body = json!({ "code": code }).to_string();
        self.send("POST", "/api/v1/pair/exchange", &body, &headers)
            .await
    }

    /// Pairs a browser from the command line's code and returns its `Cookie` header.
    async fn pair(&self, agent: Option<&str>) -> String {
        let code = PairingStore::open(&self.db())
            .unwrap()
            .mint_code(now_ms())
            .unwrap();
        self.pair_with(&code, agent).await
    }

    async fn pair_with(&self, code: &str, agent: Option<&str>) -> String {
        let response = self.exchange(code, agent).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        cookie.split_once("; ").unwrap().0.to_owned()
    }

    async fn link(&self, cookie: &str) -> Value {
        let response = self.owner(cookie, "POST", LINKS).await;
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        body(response).await
    }

    async fn list(&self, cookie: &str) -> Value {
        let response = self.owner(cookie, "GET", DEVICES).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        body(response).await
    }

    async fn signed_in(&self, cookie: &str) -> bool {
        match self
            .send("GET", "/api/v1/session", "", &[("cookie", cookie)])
            .await
            .status()
        {
            StatusCode::OK => true,
            StatusCode::UNAUTHORIZED => false,
            other => panic!("unexpected status {other}"),
        }
    }
}

async fn body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

async fn assert_code(response: Response, status: StatusCode, code: &str) {
    assert_eq!(response.status(), status);
    assert_eq!(body(response).await["code"], code);
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// The device of `list` that is not the current one.
fn other(list: &Value) -> &Value {
    let devices = list["devices"].as_array().unwrap();
    devices
        .iter()
        .find(|device| device["current"] == false)
        .unwrap()
}

// Given a paired browser
// When it mints a link and another browser opens it, twice
// Then the first use pairs that browser, the second is refused, and the link is no longer pending
#[tokio::test]
async fn a_link_minted_from_the_page_pairs_one_browser_once() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let link = home.link(&owner).await;
    let left = link["expires_in_seconds"].as_i64().unwrap();
    assert!((CODE_TTL / 1000 - 5..=CODE_TTL / 1000).contains(&left));
    let listed = home.list(&owner).await;
    assert_eq!(listed["pending_links"][0]["id"], link["id"]);
    assert!(!listed.to_string().contains(text(&link["code"])));
    assert!(!listed.to_string().contains(&sha(text(&link["code"]))));
    assert_ne!(link["id"], sha(text(&link["code"])));

    let phone = home.pair_with(text(&link["code"]), Some(ANDROID)).await;
    assert!(home.signed_in(&phone).await);
    let replay = home.exchange(text(&link["code"]), Some(ANDROID)).await;
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
    let refused = body(replay).await.to_string();
    assert!(!refused.contains(text(&link["code"])));
    assert_eq!(home.list(&owner).await["pending_links"], json!([]));
}

// Given a link minted from the page whose five minutes have passed
// When it is opened
// Then it is refused and no longer listed
#[tokio::test]
async fn an_expired_link_pairs_nobody_and_is_not_listed() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let link = home.link(&owner).await;
    let changed = Connection::open(home.db())
        .unwrap()
        .execute("UPDATE pairing_codes SET expires_at = ?1", [now_ms() - 1])
        .unwrap();
    assert_eq!(changed, 1);
    assert_eq!(home.list(&owner).await["pending_links"], json!([]));
    let late = home.exchange(text(&link["code"]), None).await;
    assert_code(late, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

// Given a pending link
// When the owner cancels it, then again
// Then it pairs nobody, and the second cancellation finds nothing; other links are untouched
#[tokio::test]
async fn a_pending_link_can_be_cancelled() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let kept = home.link(&owner).await;
    let dropped = home.link(&owner).await;
    let path = format!("{LINKS}/{}", text(&dropped["id"]));
    let done = home.owner(&owner, "DELETE", &path).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_code(
        home.owner(&owner, "DELETE", &path).await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    let refused = home.exchange(text(&dropped["code"]), None).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    home.pair_with(text(&kept["code"]), None).await;
}

// Given links minted by the page and by the command line
// When more than sixteen are pending
// Then only the sixteen most recent remain, as for the command line alone
#[tokio::test]
async fn at_most_sixteen_links_are_pending() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let first = home.link(&owner).await;
    for _ in 0..16 {
        home.link(&owner).await;
    }
    let listed = home.list(&owner).await;
    assert_eq!(listed["pending_links"].as_array().unwrap().len(), 16);
    let refused = home.exchange(text(&first["code"]), None).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

// Given two paired browsers
// When one lists them
// Then each has a readable name, its dates and which one is current, and an identifier that is
//   neither the cookie's secret nor what is stored of it
#[tokio::test]
async fn paired_browsers_are_listed_without_their_secrets() {
    let home = Home::new();
    let owner = home
        .pair(Some(
            "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
        ))
        .await;
    let phone = home.pair(Some(ANDROID)).await;
    let listed = home.list(&owner).await;
    let devices = listed["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0]["current"], true);
    assert_eq!(devices[0]["name"], "Firefox sur Linux");
    assert_eq!(devices[1]["current"], false);
    assert_eq!(devices[1]["name"], "Chrome sur Android");
    for device in devices {
        for date in ["paired_at", "last_used_at", "expires_at"] {
            assert!(text(&device[date]).contains('T'), "{date}: {device}");
        }
    }
    for cookie in [&owner, &phone] {
        let secret = secret_of(cookie);
        for hidden in [secret.to_owned(), sha(secret)] {
            assert!(!listed.to_string().contains(&hidden));
        }
    }
    assert_eq!(other(&home.list(&phone).await)["name"], "Firefox sur Linux");
}

// Given browsers describing themselves with a very long text, HTML, or control characters
// When they are paired
// Then the listed name is one of the page's own words or absent, and nothing they sent is stored
#[tokio::test]
async fn a_hostile_description_never_reaches_the_name() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let long = format!("{}Chrome/1 Android", "A".repeat(20_000));
    for (agent, name) in [
        (long.as_str(), Value::Null),
        ("<img src=x onerror=alert(1)>", Value::Null),
        (
            "<b>Chrome/1</b> Android \"><script>alert(1)</script>",
            json!("Chrome sur Android"),
        ),
        ("Chrome/1\tAndroid\tplanted", json!("Chrome sur Android")),
        ("Chrome/1 Android \u{202e}\u{e9}", Value::Null),
    ] {
        let paired = home.pair(Some(agent)).await;
        let listed = home.list(&owner).await;
        assert_eq!(other(&listed)["name"], name, "{agent:.40}");
        let gone = format!("{DEVICES}/{}", text(&other(&listed)["id"]));
        home.owner(&owner, "DELETE", &gone).await;
        assert!(!home.signed_in(&paired).await);
    }
    // A header may not carry these at all; the ones it can are checked above.
    let stored = std::fs::read(home.db()).unwrap();
    for planted in ["onerror", "<script>", "planted", "AAAAAAAA"] {
        assert!(
            !stored
                .windows(planted.len())
                .any(|window| window == planted.as_bytes())
        );
    }
}

// Given a browser last used at a known time
// When it makes requests
// Then the time moves only once some minutes have passed, never on each request
#[tokio::test]
async fn last_use_is_written_at_most_once_per_some_minutes() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let read = || async { home.list(&owner).await["devices"][0]["last_used_at"].clone() };
    let set = |at: i64| {
        Connection::open(home.db())
            .unwrap()
            .execute("UPDATE browser_devices SET last_used_at = ?1", [at])
            .unwrap()
    };
    let recent = now_ms() - 60_000;
    assert_eq!(set(recent), 1);
    let before = read().await;
    assert!(home.signed_in(&owner).await);
    assert_eq!(read().await, before);
    set(now_ms() - 10 * 60_000);
    let after = read().await;
    assert!(text(&after) > text(&before), "{after} {before}");
    // A clock set back does not freeze the time in the future.
    set(now_ms() + 24 * 3_600_000);
    let again = read().await;
    assert!(text(&again) < text(&json!("2100")));
    let shown =
        time::OffsetDateTime::parse(text(&again), &time::format_description::well_known::Rfc3339)
            .unwrap();
    assert!(
        (time::OffsetDateTime::now_utc() - shown)
            .whole_minutes()
            .abs()
            < 2
    );
}

// Given two paired browsers and a pending link
// When one disconnects the other
// Then the other is refused at its next request, the first stays, and the link, which the
//   disconnected browser may have minted, is cancelled too
#[tokio::test]
async fn disconnecting_a_device_refuses_its_next_request() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let phone = home.pair(None).await;
    let link = home.link(&phone).await;
    let id = text(&other(&home.list(&owner).await)["id"]).to_owned();
    let path = format!("{DEVICES}/{id}");
    let done = home.owner(&owner, "DELETE", &path).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert!(!home.signed_in(&phone).await);
    assert!(home.signed_in(&owner).await);
    let refused = home.exchange(text(&link["code"]), None).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    // Revoked, it can do nothing more here, minting included.
    for (method, path) in [("POST", LINKS), ("POST", OTHERS), ("GET", DEVICES)] {
        let response = home.owner(&phone, method, path).await;
        assert_code(response, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    }
    let again = home.owner(&owner, "DELETE", &path).await;
    assert_code(again, StatusCode::NOT_FOUND, "not_found").await;
}

// Given the current browser's own identifier, or something that identifies no browser
// When it asks to disconnect it
// Then it is told to sign out instead, or that there is none, and stays signed in; a session's
//   secret or stored hash is no identifier
#[tokio::test]
async fn the_current_device_is_signed_out_by_logout_only() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let id = text(&home.list(&owner).await["devices"][0]["id"]).to_owned();
    let own = home
        .owner(&owner, "DELETE", &format!("{DEVICES}/{id}"))
        .await;
    assert_code(own, StatusCode::CONFLICT, "current_device").await;
    let secret = secret_of(&owner);
    for id in [secret.to_owned(), sha(secret), "%FF".into(), "x".into()] {
        let response = home
            .owner(&owner, "DELETE", &format!("{DEVICES}/{id}"))
            .await;
        assert_code(response, StatusCode::NOT_FOUND, "not_found").await;
    }
    assert!(home.signed_in(&owner).await);
    let out = home.owner(&owner, "POST", "/api/v1/logout").await;
    assert_eq!(out.status(), StatusCode::NO_CONTENT);
    assert!(!home.signed_in(&owner).await);
}

// Given three paired browsers and links pending from the page and the command line
// When one disconnects all the others
// Then it alone stays signed in and no pending link pairs anybody
#[tokio::test]
async fn disconnecting_the_others_cancels_every_pending_link() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let others = [home.pair(None).await, home.pair(None).await];
    let minted = home.link(&owner).await;
    let printed = PairingStore::open(&home.db())
        .unwrap()
        .mint_code(now_ms())
        .unwrap();
    let response = home.owner(&owner, "POST", OTHERS).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body(response).await,
        json!({"disconnected": 2, "links_cancelled": 2})
    );
    for cookie in &others {
        assert!(!home.signed_in(cookie).await);
    }
    for code in [text(&minted["code"]), printed.as_str()] {
        let refused = home.exchange(code, None).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    let listed = home.list(&owner).await;
    assert_eq!(listed["devices"].as_array().unwrap().len(), 1);
    assert_eq!(listed["pending_links"], json!([]));
}

// Given the read-only bearer, a browser without the request header, one at another origin, and
//   no credential
// When they call any route of the devices, the list included
// Then each is refused, and nothing is minted, cancelled or disconnected
#[tokio::test]
async fn only_the_owners_page_reaches_the_devices() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let phone = home.pair(None).await;
    let link = home.link(&owner).await;
    let before = home.list(&owner).await;
    let one = format!("{DEVICES}/{}", text(&other(&before)["id"]));
    let cancel = format!("{LINKS}/{}", text(&link["id"]));
    let bearer = format!("Bearer {TOKEN}");
    for (method, path) in [
        ("GET", DEVICES),
        ("POST", LINKS),
        ("DELETE", cancel.as_str()),
        ("DELETE", one.as_str()),
        ("POST", OTHERS),
    ] {
        let as_bearer = home
            .send(
                method,
                path,
                "",
                &[
                    ("authorization", bearer.as_str()),
                    ("origin", ORIGIN),
                    ("x-assistant-request", "1"),
                ],
            )
            .await;
        assert_code(as_bearer, StatusCode::FORBIDDEN, "owner_only").await;
        let nobody = home.send(method, path, "", &[]).await;
        assert_code(nobody, StatusCode::UNAUTHORIZED, "unauthenticated").await;
        if method == "GET" {
            continue;
        }
        for (headers, code) in [
            (vec![("cookie", owner.as_str()), ("origin", ORIGIN)], "csrf"),
            (
                vec![("cookie", owner.as_str()), ("x-assistant-request", "1")],
                "origin",
            ),
            (
                vec![
                    ("cookie", owner.as_str()),
                    ("x-assistant-request", "1"),
                    ("origin", "http://evil.example"),
                ],
                "origin",
            ),
        ] {
            let response = home.send(method, path, "", &headers).await;
            assert_code(response, StatusCode::FORBIDDEN, code).await;
        }
    }
    let after = home.list(&owner).await;
    assert_eq!(after["devices"], before["devices"]);
    assert_eq!(after["pending_links"][0]["id"], link["id"]);
    assert_eq!(after["pending_links"].as_array().unwrap().len(), 1);
    assert!(home.signed_in(&phone).await);
}

// Given a browser.db written by release 0.11.0, with a paired browser and a printed link
// When this version opens it
// Then the browser stays signed in, listed without a name, and the link still pairs
#[tokio::test]
async fn browsers_paired_by_the_previous_release_stay_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let now = now_ms();
    {
        let db = Connection::open(dir.path().join("browser.db")).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        db.execute_batch(OLD_SCHEMA).unwrap();
        db.execute(
            OLD_INSERT_SESSION,
            params![sha("old-secret"), now - 1000, now + SESSION_TTL],
        )
        .unwrap();
        db.execute(OLD_INSERT_CODE, params![sha("old-code"), now + CODE_TTL])
            .unwrap();
    }
    let home = Home::over(dir);
    let old = "assistant_session=old-secret";
    assert!(home.signed_in(old).await);
    let listed = home.list(old).await;
    assert_eq!(listed["devices"][0]["name"], Value::Null);
    assert_eq!(listed["devices"][0]["current"], true);
    assert_eq!(listed["pending_links"].as_array().unwrap().len(), 1);
    let phone = home.pair_with("old-code", Some(ANDROID)).await;
    let id = text(&other(&home.list(&phone).await)["id"]).to_owned();
    let done = home
        .owner(&phone, "DELETE", &format!("{DEVICES}/{id}"))
        .await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert!(!home.signed_in(old).await);
}

// Given a browser.db this version wrote
// When release 0.11.0 opens it, pairs and revokes with its own SQL, and this version comes back
// Then both read each other's browsers, and what the older one revoked is gone here too
#[tokio::test]
async fn the_previous_release_can_use_a_database_this_version_wrote() {
    let home = Home::new();
    let owner = home.pair(Some(ANDROID)).await;
    let link = home.link(&owner).await;
    let now = now_ms();
    let old = Connection::open(home.db()).unwrap();
    old.execute_batch(OLD_SCHEMA).unwrap();
    let expires: i64 = old
        .query_row(OLD_EXPIRY, params![sha(secret_of(&owner)), now], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(expires > now);
    let spent = old
        .execute(
            "DELETE FROM pairing_codes WHERE hash = ?1",
            [sha(text(&link["code"]))],
        )
        .unwrap();
    assert_eq!(spent, 1);
    old.execute(OLD_INSERT_CODE, params![sha("old-code"), now + CODE_TTL])
        .unwrap();
    old.execute(
        OLD_INSERT_SESSION,
        params![sha("old-secret"), now, now + SESSION_TTL],
    )
    .unwrap();
    old.execute_batch(
        "DELETE FROM browser_sessions WHERE rowid IN (
            SELECT rowid FROM browser_sessions ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET 64
        );",
    )
    .unwrap();
    let listed = home.list("assistant_session=old-secret").await;
    assert_eq!(listed["devices"].as_array().unwrap().len(), 2);
    assert_eq!(listed["devices"][0]["name"], Value::Null);
    assert_eq!(other(&listed)["name"], "Chrome sur Android");
    // The older release's `pair --revoke-all`.
    old.execute("DELETE FROM browser_sessions", []).unwrap();
    old.execute("DELETE FROM pairing_codes", []).unwrap();
    assert!(!home.signed_in(&owner).await);
    let back = home.pair(None).await;
    let listed = home.list(&back).await;
    assert_eq!(listed["devices"].as_array().unwrap().len(), 1);
    // Nothing is kept about browsers that are no longer paired.
    let kept: i64 = old
        .query_row("SELECT count(*) FROM browser_devices", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

// Given a browser with a pending link, beside a terminal's code and another browser's link
// When it signs out, expires, or is evicted by a sixty-fifth pairing
// Then its link pairs nobody and is not listed, while the other two still pair
#[tokio::test]
async fn a_link_ends_with_the_browser_that_made_it() {
    for end in ["signed out", "expired", "evicted"] {
        let home = Home::new();
        let maker = home.pair(None).await;
        // The maker is the oldest session, so the first one evicted.
        Connection::open(home.db())
            .unwrap()
            .execute("UPDATE browser_sessions SET created_at = 1", [])
            .unwrap();
        let owner = home.pair(None).await;
        let doomed = home.link(&maker).await;
        let kept = home.link(&owner).await;
        let mut store = PairingStore::open(&home.db()).unwrap();
        let printed = store.mint_code(now_ms()).unwrap();
        match end {
            "signed out" => {
                let out = home.owner(&maker, "POST", "/api/v1/logout").await;
                assert_eq!(out.status(), StatusCode::NO_CONTENT);
                // In the same transaction: nothing else has run since.
                let left: i64 = Connection::open(home.db())
                    .unwrap()
                    .query_row("SELECT count(*) FROM pairing_codes", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(left, 2);
            }
            "expired" => {
                Connection::open(home.db())
                    .unwrap()
                    .execute(
                        "UPDATE browser_sessions SET expires_at = ?1 WHERE hash = ?2",
                        params![now_ms() - 1, sha(secret_of(&maker))],
                    )
                    .unwrap();
            }
            _ => {
                for _ in 0..63 {
                    home.pair(None).await;
                }
            }
        }
        assert!(!home.signed_in(&maker).await, "{end}");
        let refused = home.exchange(text(&doomed["code"]), None).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{end}");
        let listed = home.list(&owner).await;
        assert_eq!(
            listed["pending_links"].as_array().unwrap().len(),
            2,
            "{end}"
        );
        home.pair_with(text(&kept["code"]), None).await;
        home.pair_with(&printed, None).await;
    }
}

// Given codes printed by the terminal, one by the previous release, among sixteen pending
// When browsers mint more links, then the terminal one more code
// Then only links made by browsers are dropped, oldest first
#[tokio::test]
async fn a_browsers_links_never_evict_a_terminals_code() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let mut store = PairingStore::open(&home.db()).unwrap();
    let printed = store.mint_code(now_ms()).unwrap();
    Connection::open(home.db())
        .unwrap()
        .execute(
            OLD_INSERT_CODE,
            params![sha("old-code"), now_ms() + CODE_TTL],
        )
        .unwrap();
    let mut links = Vec::new();
    for _ in 0..16 {
        links.push(home.link(&owner).await);
    }
    let later = store.mint_code(now_ms()).unwrap();
    let listed = home.list(&owner).await;
    assert_eq!(listed["pending_links"].as_array().unwrap().len(), 16);
    for code in [printed.as_str(), "old-code", later.as_str()] {
        home.pair_with(code, None).await;
    }
    for link in &links[..3] {
        let refused = home.exchange(text(&link["code"]), None).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    home.pair_with(text(&links[3]["code"]), None).await;
}

// Given sixteen codes printed by the terminal
// When a browser asks for a link
// Then it is refused rather than given a dead link, and every code still pairs
#[tokio::test]
async fn a_link_is_refused_when_the_terminal_holds_every_place() {
    let home = Home::new();
    let owner = home.pair(None).await;
    let mut store = PairingStore::open(&home.db()).unwrap();
    let codes: Vec<String> = (0..16)
        .map(|_| store.mint_code(now_ms()).unwrap())
        .collect();
    let refused = home.owner(&owner, "POST", LINKS).await;
    assert_code(refused, StatusCode::CONFLICT, "too_many_links").await;
    for code in &codes {
        home.pair_with(code, None).await;
    }
}
