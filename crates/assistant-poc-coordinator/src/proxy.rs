//! The prototype page's same-origin door to the coordinator: `/v1/*` on the prototype's
//! listener is forwarded to the coordinator's loopback listener, and
//! `GET /api/coordinator/connect` hands the page a single-use pairing code.
//!
//! The browser only ever talks to the prototype's origin, so WithNav's pairing, Host, Origin and
//! token checks stay intact behind the proxy: the proxy first checks that the request's Host is
//! the prototype's loopback address (which also defeats DNS rebinding) and that its Origin and
//! `Sec-Fetch-Site`, when present, say same-origin; only then does it rewrite Host and Origin to
//! the coordinator's. It adds no CORS header and never adds a credential: the browser's own
//! pairing credential is what reaches the coordinator. The owner token stays in the
//! coordinator's 0600 owner record and is used only to mint a pairing code.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use serde_json::json;
use withnav::server::owner::{OwnerPaths, Record};

use crate::CoordinatorDirs;

/// Headers that describe one hop, never forwarded either way (RFC 9110 §7.6.1), plus the
/// ones the proxy sets itself or that would let a response change shape on the way.
const HOP_HEADERS: [&str; 12] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    "accept-encoding",
];

/// Request headers the coordinator has no use for and that would only carry the page's
/// context upstream.
const DROPPED_REQUEST_HEADERS: [&str; 2] = ["cookie", "referer"];

/// `/v1` routes a page has no business reaching through the proxy: minting a pairing code and
/// shutting down need the owner token, and the editors' LSP connection is an upgrade.
const OWNER_ONLY: [&str; 3] = ["/v1/pair", "/v1/shutdown", "/v1/lsp"];

/// Where the coordinator's owner record lives, and the prototype's own port.
#[derive(Debug, Clone)]
pub struct Link {
    record: OwnerPaths,
    workspace: PathBuf,
    public_port: u16,
    client: reqwest::Client,
    /// Serializes the choice of the conversation, so that pages connecting at the same time
    /// all get the same one instead of each creating its own.
    selecting: Arc<tokio::sync::Mutex<()>>,
}

impl Link {
    /// A link to the coordinator whose directories are `dirs`, for a prototype listening on
    /// `127.0.0.1:public_port`. Nothing is created or read until a request arrives.
    pub fn new(dirs: &CoordinatorDirs, public_port: u16) -> anyhow::Result<Self> {
        let dir = dirs.data_dir.join("server");
        let record = OwnerPaths {
            database: dirs.history_db(),
            lock: dirs.data_dir.join("coordinator.db.owner.lock"),
            record: dir.join("owner.json"),
            log: dir.join("server.log"),
            dir,
        };
        // No overall timeout: an event stream stays open as long as the page reads it.
        // No decompression: the body is forwarded byte for byte with its own encoding headers.
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .build()?;
        Ok(Self {
            record,
            workspace: dirs.workspace.clone(),
            public_port,
            client,
            selecting: Arc::default(),
        })
    }

    /// The running coordinator's record, `None` when none is published.
    fn coordinator(&self) -> Option<Record> {
        Record::read_from(&self.record).ok()
    }

    /// The page's origin when `headers` name the prototype's loopback address as Host.
    fn own_origin(&self, headers: &HeaderMap) -> Option<String> {
        let host = headers.get(header::HOST)?.to_str().ok()?.trim();
        let port = self.public_port;
        (host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}"))
            .then(|| format!("http://{host}"))
    }
}

/// How a request's browser headers relate to the prototype's origin.
enum Site {
    /// The browser says the request comes from the prototype's own page.
    SameOrigin,
    /// No browser header at all: a non-browser client on this machine.
    Unstated,
    /// Another origin, another Host, or a browser header that is not same-origin.
    Refused,
}

fn site(link: &Link, headers: &HeaderMap) -> Site {
    let Some(own) = link.own_origin(headers) else {
        return Site::Refused;
    };
    let origin = headers
        .get(header::ORIGIN)
        .map(|v| v.to_str().unwrap_or(""));
    let fetch_site = headers
        .get("sec-fetch-site")
        .map(|v| v.to_str().unwrap_or(""));
    if origin.is_some_and(|o| o != own) || fetch_site.is_some_and(|s| s != "same-origin") {
        return Site::Refused;
    }
    if origin.is_some() || fetch_site.is_some() {
        Site::SameOrigin
    } else {
        Site::Unstated
    }
}

/// The routes to merge into the prototype's router.
pub fn router<S: Clone + Send + Sync + 'static>(link: Link) -> Router<S> {
    Router::new()
        .route("/api/coordinator/connect", get(connect))
        .route("/v1", any(forward))
        .route("/v1/{*rest}", any(forward))
        .with_state(link)
}

fn failure(status: StatusCode, error: &str) -> Response {
    let mut response = (status, axum::Json(json!({ "error": error }))).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /api/coordinator/connect`: the coordinator's conversation and a single-use pairing
/// code (60 s) for the page, both obtained with the owner token. Only the prototype's own page
/// may ask: its Origin or `Sec-Fetch-Site` must say so, since the code is a credential. 404
/// when no coordinator is running.
async fn connect(State(link): State<Link>, headers: HeaderMap) -> Response {
    if !matches!(site(&link, &headers), Site::SameOrigin) {
        return failure(StatusCode::FORBIDDEN, "same-origin requests only");
    }
    let Some(record) = link.coordinator() else {
        return failure(StatusCode::NOT_FOUND, "the coordinator is not running");
    };
    let owner = Owner {
        link: &link,
        base: format!("http://127.0.0.1:{}", record.port),
        token: &record.token,
        workspace: std::fs::canonicalize(&link.workspace)
            .unwrap_or_else(|_| link.workspace.clone()),
    };
    let session_id = {
        let _one_at_a_time = link.selecting.lock().await;
        owner.conversation().await
    };
    let Some(session_id) = session_id else {
        return failure(StatusCode::BAD_GATEWAY, "the coordinator did not answer");
    };
    let Some(code) = owner.pairing_code().await else {
        return failure(StatusCode::BAD_GATEWAY, "the coordinator did not answer");
    };
    let mut response =
        axum::Json(json!({ "pairing_code": code, "session_id": session_id })).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Calls to the running coordinator with its owner token, through WithNav's own routes.
struct Owner<'a> {
    link: &'a Link,
    base: String,
    token: &'a str,
    workspace: PathBuf,
}

impl Owner<'_> {
    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Option<serde_json::Value> {
        let mut request = self
            .link
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(self.token)
            .timeout(Duration::from_secs(10));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json().await.ok()
    }

    /// The most recent top-level coordinator conversation in the workspace, made live again
    /// when the coordinator restarted since; a new one when there is none yet.
    async fn conversation(&self) -> Option<String> {
        let workspace = self.workspace.to_str()?;
        let listed = self
            .call(
                reqwest::Method::GET,
                &format!("/v1/sessions?workspace={}", encode(workspace)),
                None,
            )
            .await?;
        // Newest `updated_at` first, children and read-only conversations excluded.
        let latest = listed["sessions"].as_array()?.iter().find(|s| {
            s["parent_session_id"].is_null()
                && s["agent"] == crate::AGENT
                && s["read_only"] != true
                && s["promptable"] != false
        });
        let created = match latest {
            Some(session) if session["live"] == true => {
                return session["id"].as_str().map(str::to_owned);
            }
            Some(session) => {
                self.call(
                    reqwest::Method::POST,
                    "/v1/sessions",
                    Some(json!({ "workspace": workspace, "resume": session["id"] })),
                )
                .await?
            }
            None => {
                self.call(
                    reqwest::Method::POST,
                    "/v1/sessions",
                    Some(json!({ "workspace": workspace })),
                )
                .await?
            }
        };
        created["session_id"].as_str().map(str::to_owned)
    }

    async fn pairing_code(&self) -> Option<String> {
        let minted = self
            .call(
                reqwest::Method::POST,
                "/v1/pair",
                Some(json!({ "workspaces": [self.workspace] })),
            )
            .await?;
        minted["code"].as_str().map(str::to_owned)
    }
}

/// Percent-encodes a query value: everything but unreserved characters.
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Any `/v1/*` request: checked against the prototype's origin, then streamed both ways to the
/// coordinator with its Host and Origin. The coordinator answers authentication itself.
async fn forward(State(link): State<Link>, request: Request) -> Response {
    if matches!(site(&link, request.headers()), Site::Refused) {
        return failure(StatusCode::FORBIDDEN, "same-origin requests only");
    }
    let path = request.uri().path();
    if OWNER_ONLY.contains(&path) || request.headers().contains_key(header::UPGRADE) {
        return failure(StatusCode::NOT_FOUND, "not available through the prototype");
    }
    let Some(record) = link.coordinator() else {
        return failure(StatusCode::NOT_FOUND, "the coordinator is not running");
    };
    let upstream = format!("127.0.0.1:{}", record.port);
    let target = request
        .uri()
        .path_and_query()
        .map_or(path, |p| p.as_str())
        .to_owned();
    let (parts, body) = request.into_parts();
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in &parts.headers {
        let lower = name.as_str();
        if HOP_HEADERS.contains(&lower) || DROPPED_REQUEST_HEADERS.contains(&lower) {
            continue;
        }
        if name == header::ORIGIN {
            // Already checked equal to the page's origin; WithNav checks it against its own.
            if let Ok(value) = HeaderValue::from_str(&format!("http://{upstream}")) {
                headers.insert(header::ORIGIN, value);
            }
            continue;
        }
        headers.append(name.clone(), value.clone());
    }
    let sent = link
        .client
        .request(parts.method, format!("http://{upstream}{target}"))
        .headers(headers)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await;
    let Ok(answer) = sent else {
        return failure(StatusCode::BAD_GATEWAY, "the coordinator did not answer");
    };
    let mut response = Response::builder().status(answer.status().as_u16());
    for (name, value) in answer.headers() {
        if !HOP_HEADERS.contains(&name.as_str()) {
            response = response.header(name, value);
        }
    }
    // Streamed chunk by chunk: an event stream reaches the page as the coordinator writes it.
    response
        .body(Body::from_stream(answer.bytes_stream()))
        .unwrap_or_else(|_| failure(StatusCode::BAD_GATEWAY, "unreadable answer"))
}
