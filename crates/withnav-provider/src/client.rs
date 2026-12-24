//! One authenticated HTTP client for one provider endpoint: the shared
//! send/cancel/deadline/error-body handling behind the streaming chat call
//! and the plain JSON POSTs (fill-in-the-middle, System One).

use std::future::Future;
use std::time::Duration;

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::config::{ProviderConfig, Variant};
use crate::error::ProviderError;
use crate::opaque::{OpaqueItem, Producer, retain_for};
use crate::openai::{ChatMessage, ChatRequest, ClientCache};
use crate::reasoning_details;
use crate::{AssistantMessage, StreamDelta, extract_error_message};

/// The largest model list accepted.
/// A router in front of many providers lists thousands of models: 2,678 took 2,000,981 bytes on
/// 2026-12-24, and a bound of 2 MB kept its owner from connecting it.
const MAX_CATALOG_BYTES: usize = 16_000_000;

/// A provider's base URL, auth and extra headers over a pooled
/// `reqwest::Client`. Build it once and reuse it across calls.
#[derive(Clone)]
pub struct ModelClient {
    base_url: String,
    headers: Vec<(String, String)>,
    api_key: String,
    http: reqwest::Client,
    stream_limit: Option<usize>,
    /// The host's gate, who this client is to it, and the client that follows no redirection.
    reads: Option<(crate::openai::Gate, crate::openai::Reader, reqwest::Client)>,
}

impl std::fmt::Debug for ModelClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl ModelClient {
    /// The underlying `reqwest::Client` comes from `cache`, so its timeouts
    /// are the ones in `provider`.
    pub fn new(
        provider_name: &str,
        provider: &ProviderConfig,
        api_key: String,
        cache: &ClientCache,
    ) -> Result<Self, ProviderError> {
        let reads = match cache.gate() {
            Some(gate) => Some((
                gate.clone(),
                crate::openai::Reader::new(provider, &api_key),
                cache.get_unredirected(provider)?,
            )),
            None => None,
        };
        Ok(Self {
            base_url: provider.base_url.trim_end_matches('/').to_string(),
            headers: provider
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            api_key,
            http: cache.get(provider_name, provider)?,
            stream_limit: cache.is_pinned().then_some(64 * 1024),
            reads,
        })
    }

    /// `request` as it may be sent to `model`: unchanged, or over the client that follows no
    /// redirection when only this reader may have it (the second value).
    fn allowed(
        &self,
        model: &str,
        request: reqwest::RequestBuilder,
    ) -> Result<(reqwest::RequestBuilder, bool), ProviderError> {
        let Some((gate, reader, unredirected)) = &self.reads else {
            return Ok((request, false));
        };
        if !(gate.0)(reader, model).map_err(ProviderError::Withheld)? {
            return Ok((request, false));
        }
        let (_, request) = request.build_split();
        Ok((
            reqwest::RequestBuilder::from_parts(unredirected.clone(), request?),
            true,
        ))
    }

    fn not_followed(only: bool, status: reqwest::StatusCode) -> Result<(), ProviderError> {
        match only && status.is_redirection() {
            true => Err(ProviderError::Withheld(format!(
                "le fournisseur répond par une redirection ({}), qui n’est pas suivie : rien \
                 n’est envoyé à une autre adresse. Corrigez son adresse dans Administration › \
                 Fournisseurs.",
                status.as_u16()
            ))),
            false => Ok(()),
        }
    }

    /// A POST to `{base_url}/{endpoint}` carrying the bearer key.
    pub fn post(&self, endpoint: &str) -> reqwest::RequestBuilder {
        self.with_key(self.http.post(format!("{}/{}", self.base_url, endpoint)))
    }

    /// `request` with the bearer key, or as it is for a provider that needs none.
    fn with_key(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.api_key.is_empty() {
            request
        } else {
            request.bearer_auth(&self.api_key)
        }
    }

    /// Add the provider's configured extra headers to a request.
    pub fn prepare_request(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        req
    }

    /// [`Self::new`] over the cache's no-cross-origin-redirect client, for
    /// the model list: its credentials and headers never leave the endpoint.
    pub fn for_catalog(
        provider_name: &str,
        provider: &ProviderConfig,
        api_key: String,
        cache: &ClientCache,
    ) -> Result<Self, ProviderError> {
        let mut client = Self::new(provider_name, provider, api_key, cache)?;
        client.http = cache.get_same_origin(provider_name, provider)?;
        Ok(client)
    }

    /// Fetch model metadata (bounded in time and size). A redirect to
    /// another origin is not followed, so this client's credentials and
    /// headers never reach it.
    pub async fn get_json(
        &self,
        endpoint: &str,
        budget: Duration,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, ProviderError> {
        let url = format!("{}/{}", self.base_url, endpoint);
        let req = self.prepare_request(self.with_key(self.http.get(url)));
        let call = async {
            let mut response = cancellable(cancel, req.send()).await??;
            let status = response.status();
            if !status.is_success() {
                return Err(ProviderError::Api {
                    status: status.as_u16(),
                    message: if status.is_redirection() {
                        "model catalog redirected to another origin (not followed)"
                    } else {
                        "model catalog request failed"
                    }
                    .into(),
                    partial: None,
                });
            }
            if response
                .content_length()
                .is_some_and(|n| n > MAX_CATALOG_BYTES as u64)
            {
                return Err(ProviderError::TooLarge(
                    "model catalog response exceeds 16 MB",
                ));
            }
            let mut body = Vec::new();
            while let Some(chunk) = cancellable(cancel, response.chunk()).await?? {
                if body.len() + chunk.len() > MAX_CATALOG_BYTES {
                    return Err(ProviderError::TooLarge(
                        "model catalog response exceeds 16 MB",
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(bytes::Bytes::from(body))
        };
        tokio::time::timeout(budget, call)
            .await
            .map_err(|_| ProviderError::Api {
                status: 0,
                message: "model catalog deadline exceeded".into(),
                partial: None,
            })?
    }

    /// POSTs `body` as JSON to `{base_url}/{endpoint}` and returns the raw
    /// success body; the caller parses it. A non-2xx status becomes
    /// [`ProviderError::Api`] carrying the API's error message when the body
    /// has one. Cancellation covers the send and both bodies; `budget` is one
    /// deadline over send, body and error body.
    pub async fn post_json<B: Serialize>(
        &self,
        endpoint: &str,
        body: &B,
        budget: Duration,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, ProviderError> {
        let req = self.prepare_request(self.post(endpoint)).json(body);
        let (req, only) = match self.reads {
            Some(_) => {
                let model = serde_json::to_value(body).unwrap_or_default();
                self.allowed(model["model"].as_str().unwrap_or_default(), req)?
            }
            None => (req, false),
        };
        let call = async {
            let response = cancellable(cancel, req.send()).await??;
            let status = response.status();
            Self::not_followed(only, status)?;
            if !status.is_success() {
                let text = super::read_error_body(response, cancel).await?;
                let message = crate::scrub_data_urls(&extract_error_message(&text).unwrap_or(text));
                return Err(ProviderError::Api {
                    status: status.as_u16(),
                    message,
                    partial: None,
                });
            }
            Ok(cancellable(cancel, response.bytes()).await??)
        };
        match tokio::time::timeout(budget, call).await {
            Ok(result) => result,
            Err(_) => Err(ProviderError::Api {
                status: 0,
                message: format!("deadline exceeded ({} ms)", budget.as_millis()),
                partial: None,
            }),
        }
    }

    /// The streaming chat call: sends `request` with `variant` (the selected
    /// variant's overrides, if any) merged into the body under `cancel`, then
    /// streams the answer through `on_delta` until `[DONE]`.
    pub async fn chat(
        &self,
        request: ChatRequest,
        variant: Option<&Variant>,
        cancel: &CancellationToken,
        on_delta: &mut (dyn FnMut(StreamDelta) + Send),
    ) -> Result<AssistantMessage, ProviderError> {
        self.chat_turn(request, variant, cancel, on_delta)
            .await
            .map(|turn| turn.message)
    }

    /// [`Self::chat`] that also returns the opaque reasoning the provider sent
    /// with the answer. An error carries a partial message without opaque
    /// items: an incomplete response is never replayed.
    pub async fn chat_turn(
        &self,
        mut request: ChatRequest,
        variant: Option<&Variant>,
        cancel: &CancellationToken,
        on_delta: &mut (dyn FnMut(StreamDelta) + Send),
    ) -> Result<ChatTurn, ProviderError> {
        if let Some(variant) = variant {
            request.apply_variant(variant);
        }
        enforce_replay_rule(&mut request, &self.base_url);
        let (req, only) = self.allowed(
            &request.model,
            self.prepare_request(self.post("chat/completions"))
                .json(&request),
        )?;
        let response = cancellable(cancel, req.send()).await??;
        Self::not_followed(only, response.status())?;
        crate::start_and_consume_turn_bounded(response, cancel, on_delta, self.stream_limit)
            .await
            .map_err(|error| scrub_echoed_reasoning(error, &request))
    }
}

/// One completed model answer: what clients see, and the provider-opaque
/// reasoning that only goes back to the model that produced it.
///
/// The opaque items never reach a client: `AssistantMessage` has no field for
/// them, and they travel only into the transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatTurn {
    pub message: AssistantMessage,
    /// In the order the provider sent them; empty when it sent none.
    pub opaque: Vec<OpaqueItem>,
}

/// Last line of the replay rule: whoever built the request, no assistant
/// message goes out carrying opaque reasoning bound to another model than the
/// one the request names at this client's endpoint.
fn enforce_replay_rule(request: &mut ChatRequest, base_url: &str) {
    let holds_opaque = request.messages.iter().any(|message| {
        matches!(
            message,
            ChatMessage::Assistant {
                opaque: Some(_),
                ..
            }
        )
    });
    if !holds_opaque {
        return;
    }
    let destination = Producer::chat_completions(base_url, &request.model);
    for message in &mut request.messages {
        if let ChatMessage::Assistant { opaque, .. } = message {
            retain_for(opaque, &destination);
        }
    }
}

/// An error message that quotes the request back must not carry the opaque
/// reasoning the request held.
fn scrub_echoed_reasoning(error: ProviderError, request: &ChatRequest) -> ProviderError {
    let ProviderError::Api {
        status,
        message,
        partial,
    } = error
    else {
        return error;
    };
    let sent = request
        .messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::Assistant {
                opaque: Some(opaque),
                ..
            } => Some(opaque.items.iter()),
            _ => None,
        })
        .flatten();
    ProviderError::Api {
        status,
        message: reasoning_details::scrub_echoed(message, sent),
        partial,
    }
}

/// Awaits `fut` unless `cancel` fires first.
async fn cancellable<T>(
    cancel: &CancellationToken,
    fut: impl Future<Output = T>,
) -> Result<T, ProviderError> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ProviderError::Canceled { partial: None }),
        r = fut => Ok(r),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn client_at(addr: std::net::SocketAddr) -> ModelClient {
        let provider = ProviderConfig {
            base_url: format!("http://{addr}/v1/"),
            api_key_env: None,
            headers: Default::default(),
            connect_timeout_ms: 1_000,
            // Far above every budget below: only the call's own deadline can fire.
            request_timeout_ms: 600_000,
            catalog_format: None,
        };
        ModelClient::new("p", &provider, "key".into(), &ClientCache::new()).unwrap()
    }

    /// Accepts one connection, reads the request, writes `head` and holds the
    /// socket open without sending more.
    async fn serve_then_stall(head: &'static [u8]) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            if !head.is_empty() {
                let _ = sock.write_all(head).await;
                let _ = sock.flush().await;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        addr
    }

    #[tokio::test]
    async fn an_error_body_is_read_under_the_deadline() {
        // Promises 100 body bytes, sends none.
        let addr =
            serve_then_stall(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 100\r\n\r\n")
                .await;
        let started = Instant::now();
        let err = client_at(addr)
            .post_json(
                "x",
                &serde_json::json!({}),
                Duration::from_millis(200),
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5));
        match err {
            ProviderError::Api {
                status: 0, message, ..
            } => assert!(message.contains("deadline"), "{message}"),
            other => panic!("expected the deadline error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancel_during_a_slow_send_returns_canceled_promptly() {
        // Accepts and reads the request but never answers.
        let addr = serve_then_stall(b"").await;
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            trigger.cancel();
        });
        let started = Instant::now();
        let err = client_at(addr)
            .post_json(
                "x",
                &serde_json::json!({}),
                Duration::from_secs(30),
                &cancel,
            )
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(matches!(err, ProviderError::Canceled { partial: None }));
    }

    #[tokio::test]
    async fn cancel_during_a_slow_chat_send_returns_canceled_promptly() {
        let addr = serve_then_stall(b"").await;
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            trigger.cancel();
        });
        let request = ChatRequest {
            model: "m".into(),
            messages: vec![],
            tools: vec![],
            stream: true,
            stream_options: None,
            max_tokens: None,
            temperature: None,
            extra: Default::default(),
            images: Default::default(),
        };
        let started = Instant::now();
        let err = client_at(addr)
            .chat(request, None, &cancel, &mut |_| {})
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(matches!(err, ProviderError::Canceled { partial: None }));
    }

    #[tokio::test]
    async fn the_api_error_message_is_extracted() {
        let addr = serve_then_stall(
            b"HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: 40\r\nConnection: close\r\n\r\n{\"error\":{\"message\":\"slow down please\"}}",
        )
        .await;
        let err = client_at(addr)
            .post_json(
                "x",
                &serde_json::json!({}),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        match err {
            ProviderError::Api {
                status, message, ..
            } => {
                assert_eq!(status, 429);
                assert_eq!(message, "slow down please");
            }
            other => panic!("expected Api 429, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_success_returns_the_raw_body() {
        let addr = serve_then_stall(
            b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nnot json",
        )
        .await;
        let bytes = client_at(addr)
            .post_json(
                "x",
                &serde_json::json!({}),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        // The body is handed back unparsed, whatever it holds.
        assert_eq!(&bytes[..], b"not json");
    }

    fn assistant_with(producer: Producer, kind: &str) -> ChatMessage {
        ChatMessage::Assistant {
            content: Some("hi".into()),
            reasoning_content: None,
            tool_calls: vec![],
            opaque: Some(crate::opaque::OpaqueReasoning {
                producer,
                items: vec![crate::opaque::OpaqueItem {
                    kind: kind.into(),
                    data: "\"signature\"".into(),
                }],
            }),
        }
    }

    fn request_with(messages: Vec<ChatMessage>) -> ChatRequest {
        ChatRequest {
            model: "model-b".into(),
            messages,
            tools: vec![],
            stream: true,
            stream_options: None,
            max_tokens: None,
            temperature: None,
            extra: Default::default(),
            images: Default::default(),
        }
    }

    #[test]
    fn the_boundary_removes_opaque_bound_to_another_model_and_keeps_the_senders() {
        let own = Producer::chat_completions("http://gw.example/v1/", "model-b");
        let other = Producer::chat_completions("http://gw.example/v1", "model-a");
        let mut request = request_with(vec![
            assistant_with(other, crate::opaque::TEST_SENDABLE),
            assistant_with(own.clone(), crate::opaque::TEST_SENDABLE),
            assistant_with(own, "not.sendable"),
        ]);
        enforce_replay_rule(&mut request, "http://gw.example/v1");
        let held: Vec<bool> = request
            .messages
            .iter()
            .map(|m| {
                matches!(
                    m,
                    ChatMessage::Assistant {
                        opaque: Some(_),
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(held, [false, true, false]);
    }

    /// Accepts one connection, returns the request body it carried, answers 500.
    async fn capture_body() -> (
        std::net::SocketAddr,
        tokio::sync::oneshot::Receiver<Vec<u8>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 8192];
            let body = loop {
                let n = sock.read(&mut buf).await.unwrap();
                data.extend_from_slice(&buf[..n]);
                let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if data.len() >= end + 4 + length {
                    break data[end + 4..end + 4 + length].to_vec();
                }
            };
            let _ = tx.send(body);
            let _ = sock
                .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        });
        (addr, rx)
    }

    #[tokio::test]
    async fn opaque_reasoning_for_another_model_does_not_reach_the_wire() {
        let other = Producer::chat_completions("http://gw.example/v1", "model-a");
        let with = request_with(vec![assistant_with(other, crate::opaque::TEST_SENDABLE)]);
        let mut without = with.clone();
        if let ChatMessage::Assistant { opaque, .. } = &mut without.messages[0] {
            *opaque = None;
        }
        let expected = serde_json::to_vec(&without).unwrap();
        let (addr, body) = capture_body().await;
        let _ = client_at(addr)
            .chat(with, None, &CancellationToken::new(), &mut |_| {})
            .await;
        let sent = body.await.unwrap();
        assert_eq!(sent, expected);
        assert!(!String::from_utf8_lossy(&sent).contains("signature"));
    }

    #[tokio::test]
    async fn two_model_clients_sharing_cache_reuse_connection() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_clone = accepts.clone();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let server = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel_clone.cancelled() => break,
                    accept_res = listener.accept() => {
                        let Ok((mut sock, _)) = accept_res else { break; };
                        accepts_clone.fetch_add(1, Ordering::SeqCst);
                        let cancel_sock = cancel_clone.clone();
                        tokio::spawn(async move {
                            let mut buf = Vec::new();
                            let mut tmp = [0u8; 1024];
                            loop {
                                let body_end = loop {
                                    if let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                        let header = String::from_utf8_lossy(&buf[..idx]);
                                        let content_len = header
                                            .lines()
                                            .find_map(|l| {
                                                l.to_lowercase()
                                                    .strip_prefix("content-length:")
                                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                            })
                                            .unwrap_or(0);
                                        let body_start = idx + 4;
                                        if buf.len() >= body_start + content_len {
                                            break body_start + content_len;
                                        }
                                    }
                                    tokio::select! {
                                        _ = cancel_sock.cancelled() => return,
                                        n = sock.read(&mut tmp) => {
                                            match n {
                                                Ok(0) | Err(_) => return,
                                                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                            }
                                        }
                                    }
                                };
                                buf.drain(..body_end);
                                let resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
                                if sock.write_all(resp).await.is_err() || sock.flush().await.is_err() {
                                    return;
                                }
                            }
                        });
                    }
                }
            }
        });

        let shared_cache = Arc::new(ClientCache::new());
        let provider = ProviderConfig {
            base_url: format!("http://{addr}/v1/"),
            api_key_env: None,
            headers: Default::default(),
            connect_timeout_ms: 1_000,
            request_timeout_ms: 600_000,
            catalog_format: None,
        };
        let client1 = ModelClient::new("p", &provider, "key".into(), &shared_cache).unwrap();
        let client2 = ModelClient::new("p", &provider, "key".into(), &shared_cache).unwrap();

        let _ = client1
            .post_json(
                "test",
                &serde_json::json!({}),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let _ = client2
            .post_json(
                "test",
                &serde_json::json!({}),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(accepts.load(Ordering::SeqCst), 1);

        let cache_a = ClientCache::new();
        let cache_b = ClientCache::new();
        let client_a = ModelClient::new("p", &provider, "key".into(), &cache_a).unwrap();
        let client_b = ModelClient::new("p", &provider, "key".into(), &cache_b).unwrap();

        let _ = client_a
            .post_json(
                "test",
                &serde_json::json!({}),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let _ = client_b
            .post_json(
                "test",
                &serde_json::json!({}),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(accepts.load(Ordering::SeqCst), 3);

        cancel.cancel();
        let _ = server.await;
    }
}
