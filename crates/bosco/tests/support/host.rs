//! A Bosco served inside the test process over a home of its own, asked as a browser asks it.
//! Where a suite differs (its folders, budget, proxy, what a browser keeps) stays in that suite.
#![allow(dead_code)]

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use bosco::BoscoDirs;
use bosco::pairing::PairingStore;
use bosco::web::{HostConfig, HostState, router};
use bosco_engine::Engine;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

pub const TOKEN: &str = "0123456789abcdef0123456789abcdef";
pub const ORIGIN: &str = "http://127.0.0.1:8711";
pub const DEVICES: &str = "/api/v1/admin/devices";
pub const HERE: [u8; 4] = [127, 0, 0, 1];

pub fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

pub fn config(listen: &str, public_origin: Option<&str>) -> HostConfig {
    HostConfig {
        listen: listen.parse().unwrap(),
        public_origin: public_origin.map(str::to_owned),
    }
}

pub fn loopback() -> HostConfig {
    config("127.0.0.1:8711", None)
}

pub struct Home {
    pub dir: tempfile::TempDir,
    pub dirs: BoscoDirs,
    pub app: axum::Router,
    pub engine: Engine,
    pub origin: String,
}

impl Home {
    /// Serves what `dirs`, inside `dir`, hold, at `config`, after `change` to the host.
    pub fn serve(
        dir: tempfile::TempDir,
        dirs: BoscoDirs,
        config: &HostConfig,
        change: impl FnOnce(HostState) -> HostState,
    ) -> Self {
        let engine = Engine::open(dirs.engine_db()).unwrap();
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), config)
            .unwrap()
            .with_bosco_dirs(&dirs);
        Self {
            app: router(change(state)),
            engine,
            origin: config.allowed_origins()[0].clone(),
            dir,
            dirs,
        }
    }

    /// Stops serving and hands back the folder, to serve it again.
    pub fn close(self) -> tempfile::TempDir {
        let Self {
            dir, app, engine, ..
        } = self;
        drop(app);
        engine.close();
        dir
    }

    pub fn store(&self) -> PairingStore {
        PairingStore::open(&self.dirs.browser_db()).unwrap()
    }

    /// A pairing code, as the terminal prints one.
    pub fn code(&self) -> String {
        self.store().mint_code(now_ms()).unwrap()
    }

    pub async fn send(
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

    /// As the page of the browser holding `cookie` asks.
    pub async fn owner(
        &self,
        cookie: impl AsRef<str>,
        method: &str,
        path: &str,
        body: &str,
    ) -> Response {
        let headers = [
            ("cookie", cookie.as_ref()),
            ("origin", self.origin.as_str()),
            ("x-bosco-request", "1"),
        ];
        self.send(HERE, method, path, body, &headers).await
    }

    pub async fn exchange(&self, code: &str, agent: Option<&str>) -> Response {
        let mut headers = vec![("origin", self.origin.as_str())];
        headers.extend(agent.map(|agent| ("user-agent", agent)));
        let body = json!({ "code": code }).to_string();
        self.send(HERE, "POST", "/api/v1/pair/exchange", &body, &headers)
            .await
    }

    /// Pairs a browser with `code` and returns its `Cookie` header.
    pub async fn pair_with(&self, code: &str, agent: Option<&str>) -> String {
        cookie_of(&self.exchange(code, agent).await)
    }

    pub async fn signed_in(&self, cookie: impl AsRef<str>) -> bool {
        let headers = [("cookie", cookie.as_ref())];
        match self
            .send(HERE, "GET", "/api/v1/session", "", &headers)
            .await
            .status()
        {
            StatusCode::OK => true,
            StatusCode::UNAUTHORIZED => false,
            other => panic!("unexpected status {other}"),
        }
    }

    pub async fn devices(&self, cookie: impl AsRef<str>) -> Vec<Value> {
        let listed = self.owner(cookie, "GET", DEVICES, "").await;
        assert_eq!(listed.status(), StatusCode::OK);
        json_of(listed).await["devices"].as_array().unwrap().clone()
    }
}

/// The `Cookie` header of a browser just signed in.
pub fn cookie_of(response: &Response) -> String {
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    cookie.split_once("; ").unwrap().0.to_owned()
}

pub async fn text(response: Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

pub async fn json_of(response: Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap()
}

pub async fn assert_code(response: Response, status: StatusCode, code: &str) {
    assert_eq!(response.status(), status, "{code}");
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(json_of(response).await["code"], code);
}
