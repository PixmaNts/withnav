//! Signing in at the owner's OpenID Connect provider, and the owner's page that sets it up and links
//! the one identity it lets in. The protocol is in [`crate::oidc`].
//!
//! A round goes from the page to the provider and back to [`callback`]. Another site starts the way
//! back, so the browser keeps its `SameSite=Strict` session to itself: a cookie of its own, sent on
//! such a navigation, ties the round to the browser that started it, and what the round is for is
//! remembered here. The answer sets the session cookie, which a browser takes even then, and sends
//! the browser to the page; that one's requests come from this site and carry it.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

use assistant_api::admin::{AdminOidc, OidcCheck, OidcChecked, OidcOff, OidcProof, OidcSettings};
use assistant_api::web::{Diagnostic, OidcDeparture};
use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use openidconnect::{CsrfToken, Nonce, PkceCodeVerifier};
use subtle::ConstantTimeEq;
use tokio::time::Instant;

use super::super::handlers::{cookie, now_ms};
use super::super::no_authentication::no_session;
use super::super::{
    HostState, SIGN_IN_OIDC_CALLBACK, browser, client_address, origin_allowed, problem,
};
use super::{
    account_changed, as_owner, check_current, current_missing, current_needed, field, invalid,
    newcomer, plain_http, read_body, safe_origin, through_https,
};
use crate::oidc::{self, Fault, FaultKind, Metadata, Refused, SecretProblem};
use crate::pairing::{
    self, Access, Account, AccountChange, Newcomer, Proof, Provider, SESSION_TTL,
};
use crate::{auth, secrets};

/// Ties a round to the browser that started it.
const ROUND_COOKIE: &str = "assistant_oidc";
/// Time to sign in at the provider, a second factor included.
const ROUND_TIME: Duration = Duration::from_secs(10 * 60);
/// Rounds remembered at once, of a few hundred bytes each. One address cannot start as many in
/// [`ROUND_TIME`] within its request budget.
const MAX_ROUNDS: usize = 4096;
/// How long what the provider said of itself serves to send browsers there. Its keys are read again
/// for each identity.
const KNOWN_TIME: Duration = Duration::from_secs(10 * 60);
/// After a failure, those who ask next are answered the same for this long: they would otherwise
/// each wait in turn for a provider that is down.
const FAULT_TIME: Duration = Duration::from_secs(5);

const MAX_CLIENT_ID: usize = 255;
/// It has to fit in a button.
const MAX_NAME: usize = 40;

/// What a round is for.
enum Purpose {
    SignIn,
    /// The link is written with what it was decided on.
    Link {
        session_hash: String,
        account: Option<Account>,
        proof: Proof,
    },
}

struct Round {
    browser: String,
    client: Option<IpAddr>,
    started: Instant,
    provider: Provider,
    callback: String,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
    purpose: Purpose,
}

/// Why a callback finds no round.
#[derive(Clone, Copy)]
enum NoRound {
    /// Unknown, used, too old, or another browser's.
    Stale,
    /// It comes back to another address of this host.
    Elsewhere,
}

/// What the provider last said of itself, or why it did not.
struct Known {
    issuer: String,
    at: Instant,
    found: Result<Metadata, Fault>,
}

/// The rounds under way, by `state`, and what is known of the provider.
#[derive(Default)]
pub(in crate::web) struct Rounds {
    pending: Mutex<HashMap<String, Round>>,
    /// Held while the provider is asked: one request serves all who wait.
    known: tokio::sync::Mutex<Option<Known>>,
}

impl Rounds {
    fn start(&self, state: String, round: Round) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let now = round.started;
        pending.retain(|_, round| now.duration_since(round.started) < ROUND_TIME);
        if pending.len() >= MAX_ROUNDS
            && let Some(state) = least_useful(&pending)
        {
            pending.remove(&state);
        }
        pending.insert(state, round);
    }

    /// The round of `state`, once, for the browser that started it and at the address it comes back
    /// to, `callback`.
    fn finish(&self, state: &str, browser: &str, callback: &str) -> Result<Round, NoRound> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let round = pending.get(state).ok_or(NoRound::Stale)?;
        if round.started.elapsed() >= ROUND_TIME {
            pending.remove(state);
            return Err(NoRound::Stale);
        }
        // Another browser spends nothing: whoever saw the address could end the owner's round.
        let same: bool = round.browser.as_bytes().ct_eq(browser.as_bytes()).into();
        if !same {
            return Err(NoRound::Stale);
        }
        if round.callback != callback {
            return Err(NoRound::Elsewhere);
        }
        pending.remove(state).ok_or(NoRound::Stale)
    }

    /// What the provider at `issuer` says of itself, asked now unless that is known.
    async fn metadata(&self, issuer: &str) -> Result<Metadata, Fault> {
        let mut known = self.known.lock().await;
        if let Some(known) = known.as_ref().filter(|known| known.issuer == issuer) {
            let serves = match &known.found {
                Ok(_) => KNOWN_TIME,
                Err(_) => FAULT_TIME,
            };
            if known.at.elapsed() < serves {
                return known.found.clone();
            }
        }
        let found = oidc::discover(issuer).await;
        *known = Some(Known {
            issuer: issuer.to_owned(),
            at: Instant::now(),
            found: found.clone(),
        });
        found
    }
}

/// The round to forget when there is no more room: the oldest sign-in of the address that has the
/// most, so that a crowd from one place pushes out its own. A link only goes when there is nothing
/// else: only a connected browser starts one.
fn least_useful(pending: &HashMap<String, Round>) -> Option<String> {
    let mut held = HashMap::<_, usize>::new();
    for round in pending.values() {
        *held.entry(round.client).or_default() += 1;
    }
    pending
        .iter()
        .max_by_key(|(_, round)| {
            let sign_in = matches!(round.purpose, Purpose::SignIn);
            (sign_in, held[&round.client], round.started.elapsed())
        })
        .map(|(state, _)| state.clone())
}

/// While authentication is off, this way is neither used nor changed.
fn in_use(state: &HostState) -> Result<(), Box<Response>> {
    match state.open_as {
        Some(_) => Err(Box::new(no_session())),
        None => Ok(()),
    }
}

/// The provider a browser may sign in at now, from where it asks, and its secret. `allowed` is
/// [`safe_origin`]'s answer.
pub(super) async fn open_provider(
    state: &HostState,
    allowed: bool,
) -> Result<Option<Provider>, Box<Response>> {
    if !allowed {
        return Ok(None);
    }
    let config_dir = state.config_dir.clone();
    browser::browser_operation(state.browser_db.clone(), move |store| {
        Ok(store.provider()?.filter(|provider| {
            provider.subject.is_some()
                && oidc::client_secret(config_dir.as_deref(), provider).is_ok()
        }))
    })
    .await
    .map_err(|_| Box::new(problem::internal()))
}

/// The provider at once with its secret or why that one cannot be read.
type Configured = (Provider, Result<String, SecretProblem>);

async fn configured(state: &HostState) -> Result<Option<Configured>, Box<Response>> {
    let config_dir = state.config_dir.clone();
    browser::browser_operation(state.browser_db.clone(), move |store| {
        let provider = store.provider()?;
        Ok(provider.map(|provider| {
            let secret = oidc::client_secret(config_dir.as_deref(), &provider);
            (provider, secret)
        }))
    })
    .await
    .map_err(|_| Box::new(problem::internal()))
}

/// The callback address at `origin`, as registered at the provider.
fn callback_at(origin: &str) -> String {
    format!("{origin}{SIGN_IN_OIDC_CALLBACK}")
}

/// Sends the browser to the provider: `200 {location}` and the cookie that ties the round to it.
async fn depart(
    state: &HostState,
    (client, https): (Option<IpAddr>, bool),
    origin: &str,
    provider: Provider,
    purpose: Purpose,
) -> Result<Response, Box<Response>> {
    let metadata = state
        .oidc
        .metadata(&provider.issuer)
        .await
        .map_err(|fault| Box::new(provider_fault(&fault)))?;
    let callback = callback_at(origin);
    let departure = oidc::depart(metadata, &provider, &callback).map_err(|error| {
        tracing::error!(%error, "preparing a sign-in at the provider failed");
        Box::new(problem::internal())
    })?;
    let browser = CsrfToken::new_random_len(32).into_secret();
    let mut response = Json(OidcDeparture {
        location: departure.location,
    })
    .into_response();
    let bound = round_cookie(
        &browser,
        ROUND_TIME.as_secs(),
        state.secure_cookies || https,
    );
    response.headers_mut().insert(header::SET_COOKIE, bound);
    let round = Round {
        browser,
        client,
        started: Instant::now(),
        provider,
        callback,
        nonce: departure.nonce,
        verifier: departure.verifier,
        purpose,
    };
    state.oidc.start(departure.state, round);
    Ok(response)
}

/// `Lax`: see the module's documentation. Never cleared: a round that ends could not tell it from
/// the one of a newer round, started in another tab meanwhile. It ends with its round's time and
/// means nothing without it.
fn round_cookie(value: &str, max_age: u64, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    let mut value = HeaderValue::from_str(&format!(
        "{ROUND_COOKIE}={value}; Path={SIGN_IN_OIDC_CALLBACK}; HttpOnly; SameSite=Lax; \
         Max-Age={max_age}{secure}"
    ))
    .expect("a random token is ASCII");
    value.set_sensitive(true);
    value
}

fn provider_fault(fault: &Fault) -> Response {
    tracing::warn!(problem = fault.kind.as_str(), detail = %fault.detail, "the identity provider cannot be used");
    let code = match fault.kind {
        FaultKind::Unreachable => "provider_unreachable",
        _ => "provider_invalid",
    };
    problem::problem(StatusCode::BAD_GATEWAY, code, vec![])
}

/// `POST /api/v1/sign-in/oidc`: starts signing in. `404`, as for a path that does not exist, unless
/// `GET /api/v1/sign-in` lists this way; `403 origin` without an allowed `Origin`; `502
/// provider_unreachable` or `provider_invalid`.
pub(in crate::web) async fn start(State(state): State<HostState>, request: Request) -> Response {
    match start_sign_in(&state, request).await {
        Ok(response) => response,
        Err(refusal) => *refusal,
    }
}

async fn start_sign_in(state: &HostState, request: Request) -> Result<Response, Box<Response>> {
    in_use(state)?;
    let origin = safe_origin(state, &request);
    let from_the_page = origin_allowed(request.headers(), &state.origins);
    let from = (client_address(&request), through_https(&request));
    let provider = open_provider(state, origin.is_some()).await?;
    let (Some(origin), Some(provider)) = (origin, provider) else {
        return Err(Box::new(problem::not_found()));
    };
    if !from_the_page {
        return Err(Box::new(problem::forbidden("origin")));
    }
    depart(state, from, origin, provider, Purpose::SignIn).await
}

/// How a round ended, as the page is told.
#[derive(Clone, Copy)]
enum End {
    SignedIn,
    Linked,
    /// No such round for this browser: used, too old, or another browser's.
    Stale,
    /// Given up at the provider, or refused there.
    Denied,
    ProviderError,
    Unreachable,
    ClientRefused,
    /// The token did not check.
    IdentityRefused,
    NotLinked,
    /// The session, the settings or the password is no longer what the link was decided on.
    Changed,
    RightOver,
    /// This way was turned off meanwhile.
    Closed,
    Failed,
}

impl End {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignedIn => "signed_in",
            Self::Linked => "linked",
            Self::Stale => "stale",
            Self::Denied => "denied",
            Self::ProviderError => "provider_error",
            Self::Unreachable => "unreachable",
            Self::ClientRefused => "client_refused",
            Self::IdentityRefused => "identity_refused",
            Self::NotLinked => "not_linked",
            Self::Changed => "changed",
            Self::RightOver => "right_over",
            Self::Closed => "closed",
            Self::Failed => "failed",
        }
    }
}

/// `response` made a redirect to the page, always the same address: nothing the provider or the
/// request said is in it, and the code and the state leave the address bar and the history.
fn back_to_the_page(mut response: Response, end: End) -> Response {
    *response.status_mut() = StatusCode::SEE_OTHER;
    let headers = response.headers_mut();
    let page = HeaderValue::from_str(&format!("/#oidc={}", end.as_str())).expect("a known word");
    headers.insert(header::LOCATION, page);
    let quiet = HeaderValue::from_static("no-referrer");
    headers.insert(header::REFERRER_POLICY, quiet);
    response
}

/// `GET /api/v1/sign-in/oidc/callback`: where the provider sends the browser back. Always `303` to
/// the page with a word on how it ended, never kept in the history; `404` for a home without a
/// provider, where this way may not be used and at another address than the round's, which it does
/// not spend.
pub(in crate::web) async fn callback(
    State(state): State<HostState>,
    query: Result<Query<Vec<(String, String)>>, QueryRejection>,
    request: Request,
) -> Response {
    if let Err(refusal) = in_use(&state) {
        return *refusal;
    }
    let Some(origin) = safe_origin(&state, &request) else {
        return problem::not_found();
    };
    let query = query.map(|Query(query)| query).unwrap_or_default();
    // Exactly one: a parameter given twice is none of a provider's.
    let parameter = |name: &str| {
        let mut values = query.iter().filter(|(named, _)| named == name);
        match (values.next(), values.next()) {
            (Some((_, value)), None) => Some(value.as_str()),
            _ => None,
        }
    };
    let headers = request.headers();
    let round = parameter("state")
        .zip(auth::cookie(headers, ROUND_COOKIE))
        .ok_or(NoRound::Stale)
        .and_then(|(given, browser)| state.oidc.finish(given, browser, &callback_at(origin)));
    let round = match round {
        Ok(round) => round,
        Err(NoRound::Elsewhere) => return problem::not_found(),
        Err(NoRound::Stale) => {
            return match configured(&state).await {
                Ok(Some(_)) => back_to_the_page(StatusCode::SEE_OTHER.into_response(), End::Stale),
                Ok(None) => problem::not_found(),
                Err(refusal) => *refusal,
            };
        }
    };
    let newcomer = newcomer(headers, client_address(&request));
    let (end, session) = match (parameter("error"), parameter("code")) {
        (Some("access_denied"), _) => (End::Denied, None),
        (None, Some(code)) => conclude(&state, round, code.to_owned(), newcomer).await,
        _ => (End::ProviderError, None),
    };
    let response = match session {
        Some(secret) => cookie(
            &secret,
            SESSION_TTL / 1000,
            state.secure_cookies || through_https(&request),
        ),
        None => StatusCode::SEE_OTHER.into_response(),
    };
    back_to_the_page(response, end)
}

/// Trades the code for an identity and does what the round was for; the secret of the session
/// opened, if one was.
async fn conclude(
    state: &HostState,
    round: Round,
    code: String,
    newcomer: Newcomer,
) -> (End, Option<String>) {
    // Read again: the settings of now, never the secret of one provider sent to another.
    let secret = match configured(state).await {
        Ok(Some((now, _))) if !now.same_client(&round.provider) => return (End::Changed, None),
        Ok(Some((_, Ok(secret)))) => secret,
        Ok(_) => return (End::Closed, None),
        Err(_) => return (End::Failed, None),
    };
    let Round {
        provider,
        callback,
        nonce,
        verifier,
        purpose,
        ..
    } = round;
    let subject = async {
        // Asked at each round: a provider may change its keys at any time.
        let metadata = oidc::discover(&provider.issuer)
            .await
            .map_err(Refused::Fault)?;
        oidc::identity(
            metadata, &provider, secret, &callback, code, &nonce, verifier,
        )
        .await
    }
    .await;
    let subject = match subject {
        Ok(subject) => subject,
        Err(refused) => return (refusal(refused), None),
    };
    let revocations = state.revocations.clone();
    let done = browser::browser_operation(state.browser_db.clone(), move |store| {
        let now = now_ms();
        let done = match purpose {
            Purpose::SignIn => {
                let opened = store.open_with_identity(&provider, &subject, &newcomer, now)?;
                match opened {
                    Some(secret) => (End::SignedIn, Some(secret)),
                    None => (End::NotLinked, None),
                }
            }
            Purpose::Link {
                session_hash,
                account,
                proof,
            } => {
                let on = (&provider, account.as_ref());
                let end = match store.link_identity(&session_hash, on, &subject, proof, now)? {
                    Some(AccountChange::Done { .. }) => End::Linked,
                    Some(AccountChange::RightOver) => End::RightOver,
                    Some(AccountChange::Changed) | None => End::Changed,
                };
                (end, None)
            }
        };
        // Another identity linked, or a new browser in the place of the oldest one.
        revocations.send_replace(());
        Ok(done)
    })
    .await;
    match done {
        Ok((End::NotLinked, _)) => {
            tracing::warn!("an identity that is not the owner's tried to sign in");
            (End::NotLinked, None)
        }
        Ok(done) => done,
        Err(_) => (End::Failed, None),
    }
}

fn refusal(refused: Refused) -> End {
    let (end, reason) = match refused {
        Refused::Fault(fault) => {
            let end = match fault.kind {
                FaultKind::Unreachable => End::Unreachable,
                _ => End::ProviderError,
            };
            (end, fault.detail)
        }
        Refused::Client(reason) => (End::ClientRefused, reason),
        Refused::Provider(reason) => (End::ProviderError, reason),
        Refused::Identity(reason) => (End::IdentityRefused, reason),
    };
    tracing::warn!(end = end.as_str(), %reason, "the provider gave no identity");
    end
}

/// This way as the owner's page shows it. `origin` is [`safe_origin`]'s answer.
pub(super) fn admin_state(
    state: &HostState,
    origin: Option<&str>,
    provider: Option<Provider>,
) -> AdminOidc {
    let problem = provider
        .as_ref()
        .and_then(|provider| oidc::client_secret(state.config_dir.as_deref(), provider).err())
        .map(|problem| problem.as_str().to_owned());
    let allowed_here = origin.is_some();
    // Asked at another address, the page still says what to register.
    let origin = origin.or_else(|| {
        let mut origins = state.origins.iter().map(String::as_str);
        origins.find(|origin| super::safe(origin))
    });
    let linked = provider
        .as_ref()
        .is_some_and(|provider| provider.subject.is_some());
    let (issuer, client_id, name) = match provider {
        Some(provider) => (
            Some(provider.issuer),
            Some(provider.client_id),
            provider.name,
        ),
        None => (None, None, None),
    };
    AdminOidc {
        configured: issuer.is_some(),
        linked,
        issuer,
        client_id,
        name,
        problem,
        allowed_here,
        callback: origin.map(callback_at),
    }
}

/// What a change of this way is decided on.
async fn access(
    state: &HostState,
    headers: &HeaderMap,
) -> Result<(Access, Option<Provider>), Box<Response>> {
    as_owner(state, headers, |store, secret, now| {
        let provider = store.provider()?;
        Ok(store
            .account_access(secret, now)?
            .map(|access| (access, provider)))
    })
    .await
}

fn done(change: AccountChange) -> Result<(), Box<Response>> {
    match change {
        AccountChange::Done { .. } => Ok(()),
        AccountChange::Changed => Err(account_changed()),
        AccountChange::RightOver => Err(current_missing()),
    }
}

/// `409` with the reason the client's secret cannot be read or kept.
fn no_secret(problem: SecretProblem) -> Box<Response> {
    let code = problem.as_str();
    Box::new(problem::problem(StatusCode::CONFLICT, code, vec![]))
}

/// `PUT /api/v1/admin/sign-in/oidc`: the provider's address, the client and its secret. `204`; opens
/// nothing until an identity is linked. `422 invalid` names the field, `409 plain_http` where the
/// secret would travel in clear, `409 vault_locked` when it cannot be kept. Changing a linked
/// provider asks for what changing the password does.
pub(in crate::web) async fn save(State(state): State<HostState>, request: Request) -> Response {
    match save_settings(&state, request).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => *refusal,
    }
}

fn check_settings(
    settings: &OidcSettings,
    next: &Provider,
    previous: Option<&Provider>,
) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    if let Err(fault) = oidc::issuer_url(&next.issuer) {
        errors.push(field("/issuer", fault.kind.as_str(), &fault.detail));
    }
    let mut sized = |path, value: &str, most| {
        if value.is_empty() {
            errors.push(field(path, "required", "a value is needed"));
        } else if value.len() > most {
            errors.push(field(path, "too_long", &format!("at most {most} bytes")));
        }
    };
    sized("/client_id", &next.client_id, MAX_CLIENT_ID);
    match &settings.client_secret {
        Some(secret) => sized("/client_secret", secret, secrets::MAX_VALUE_BYTES),
        // Never sent to an address or for a client it was not given for.
        None if !previous.is_some_and(|previous| previous.same_client(next)) => {
            sized("/client_secret", "", 0);
        }
        None => {}
    }
    if let Some(name) = &next.name
        && (name.chars().count() > MAX_NAME || name.contains(char::is_control))
    {
        errors.push(field(
            "/name",
            "name",
            "a name is one line of 40 characters",
        ));
    }
    errors
}

async fn save_settings(state: &HostState, request: Request) -> Result<(), Box<Response>> {
    in_use(state)?;
    let (headers, client) = (request.headers().clone(), client_address(&request));
    if safe_origin(state, &request).is_none() {
        return Err(plain_http());
    }
    let settings: OidcSettings = read_body(request).await?;
    let (access, previous) = access(state, &headers).await?;
    let next = Provider {
        issuer: settings.issuer.trim().to_owned(),
        client_id: settings.client_id.trim().to_owned(),
        name: settings
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        subject: None,
    };
    let errors = check_settings(&settings, &next, previous.as_ref());
    if !errors.is_empty() {
        return Err(invalid(errors));
    }
    let secret = match (settings.client_secret, state.config_dir.clone()) {
        (Some(secret), Some(config_dir)) => {
            // Said before the password is checked; read again when the secret is kept.
            match oidc::client_secret(Some(&config_dir), &next) {
                Ok(_) | Err(SecretProblem::Missing) => {}
                Err(problem) => return Err(no_secret(problem)),
            }
            let Some(kept) = oidc::kept_secret(&next, secret) else {
                let why = "it does not fit in the vault with its address";
                return Err(invalid(vec![field("/client_secret", "too_long", why)]));
            };
            Some((config_dir, kept))
        }
        (Some(_), None) => return Err(no_secret(SecretProblem::VaultError)),
        (None, _) => None,
    };
    let linked = previous.as_ref().is_some_and(|it| it.subject.is_some());
    let proof = if linked {
        check_current(state, client, &access, settings.current_password).await?
    } else {
        Proof::Password
    };
    let saved = as_owner(state, &headers, move |store, session, now| {
        let on = (previous.as_ref(), access.account.as_ref());
        store.set_provider(session, on, &next, proof, now, || {
            if let Some((config_dir, secret)) = secret {
                secrets::set(&config_dir, oidc::CLIENT_SECRET, &secret)?;
            }
            Ok(())
        })
    })
    .await?;
    done(saved)
}

/// `POST /api/v1/admin/sign-in/oidc/check`: asks the address what it is, without saving anything.
/// `200 {problem, detail}`, both `null` when it is a provider this program can use.
pub(in crate::web) async fn check(State(state): State<HostState>, request: Request) -> Response {
    if let Err(refusal) = in_use(&state) {
        return *refusal;
    }
    let OidcCheck { issuer } = match read_body(request).await {
        Ok(body) => body,
        Err(refusal) => return *refusal,
    };
    let fault = oidc::discover(issuer.trim()).await.err();
    let (problem, detail) = fault
        .map(|fault| (fault.kind.as_str().to_owned(), fault.detail))
        .unzip();
    Json(OidcChecked { problem, detail }).into_response()
}

/// `POST /api/v1/admin/sign-in/oidc/link`: starts linking the identity the owner signs in with at
/// the provider, in place of the one linked before. Answers as [`start`]; `404` without settings,
/// the refusals of [`save`] otherwise.
pub(in crate::web) async fn link(State(state): State<HostState>, request: Request) -> Response {
    match start_link(&state, request).await {
        Ok(response) => response,
        Err(refusal) => *refusal,
    }
}

async fn start_link(state: &HostState, request: Request) -> Result<Response, Box<Response>> {
    in_use(state)?;
    let (headers, client) = (request.headers().clone(), client_address(&request));
    let https = through_https(&request);
    let Some(origin) = safe_origin(state, &request).map(str::to_owned) else {
        return Err(plain_http());
    };
    let OidcProof { current_password } = read_body(request).await?;
    let (access, provider) = access(state, &headers).await?;
    let Some(provider) = provider else {
        return Err(Box::new(problem::not_found()));
    };
    if let Some((_, Err(problem))) = configured(state).await? {
        return Err(no_secret(problem));
    }
    let proof = check_current(state, client, &access, current_password).await?;
    let Some(session) = auth::session_cookie(&headers) else {
        return Err(Box::new(problem::unauthenticated()));
    };
    let purpose = Purpose::Link {
        session_hash: pairing::hash(session),
        account: access.account,
        proof,
    };
    depart(state, (client, https), &origin, provider, purpose).await
}

/// `POST /api/v1/admin/sign-in/oidc/off`: forgets the settings, the identity and the secret;
/// connected browsers stay. `200 {secret_left}`; `404` without settings; asks for what turning the
/// password off does.
pub(in crate::web) async fn off(State(state): State<HostState>, request: Request) -> Response {
    match turn_off(&state, request).await {
        Ok(response) => response,
        Err(refusal) => *refusal,
    }
}

async fn turn_off(state: &HostState, request: Request) -> Result<Response, Box<Response>> {
    in_use(state)?;
    let (headers, client) = (request.headers().clone(), client_address(&request));
    let allowed = safe_origin(state, &request).is_some();
    let OidcProof { current_password } = read_body(request).await?;
    let (access, provider) = access(state, &headers).await?;
    if !allowed && (current_needed(&access) || current_password.is_some()) {
        return Err(plain_http());
    }
    let Some(provider) = provider else {
        return Err(Box::new(problem::not_found()));
    };
    let proof = check_current(state, client, &access, current_password).await?;
    let config_dir = state.config_dir.clone();
    let (removed, secret_left) = as_owner(state, &headers, move |store, session, now| {
        let on = (&provider, access.account.as_ref());
        let removed = store.remove_provider(session, on, proof, now)?;
        // After the settings: a vault that cannot be opened does not keep this way open.
        let left = matches!(removed, Some(AccountChange::Done { .. }))
            && config_dir.is_some_and(|dir| secrets::remove(&dir, oidc::CLIENT_SECRET).is_err());
        Ok(removed.map(|removed| (removed, left)))
    })
    .await?;
    done(removed)?;
    Ok(Json(OidcOff { secret_left }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(address: [u8; 4], purpose: Purpose) -> Round {
        Round {
            browser: "browser".into(),
            client: Some(IpAddr::from(address)),
            started: Instant::now(),
            provider: Provider {
                issuer: "https://auth.example".into(),
                client_id: "client".into(),
                name: None,
                subject: None,
            },
            callback: String::new(),
            nonce: Nonce::new(String::new()),
            verifier: PkceCodeVerifier::new(String::new()),
            purpose,
        }
    }

    // Given the owner's sign-in and a link under way
    // When a crowd at a few other addresses starts more rounds than are remembered
    // Then the crowd's own are forgotten, never the owner's, and the number stays bounded
    #[tokio::test(start_paused = true)]
    async fn a_crowd_pushes_out_its_own_rounds() {
        let rounds = Rounds::default();
        rounds.start("mine".into(), round([192, 0, 2, 1], Purpose::SignIn));
        let link = Purpose::Link {
            session_hash: String::new(),
            account: None,
            proof: Proof::Password,
        };
        rounds.start("link".into(), round([198, 51, 100, 0], link));
        for n in 0..MAX_ROUNDS + 50 {
            tokio::time::advance(Duration::from_millis(1)).await;
            let last = u8::try_from(n % 4).unwrap();
            let from = round([198, 51, 100, last], Purpose::SignIn);
            rounds.start(format!("crowd-{n}"), from);
        }
        assert_eq!(rounds.pending.lock().unwrap().len(), MAX_ROUNDS);
        assert!(rounds.finish("crowd-0", "browser", "").is_err());
        assert!(rounds.finish("mine", "browser", "").is_ok());
        assert!(rounds.finish("link", "browser", "").is_ok());
    }
}
