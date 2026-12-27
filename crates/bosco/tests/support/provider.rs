//! A small OpenID Connect provider on loopback for tests. It signs its tokens with a key made at
//! random, checks what a real one checks at its token endpoint, and can be told to answer badly.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreIdToken, CoreIdTokenClaims, CoreJwsSigningAlgorithm,
};
use openidconnect::{
    Audience, EmptyAdditionalClaims, IssuerUrl, JsonWebKeyId, Nonce, PrivateSigningKey,
    StandardClaims, SubjectIdentifier,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const CLIENT: &str = "assistant-client";
pub const SECRET: &str = "client-marker-secret";

/// What is wrong with the next tokens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Token {
    Good,
    /// Signed by a key that is not the published one, under the published one's name.
    WrongSignature,
    Unsigned,
    WrongIssuer,
    WrongAudience,
    /// The right audience and one this client knows nothing of.
    ExtraAudience,
    WrongNonce,
    NoNonce,
    Expired,
    Missing,
}

/// How the discovery document answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Discovery {
    Good,
    NotFound,
    Html,
    Redirect,
    OtherIssuer,
    PlainEndpoint,
    TooLong,
    /// What a proxy answers for a provider that is stopped.
    BadGateway,
    Stuck,
}

struct Grant {
    subject: String,
    nonce: String,
    challenge: String,
    redirect: String,
}

struct Inner {
    issuer: String,
    key: [u8; 32],
    kid: String,
    token: Token,
    discovery: Discovery,
    secret_in_body: bool,
    grants: HashMap<String, Grant>,
    requests: Vec<String>,
}

#[derive(Clone)]
pub struct Provider {
    inner: Arc<Mutex<Inner>>,
    server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    pub issuer: String,
}

fn random() -> [u8; 32] {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes).unwrap();
    bytes
}

fn signing_key(seed: &[u8; 32], kid: &str) -> CoreEdDsaPrivateSigningKey {
    // PKCS #8 of an Ed25519 key: a fixed header, then the 32 bytes.
    let mut der = hex::decode("302e020100300506032b657004220420").unwrap();
    der.extend_from_slice(seed);
    let kind = "PRIVATE KEY";
    let pem = format!(
        "-----BEGIN {kind}-----\n{}\n-----END {kind}-----\n",
        STANDARD.encode(der)
    );
    CoreEdDsaPrivateSigningKey::from_ed25519_pem(&pem, Some(JsonWebKeyId::new(kid.into()))).unwrap()
}

/// The parameters of an address the assistant sent a browser to.
pub fn query(location: &str) -> HashMap<String, String> {
    openidconnect::url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

impl Provider {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let provider = Self {
            inner: Arc::new(Mutex::new(Inner {
                issuer: issuer.clone(),
                key: random(),
                kid: "first".into(),
                token: Token::Good,
                discovery: Discovery::Good,
                secret_in_body: false,
                grants: HashMap::new(),
                requests: Vec::new(),
            })),
            server: Default::default(),
            issuer,
        };
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/moved", get(moved))
            .route("/keys", get(keys))
            .route("/token", post(token))
            .with_state(provider.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        *provider.server.lock().unwrap() = Some(server);
        provider
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    /// Nothing answers at this address any more.
    pub async fn stop(&self) {
        let server = self.server.lock().unwrap().take().unwrap();
        server.abort();
        let _ = server.await;
    }

    pub fn tokens(&self, token: Token) {
        self.inner().token = token;
    }

    pub fn discovery(&self, discovery: Discovery) {
        self.inner().discovery = discovery;
    }

    /// Says it takes the client's secret in the body only, and does.
    pub fn take_secret_in_body(&self) {
        self.inner().secret_in_body = true;
    }

    /// A new signing key; the old one is no longer published. `kid` may be the old one's name.
    pub fn change_keys(&self, kid: &str) {
        let mut inner = self.inner();
        inner.key = random();
        inner.kid = kid.into();
    }

    /// The paths asked for so far.
    pub fn requests(&self) -> Vec<String> {
        self.inner().requests.clone()
    }

    /// Someone signs in as `subject` at `location`: the code the browser is sent back with.
    pub fn sign_in(&self, location: &str, subject: &str) -> String {
        let asked = query(location);
        assert_eq!(asked["response_type"], "code");
        assert_eq!(asked["client_id"], CLIENT);
        assert_eq!(asked["scope"], "openid");
        assert_eq!(asked["code_challenge_method"], "S256");
        assert!(asked["state"].len() >= 16 && asked["nonce"].len() >= 16);
        let code = format!("code-marker-{}", hex::encode(random()));
        self.inner().grants.insert(
            code.clone(),
            Grant {
                subject: subject.into(),
                nonce: asked["nonce"].clone(),
                challenge: asked["code_challenge"].clone(),
                redirect: asked["redirect_uri"].clone(),
            },
        );
        code
    }
}

async fn discovery(State(provider): State<Provider>) -> Response {
    let (kind, issuer, in_body) = {
        let mut inner = provider.inner();
        inner.requests.push("discovery".into());
        (inner.discovery, inner.issuer.clone(), inner.secret_in_body)
    };
    let mut document = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
    });
    if in_body {
        document["token_endpoint_auth_methods_supported"] = json!(["client_secret_post"]);
    }
    match kind {
        Discovery::OtherIssuer => document["issuer"] = "https://other.example".into(),
        Discovery::PlainEndpoint => {
            document["authorization_endpoint"] = "http://provider.example/authorize".into();
        }
        Discovery::NotFound => return StatusCode::NOT_FOUND.into_response(),
        Discovery::BadGateway => return StatusCode::BAD_GATEWAY.into_response(),
        Discovery::Html => {
            return ([(header::CONTENT_TYPE, "text/html")], "<h1>Home</h1>").into_response();
        }
        Discovery::Redirect => {
            return (StatusCode::FOUND, [(header::LOCATION, "/moved")]).into_response();
        }
        // Right but for its size.
        Discovery::TooLong => document["padding"] = "x".repeat(4 * 1024 * 1024).into(),
        Discovery::Stuck => tokio::time::sleep(Duration::from_secs(3600)).await,
        Discovery::Good => {}
    }
    Json(document).into_response()
}

/// Where a client that follows redirects would find a good answer.
async fn moved(State(provider): State<Provider>) -> Response {
    provider.discovery(Discovery::Good);
    discovery(State(provider)).await
}

async fn keys(State(provider): State<Provider>) -> Json<Value> {
    let inner = provider.inner();
    let key = signing_key(&inner.key, &inner.kid).as_verification_key();
    Json(json!({ "keys": [key] }))
}

async fn token(State(provider): State<Provider>, headers: HeaderMap, body: String) -> Response {
    let refused =
        |status: StatusCode, error: &str| (status, Json(json!({ "error": error }))).into_response();
    let mut inner = provider.inner();
    inner.requests.push("token".into());
    let sent = query(&format!("http://form/?{body}"));
    let basic = format!("Basic {}", STANDARD.encode(format!("{CLIENT}:{SECRET}")));
    let known = if inner.secret_in_body {
        !headers.contains_key(header::AUTHORIZATION)
            && sent.get("client_id").is_some_and(|id| id == CLIENT)
            && sent.get("client_secret").is_some_and(|it| it == SECRET)
    } else {
        headers
            .get(header::AUTHORIZATION)
            .is_some_and(|value| value == basic.as_str())
    };
    if !known {
        return refused(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    let Some(grant) = inner.grants.remove(&sent["code"]) else {
        return refused(StatusCode::BAD_REQUEST, "invalid_grant");
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(sent["code_verifier"].as_bytes()));
    if challenge != grant.challenge || sent["redirect_uri"] != grant.redirect {
        return refused(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    let mut answer = json!({"access_token": "access-marker", "token_type": "Bearer"});
    if let Some(id_token) = id_token(&inner, &grant) {
        answer["id_token"] = id_token.into();
    }
    Json(answer).into_response()
}

fn id_token(inner: &Inner, grant: &Grant) -> Option<String> {
    let audience = |name: &str| Audience::new(name.into());
    let now = std::time::SystemTime::now();
    let expires = match inner.token {
        Token::Expired => now - Duration::from_secs(60),
        _ => now + Duration::from_secs(300),
    };
    let claims = CoreIdTokenClaims::new(
        IssuerUrl::new(match inner.token {
            Token::WrongIssuer => "http://127.0.0.1:1".into(),
            _ => inner.issuer.clone(),
        })
        .unwrap(),
        match inner.token {
            Token::WrongAudience => vec![audience("another-client")],
            Token::ExtraAudience => vec![audience(CLIENT), audience("another-client")],
            _ => vec![audience(CLIENT)],
        },
        expires.into(),
        (now - Duration::from_secs(120)).into(),
        StandardClaims::new(SubjectIdentifier::new(grant.subject.clone())),
        EmptyAdditionalClaims {},
    )
    .set_nonce(match inner.token {
        Token::NoNonce => None,
        Token::WrongNonce => Some(Nonce::new("another-nonce".into())),
        _ => Some(Nonce::new(grant.nonce.clone())),
    });
    match inner.token {
        Token::Missing => return None,
        Token::Unsigned => {
            let part = |value: &[u8]| URL_SAFE_NO_PAD.encode(value);
            let claims = serde_json::to_vec(&claims).unwrap();
            return Some(format!("{}.{}.", part(br#"{"alg":"none"}"#), part(&claims)));
        }
        _ => {}
    }
    let seed = match inner.token {
        Token::WrongSignature => random(),
        _ => inner.key,
    };
    let key = signing_key(&seed, &inner.kid);
    let token = CoreIdToken::new(claims, &key, CoreJwsSigningAlgorithm::EdDsa, None, None).unwrap();
    Some(token.to_string())
}
