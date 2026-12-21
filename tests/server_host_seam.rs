//! A host serving WithNav's session routes over a service it built itself
//! (`AppState::from_service`, `serve_wrapped_until`): the routes, the token check and the
//! loopback Host check are exactly those of `nav serve`, and a host layer can refuse a request
//! but never admit one the routes would refuse.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use withnav::agent::host::HostComposition;
use withnav::provider::openai::ClientCache;
use withnav::server::AppState;
use withnav::session::{NoHooks, Service};

mod common;
use common::server::TestServerConfig;

const TOKEN: &str = "seam-test-token-0123456789abcdef0123456789";

/// The same configuration twice: once through `AppState::with_hooks` (what `nav serve`
/// builds), once through a caller-built service and `AppState::from_service`.
fn both_states(root: &std::path::Path) -> (AppState, AppState) {
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    let builtin = TestServerConfig::unreachable(&root.join("a"))
        .bearer_token(TOKEN)
        .config();
    let builtin = AppState::with_hooks(builtin, Arc::new(NoHooks), Arc::new(ClientCache::new()))
        .expect("builtin state");
    let config = TestServerConfig::unreachable(&root.join("b"))
        .bearer_token(TOKEN)
        .config();
    let (session, http) = config.split();
    let service = Service::with_composition(
        session,
        Arc::new(NoHooks),
        HostComposition::withnav(),
        Arc::new(ClientCache::new()),
    )
    .expect("service");
    let hosted = AppState::from_service(service, http);
    (builtin, hosted)
}

async fn serve(
    state: AppState,
    wrap: impl FnOnce(axum::Router) -> axum::Router + Send + 'static,
) -> (String, tokio::sync::oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(withnav::server::routes::serve_wrapped_until(
        state,
        listener,
        wrap,
        async {
            let _ = rx.await;
        },
    ));
    (base, tx)
}

/// Status of `GET path` with an optional bearer and Host override.
async fn status(base: &str, path: &str, bearer: Option<&str>, host: Option<&str>) -> StatusCode {
    let mut request = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
        .get(format!("{base}{path}"));
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    if let Some(host) = host {
        request = request.header("host", host);
    }
    StatusCode::from_u16(request.send().await.unwrap().status().as_u16()).unwrap()
}

// Given the same configuration built by `nav serve`'s path and by a host's own service
// When each is served with no host layer
// Then health, the token check, an owner-only route and the Host check answer the same
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_built_state_serves_the_routes_as_nav_serve_does() {
    let root = tempfile::tempdir().unwrap();
    let (builtin, hosted) = both_states(root.path());
    let (a, stop_a) = serve(builtin, |router| router).await;
    let (b, stop_b) = serve(hosted, |router| router).await;
    let workspace = root.path().join("ws");
    let list = format!("/v1/sessions?workspace={}", workspace.display());
    for (path, bearer, host) in [
        ("/v1/health", None, None),
        (list.as_str(), None, None),
        (list.as_str(), Some("wrong"), None),
        (list.as_str(), Some(TOKEN), None),
        ("/v1/models", None, None),
        ("/v1/health", None, Some("evil.example")),
        (list.as_str(), Some(TOKEN), Some("evil.example:80")),
    ] {
        let (sa, sb) = (
            status(&a, path, bearer, host).await,
            status(&b, path, bearer, host).await,
        );
        assert_eq!(sa, sb, "{path} bearer={bearer:?} host={host:?}");
    }
    assert_eq!(
        status(&b, &list, None, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(status(&b, &list, Some(TOKEN), None).await, StatusCode::OK);
    assert_eq!(
        status(&b, "/v1/health", None, Some("evil.example")).await,
        StatusCode::MISDIRECTED_REQUEST
    );
    let _ = stop_a.send(());
    let _ = stop_b.send(());
}

// Given a host layer that refuses one path and lets everything else through
// When requests arrive
// Then the refused path is refused even with the token, and the token check still applies to
//   every other path: the layer adds no admission of its own
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_layer_can_refuse_but_not_admit() {
    let root = tempfile::tempdir().unwrap();
    let (_, hosted) = both_states(root.path());
    let (base, stop) = serve(hosted, |router| {
        router.layer(axum::middleware::from_fn(
            |request: axum::extract::Request, next: axum::middleware::Next| async move {
                if request.uri().path() == "/v1/agents" {
                    return StatusCode::FORBIDDEN.into_response();
                }
                next.run(request).await
            },
        ))
    })
    .await;
    assert_eq!(
        status(&base, "/v1/agents", Some(TOKEN), None).await,
        StatusCode::FORBIDDEN
    );
    let workspace = root.path().join("ws");
    let list = format!("/v1/sessions?workspace={}", workspace.display());
    assert_eq!(
        status(&base, &list, None, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&base, &list, Some(TOKEN), None).await,
        StatusCode::OK
    );
    let _ = stop.send(());
}
