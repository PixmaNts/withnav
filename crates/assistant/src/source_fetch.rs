//! The one GET a scheduled source broker performs.
//!
//! A source definition names one fixed https URL; the host fetches it independently of the N1
//! worker that only receives the decoded JSON body. Every fetch parses the URL again, resolves
//! the host once, keeps only globally reachable addresses, connects to those while keeping the
//! URL's hostname for SNI and certificate checks, follows no redirect and no ambient proxy, caps
//! the streamed body at one MiB and the whole exchange at twenty seconds, and refuses anything
//! but a 2xx JSON response.
#![allow(dead_code)] // The fetch entry point is used by the source schedule runner.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;

use assistant_core::definitions::source::{UrlProblem, origin};
use reqwest::header::{ACCEPT, HeaderValue};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;

/// The largest response body a fetch reads, in bytes.
pub(crate) const MAX_BODY_BYTES: usize = 1024 * 1024;
/// The most time one fetch may take, from the start of resolution to the last body byte.
pub(crate) const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// The User-Agent the broker sends with its one GET.
pub(crate) const USER_AGENT: &str = "WithNav-source/1";

/// One body chunk read from the transport.
type ChunkFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, FetchRefusal>> + Send + 'a>>;
/// One transport GET attempt.
type ResponseFuture<'a> =
    Pin<Box<dyn Future<Output = Result<TransportResponse, FetchRefusal>> + Send + 'a>>;

/// What one fetch returned: the 2xx status, the decoded JSON body and the UTC instant the fetch
/// finished, RFC 3339.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fetched {
    pub(crate) status: u16,
    pub(crate) body: Value,
    pub(crate) fetched_at: String,
}

/// Why a fetch was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum FetchRefusal {
    /// The stored URL no longer passes the broker's URL rules: `(code, reason)`.
    InvalidUrl(&'static str, &'static str),
    /// No globally reachable address is left after vetting the resolved addresses.
    AddressNotPublic,
    /// The server answered outside the 2xx range; its status code.
    Status(u16),
    /// The streamed body passed [`MAX_BODY_BYTES`].
    BodyTooLarge,
    /// The fetch did not finish within [`FETCH_TIMEOUT`].
    Timeout,
    /// The body is not valid JSON.
    NotJson,
    /// A transport failure below HTTP semantics.
    Transport(String),
}

impl FetchRefusal {
    /// The stable short code a health update records.
    pub(crate) fn code(&self) -> String {
        match self {
            Self::InvalidUrl(code, _) => (*code).to_owned(),
            Self::AddressNotPublic => "address_not_public".into(),
            Self::Status(status) => format!("status_{status}"),
            Self::BodyTooLarge => "body_too_large".into(),
            Self::Timeout => "timeout".into(),
            Self::NotJson => "not_json".into(),
            Self::Transport(_) => "transport".into(),
        }
    }
}

/// The validated target of one fetch: the stored URL parsed as an https URL with a host.
pub(crate) struct FetchTarget {
    pub(crate) url: reqwest::Url,
}

/// One raw HTTP response: its status and a stream of body chunks.
pub(crate) struct TransportResponse {
    pub(crate) status: u16,
    pub(crate) body: Box<dyn BodyStream>,
}

/// The response body, streamed in chunks so the broker enforces its byte cap as bytes arrive.
pub(crate) trait BodyStream: Send {
    fn chunk<'a>(&'a mut self) -> ChunkFuture<'a>;
}

/// How the broker reaches the network: one GET of the validated target. Production uses
/// [`ProductionTransport`]; unit tests substitute a loopback fake through this trait, never a
/// runtime switch.
pub(crate) trait Transport: Send + Sync {
    fn get<'a>(&'a self, target: &'a FetchTarget) -> ResponseFuture<'a>;
}

/// The production transport: resolve the host once, vet its addresses, and connect through a
/// per-fetch client pinned to those addresses while the URL keeps the hostname for SNI and
/// certificate verification.
pub(crate) struct ProductionTransport;

impl Transport for ProductionTransport {
    fn get<'a>(&'a self, target: &'a FetchTarget) -> ResponseFuture<'a> {
        Box::pin(async move {
            let url = &target.url;
            let port = url.port_or_known_default().unwrap_or(443);
            let host = url.host_str().ok_or(FetchRefusal::InvalidUrl(
                "source_url",
                "the fetch URL has no host",
            ))?;
            let bare_host = host.trim_start_matches('[').trim_end_matches(']');
            let literal = bare_host.parse::<IpAddr>().ok();
            let addresses = match literal {
                Some(ip) => {
                    if !is_public(ip) {
                        return Err(FetchRefusal::AddressNotPublic);
                    }
                    vec![SocketAddr::new(ip, port)]
                }
                None => {
                    let host_lower = bare_host.to_ascii_lowercase();
                    let resolved = tokio::net::lookup_host((host_lower.as_str(), port))
                        .await
                        .map_err(|_| {
                            FetchRefusal::Transport("the host could not be resolved".into())
                        })?;
                    let vetted: Vec<SocketAddr> =
                        resolved.filter(|address| is_public(address.ip())).collect();
                    if vetted.is_empty() {
                        return Err(FetchRefusal::AddressNotPublic);
                    }
                    vetted
                }
            };
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
            let mut builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .user_agent(USER_AGENT)
                .default_headers(headers);
            if literal.is_none() {
                builder = builder.resolve_to_addrs(&bare_host.to_ascii_lowercase(), &addresses);
            }
            let client = builder.build().map_err(|_| {
                FetchRefusal::Transport("the fetch client could not be built".into())
            })?;
            let response = client.get(url.clone()).send().await.map_err(|_| {
                FetchRefusal::Transport("the request could not be completed".into())
            })?;
            let status = response.status().as_u16();
            Ok(TransportResponse {
                status,
                body: Box::new(ReqwestBody(response)),
            })
        })
    }
}

/// A reqwest response body streamed chunk by chunk.
struct ReqwestBody(reqwest::Response);

impl BodyStream for ReqwestBody {
    fn chunk<'a>(&'a mut self) -> ChunkFuture<'a> {
        Box::pin(async move {
            self.0
                .chunk()
                .await
                .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
                .map_err(|_| FetchRefusal::Transport("the body stream failed".into()))
        })
    }
}

/// Whether `address` is a globally reachable unicast address: loopback, private, shared
/// (100.64/10), link-local, unique-local, multicast, unspecified, documentation, benchmarking,
/// reserved blocks, IPv4-mapped or IPv4-compatible IPv6 and the NAT64 prefixes are refused.
pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b & 0xfe) == 18)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    // An allow-list reading of global unicast: only 2000::/3 is global unicast, and the
    // special-purpose blocks inside it are refused; everything outside (IPv4-mapped,
    // IPv4-compatible and IPv4-translated ::ffff:0:0/96, NAT64, discard 100::/64, unique-local,
    // link-local, site-local, multicast, unspecified, loopback) is refused by the prefix.
    let segments = ip.segments();
    if (segments[0] & 0xe000) != 0x2000 {
        return false;
    }
    // 2001::/23 IETF protocol assignments (Teredo 2001::/32, benchmarking 2001:2::/48, ORCHID...).
    if segments[0] == 0x2001 && (segments[1] & 0xfe00) == 0 {
        return false;
    }
    // Documentation 2001:db8::/32 and 3fff::/20.
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return false;
    }
    if segments[0] == 0x3fff && (segments[1] & 0xf000) == 0 {
        return false;
    }
    // 6to4 2002::/16 embeds an IPv4 address and is not a directly routable global unicast block.
    segments[0] != 0x2002
}

/// Parse and validate the stored source URL again: https only, host present, no userinfo, no
/// fragment.
fn parse_target(url: &str) -> Result<FetchTarget, FetchRefusal> {
    origin(url).map_err(|problem| match problem {
        UrlProblem::NotHttps => FetchRefusal::InvalidUrl(
            "source_url_scheme",
            "the fetch URL is not an absolute https URL",
        ),
        UrlProblem::Userinfo => {
            FetchRefusal::InvalidUrl("source_url_userinfo", "the fetch URL carries userinfo")
        }
        UrlProblem::Fragment => {
            FetchRefusal::InvalidUrl("source_url_fragment", "the fetch URL carries a fragment")
        }
        UrlProblem::Invalid => FetchRefusal::InvalidUrl(
            "source_url",
            "the fetch URL is not an absolute https URL with a host",
        ),
    })?;
    let url = reqwest::Url::parse(url).map_err(|_| {
        FetchRefusal::InvalidUrl(
            "source_url",
            "the fetch URL is not an absolute https URL with a host",
        )
    })?;
    Ok(FetchTarget { url })
}

/// Fetch `url` once through `transport`: URL rules first, then one GET inside the fixed deadline,
/// a 2xx status, a streamed body of at most [`MAX_BODY_BYTES`] bytes decoded as JSON.
pub(crate) async fn fetch_once(
    url: &str,
    transport: &dyn Transport,
) -> Result<Fetched, FetchRefusal> {
    let target = parse_target(url)?;
    match tokio::time::timeout(FETCH_TIMEOUT, exchange(&target, transport)).await {
        Ok(result) => result,
        Err(_) => Err(FetchRefusal::Timeout),
    }
}

async fn exchange(
    target: &FetchTarget,
    transport: &dyn Transport,
) -> Result<Fetched, FetchRefusal> {
    let mut response = transport.get(target).await?;
    if !(200..300).contains(&response.status) {
        return Err(FetchRefusal::Status(response.status));
    }
    let status = response.status;
    let mut body = Vec::new();
    while let Some(chunk) = response.body.chunk().await? {
        if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            return Err(FetchRefusal::BodyTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&body).map_err(|_| FetchRefusal::NotJson)?;
    let fetched_at = time::OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default();
    Ok(Fetched {
        status,
        body,
        fetched_at,
    })
}

#[cfg(test)]
pub(crate) struct LoopbackHttp {
    pub(crate) addr: SocketAddr,
}

#[cfg(test)]
impl Transport for LoopbackHttp {
    fn get<'a>(&'a self, target: &'a FetchTarget) -> ResponseFuture<'a> {
        Box::pin(async move {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| {
                    FetchRefusal::Transport("the test client could not be built".into())
                })?;
            let mut path = target.url.path().to_owned();
            if let Some(query) = target.url.query() {
                path.push('?');
                path.push_str(query);
            }
            let response = client
                .get(format!("http://{}{}", self.addr, path))
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::USER_AGENT, "WithNav-source/1")
                .send()
                .await
                .map_err(|_| FetchRefusal::Transport("the test request failed".into()))?;
            let status = response.status().as_u16();
            Ok(TransportResponse {
                status,
                body: Box::new(ReqwestBody(response)),
            })
        })
    }
}

/// Spawns `router` on a loopback port the OS picks and returns its address (unit tests only).
#[cfg(test)]
pub(crate) async fn serve_loopback(router: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;
    use std::time::Duration;
    use time::OffsetDateTime;
    use time::format_description::well_known::Rfc3339;

    // Given every non-global address class
    // When each is classified
    // Then every special, private, loopback, mapped, NAT64, documentation and multicast address is
    //   refused and ordinary public addresses are accepted
    #[test]
    fn only_global_unicast_addresses_are_public() {
        for text in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.1.2.3",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.2.1",
            "192.168.0.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.255.255.250",
            "255.255.255.255",
            "::",
            "::1",
            "::c000:201",
            "::ffff:8.8.8.8",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::8.8.8.8",
            "64:ff9b:1::8.8.8.8",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "ff0e::1",
            "2001:db8::1",
            "100::1",
        ] {
            let ip: IpAddr = text.parse().unwrap();
            assert!(!is_public(ip), "{text} must be refused");
        }
        for text in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "2a00:1450:4007:80e::200e",
        ] {
            let ip: IpAddr = text.parse().unwrap();
            assert!(is_public(ip), "{text} must be accepted");
        }
    }

    // Given URLs that break the broker's URL rules
    // When they are fetched
    // Then each is refused with its stable code before the transport is touched
    #[tokio::test]
    async fn url_rules_refuse_http_userinfo_and_fragment_before_transport() {
        for (url, code) in [
            ("http://example.test/feed.json", "source_url_scheme"),
            (
                "https://user:secret@example.test/feed.json",
                "source_url_userinfo",
            ),
            ("https://example.test/feed.json#part", "source_url_fragment"),
        ] {
            let refusal = fetch_once(url, &NeverTransport).await.unwrap_err();
            assert_eq!(refusal.code(), code, "{url}");
        }
    }

    // A transport that must not be reached: any call fails the test.
    struct NeverTransport;

    impl Transport for NeverTransport {
        fn get<'a>(&'a self, _: &'a FetchTarget) -> ResponseFuture<'a> {
            Box::pin(async { panic!("the transport was called") })
        }
    }

    // Given a loopback HTTP fake
    // When the broker fetches a 200 JSON body
    // Then the status, parsed body and RFC 3339 fetch instant come back
    #[tokio::test]
    async fn a_json_response_is_fetched_through_the_test_transport() {
        let addr = serve_loopback(axum::Router::new().route("/ok", axum::routing::get(ok))).await;
        let fake = LoopbackHttp { addr };
        let fetched = fetch_once("https://example.test/ok", &fake).await.unwrap();
        assert_eq!(fetched.status, 200);
        assert_eq!(fetched.body, serde_json::json!({"ok": true}));
        assert!(OffsetDateTime::parse(&fetched.fetched_at, &Rfc3339).is_ok());
    }

    // Given the loopback fake answers a redirect, an oversized body or a non-JSON body
    // When the broker fetches each
    // Then each is refused with its stable code and the redirect is not followed
    #[tokio::test]
    async fn redirect_oversize_and_non_json_are_refused() {
        let addr = serve_loopback(
            axum::Router::new()
                .route("/redirect", axum::routing::get(moved))
                .route("/large", axum::routing::get(large))
                .route("/not-json", axum::routing::get(not_json)),
        )
        .await;
        let fake = LoopbackHttp { addr };
        let refusal = fetch_once("https://example.test/redirect", &fake)
            .await
            .unwrap_err();
        assert_eq!(refusal.code(), "status_302");
        let refusal = fetch_once("https://example.test/large", &fake)
            .await
            .unwrap_err();
        assert_eq!(refusal.code(), "body_too_large");
        let refusal = fetch_once("https://example.test/not-json", &fake)
            .await
            .unwrap_err();
        assert_eq!(refusal.code(), "not_json");
    }

    // Given a body that never finishes within the fetch time limit
    // When the broker fetches it
    // Then the fetch is refused as a timeout
    #[tokio::test(start_paused = true)]
    async fn a_slow_body_past_the_time_limit_is_refused() {
        let refusal = fetch_once("https://slow.test/feed.json", &SlowBody)
            .await
            .unwrap_err();
        assert_eq!(refusal.code(), "timeout");
    }

    struct SlowBody;

    impl Transport for SlowBody {
        fn get<'a>(&'a self, _: &'a FetchTarget) -> ResponseFuture<'a> {
            Box::pin(async {
                Ok(TransportResponse {
                    status: 200,
                    body: Box::new(SlowChunk),
                })
            })
        }
    }

    struct SlowChunk;

    impl BodyStream for SlowChunk {
        fn chunk<'a>(&'a mut self) -> ChunkFuture<'a> {
            Box::pin(async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(Some(br#"{"ok":true}"#.to_vec()))
            })
        }
    }

    // Given the production transport and a loopback URL
    // When the broker fetches it
    // Then it is refused as address_not_public before any connection is attempted
    #[tokio::test]
    async fn the_production_transport_refuses_loopback_before_connecting() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("https://{addr}/feed.json");
        let refusal = fetch_once(&url, &ProductionTransport).await.unwrap_err();
        assert_eq!(refusal.code(), "address_not_public");
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err(),
            "a connection was attempted"
        );
    }

    async fn ok() -> axum::response::Response {
        response(axum::http::StatusCode::OK, br#"{"ok":true}"#.to_vec())
    }

    async fn moved() -> axum::response::Response {
        axum::response::Response::builder()
            .status(axum::http::StatusCode::FOUND)
            .header(axum::http::header::LOCATION, "/ok")
            .body(axum::body::Body::empty())
            .unwrap()
    }

    async fn large() -> axum::response::Response {
        response(axum::http::StatusCode::OK, vec![b'a'; MAX_BODY_BYTES + 1])
    }

    async fn not_json() -> axum::response::Response {
        response(axum::http::StatusCode::OK, b"not json".to_vec())
    }

    fn response(status: axum::http::StatusCode, body: Vec<u8>) -> axum::response::Response {
        axum::response::Response::builder()
            .status(status)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body))
            .unwrap()
    }

    // Given IPv6 and IPv4 special-purpose addresses, including the 6to4, Teredo, documentation,
    //   discard, IPv4-translated, NAT64 and mapped forms
    // When each is classified for the broker's public-address check
    // Then every special form is refused and the public address stays accepted
    #[test]
    fn special_ipv6_forms_are_not_global() {
        assert!(is_public("2606:4700:4700::1111".parse().unwrap()));
        let bad = [
            "2002:a00:1::1",
            "2001:0:4136:e378:8000:63bf:f5ff:fffe",
            "3fff::1",
            "100:0:0:1::1",
            "::ffff:0:10.0.0.1",
            "fec0::1",
            "::10.0.0.1",
            "64:ff9b:1::1",
            "100.127.255.255",
            "198.19.255.255",
            "0.0.0.0",
            "255.255.255.255",
        ];
        let accepted: Vec<_> = bad
            .into_iter()
            .filter(|text| is_public(text.parse().unwrap()))
            .collect();
        assert!(accepted.is_empty(), "{accepted:?}");
    }

    // Given URLs the fetch parser accepts or refuses
    // When the core computes their canonical origin and the fetch parser computes theirs
    // Then both agree on every valid URL and both refuse every invalid one
    #[test]
    fn core_origin_matches_the_fetch_url_parser() {
        for url in [
            "https://[abc]/",
            "https://999.1.1.1/",
            "https://[2606:4700:4700:0:0:0:0:1111]/",
            "https://Example.ORG:443/feed.json",
            "https://example.org:8443/feed.json?x=1",
        ] {
            assert_eq!(
                super::origin(url).ok(),
                reqwest::Url::parse(url)
                    .ok()
                    .map(|parsed| parsed.origin().ascii_serialization()),
                "{url}"
            );
        }
    }

    // Given a gzip-encoded body that decodes past the one-MiB body ceiling
    // When the broker fetches it through the loopback transport
    // Then the decoded stream is refused as body_too_large
    #[tokio::test]
    async fn a_decoded_gzip_body_past_the_cap_is_refused() {
        let addr = serve_loopback(axum::Router::new().route(
            "/",
            axum::routing::get(|| async {
                (
                    [("content-encoding", "gzip")],
                    include_bytes!("../tests/fixtures/bomb.gz").as_slice(),
                )
            }),
        ))
        .await;
        assert_eq!(
            fetch_once("https://example.test/", &LoopbackHttp { addr }).await,
            Err(FetchRefusal::BodyTooLarge)
        );
    }
}
