//! The owner's OpenID Connect provider as this program talks to it. The protocol is the
//! `openidconnect` crate's: discovery, authorization code with PKCE S256, `state`, `nonce`, and the
//! signature, issuer, audience and dates of a token. Here are its HTTP requests, kept short, bounded
//! and off plain HTTP, and what went wrong in words the owner's page can translate.

use std::path::Path;
use std::time::Duration;

use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreClientAuthMethod, CoreErrorResponseType,
    CoreProviderMetadata,
};
use openidconnect::url::Url;
use openidconnect::{
    AuthType, AuthorizationCode, ClientId, ClientSecret, CsrfToken, DiscoveryError,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, IssuerUrl, Nonce,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RequestTokenError, TokenResponse,
};

use serde::{Deserialize, Serialize};

use crate::pairing::Provider;
use crate::secrets::{self, SecretError};

/// The name the client's secret has in the vault. Only Administration › Connexion writes it
/// ([`secrets::reserved`]).
pub const CLIENT_SECRET: &str = "oidc_client_secret";
/// One request to the provider, connection included.
const REQUEST_TIME: Duration = Duration::from_secs(5);
/// All the requests of one step of a sign-in.
const STEP_TIME: Duration = Duration::from_secs(10);
/// A discovery document, a key set or a token answer is some kilobytes.
const MAX_ANSWER: usize = 1024 * 1024;
/// The longest technical detail shown to the owner.
const MAX_DETAIL: usize = 400;

pub type Metadata = CoreProviderMetadata;

/// Why the provider cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultKind {
    /// Not an address a provider can have.
    Address,
    /// It, or an address it gives, is plain HTTP.
    PlainHttp,
    Unreachable,
    Certificate,
    NotAProvider,
    /// It calls itself by another address than the one asked.
    IssuerDiffers,
}

impl FaultKind {
    /// The word the API gives.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Address => "address",
            Self::PlainHttp => "plain_http",
            Self::Unreachable => "unreachable",
            Self::Certificate => "certificate",
            Self::NotAProvider => "not_a_provider",
            Self::IssuerDiffers => "issuer_differs",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Fault {
    pub kind: FaultKind,
    /// Technical, in English, without anything secret.
    pub detail: String,
}

impl Fault {
    fn new(kind: FaultKind, detail: impl Into<String>) -> Self {
        let mut detail = detail.into();
        detail.truncate(detail.floor_char_boundary(MAX_DETAIL));
        Self { kind, detail }
    }
}

#[derive(Debug, thiserror::Error)]
enum HttpError {
    #[error("{0} is plain HTTP")]
    Plain(Url),
    #[error("the server answered {0}")]
    Down(reqwest::StatusCode),
    #[error("the answer is too long")]
    TooLong,
    #[error("the address of a request is not valid")]
    Address,
    #[error(transparent)]
    Request(#[from] reqwest::Error),
    #[error(transparent)]
    Answer(#[from] openidconnect::http::Error),
}

/// HTTPS, or plain HTTP that does not leave the machine.
fn may_travel(url: &Url) -> bool {
    let local = match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    url.scheme() == "https" || (url.scheme() == "http" && local)
}

/// `issuer` as the provider's address: absolute, with nothing after its path.
///
/// # Errors
/// [`FaultKind::Address`] or [`FaultKind::PlainHttp`].
pub fn issuer_url(issuer: &str) -> Result<IssuerUrl, Fault> {
    let refused = |why: &str| Fault::new(FaultKind::Address, why);
    let url = Url::parse(issuer).map_err(|error| refused(&error.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(refused("not a web address"));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(refused("an address without user, `?` or `#` is needed"));
    }
    if !may_travel(&url) {
        return Err(Fault::new(
            FaultKind::PlainHttp,
            HttpError::Plain(url).to_string(),
        ));
    }
    IssuerUrl::new(issuer.to_owned()).map_err(|error| refused(&error.to_string()))
}

/// Made for each step: a certificate authority just added to the system is then known without a
/// restart, and a home without this option pays nothing.
fn http_client() -> Result<reqwest::Client, HttpError> {
    Ok(reqwest::Client::builder()
        // A redirect could lead a request, and the client's secret with it, anywhere.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_TIME)
        .build()?)
}

/// One request of the `openidconnect` crate.
async fn send(client: reqwest::Client, request: HttpRequest) -> Result<HttpResponse, HttpError> {
    let url: Url = request
        .uri()
        .to_string()
        .parse()
        .map_err(|_| HttpError::Address)?;
    if !may_travel(&url) {
        return Err(HttpError::Plain(url));
    }
    let mut answer = client.execute(request.try_into()?).await?;
    // Also what a proxy says for a provider that is stopped.
    if answer.status().is_server_error() {
        return Err(HttpError::Down(answer.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(HttpError::TooLong);
        }
        body.extend_from_slice(&chunk);
    }
    let mut built = openidconnect::http::Response::builder().status(answer.status());
    for (name, value) in answer.headers() {
        built = built.header(name, value);
    }
    Ok(built.body(body)?)
}

/// `error` with everything it comes from.
fn chain(error: &dyn std::error::Error) -> String {
    let mut said = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        said.push_str(": ");
        said.push_str(&cause.to_string());
        next = cause.source();
    }
    said
}

fn http_fault(error: &HttpError) -> Fault {
    let said = chain(error);
    let kind = match error {
        HttpError::Plain(_) => FaultKind::PlainHttp,
        // rustls gives its reason in words only.
        HttpError::Request(_) if said.contains("certificate") => FaultKind::Certificate,
        HttpError::Request(_) | HttpError::Down(_) => FaultKind::Unreachable,
        HttpError::TooLong | HttpError::Address | HttpError::Answer(_) => FaultKind::NotAProvider,
    };
    Fault::new(kind, said)
}

/// Asks the provider at `issuer` what it is and for its keys.
///
/// # Errors
/// Every [`FaultKind`].
pub async fn discover(issuer: &str) -> Result<Metadata, Fault> {
    let issuer = issuer_url(issuer)?;
    let client = http_client().map_err(|error| http_fault(&error))?;
    let http = |request| send(client.clone(), request);
    let found = tokio::time::timeout(STEP_TIME, Metadata::discover_async(issuer, &http))
        .await
        .map_err(|_| Fault::new(FaultKind::Unreachable, "no answer in time"))?;
    let metadata = found.map_err(|error| match &error {
        DiscoveryError::Request(error) => http_fault(error),
        DiscoveryError::Validation(said) => Fault::new(FaultKind::IssuerDiffers, said),
        _ => Fault::new(FaultKind::NotAProvider, chain(&error)),
    })?;
    let Some(token) = metadata.token_endpoint() else {
        return Err(Fault::new(FaultKind::NotAProvider, "no token endpoint"));
    };
    for url in [metadata.authorization_endpoint().url(), token.url()] {
        if !may_travel(url) {
            let plain = HttpError::Plain(url.clone());
            return Err(http_fault(&plain));
        }
    }
    Ok(metadata)
}

type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

fn client(
    metadata: Metadata,
    client_id: &str,
    secret: Option<String>,
    callback: &str,
) -> anyhow::Result<Client> {
    // The secret goes in the header unless the provider says it only takes it in the body.
    let in_body = metadata
        .token_endpoint_auth_methods_supported()
        .is_some_and(|methods| {
            methods.contains(&CoreClientAuthMethod::ClientSecretPost)
                && !methods.contains(&CoreClientAuthMethod::ClientSecretBasic)
        });
    Ok(CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(client_id.to_owned()),
        secret.map(ClientSecret::new),
    )
    .set_auth_type(if in_body {
        AuthType::RequestBody
    } else {
        AuthType::BasicAuth
    })
    .set_redirect_uri(RedirectUrl::new(callback.to_owned())?))
}

/// What a browser takes to the provider, and what is kept to check what it brings back.
pub struct Departure {
    pub location: String,
    pub state: String,
    pub nonce: Nonce,
    pub verifier: PkceCodeVerifier,
}

/// Prepares one sign-in at the provider, which comes back to `callback`.
pub fn depart(
    metadata: Metadata,
    provider: &Provider,
    callback: &str,
) -> anyhow::Result<Departure> {
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    // `openid` is the only scope: the crate asks for it, and nothing else is of use here.
    let (location, state, nonce) = client(metadata, &provider.client_id, None, callback)?
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .set_pkce_challenge(challenge)
        .url();
    Ok(Departure {
        location: location.into(),
        state: state.into_secret(),
        nonce,
        verifier,
    })
}

/// Why a code gave no identity.
#[derive(Debug)]
pub enum Refused {
    Fault(Fault),
    /// The provider does not know this client, or not with this secret.
    Client(String),
    Provider(String),
    /// The token is missing or did not check.
    Identity(String),
}

/// Trades `code` for a token, checks it and gives the `sub` it names. Its `iss` is the issuer of
/// `metadata`, or it is refused.
///
/// # Errors
/// See [`Refused`]; none of them carries the code, the token or the identity.
pub async fn identity(
    metadata: Metadata,
    provider: &Provider,
    secret: String,
    callback: &str,
    code: String,
    nonce: &Nonce,
    verifier: PkceCodeVerifier,
) -> Result<String, Refused> {
    let internal = |error: &dyn std::fmt::Display| Refused::Provider(error.to_string());
    let http_client = http_client().map_err(|error| Refused::Fault(http_fault(&error)))?;
    let http = |request| send(http_client.clone(), request);
    let client = client(metadata, &provider.client_id, Some(secret), callback)
        .map_err(|error| internal(&error))?;
    let request = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|error| internal(&error))?
        .set_pkce_verifier(verifier);
    let answer = tokio::time::timeout(STEP_TIME, request.request_async(&http))
        .await
        .map_err(|_| Refused::Fault(Fault::new(FaultKind::Unreachable, "no answer in time")))?
        .map_err(|error| match error {
            RequestTokenError::Request(error) => Refused::Fault(http_fault(&error)),
            // The code alone: a description is free text of the provider's.
            RequestTokenError::ServerResponse(said) => {
                let error = said.error().to_string();
                match said.error() {
                    CoreErrorResponseType::InvalidClient
                    | CoreErrorResponseType::UnauthorizedClient => Refused::Client(error),
                    _ => Refused::Provider(error),
                }
            }
            RequestTokenError::Parse(error, _) => Refused::Provider(error.to_string()),
            RequestTokenError::Other(error) => Refused::Provider(error),
        })?;
    let token = answer
        .id_token()
        .ok_or_else(|| Refused::Identity("no identity token".to_owned()))?;
    let claims = token
        .claims(&client.id_token_verifier(), nonce)
        .map_err(|error| Refused::Identity(chain(&error)))?;
    Ok(claims.subject().to_string())
}

/// Why this way in is off although an identity is linked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecretProblem {
    VaultLocked,
    VaultError,
    Missing,
}

impl SecretProblem {
    /// The word the API and `health` give.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VaultLocked => "vault_locked",
            Self::VaultError => "vault_error",
            Self::Missing => "secret_missing",
        }
    }
}

/// What the vault keeps, in one value: the secret with the client it was given for. The vault and
/// the settings are two files, which a crash or a backup can leave at two different moments; a secret
/// kept alone could then be sent to another provider.
#[derive(Serialize, Deserialize)]
struct Kept {
    issuer: String,
    client_id: String,
    secret: String,
}

/// `secret`, given for the client of `provider`, as the vault keeps it; `None` when it is too long
/// for it.
pub fn kept_secret(provider: &Provider, secret: String) -> Option<String> {
    let kept = Kept {
        issuer: provider.issuer.clone(),
        client_id: provider.client_id.clone(),
        secret,
    };
    serde_json::to_string(&kept)
        .ok()
        .filter(|value| secrets::valid_value(value))
}

/// The secret of the client of `provider`, or why it cannot be read. One given for another client is
/// as missing.
pub fn client_secret(
    config_dir: Option<&Path>,
    provider: &Provider,
) -> Result<String, SecretProblem> {
    match config_dir.map(|dir| secrets::get(dir, CLIENT_SECRET)) {
        Some(Ok(Some(value))) => serde_json::from_str::<Kept>(&value)
            .ok()
            .filter(|kept| kept.issuer == provider.issuer && kept.client_id == provider.client_id)
            .map(|kept| kept.secret)
            .ok_or(SecretProblem::Missing),
        Some(Ok(None)) | None => Err(SecretProblem::Missing),
        Some(Err(SecretError::Locked(_))) => Err(SecretProblem::VaultLocked),
        Some(Err(_)) => Err(SecretProblem::VaultError),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_never_leaves_the_machine() {
        for (url, allowed) in [
            ("https://auth.example/", true),
            ("http://localhost:9091/", true),
            ("http://127.0.0.1:9091/", true),
            ("http://[::1]:9091/", true),
            ("http://auth.example/", false),
            ("http://localhost.example/", false),
            ("http://10.0.0.1/", false),
            ("ftp://localhost/", false),
        ] {
            assert_eq!(may_travel(&Url::parse(url).unwrap()), allowed, "{url}");
        }
    }

    #[test]
    fn a_detail_is_cut_between_characters() {
        let fault = Fault::new(FaultKind::NotAProvider, "é".repeat(500));
        assert_eq!(fault.detail.len(), MAX_DETAIL);
    }
}
