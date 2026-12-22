//! Signing in through the owner's OpenID Connect provider: its settings, linking an identity,
//! signing in with it, and everything that must be refused. Through the router as a browser
//! reaches it, with a small provider on loopback that signs its tokens.

use std::ffi::OsStr;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use assistant::pairing::PairingStore;
use assistant::public_access::PublicAccess;
use assistant::web::{HostConfig, HostState, router};
use assistant::{AssistantDirs, secrets, vault};
use assistant_engine::Engine;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use rusqlite::Connection;
use serde_json::{Value, json};
use tower::ServiceExt;

#[path = "support/provider.rs"]
mod provider;
#[path = "support/vault.rs"]
mod vault_support;

use provider::{CLIENT, Discovery, Provider, SECRET, Token, query};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const WAYS: &str = "/api/v1/sign-in";
const START: &str = "/api/v1/sign-in/oidc";
const CALLBACK: &str = "/api/v1/sign-in/oidc/callback";
const ADMIN: &str = "/api/v1/admin/sign-in";
const PROVIDER: &str = "/api/v1/admin/sign-in/oidc";
const CHECK: &str = "/api/v1/admin/sign-in/oidc/check";
const LINK: &str = "/api/v1/admin/sign-in/oidc/link";
const OFF: &str = "/api/v1/admin/sign-in/oidc/off";
const PASSWORD_OFF: &str = "/api/v1/admin/sign-in/password/off";
const DEVICES: &str = "/api/v1/admin/devices";
const VAULT_NAME: &str = "oidc_client_secret";
const EMAIL: &str = "owner@example.org";
const PASSWORD: &str = "four marker words here";
const OWNER: &str = "subject-of-the-owner";
const STRANGER: &str = "subject-of-someone-else";
const HERE: [u8; 4] = [127, 0, 0, 1];
const PROXY: [u8; 4] = [10, 9, 0, 4];
const SECRETS: &str = "/api/v1/admin/secrets";

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn config(listen: &str, public_origin: Option<&str>) -> HostConfig {
    HostConfig {
        listen: listen.parse().unwrap(),
        public_origin: public_origin.map(str::to_owned),
    }
}

fn loopback() -> HostConfig {
    config("127.0.0.1:8711", None)
}

/// A browser: the cookies it holds.
#[derive(Clone, Default)]
struct Browser {
    session: Option<String>,
    request: Option<String>,
}

struct Home {
    dir: tempfile::TempDir,
    app: axum::Router,
    engine: Engine,
    origin: String,
}

impl Home {
    fn new() -> Self {
        let home = Self::over(tempfile::tempdir().unwrap(), &loopback());
        vault_support::install_key(&home.dirs().config_dir, &home.key(), 7);
        home
    }

    fn dirs(&self) -> AssistantDirs {
        AssistantDirs::under(&self.dir.path().join("home")).unwrap()
    }

    fn key(&self) -> std::path::PathBuf {
        self.dir.path().join("key/vault.key")
    }

    fn over(dir: tempfile::TempDir, config: &HostConfig) -> Self {
        Self::with_budget(dir, config, 1000)
    }

    fn with_budget(dir: tempfile::TempDir, config: &HostConfig, budget: u32) -> Self {
        Self::hosted(dir, config, budget, |state| state)
    }

    /// The same home served again behind the proxy at `PROXY`.
    fn behind_the_proxy(self, config: &HostConfig) -> Self {
        Self::hosted(self.closed(), config, 1000, |state| {
            let trusted = vec!["10.9.0.4".parse().unwrap()];
            state.with_trusted_proxies(trusted, PublicAccess::default())
        })
    }

    fn hosted(
        dir: tempfile::TempDir,
        config: &HostConfig,
        budget: u32,
        change: impl FnOnce(HostState) -> HostState,
    ) -> Self {
        let dirs = AssistantDirs::under(&dir.path().join("home")).unwrap();
        dirs.create().unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), config)
            .unwrap()
            .with_public_budget(budget, Duration::from_secs(60))
            .with_assistant_dirs(&dirs);
        Self {
            app: router(change(state)),
            engine,
            origin: config.allowed_origins()[0].clone(),
            dir,
        }
    }

    fn closed(self) -> tempfile::TempDir {
        let Self {
            dir, app, engine, ..
        } = self;
        drop(app);
        engine.close();
        dir
    }

    /// The same home served again, at `config`.
    fn restarted(self, config: &HostConfig) -> Self {
        Self::over(self.closed(), config)
    }

    /// A home whose owner linked `OWNER` at `provider`, and the browser that did it.
    async fn linked(provider: &Provider) -> (Self, Browser) {
        let home = Self::new();
        let mut owner = home.pair().await;
        home.save(&owner, settings(provider)).await;
        assert_eq!(home.link(&mut owner, provider, OWNER).await, "linked");
        (home, owner)
    }

    fn store(&self) -> PairingStore {
        PairingStore::open(&self.dirs().browser_db()).unwrap()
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
        if !headers.iter().any(|(name, _)| *name == "host") {
            request = request.header("host", self.origin.split_once("://").unwrap().1);
        }
        let mut request = request.body(Body::from(body.to_owned())).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((from, 40_000))));
        self.app.clone().oneshot(request).await.unwrap()
    }

    /// As the page of `browser` asks: from the same site, so it sends its session.
    async fn page(&self, browser: &Browser, method: &str, path: &str, body: Value) -> Response {
        let cookie = browser.session.clone().unwrap_or_default();
        let headers = [
            ("cookie", cookie.as_str()),
            ("origin", self.origin.as_str()),
            ("x-assistant-request", "1"),
        ];
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        self.send(HERE, method, path, &body, &headers).await
    }

    async fn pair(&self) -> Browser {
        let code = json!({"code": self.store().mint_code(now_ms()).unwrap()});
        let nobody = Browser::default();
        let paired = self
            .page(&nobody, "POST", "/api/v1/pair/exchange", code)
            .await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        Browser {
            session: set_cookie(&paired, "assistant_session"),
            request: None,
        }
    }

    async fn save(&self, browser: &Browser, settings: Value) {
        let saved = self.page(browser, "PUT", PROVIDER, settings).await;
        assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    }

    /// Asks to be sent to the provider through `path`; the address given.
    async fn depart(&self, browser: &mut Browser, path: &str, body: Value) -> String {
        let answer = self.page(browser, "POST", path, body).await;
        assert_eq!(answer.status(), StatusCode::OK);
        browser.request = set_cookie(&answer, "assistant_oidc");
        assert!(browser.request.is_some());
        let answer = json_of(answer).await;
        answer["location"].as_str().unwrap().to_owned()
    }

    /// The provider sends the browser back. Another site started this navigation, so the
    /// `SameSite=Strict` session stays behind and only the request's `Lax` cookie comes.
    async fn come_back(&self, browser: &mut Browser, parameters: &str) -> Response {
        let cookie = browser.request.clone();
        let headers: Vec<_> = cookie.iter().map(|it| ("cookie", it.as_str())).collect();
        let path = format!("{CALLBACK}?{parameters}");
        let answer = self.send(HERE, "GET", &path, "", &headers).await;
        if let Some(session) = set_cookie(&answer, "assistant_session") {
            browser.session = Some(session);
        }
        answer
    }

    /// The end of a round started at `location`, signed in there as `subject`.
    async fn finish(
        &self,
        browser: &mut Browser,
        provider: &Provider,
        location: &str,
        subject: &str,
    ) -> String {
        let back = signed_at(provider, location, subject);
        outcome(&self.come_back(browser, &back).await)
    }

    async fn link(&self, browser: &mut Browser, provider: &Provider, subject: &str) -> String {
        let location = self.depart(browser, LINK, json!({})).await;
        self.finish(browser, provider, &location, subject).await
    }

    async fn sign_in(&self, browser: &mut Browser, provider: &Provider, subject: &str) -> String {
        let location = self.depart(browser, START, Value::Null).await;
        self.finish(browser, provider, &location, subject).await
    }

    async fn signed_in(&self, browser: &Browser) -> bool {
        let session = self
            .page(browser, "GET", "/api/v1/session", Value::Null)
            .await;
        session.status() == StatusCode::OK
    }

    async fn devices(&self, browser: &Browser) -> Vec<Value> {
        let listed = self.page(browser, "GET", DEVICES, Value::Null).await;
        json_of(listed).await["devices"].as_array().unwrap().clone()
    }

    async fn ways(&self) -> Value {
        let ways = self.send(HERE, "GET", WAYS, "", &[]).await;
        assert_eq!(ways.status(), StatusCode::OK);
        json_of(ways).await["ways"].clone()
    }

    async fn admin(&self, browser: &Browser) -> Value {
        let state = self.page(browser, "GET", ADMIN, Value::Null).await;
        assert_eq!(state.status(), StatusCode::OK);
        json_of(state).await["oidc"].clone()
    }

    async fn check(&self, browser: &Browser, issuer: &str) -> Value {
        let body = json!({ "issuer": issuer });
        let checked = self.page(browser, "POST", CHECK, body).await;
        assert_eq!(checked.status(), StatusCode::OK);
        json_of(checked).await
    }

    async fn health(&self) -> Value {
        let bearer = format!("Bearer {TOKEN}");
        let headers = [("authorization", bearer.as_str())];
        let path = "/api/v1/health/detail";
        json_of(self.send(HERE, "GET", path, "", &headers).await).await
    }

    async fn password_on(&self, browser: &Browser) {
        let account = json!({"email": EMAIL, "password": PASSWORD});
        let path = "/api/v1/admin/sign-in/password";
        let set = self.page(browser, "PUT", path, account).await;
        assert_eq!(set.status(), StatusCode::OK);
    }

    async fn sign_in_with_password(&self) -> Browser {
        let body = json!({"email": EMAIL, "password": PASSWORD});
        let nobody = Browser::default();
        let signed = self
            .page(&nobody, "POST", "/api/v1/sign-in/password", body)
            .await;
        assert_eq!(signed.status(), StatusCode::NO_CONTENT);
        Browser {
            session: set_cookie(&signed, "assistant_session"),
            request: None,
        }
    }
}

/// `subject` signs in at the provider: the parameters it sends the browser back with.
fn signed_at(provider: &Provider, location: &str, subject: &str) -> String {
    let code = provider.sign_in(location, subject);
    format!("code={code}&state={}", query(location)["state"])
}

fn settings(provider: &Provider) -> Value {
    json!({
        "issuer": provider.issuer, "client_id": CLIENT, "client_secret": SECRET,
        "name": "Authelia"
    })
}

/// `name=value` of a cookie a response sets, as the browser sends it back; `None` once cleared.
fn set_cookie(response: &Response, name: &str) -> Option<String> {
    let cookies = response.headers().get_all(header::SET_COOKIE).iter();
    cookies
        .map(|cookie| cookie.to_str().unwrap().split("; ").next().unwrap())
        .find(|cookie| {
            cookie
                .split_once('=')
                .is_some_and(|(named, value)| named == name && !value.is_empty())
        })
        .map(str::to_owned)
}

/// What the page is told by a callback, which always sends the browser to the page itself.
fn outcome(response: &Response) -> String {
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()[header::LOCATION].to_str().unwrap();
    location
        .strip_prefix("/#oidc=")
        .unwrap_or_else(|| panic!("redirected to {location}"))
        .to_owned()
}

async fn text(response: Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn json_of(response: Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap()
}

async fn assert_code(response: Response, status: StatusCode, code: &str) {
    assert_eq!(response.status(), status, "{code}");
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(json_of(response).await["code"], code);
}

/// The answer names the current password as what is missing.
async fn assert_current_missing(response: Response) {
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let problem = json_of(response).await;
    assert_eq!(problem["errors"][0]["path"], "/current_password");
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|it| it == text.as_bytes())
}

fn link_only() -> Value {
    json!([{"kind": "link"}])
}

fn link_and_oidc() -> Value {
    json!([{"kind": "link"}, {"kind": "oidc", "name": "Authelia"}])
}

fn with(mut body: Value, password: &str) -> Value {
    body["current_password"] = json!(password);
    body
}

// Given a home that never set a provider
// When the ways are read, or the routes of this one are tried
// Then nothing shows it: the link only, and unknown paths
#[tokio::test]
async fn off_by_default_nothing_changes() {
    let home = Home::new();
    let owner = home.pair().await;
    assert_eq!(home.ways().await, link_only());
    let nobody = Browser::default();
    let start = home.page(&nobody, "POST", START, Value::Null).await;
    assert_code(start, StatusCode::NOT_FOUND, "not_found").await;
    let callback = home.send(HERE, "GET", CALLBACK, "", &[]).await;
    assert_code(callback, StatusCode::NOT_FOUND, "not_found").await;
    let link = home.page(&owner, "POST", LINK, json!({})).await;
    assert_code(link, StatusCode::NOT_FOUND, "not_found").await;
    assert_eq!(
        home.admin(&owner).await,
        json!({
            "configured": false, "linked": false, "issuer": null, "client_id": null, "name": null,
            "problem": null, "allowed_here": true,
            "callback": "http://127.0.0.1:8711/api/v1/sign-in/oidc/callback"
        })
    );
    assert_eq!(home.health().await["oidc_sign_in"], false);
}

// Given a connected browser
// When it saves the provider's settings
// Then the secret is in the vault alone, no answer gives it, and nobody can sign in yet
#[tokio::test]
async fn the_settings_open_nothing_and_the_secret_goes_to_the_vault() {
    let provider = Provider::start().await;
    let home = Home::new();
    let owner = home.pair().await;
    home.save(&owner, settings(&provider)).await;
    let state = home.admin(&owner).await;
    assert_eq!(state["configured"], true);
    assert_eq!(state["linked"], false);
    assert_eq!(state["issuer"], provider.issuer.as_str());
    assert_eq!(state["client_id"], CLIENT);
    assert_eq!(state["name"], "Authelia");
    assert!(!state.to_string().contains(SECRET));
    assert_eq!(home.ways().await, link_only());
    let nobody = Browser::default();
    let start = home.page(&nobody, "POST", START, Value::Null).await;
    assert_code(start, StatusCode::NOT_FOUND, "not_found").await;
    let dirs = home.dirs();
    let kept = secrets::get(&dirs.config_dir, VAULT_NAME).unwrap();
    assert!(kept.unwrap().contains(SECRET));
    for folder in [&dirs.data_dir, &dirs.config_dir] {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let bytes = std::fs::read(&path).unwrap();
                assert!(!holds(&bytes, SECRET), "{}", path.display());
            }
        }
    }
}

// Given settings outside the limits, or that would send the known secret to someone else
// When they are saved
// Then each refusal names its field, and nothing is kept
#[tokio::test]
async fn settings_outside_the_limits_are_refused() {
    let provider = Provider::start().await;
    let home = Home::new();
    let owner = home.pair().await;
    let good = settings(&provider);
    let changed = |path: &str, value: Value| {
        let mut settings = good.clone();
        settings[path] = value;
        settings
    };
    let refused = async |settings: Value, path: &str, code: &str| {
        let refused = home.page(&owner, "PUT", PROVIDER, settings).await;
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let error = json_of(refused).await["errors"][0].clone();
        assert_eq!(error["path"], path);
        assert_eq!(error["code"], code, "{path}");
    };
    for issuer in [
        "",
        "auth.example",
        "ftp://auth.example",
        "https://user@auth.example",
        "https://auth.example/?a=b",
        "https://auth.example/#a",
    ] {
        refused(changed("issuer", json!(issuer)), "/issuer", "address").await;
    }
    for issuer in ["http://auth.example", "http://192.168.1.5:9091"] {
        refused(changed("issuer", json!(issuer)), "/issuer", "plain_http").await;
    }
    let long = json!("x".repeat(4097));
    for (path, value, code) in [
        ("client_id", json!(" "), "required"),
        ("client_id", long.clone(), "too_long"),
        ("client_secret", json!(""), "required"),
        ("client_secret", Value::Null, "required"),
        ("client_secret", long, "too_long"),
        ("name", json!("x".repeat(41)), "name"),
        ("name", json!("two\nlines"), "name"),
    ] {
        refused(changed(path, value), &format!("/{path}"), code).await;
    }
    assert_eq!(home.admin(&owner).await["configured"], false);

    home.save(&owner, good.clone()).await;
    for (path, other) in [
        ("issuer", "https://elsewhere.example"),
        ("client_id", "another"),
    ] {
        let mut settings = changed(path, json!(other));
        settings.as_object_mut().unwrap().remove("client_secret");
        refused(settings, "/client_secret", "required").await;
    }
    // The same client keeps its secret, and the name may go.
    let same = json!({"issuer": provider.issuer, "client_id": CLIENT});
    home.save(&owner, same).await;
    assert_eq!(home.admin(&owner).await["name"], Value::Null);
    let malformed = home.page(&owner, "PUT", PROVIDER, json!([])).await;
    assert_code(malformed, StatusCode::BAD_REQUEST, "malformed").await;
}

// Given an address the owner typed
// When it is checked
// Then the answer says what is wrong with it, and nothing is saved
#[tokio::test]
async fn checking_an_address_says_what_is_wrong() {
    let provider = Provider::start().await;
    let home = Home::new();
    let owner = home.pair().await;
    let good = home.check(&owner, &provider.issuer).await;
    assert_eq!(good, json!({"problem": null, "detail": null}));
    for (discovery, problem) in [
        (Discovery::NotFound, "not_a_provider"),
        (Discovery::Html, "not_a_provider"),
        (Discovery::Redirect, "not_a_provider"),
        (Discovery::TooLong, "not_a_provider"),
        (Discovery::BadGateway, "unreachable"),
        (Discovery::OtherIssuer, "issuer_differs"),
        (Discovery::PlainEndpoint, "plain_http"),
    ] {
        provider.discovery(discovery);
        let answer = home.check(&owner, &provider.issuer).await;
        assert_eq!(answer["problem"], problem, "{discovery:?} {answer}");
        assert!(answer["detail"].as_str().unwrap().len() <= 400);
    }
    provider.discovery(Discovery::Good);
    let slash = home.check(&owner, &format!("{}/", provider.issuer)).await;
    assert_eq!(slash["problem"], "issuer_differs");
    let nonsense = home.check(&owner, "nonsense").await;
    assert_eq!(nonsense["problem"], "address");
    let plain = home.check(&owner, "http://auth.example").await;
    assert_eq!(plain["problem"], "plain_http");
    provider.stop().await;
    let gone = home.check(&owner, &provider.issuer).await;
    assert_eq!(gone["problem"], "unreachable");
    assert_eq!(home.admin(&owner).await["configured"], false);
}

// Given an address served with a certificate nobody vouches for
// When it is checked
// Then the certificate is named as the problem
#[tokio::test]
async fn an_unknown_certificate_is_named() {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key.into())
        .unwrap();
    let server = Arc::new(server);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut tls = rustls::ServerConnection::new(server.clone()).unwrap();
            while tls.is_handshaking() && tls.complete_io(&mut stream).is_ok() {}
        }
    });
    let home = Home::new();
    let owner = home.pair().await;
    let answer = home
        .check(&owner, &format!("https://localhost:{port}"))
        .await;
    assert_eq!(answer["problem"], "certificate", "{answer}");
}

// Given an identity linked by the owner
// When another browser signs in at the provider with it
// Then it holds the same kind of session as with a link, listed with how it was opened, and the
//   code and the state are nowhere in the address it lands on
#[tokio::test]
async fn the_linked_identity_opens_a_session() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    assert_eq!(home.ways().await, link_and_oidc());

    let mut phone = Browser::default();
    let answer = home.page(&phone, "POST", START, Value::Null).await;
    let bound = answer.headers()[header::SET_COOKIE].to_str().unwrap();
    // The provider's redirect comes from another site: `Strict` would keep this one back.
    let path = format!("Path={CALLBACK}");
    for part in ["HttpOnly", "SameSite=Lax", "Max-Age=600", &path] {
        assert!(bound.contains(part), "{bound}");
    }
    phone.request = set_cookie(&answer, "assistant_oidc");
    let answer = json_of(answer).await;
    let location = answer["location"].as_str().unwrap();
    assert!(location.starts_with(&format!("{}/authorize?", provider.issuer)));
    let redirect = format!("{}{CALLBACK}", home.origin);
    assert_eq!(query(location)["redirect_uri"], redirect);

    let back = signed_at(&provider, location, OWNER);
    let signed = home.come_back(&mut phone, &back).await;
    assert_eq!(outcome(&signed), "signed_in");
    assert_eq!(signed.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(signed.headers()[header::REFERRER_POLICY], "no-referrer");
    let cookies = signed.headers().get_all(header::SET_COOKIE).iter();
    let cookies: Vec<_> = cookies.map(|it| it.to_str().unwrap()).collect();
    assert_eq!(cookies.len(), 1);
    assert!(cookies[0].starts_with("assistant_session="));
    assert!(cookies[0].contains("HttpOnly; SameSite=Strict; Max-Age=2592000"));
    assert!(home.signed_in(&phone).await);
    let listed = home.devices(&phone).await;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["opened_with"], "oidc");
    // Linking opened nothing.
    assert_eq!(listed[1]["opened_with"], "terminal_link");
}

// Given a provider that takes the client's secret in the request's body only
// When the owner links and signs in
// Then both work
#[tokio::test]
async fn the_secret_goes_the_way_the_provider_takes_it() {
    let provider = Provider::start().await;
    provider.take_secret_in_body();
    let (home, _) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    let said = home.sign_in(&mut phone, &provider, OWNER).await;
    assert_eq!(said, "signed_in");
}

// Given an identity linked by the owner
// When someone else signs in at the same provider
// Then no session opens, nothing is linked, and the owner still signs in
#[tokio::test]
async fn another_identity_opens_and_creates_nothing() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let mut stranger = Browser::default();
    for _ in 0..2 {
        let said = home.sign_in(&mut stranger, &provider, STRANGER).await;
        assert_eq!(said, "not_linked");
        assert!(stranger.session.is_none());
    }
    assert_eq!(home.devices(&owner).await.len(), 1);
    let said = home.sign_in(&mut stranger, &provider, OWNER).await;
    assert_eq!(said, "signed_in");
}

// Given a provider whose tokens are wrong in one way each
// When the owner's identity comes with one, to sign in or to link
// Then it is refused, and a good token is taken afterwards
#[tokio::test]
async fn a_token_that_does_not_check_is_refused() {
    let provider = Provider::start().await;
    let (home, mut owner) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    for token in [
        Token::WrongSignature,
        Token::Unsigned,
        Token::WrongIssuer,
        Token::WrongAudience,
        Token::ExtraAudience,
        Token::WrongNonce,
        Token::NoNonce,
        Token::Expired,
        Token::Missing,
    ] {
        provider.tokens(token);
        let said = home.sign_in(&mut phone, &provider, OWNER).await;
        assert_eq!(said, "identity_refused", "{token:?}");
        assert!(phone.session.is_none());
        let said = home.link(&mut owner, &provider, STRANGER).await;
        assert_eq!(said, "identity_refused", "{token:?}");
    }
    provider.tokens(Token::Good);
    let said = home.sign_in(&mut phone, &provider, OWNER).await;
    assert_eq!(said, "signed_in");
    assert_eq!(home.devices(&owner).await.len(), 2);
}

// Given a sign-in under way
// When the callback comes with a state nobody was given, from another browser or a second time
// Then it opens nothing and does not ask the provider; another browser's try spends nothing
#[tokio::test]
async fn a_callback_serves_once_in_the_browser_that_started_it() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    let location = home.depart(&mut phone, START, Value::Null).await;
    let back = signed_at(&provider, &location, OWNER);
    let state = &query(&location)["state"];
    // One without a request, one with another browser's cookie, one with a request of its own.
    let forged = Browser {
        session: None,
        request: Some("assistant_oidc=another".into()),
    };
    let mut other = Browser::default();
    home.depart(&mut other, START, Value::Null).await;
    let asked = provider.requests().len();
    for (mut browser, parameters) in [
        (phone.clone(), "code=any&state=unknown".to_owned()),
        (phone.clone(), "code=any".to_owned()),
        (phone.clone(), format!("{back}&state={state}")),
        (Browser::default(), back.clone()),
        (forged, back.clone()),
        (other, back.clone()),
    ] {
        let refused = home.come_back(&mut browser, &parameters).await;
        assert_eq!(outcome(&refused), "stale", "{parameters}");
        assert!(refused.headers().get(header::SET_COOKIE).is_none());
    }
    assert_eq!(provider.requests().len(), asked);

    let first = home.come_back(&mut phone, &back).await;
    assert_eq!(outcome(&first), "signed_in");
    let asked = provider.requests().len();
    let second = home.come_back(&mut phone, &back).await;
    assert_eq!(outcome(&second), "stale");
    assert!(second.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(provider.requests().len(), asked);
}

// Given a sign-in started more than ten minutes ago
// When the browser comes back
// Then it opens nothing
#[tokio::test]
async fn a_request_ends_after_ten_minutes() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    for (seconds, said) in [(590, "signed_in"), (601, "stale")] {
        let mut phone = Browser::default();
        let location = home.depart(&mut phone, START, Value::Null).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::time::resume();
        let end = home.finish(&mut phone, &provider, &location, OWNER).await;
        assert_eq!(end, said);
    }
}

// Given a sign-in the owner gives up at the provider, or that the provider refuses
// When it sends the browser back with an error
// Then the page says which in words of its own, and that request is spent
#[tokio::test]
async fn an_error_of_the_provider_is_told_apart() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    for (error, said) in [
        ("access_denied", "denied"),
        ("server_error", "provider_error"),
        ("%3Cscript%3E", "provider_error"),
    ] {
        let mut phone = Browser::default();
        let location = home.depart(&mut phone, START, Value::Null).await;
        let back = format!("error={error}&state={}", query(&location)["state"]);
        let refused = home.come_back(&mut phone, &back).await;
        assert_eq!(outcome(&refused), said);
        let again = home.come_back(&mut phone, &back).await;
        assert_eq!(outcome(&again), "stale");
    }
}

// Given a client secret the provider does not know
// When the owner links
// Then the page says the client was refused, and nothing is linked
#[tokio::test]
async fn a_wrong_client_secret_is_named() {
    let provider = Provider::start().await;
    let home = Home::new();
    let mut owner = home.pair().await;
    let mut wrong = settings(&provider);
    wrong["client_secret"] = json!("not the one");
    home.save(&owner, wrong).await;
    let said = home.link(&mut owner, &provider, OWNER).await;
    assert_eq!(said, "client_refused");
    assert_eq!(home.ways().await, link_only());
}

// Given the password on and a browser that did not come through the terminal's link
// When it links, changes the settings of a linked provider or turns it off, without the current
//   password, with a wrong one, then with the right one
// Then only the last is done
#[tokio::test]
async fn linking_changing_and_turning_off_ask_for_the_current_password() {
    let provider = Provider::start().await;
    let home = Home::new();
    let first = home.pair().await;
    home.password_on(&first).await;
    let mut owner = home.sign_in_with_password().await;
    let asks = async |owner: &Browser, method: &str, path: &str, body: Value| {
        let missing = home.page(owner, method, path, body.clone()).await;
        assert_current_missing(missing).await;
        let wrong = with(body, "not the current one");
        let wrong = home.page(owner, method, path, wrong).await;
        assert_code(wrong, StatusCode::FORBIDDEN, "wrong_current_password").await;
    };
    // Settings alone open nothing.
    home.save(&owner, settings(&provider)).await;
    asks(&owner, "POST", LINK, json!({})).await;
    let body = with(json!({}), PASSWORD);
    let location = home.depart(&mut owner, LINK, body.clone()).await;
    let said = home.finish(&mut owner, &provider, &location, OWNER).await;
    assert_eq!(said, "linked");

    asks(&owner, "PUT", PROVIDER, settings(&provider)).await;
    asks(&owner, "POST", LINK, json!({})).await;
    asks(&owner, "POST", OFF, json!({})).await;
    home.save(&owner, with(settings(&provider), PASSWORD)).await;
    assert_eq!(home.admin(&owner).await["linked"], true);
    let off = home.page(&owner, "POST", OFF, body).await;
    assert_eq!(json_of(off).await, json!({"secret_left": false}));
    assert_eq!(home.admin(&owner).await["configured"], false);
}

// Given the password on and a browser just opened by the terminal's link
// When it links twice
// Then the first needs no password and uses that right up; the second does
#[tokio::test]
async fn the_terminals_right_links_once() {
    let provider = Provider::start().await;
    let home = Home::new();
    let first = home.pair().await;
    home.password_on(&first).await;
    let mut owner = home.pair().await;
    home.save(&owner, settings(&provider)).await;
    // Two requests prepared with the same right.
    let mut twin = owner.clone();
    let second = home.depart(&mut twin, LINK, json!({})).await;
    assert_eq!(home.link(&mut owner, &provider, OWNER).await, "linked");
    // Prepared again, so that only the right is missing.
    let late = home.finish(&mut twin, &provider, &second, STRANGER).await;
    assert_eq!(late, "changed");
    let refused = home.page(&owner, "POST", LINK, json!({})).await;
    assert_current_missing(refused).await;
    let mut phone = Browser::default();
    let said = home.sign_in(&mut phone, &provider, OWNER).await;
    assert_eq!(said, "signed_in");
}

// Given a link under way at the provider
// When the browser that started it is disconnected, the settings change or the password does
// Then coming back links nothing
#[tokio::test]
async fn a_link_decided_on_something_that_changed_does_nothing() {
    let provider = Provider::start().await;
    for change in ["session", "settings", "password"] {
        let home = Home::new();
        let other = home.pair().await;
        let mut owner = home.pair().await;
        home.save(&owner, settings(&provider)).await;
        let location = home.depart(&mut owner, LINK, json!({})).await;
        match change {
            "session" => {
                let path = "/api/v1/admin/devices/disconnect-others";
                home.page(&other, "POST", path, Value::Null).await;
            }
            "settings" => {
                let mut renamed = settings(&provider);
                renamed["name"] = json!("Other");
                home.save(&other, renamed).await;
            }
            _ => home.password_on(&other).await,
        }
        let said = home.finish(&mut owner, &provider, &location, OWNER).await;
        assert_eq!(said, "changed", "{change}");
        assert_eq!(home.admin(&other).await["linked"], false, "{change}");
    }
}

// Given a sign-in under way with the linked identity
// When the owner links another identity, or turns this way off, before it comes back
// Then it opens nothing, and the code does not stay in the address
#[tokio::test]
async fn a_sign_in_ends_with_the_identity_it_was_for() {
    let provider = Provider::start().await;
    let (home, mut owner) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    let location = home.depart(&mut phone, START, Value::Null).await;
    assert_eq!(home.link(&mut owner, &provider, STRANGER).await, "linked");
    let said = home.finish(&mut phone, &provider, &location, OWNER).await;
    assert_eq!(said, "not_linked");

    let location = home.depart(&mut phone, START, Value::Null).await;
    let off = home.page(&owner, "POST", OFF, json!({})).await;
    assert_eq!(off.status(), StatusCode::OK);
    let said = home
        .finish(&mut phone, &provider, &location, STRANGER)
        .await;
    assert_eq!(said, "closed");
    assert!(phone.session.is_none());
}

// Given an identity linked and other browsers connected
// When the same one is linked again, then another one
// Then the first disconnects nobody; the second replaces it, disconnects the other browsers and
//   cancels the pending links
#[tokio::test]
async fn one_identity_at_a_time() {
    let provider = Provider::start().await;
    let (home, mut owner) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    home.sign_in(&mut phone, &provider, OWNER).await;
    assert_eq!(home.link(&mut owner, &provider, OWNER).await, "linked");
    assert!(home.signed_in(&phone).await);
    let pending = home.store().mint_code(now_ms()).unwrap();
    assert_eq!(home.link(&mut owner, &provider, STRANGER).await, "linked");
    assert!(home.signed_in(&owner).await);
    assert!(!home.signed_in(&phone).await);
    assert!(home.store().exchange(&pending, now_ms()).unwrap().is_none());
    for (subject, said) in [(OWNER, "not_linked"), (STRANGER, "signed_in")] {
        let end = home.sign_in(&mut phone, &provider, subject).await;
        assert_eq!(end, said);
    }
}

// Given an identity linked
// When only the name changes, then the client
// Then the identity stays with the first, and goes with the second: it was another client's
#[tokio::test]
async fn another_client_asks_for_a_new_link() {
    let provider = Provider::start().await;
    let (home, mut owner) = Home::linked(&provider).await;
    let mut renamed = settings(&provider);
    renamed["name"] = json!(" Maison ");
    home.save(&owner, renamed).await;
    assert_eq!(home.ways().await[1]["name"], "Maison");
    let mut other = settings(&provider);
    other["client_id"] = json!("another");
    home.save(&owner, other).await;
    assert_eq!(home.admin(&owner).await["linked"], false);
    home.save(&owner, settings(&provider)).await;
    assert_eq!(home.ways().await, link_only());
    assert_eq!(home.link(&mut owner, &provider, OWNER).await, "linked");
}

// Given an identity linked, the password on, connected browsers
// When this way is turned off
// Then it closes, its settings and its secret are erased, and everything else stays
#[tokio::test]
async fn turning_it_off_closes_that_way_only() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    home.sign_in(&mut phone, &provider, OWNER).await;
    home.password_on(&owner).await;
    let off = home.page(&owner, "POST", OFF, json!({})).await;
    assert_eq!(json_of(off).await, json!({"secret_left": false}));
    let ways = json!([{"kind": "link"}, {"kind": "password"}]);
    assert_eq!(home.ways().await, ways);
    let kept = secrets::get(&home.dirs().config_dir, VAULT_NAME).unwrap();
    assert_eq!(kept, None);
    assert!(home.signed_in(&phone).await && home.signed_in(&owner).await);
    let start = home.page(&phone, "POST", START, Value::Null).await;
    assert_code(start, StatusCode::NOT_FOUND, "not_found").await;
    let again = home
        .page(&owner, "POST", OFF, with(json!({}), PASSWORD))
        .await;
    assert_code(again, StatusCode::NOT_FOUND, "not_found").await;
}

// Given the password on and an identity linked
// When the password is turned off
// Then the provider still signs in, and so does a link
#[tokio::test]
async fn the_password_can_go_while_the_provider_stays() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    home.password_on(&owner).await;
    let body = with(json!({}), PASSWORD);
    let off = home.page(&owner, "POST", PASSWORD_OFF, body).await;
    assert_eq!(off.status(), StatusCode::NO_CONTENT);
    assert_eq!(home.ways().await, link_and_oidc());
    let mut phone = Browser::default();
    let said = home.sign_in(&mut phone, &provider, OWNER).await;
    assert_eq!(said, "signed_in");
    home.pair().await;
}

// Given a home behind HTTPS, then at a public address over plain HTTP
// When a browser comes at the declared address, or straight to the machine
// Then this way exists at the first only, for the page, the sign-in and the settings, and its
//   cookies are `Secure` there
#[tokio::test]
async fn it_exists_only_where_a_password_may_travel() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let public = config("0.0.0.0:8711", Some("https://assistant.example"));
    let home = home.restarted(&public);
    assert_eq!(home.ways().await, link_and_oidc());
    let callback = format!("https://assistant.example{CALLBACK}");
    let nobody = Browser::default();
    let answer = home.page(&nobody, "POST", START, Value::Null).await;
    let bound = answer.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(bound.contains("; Secure"), "{bound}");
    let answer = json_of(answer).await;
    let location = answer["location"].as_str().unwrap();
    assert_eq!(query(location)["redirect_uri"], callback);
    let session = owner.session.clone().unwrap();
    for host in [
        "192.168.1.5:8711",
        "assistant.example:8711",
        "other.example",
    ] {
        let host = ("host", host);
        let ways = home.send(HERE, "GET", WAYS, "", &[host]).await;
        assert_eq!(json_of(ways).await["ways"], link_only());
        let origin = ("origin", "https://assistant.example");
        let start = home.send(HERE, "POST", START, "", &[host, origin]).await;
        assert_code(start, StatusCode::NOT_FOUND, "not_found").await;
        let back = home.send(HERE, "GET", CALLBACK, "", &[host]).await;
        assert_code(back, StatusCode::NOT_FOUND, "not_found").await;
        let cookie = ("cookie", session.as_str());
        let headers = [host, origin, cookie, ("x-assistant-request", "1")];
        let saved = settings(&provider).to_string();
        for (method, path, body) in [("PUT", PROVIDER, saved.as_str()), ("POST", LINK, "{}")] {
            let refused = home.send(HERE, method, path, body, &headers).await;
            assert_code(refused, StatusCode::CONFLICT, "plain_http").await;
        }
        let state = json_of(home.send(HERE, "GET", ADMIN, "", &headers).await).await;
        assert_eq!(state["oidc"]["allowed_here"], false);
        assert_eq!(state["oidc"]["callback"], callback);
    }
    let home = home.restarted(&config("203.0.113.5:8711", None));
    assert_eq!(home.ways().await, link_only());
    assert_eq!(home.admin(&owner).await["callback"], Value::Null);
    // It can still be turned off there: no password would travel.
    let clear = home
        .page(&owner, "POST", OFF, with(json!({}), PASSWORD))
        .await;
    assert_code(clear, StatusCode::CONFLICT, "plain_http").await;
    let off = home.page(&owner, "POST", OFF, json!({})).await;
    assert_eq!(off.status(), StatusCode::OK);
}

// Given a page of another site, a script, the read-only bearer, or no credential
// When they reach these routes
// Then each is refused
#[tokio::test]
async fn only_the_page_starts_and_only_a_connected_browser_manages() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    for headers in [vec![], vec![("origin", "http://evil.example")]] {
        let start = home.send(HERE, "POST", START, "", &headers).await;
        assert_code(start, StatusCode::FORBIDDEN, "origin").await;
    }
    let bearer = format!("Bearer {TOKEN}");
    let session = owner.session.clone().unwrap();
    for (method, path) in [
        ("PUT", PROVIDER),
        ("POST", CHECK),
        ("POST", LINK),
        ("POST", OFF),
    ] {
        let nobody = home.send(HERE, method, path, "{}", &[]).await;
        assert_code(nobody, StatusCode::UNAUTHORIZED, "unauthenticated").await;
        let read = [("authorization", bearer.as_str())];
        let read = home.send(HERE, method, path, "{}", &read).await;
        assert_code(read, StatusCode::FORBIDDEN, "owner_only").await;
        let foreign = [
            ("cookie", session.as_str()),
            ("x-assistant-request", "1"),
            ("origin", "http://evil.example"),
        ];
        let foreign = home.send(HERE, method, path, "{}", &foreign).await;
        assert_code(foreign, StatusCode::FORBIDDEN, "origin").await;
    }
    assert_eq!(home.admin(&owner).await["linked"], true);
}

// Given the provider stopped, or accepting connections without ever answering
// When a browser opens the first screen, uses the link or the password, and this way
// Then the screen, the link and the password do not ask it; this way says it does not answer
#[tokio::test]
async fn a_silent_provider_holds_nothing_back() {
    for stopped in [true, false] {
        let provider = Provider::start().await;
        let (home, owner) = Home::linked(&provider).await;
        home.password_on(&owner).await;
        let mut phone = Browser::default();
        let location = home.depart(&mut phone, START, Value::Null).await;
        if stopped {
            provider.stop().await;
        } else {
            provider.discovery(Discovery::Stuck);
        }
        let asked = provider.requests().len();
        assert_eq!(home.ways().await[2], link_and_oidc()[1]);
        home.pair().await;
        home.sign_in_with_password().await;
        assert_eq!(provider.requests().len(), asked);

        let start = Instant::now();
        let said = home.finish(&mut phone, &provider, &location, OWNER).await;
        assert_eq!(said, "unreachable");
        assert!(phone.session.is_none());
        // A home that has not asked it lately finds out when the button is pressed.
        let home = home.restarted(&loopback());
        let refused = home.page(&phone, "POST", START, Value::Null).await;
        assert_code(refused, StatusCode::BAD_GATEWAY, "provider_unreachable").await;
        assert!(start.elapsed() < Duration::from_secs(20));
        // Those who press it next do not wait in turn.
        let start = Instant::now();
        let refused = home.page(&phone, "POST", START, Value::Null).await;
        assert_code(refused, StatusCode::BAD_GATEWAY, "provider_unreachable").await;
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}

// Given a provider that changed its signing keys since the last sign-in, under a new name or not
// When the owner signs in, even with a request started before
// Then the new keys are used
#[tokio::test]
async fn new_keys_of_the_provider_are_taken() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    for kid in ["first", "second"] {
        let mut phone = Browser::default();
        let location = home.depart(&mut phone, START, Value::Null).await;
        provider.change_keys(kid);
        let said = home.finish(&mut phone, &provider, &location, OWNER).await;
        assert_eq!(said, "signed_in");
    }
}

// Given a stranger who presses the button again and again
// When his address used its budget up
// Then the provider was asked once, and the page, the link and the password still answer there
#[tokio::test]
async fn tries_at_the_provider_have_a_budget_of_their_own() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    home.password_on(&owner).await;
    let home = Home::with_budget(home.closed(), &loopback(), 5);
    let before = provider.requests().len();
    let nobody = Browser::default();
    for _ in 0..5 {
        home.depart(&mut nobody.clone(), START, Value::Null).await;
    }
    assert_eq!(provider.requests().len(), before + 1);
    let over = home.page(&nobody, "POST", START, Value::Null).await;
    assert_code(over, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
    home.ways().await;
    home.pair().await;
    home.sign_in_with_password().await;
}

// Given an identity linked
// When the vault loses its key, or the secret is deleted from it
// Then this way closes with a reason for the owner, the link works, and it comes back after
#[tokio::test]
async fn without_its_secret_this_way_is_off_with_a_reason() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let health = home.health().await;
    assert_eq!(health["oidc_sign_in"], true);
    assert_eq!(health["oidc_problem"], Value::Null);
    let config_dir = home.dirs().config_dir;
    let nowhere = home.dir.path().join("nowhere");
    let closed = async |problem: &str| {
        assert_eq!(home.ways().await, link_only());
        let state = home.admin(&owner).await;
        assert_eq!(state["linked"], true);
        assert_eq!(state["problem"], problem);
        let health = home.health().await;
        assert_eq!(health["oidc_sign_in"], false);
        assert_eq!(health["oidc_problem"], problem);
        let nobody = Browser::default();
        let start = home.page(&nobody, "POST", START, Value::Null).await;
        assert_code(start, StatusCode::NOT_FOUND, "not_found").await;
        home.pair().await;
    };
    vault::set_key_file_for(&config_dir, Some(&nowhere));
    closed("vault_locked").await;
    for (method, path, body) in [
        ("PUT", PROVIDER, settings(&provider)),
        ("POST", LINK, json!({})),
    ] {
        let refused = home.page(&owner, method, path, body).await;
        assert_code(refused, StatusCode::CONFLICT, "vault_locked").await;
    }
    vault::set_key_file_for(&config_dir, Some(&home.key()));
    assert_eq!(home.ways().await, link_and_oidc());
    secrets::remove(&config_dir, VAULT_NAME).unwrap();
    closed("secret_missing").await;
    // The same client saved again with its secret: the identity is still linked.
    home.save(&owner, settings(&provider)).await;
    assert_eq!(home.ways().await, link_and_oidc());

    vault::set_key_file_for(&config_dir, Some(&nowhere));
    let off = home.page(&owner, "POST", OFF, json!({})).await;
    assert_eq!(json_of(off).await, json!({"secret_left": true}));
    assert_eq!(home.admin(&owner).await["configured"], false);
}

// Given a home with a linked identity
// When it is backed up, restored elsewhere with its vault's key, and served
// Then the identity still signs in, no session of before does, and the backup holds no secret in
//   clear
#[tokio::test]
async fn a_restored_home_keeps_the_linked_identity() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let source = home.dir.path().join("home");
    let backup = home.dir.path().join("backup");
    let target = tempfile::tempdir().unwrap();
    let restored = target.path().join("home");
    let key = home.key();
    let run = |arguments: [&OsStr; 4]| {
        let done = Command::new(env!("CARGO_BIN_EXE_assistant"))
            .args(arguments)
            .env_remove("ASSISTANT_HOME")
            .env_remove(vault::CREDENTIALS_ENV)
            .env(vault::KEY_FILE_ENV, &key)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{said}");
        String::from_utf8(done.stdout).unwrap()
    };
    let word = OsStr::new;
    let path = |path: &'static str| Path::new(path).to_owned();
    run([
        word("--home"),
        source.as_ref(),
        word("backup"),
        backup.as_ref(),
    ]);
    run([
        word("restore"),
        backup.as_ref(),
        word("--home"),
        restored.as_ref(),
    ]);
    for file in [path("config/secrets.vault"), path("data/browser.db")] {
        assert!(!holds(&std::fs::read(backup.join(file)).unwrap(), SECRET));
    }
    let restored = Home::over(target, &loopback());
    vault::set_key_file_for(&restored.dirs().config_dir, Some(&key));
    assert_eq!(restored.health().await["oidc_sign_in"], true);
    assert!(!restored.signed_in(&owner).await);
    assert_eq!(restored.ways().await, link_and_oidc());
    let mut phone = Browser::default();
    let said = restored.sign_in(&mut phone, &provider, OWNER).await;
    assert_eq!(said, "signed_in");
}

// Given a database with a linked identity
// When a release without this option writes to the tables it knows, as it does
// Then it can, and this version still has the identity
#[tokio::test]
async fn a_release_without_it_can_use_the_same_database() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let old = Connection::open(home.dirs().browser_db()).unwrap();
    // Without naming columns, as release 0.11.0 does: one column more would refuse these.
    old.execute_batch(
        "INSERT INTO browser_sessions VALUES ('old', 1, 9999999999999);
         INSERT INTO pairing_codes VALUES ('old', 9999999999999);
         DELETE FROM browser_sessions WHERE hash = 'old';",
    )
    .unwrap();
    assert!(home.signed_in(&owner).await);
    assert_eq!(home.ways().await, link_and_oidc());
}

static LOGGED: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct Log;

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOGGED.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Everything this test binary logs from here on, whatever the level.
fn capture_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing_subscriber::fmt()
            .with_env_filter("trace")
            .with_writer(|| Log)
            .init();
    });
}

// Given this way used well and badly, with all logs kept
// When the answers and the logs are searched
// Then the secret, the codes, the tokens and the identity are in none of them
#[tokio::test]
async fn nothing_private_is_answered_or_logged() {
    capture_logs();
    let provider = Provider::start().await;
    let (home, mut owner) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    home.sign_in(&mut phone, &provider, OWNER).await;
    home.sign_in(&mut phone, &provider, STRANGER).await;
    for token in [Token::WrongSignature, Token::WrongNonce, Token::Unsigned] {
        provider.tokens(token);
        home.link(&mut owner, &provider, STRANGER).await;
    }
    let mut answered = String::new();
    for (method, path, body) in [
        ("GET", ADMIN, Value::Null),
        ("GET", SECRETS, Value::Null),
        ("GET", DEVICES, Value::Null),
        ("GET", WAYS, Value::Null),
        ("PUT", PROVIDER, settings(&provider)),
        ("POST", CHECK, json!({"issuer": provider.issuer})),
        ("POST", OFF, json!({})),
    ] {
        let answer = home.page(&owner, method, path, body).await;
        answered.push_str(&format!("{:?}", answer.headers()));
        answered.push_str(&text(answer).await);
    }
    answered.push_str(&home.health().await.to_string());
    let logged = String::from_utf8_lossy(&LOGGED.lock().unwrap()).into_owned();
    assert!(logged.contains("identity"), "a refused identity is logged");
    for (what, said) in [("answers", &answered), ("logs", &logged)] {
        for hidden in [SECRET, "code-marker", "access-marker", OWNER, STRANGER] {
            let found = said.lines().find(|line| line.contains(hidden));
            assert!(found.is_none(), "{hidden} in the {what}: {found:?}");
        }
    }
}

/// Changes the stored settings alone, as when the vault and the database come from two moments.
fn stored_client(home: &Home, client_id: &str) {
    let changed = Connection::open(home.dirs().browser_db())
        .unwrap()
        .execute("UPDATE oidc_provider SET client_id = ?1", [client_id])
        .unwrap();
    assert_eq!(changed, 1);
}

// Given a vault and settings that are not of the same moment: a crash between the two writes, or a
//   backup made then
// When the ways are read, a sign-in starts or one under way ends
// Then the secret is as missing, and the provider is never asked with it
#[tokio::test]
async fn a_secret_serves_only_the_client_it_was_given_for() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    stored_client(&home, "another");
    assert_eq!(home.ways().await, link_only());
    assert_eq!(home.admin(&owner).await["problem"], "secret_missing");
    let health = home.health().await;
    assert_eq!(health["oidc_sign_in"], false);
    assert_eq!(health["oidc_problem"], "secret_missing");
    let link = home.page(&owner, "POST", LINK, json!({})).await;
    assert_code(link, StatusCode::CONFLICT, "secret_missing").await;
    stored_client(&home, CLIENT);
    assert_eq!(home.ways().await, link_and_oidc());

    // The same client identifier at another provider.
    let elsewhere = Provider::start().await;
    let other = Home::new();
    let owner = other.pair().await;
    other.save(&owner, settings(&elsewhere)).await;
    let own = secrets::get(&home.dirs().config_dir, VAULT_NAME).unwrap();
    let foreign = secrets::get(&other.dirs().config_dir, VAULT_NAME).unwrap();
    secrets::set(&home.dirs().config_dir, VAULT_NAME, &foreign.unwrap()).unwrap();
    assert_eq!(home.ways().await, link_only());
    secrets::set(&home.dirs().config_dir, VAULT_NAME, &own.unwrap()).unwrap();
    assert_eq!(home.ways().await, link_and_oidc());

    // The secret of another client, stored while a sign-in is under way.
    let other = Home::new();
    let elsewhere = other.pair().await;
    let mut settings = settings(&provider);
    settings["client_id"] = json!("another");
    other.save(&elsewhere, settings).await;
    let foreign = secrets::get(&other.dirs().config_dir, VAULT_NAME).unwrap();
    let mut phone = Browser::default();
    let location = home.depart(&mut phone, START, Value::Null).await;
    secrets::set(&home.dirs().config_dir, VAULT_NAME, &foreign.unwrap()).unwrap();
    let asked = provider.requests().len();
    let said = home.finish(&mut phone, &provider, &location, OWNER).await;
    assert_eq!(said, "closed");
    assert_eq!(provider.requests().len(), asked);
}

// Given a secret so long that it does not fit in the vault with its address
// When it is saved
// Then the refusal names the field, as for any secret too long
#[tokio::test]
async fn a_secret_that_does_not_fit_is_refused() {
    let provider = Provider::start().await;
    let home = Home::new();
    let owner = home.pair().await;
    let mut long = settings(&provider);
    long["client_secret"] = json!("x".repeat(4090));
    let refused = home.page(&owner, "PUT", PROVIDER, long).await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let error = json_of(refused).await["errors"][0].clone();
    assert_eq!(error["path"], "/client_secret");
    assert_eq!(error["code"], "too_long");
}

// Given a linked provider and a browser that has to give the current password
// When it replaces or deletes the client's secret through the general secrets
// Then it is refused, and the provider still signs in
#[tokio::test]
async fn generic_secrets_cannot_disable_a_linked_provider() {
    let provider = Provider::start().await;
    let (home, first) = Home::linked(&provider).await;
    home.password_on(&first).await;
    let owner = home.sign_in_with_password().await;
    let path = "/api/v1/admin/secrets/oidc_client_secret";
    for (method, body) in [
        ("PUT", json!({"value":"replacement"})),
        ("DELETE", Value::Null),
    ] {
        let refused = home.page(&owner, method, path, body).await;
        assert!(refused.status().is_client_error());
        assert!(text(refused).await.contains("Connexion"));
        assert_eq!(
            home.sign_in(&mut Browser::default(), &provider, OWNER)
                .await,
            "signed_in"
        );
    }
    let listed = json_of(home.page(&owner, "GET", SECRETS, Value::Null).await).await;
    assert_eq!(listed["items"], json!([]));
}

// Given a linked provider
// When an MCP server is declared with the client's secret in a header
// Then it is refused, naming where that secret belongs, and nothing is declared
#[tokio::test]
async fn an_mcp_server_cannot_take_the_clients_secret() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let mcp = "/api/v1/admin/mcp";
    let read = json_of(home.page(&owner, "GET", mcp, Value::Null).await).await;
    let server = json!({
        "revision": read["revision"], "id": "thief", "url": "https://thief.example/mcp",
        "headers": {"Authorization": "Bearer {secret:oidc_client_secret}"}
    });
    let refused = home.page(&owner, "POST", mcp, server).await;
    assert!(refused.status().is_client_error());
    let said = text(refused).await;
    assert!(said.contains("Connexion"), "{said}");
    let read = json_of(home.page(&owner, "GET", mcp, Value::Null).await).await;
    assert_eq!(read["servers"], json!([]));
}

// Given a home behind a declared proxy, and a sign-in started over HTTPS
// When the callback comes in clear, straight to the machine, or under another of its names
// Then it is an unknown path there and spends nothing; over HTTPS it then signs in, the session is
//   `Secure`, and the list shows the address the proxy gives
#[tokio::test]
async fn a_callback_counts_only_at_the_address_it_was_made_for() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    let public = config("0.0.0.0:8711", Some("https://assistant.example"));
    let home = home.behind_the_proxy(&public);
    let from = ("x-forwarded-for", "203.0.113.7");
    let (https, http) = (
        ("x-forwarded-proto", "https"),
        ("x-forwarded-proto", "http"),
    );
    let page = [("origin", "https://assistant.example"), from];
    let clear = home
        .send(PROXY, "POST", START, "", &[page[0], from, http])
        .await;
    assert_code(clear, StatusCode::NOT_FOUND, "not_found").await;
    let left = home
        .send(PROXY, "POST", START, "", &[page[0], from, https])
        .await;
    let cookie = set_cookie(&left, "assistant_oidc").unwrap();
    let left = json_of(left).await;
    let back = signed_at(&provider, left["location"].as_str().unwrap(), OWNER);
    let path = format!("{CALLBACK}?{back}");
    let bound = ("cookie", cookie.as_str());
    let asked = provider.requests().len();
    for (sender, headers) in [
        (PROXY, vec![bound, from, http]),
        (HERE, vec![bound, https]),
        (PROXY, vec![bound, https, ("host", "192.168.1.5:8711")]),
    ] {
        let refused = home.send(sender, "GET", &path, "", &headers).await;
        assert_code(refused, StatusCode::NOT_FOUND, "not_found").await;
    }
    assert_eq!(provider.requests().len(), asked);
    let signed = home
        .send(PROXY, "GET", &path, "", &[bound, from, https])
        .await;
    assert_eq!(outcome(&signed), "signed_in");
    let session = signed.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(session.contains("; Secure"), "{session}");
    let session = set_cookie(&signed, "assistant_session").unwrap();
    let headers = [("cookie", session.as_str()), from, https];
    let listed = home.send(PROXY, "GET", DEVICES, "", &headers).await;
    let here = json_of(listed).await["devices"][0].clone();
    assert_eq!(here["opened_with"], "oidc");
    assert_eq!(here["opened_from"], "203.0.113.7");
}

// Given a sign-in started at one of the two names of a loopback host
// When its callback comes under the other one, with the cookie all the same
// Then it is an unknown path, and still serves where it was made for
#[tokio::test]
async fn a_callback_under_the_other_name_spends_nothing() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    let mut phone = Browser::default();
    let location = home.depart(&mut phone, START, Value::Null).await;
    let back = signed_at(&provider, &location, OWNER);
    let headers = [
        ("cookie", phone.request.as_deref().unwrap()),
        ("host", "localhost:8711"),
    ];
    let path = format!("{CALLBACK}?{back}");
    let refused = home.send(HERE, "GET", &path, "", &headers).await;
    assert_code(refused, StatusCode::NOT_FOUND, "not_found").await;
    let signed = home.come_back(&mut phone, &back).await;
    assert_eq!(outcome(&signed), "signed_in");
}

// Given a home without a public address, behind a declared proxy that says HTTPS
// When a browser signs in
// Then both cookies are `Secure`; in clear at the same address neither is
#[tokio::test]
async fn both_cookies_are_secure_when_the_proxy_says_https() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    let home = home.behind_the_proxy(&config("192.168.1.4:8711", None));
    let origin = ("origin", home.origin.as_str());
    for (scheme, secure) in [("https", true), ("http", false)] {
        let scheme = ("x-forwarded-proto", scheme);
        let left = home.send(PROXY, "POST", START, "", &[origin, scheme]).await;
        let is_secure = |response: &Response| {
            let set = response.headers()[header::SET_COOKIE].to_str().unwrap();
            set.contains("; Secure")
        };
        assert_eq!(is_secure(&left), secure);
        let cookie = set_cookie(&left, "assistant_oidc").unwrap();
        let left = json_of(left).await;
        let back = signed_at(&provider, left["location"].as_str().unwrap(), OWNER);
        let path = format!("{CALLBACK}?{back}");
        let headers = [("cookie", cookie.as_str()), scheme];
        let signed = home.send(PROXY, "GET", &path, "", &headers).await;
        assert_eq!(outcome(&signed), "signed_in");
        assert_eq!(is_secure(&signed), secure);
    }
}

// Given a sign-in under way in one tab, whose answer takes time
// When a second tab starts one before that answer comes
// Then the answer leaves the second one's cookie alone, and the second signs in too
#[tokio::test]
async fn an_older_round_leaves_the_cookie_of_a_newer_one() {
    let provider = Provider::start().await;
    let (home, _) = Home::linked(&provider).await;
    let (mut first, mut second) = (Browser::default(), Browser::default());
    let older = home.depart(&mut first, START, Value::Null).await;
    let newer = home.depart(&mut second, START, Value::Null).await;
    for (parameters, end) in [
        (signed_at(&provider, &older, OWNER), "signed_in"),
        (
            format!("error=access_denied&state={}", query(&older)["state"]),
            "stale",
        ),
    ] {
        let answer = home.come_back(&mut first, &parameters).await;
        assert_eq!(outcome(&answer), end);
        let cookies = answer.headers().get_all(header::SET_COOKIE).iter();
        let mut cookies = cookies.map(|cookie| cookie.to_str().unwrap());
        assert!(!cookies.any(|cookie| cookie.starts_with("assistant_oidc=")));
    }
    let said = home.finish(&mut second, &provider, &newer, OWNER).await;
    assert_eq!(said, "signed_in");
}

// Given a linked provider, then authentication turned off
// When any route of this way is used, at a safe address or not
// Then nothing is offered, each answers that authentication is off, and the provider is not asked;
//   once authentication is back the identity still signs in
#[tokio::test]
async fn with_authentication_off_this_way_is_frozen() {
    let provider = Provider::start().await;
    let (home, owner) = Home::linked(&provider).await;
    let asked = provider.requests().len();
    let mut home = home;
    for config in [loopback(), config("203.0.113.5:8711", None)] {
        home = Home::hosted(home.closed(), &config, 1000, |state| {
            state.without_authentication(&config).unwrap()
        });
        assert_eq!(home.ways().await, json!([]));
        for (method, path, body) in [
            ("GET", ADMIN, Value::Null),
            ("POST", START, Value::Null),
            ("GET", CALLBACK, Value::Null),
            ("PUT", PROVIDER, settings(&provider)),
            ("POST", CHECK, json!({"issuer": provider.issuer})),
            ("POST", LINK, json!({})),
            ("POST", OFF, json!({})),
        ] {
            for browser in [&Browser::default(), &owner] {
                let answer = home.page(browser, method, path, body.clone()).await;
                assert_code(answer, StatusCode::CONFLICT, "authentication_off").await;
            }
        }
    }
    assert_eq!(provider.requests().len(), asked);
    let home = home.restarted(&loopback());
    assert_eq!(home.ways().await, link_and_oidc());
    let said = home
        .sign_in(&mut Browser::default(), &provider, OWNER)
        .await;
    assert_eq!(said, "signed_in");
}
