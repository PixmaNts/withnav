//! One connection to a Streamable HTTP server that nothing keeps: whether it answers, and the
//! names of its tools, for a host asking its owner before it declares the server. The reason of
//! a failure is a kind, never the server's text, which could repeat a credential.

use std::collections::HashMap;
use std::time::Duration;

use rmcp::ServiceExt;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransportConfig, StreamableHttpError,
};

/// The longest list of tools and tool name a probe reads.
const MAX_TOOLS: usize = 500;
const MAX_PAGES: usize = 20;
const MAX_NAME: usize = 128;

/// Why a server could not be probed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailure {
    /// 401 or 403: a credential is missing or not accepted.
    Unauthorized,
    /// It asks for an OAuth sign-in, which this client does not do.
    OAuth,
    /// No answer: not found, refused, cut or too slow.
    Unreachable,
    /// Its certificate is not accepted.
    Certificate,
    /// It sends to another address; nothing was sent there.
    Redirected,
    /// It answers, but not as an MCP server does.
    NotMcp,
}

/// A tool as the server tells it: its words, not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbedTool {
    pub name: String,
    pub description: String,
    /// The server says it changes nothing (`readOnlyHint: true`). Its word, not a proof.
    pub read_only: bool,
}

/// The tools the server at `url` offers, reached with `headers` as they are.
///
/// # Errors
/// Why it could not be reached or read, within `timeout`.
pub async fn probe(
    url: &str,
    headers: &[(String, String)],
    timeout: Duration,
) -> Result<Vec<ProbedTool>, ProbeFailure> {
    let mut custom = HashMap::new();
    for (name, value) in headers {
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ProbeFailure::Unauthorized)?;
        let mut value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| ProbeFailure::Unauthorized)?;
        value.set_sensitive(true);
        custom.insert(name, value);
    }
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(url).custom_headers(custom),
    );
    let list = async {
        let mut client = ().serve(transport).await.map_err(|e| initialize(&e))?;
        let mut tools = Vec::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let page = client
                .peer()
                .list_tools(Some(
                    rmcp::model::PaginatedRequestParams::default().with_cursor(cursor),
                ))
                .await
                .map_err(|_| ProbeFailure::NotMcp)?;
            tools.extend(
                page.tools
                    .into_iter()
                    .filter(|tool| !tool.name.is_empty() && tool.name.len() <= MAX_NAME)
                    .map(|tool| ProbedTool {
                        name: tool.name.into_owned(),
                        description: tool
                            .description
                            .map_or_else(String::new, |d| d.into_owned()),
                        read_only: tool.annotations.and_then(|a| a.read_only_hint) == Some(true),
                    }),
            );
            cursor = page.next_cursor;
            if cursor.is_none() || tools.len() >= MAX_TOOLS {
                break;
            }
        }
        let _ = client.close().await;
        tools.truncate(MAX_TOOLS);
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools.dedup_by(|a, b| a.name == b.name);
        Ok(tools)
    };
    tokio::time::timeout(timeout, list)
        .await
        .unwrap_or(Err(ProbeFailure::Unreachable))
}

fn initialize(error: &rmcp::service::ClientInitializeError) -> ProbeFailure {
    let rmcp::service::ClientInitializeError::TransportError { error, .. } = error else {
        return ProbeFailure::NotMcp;
    };
    match error
        .error
        .downcast_ref::<StreamableHttpError<reqwest::Error>>()
    {
        Some(StreamableHttpError::Client(e)) if says_certificate(e) => ProbeFailure::Certificate,
        Some(StreamableHttpError::Client(e)) if e.is_connect() || e.is_timeout() => {
            ProbeFailure::Unreachable
        }
        Some(StreamableHttpError::AuthRequired(required)) => {
            if required
                .www_authenticate_header
                .contains("resource_metadata")
            {
                ProbeFailure::OAuth
            } else {
                ProbeFailure::Unauthorized
            }
        }
        Some(StreamableHttpError::InsufficientScope(_)) => ProbeFailure::Unauthorized,
        Some(StreamableHttpError::HttpStatus(status)) => http_status(status.status),
        // Without a challenge a failure reads `HTTP <status>: <body>`.
        Some(StreamableHttpError::UnexpectedServerResponse(text)) => text
            .strip_prefix("HTTP ")
            .and_then(|rest| rest.get(..3))
            .and_then(|code| code.parse().ok())
            .map_or(ProbeFailure::NotMcp, http_status),
        _ => ProbeFailure::NotMcp,
    }
}

fn http_status(status: u16) -> ProbeFailure {
    match status {
        401 | 403 => ProbeFailure::Unauthorized,
        300..=399 => ProbeFailure::Redirected,
        502..=504 => ProbeFailure::Unreachable,
        _ => ProbeFailure::NotMcp,
    }
}

/// rustls gives its reason in words only, somewhere down the chain of causes.
fn says_certificate(error: &reqwest::Error) -> bool {
    let mut cause: Option<&dyn std::error::Error> = Some(error);
    while let Some(error) = cause {
        if error
            .to_string()
            .to_ascii_lowercase()
            .contains("certificate")
        {
            return true;
        }
        cause = error.source();
    }
    false
}
