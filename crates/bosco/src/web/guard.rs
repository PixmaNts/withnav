//! What each class of route checks before its handler: the credential, the page's own header
//! and origin, and the request budgets.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, header};
use axum::middleware::{self, Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::MethodRouter;

use super::routes::{PAIR_EXCHANGE, SIGN_IN_OIDC, SIGN_IN_OIDC_CALLBACK, SIGN_IN_PASSWORD};
use super::{Class, HostState, browser, limit, problem};
use crate::auth;
use crate::health::now_ms;
use crate::public_access::{self, Client};

/// Requests a client address may make per [`PUBLIC_WINDOW`] in each group of [`PublicLimits`].
pub const PUBLIC_BUDGET: u32 = 120;
pub const PUBLIC_WINDOW: Duration = Duration::from_secs(60);

/// The request budgets of the public routes. Those a stranger has a reason to repeat are apart:
/// behind one proxy he may share the owner's address, and his tries at the password must leave
/// the owner the page and the link, the way in that always works.
pub(super) struct PublicLimits {
    link: limit::RateLimit,
    password: limit::RateLimit,
    oidc: limit::RateLimit,
    others: limit::RateLimit,
}

impl PublicLimits {
    pub(super) fn new(budget: u32, window: Duration) -> Self {
        let limit = || limit::RateLimit::new(budget, window);
        Self {
            link: limit(),
            password: limit(),
            oidc: limit(),
            others: limit(),
        }
    }

    fn of(&self, path: &str) -> &limit::RateLimit {
        match path {
            PAIR_EXCHANGE => &self.link,
            SIGN_IN_PASSWORD => &self.password,
            SIGN_IN_OIDC | SIGN_IN_OIDC_CALLBACK => &self.oidc,
            _ => &self.others,
        }
    }
}

/// How a request on a Read or Owner route authenticated.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Caller {
    Bearer,
    Cookie {
        expires_at: i64,
    },
    /// Authentication is off: nobody was asked anything.
    Anyone,
}

/// Attaches the [`Client`] of every request: the only place that tells one from a proxy.
/// `handler` behind the checks of its `class`.
pub(super) fn guarded(
    class: Class,
    handler: MethodRouter<HostState>,
    state: &HostState,
) -> MethodRouter<HostState> {
    let state = state.clone();
    match class {
        Class::Public => handler.route_layer(from_fn_with_state(state, public)),
        Class::Read => handler.route_layer(from_fn_with_state(state, read)),
        Class::Owner => handler.route_layer(from_fn_with_state(state, owner)),
        Class::OwnerAct => handler
            .route_layer(middleware::from_fn(page_header))
            .route_layer(from_fn_with_state(state, owner)),
        Class::Source => handler.route_layer(from_fn_with_state(state, source)),
    }
}

pub(super) async fn known_client(
    State(state): State<HostState>,
    mut request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let client = public_access::client(
        peer,
        request.headers(),
        &state.access.running.trusted_proxies,
    );
    request.extensions_mut().insert(client);
    next.run(request).await
}

/// Every `/api/` answer is private to its caller and never cached. An event stream also passes
/// through proxies as it comes: Nginx holds answers back unless told not to, and one that
/// compresses them groups the events.
pub(super) async fn no_store_api(request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    if api {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    let headers = response.headers_mut();
    if headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"))
    {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-transform"),
        );
        headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    }
    response
}

pub(super) fn client_address(extensions: &Extensions) -> Option<IpAddr> {
    extensions.get::<Client>().and_then(|client| client.address)
}

async fn public(State(state): State<HostState>, request: Request, next: Next) -> Response {
    let limit = state.public_limits.of(request.uri().path());
    match limit.admit(client_address(request.extensions()), Instant::now()) {
        Ok(()) => next.run(request).await,
        Err(retry_after) => problem::rate_limited(retry_after),
    }
}

/// The webhook source's budget; its credential is the handler's to check, against the engine.
async fn source(State(state): State<HostState>, request: Request, next: Next) -> Response {
    match state
        .events_limit
        .admit(client_address(request.extensions()), Instant::now())
    {
        Ok(()) => next.run(request).await,
        Err(retry_after) => problem::rate_limited(retry_after),
    }
}

/// Why a request carries no usable credential.
enum NoCredential {
    Unauthenticated,
    /// browser.db could not be read.
    Internal,
}

impl NoCredential {
    fn response(self) -> Response {
        match self {
            Self::Unauthenticated => problem::unauthenticated(),
            Self::Internal => problem::internal(),
        }
    }
}

/// The caller's credential: a bearer if one is presented (valid or not), else the cookie, whose
/// browser is then recorded as seen at `address`. While authentication is off nobody needs the cookie
/// and it is not read.
async fn authenticate(
    state: &HostState,
    headers: &HeaderMap,
    address: Option<IpAddr>,
) -> Result<Caller, NoCredential> {
    if headers.contains_key(header::AUTHORIZATION) {
        return if auth::authorized(headers, &state.token) {
            Ok(Caller::Bearer)
        } else {
            Err(NoCredential::Unauthenticated)
        };
    }
    if state.open_as.is_some() {
        return Ok(Caller::Anyone);
    }
    let Some(secret) = auth::session_cookie(headers) else {
        return Err(NoCredential::Unauthenticated);
    };
    let secret = secret.to_owned();
    match browser::browser_operation(state.browser_db.clone(), move |store| {
        let now = now_ms();
        let expiry = store.session_expiry(&secret, now)?;
        // A date that could not be written is no reason to refuse a paired browser.
        if expiry.is_some() && store.touch(&secret, address, now).is_err() {
            tracing::debug!("the browser's last use was not recorded");
        }
        Ok(expiry)
    })
    .await
    {
        Ok(Some(expires_at)) => Ok(Caller::Cookie { expires_at }),
        Ok(None) => Err(NoCredential::Unauthenticated),
        Err(_) => Err(NoCredential::Internal),
    }
}

async fn read(State(state): State<HostState>, mut request: Request, next: Next) -> Response {
    match authenticate(
        &state,
        request.headers(),
        client_address(request.extensions()),
    )
    .await
    {
        Ok(caller) => {
            request.extensions_mut().insert(caller);
            next.run(request).await
        }
        Err(refusal) => refusal.response(),
    }
}

async fn owner(State(state): State<HostState>, mut request: Request, next: Next) -> Response {
    let caller = match authenticate(
        &state,
        request.headers(),
        client_address(request.extensions()),
    )
    .await
    {
        Ok(Caller::Bearer) => return problem::forbidden("owner_only"),
        Ok(caller) => caller,
        Err(refusal) => return refusal.response(),
    };
    if request.method() != Method::GET {
        let headers = request.headers();
        if !has_page_header(headers) {
            return problem::forbidden("csrf");
        }
        if !origin_allowed(headers, &state.origins) {
            return problem::origin(headers);
        }
    }
    request.extensions_mut().insert(caller);
    next.run(request).await
}

/// The header no other website can add: its browser would ask first, and nothing here grants it.
fn has_page_header(headers: &HeaderMap) -> bool {
    headers
        .get("x-bosco-request")
        .is_some_and(|value| value == "1")
}

async fn page_header(request: Request, next: Next) -> Response {
    if has_page_header(request.headers()) {
        next.run(request).await
    } else {
        problem::forbidden("csrf")
    }
}

/// Exactly one `Origin` header, equal to an allowed origin.
pub(super) fn origin_allowed(headers: &HeaderMap, origins: &[String]) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    match (values.next(), values.next()) {
        (Some(origin), None) => origin
            .to_str()
            .is_ok_and(|origin| origins.iter().any(|allowed| allowed == origin)),
        _ => false,
    }
}

/// A foreign `Origin` on a public mutation; a request without one (a script) passes.
pub(super) fn foreign_origin(headers: &HeaderMap, origins: &[String]) -> bool {
    headers.contains_key(header::ORIGIN) && !origin_allowed(headers, origins)
}
