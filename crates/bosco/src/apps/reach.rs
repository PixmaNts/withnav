//! What is read outside for an app: one request at a time, inside the approved addresses,
//! decoded so that a small program can use it (JSON, a feed as items, a page as text).

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use serde::de::IgnoredAny;
use serde_json::{Value, json};
use time::format_description::well_known::{Rfc2822, Rfc3339};

use bosco_core::app::{origin, within};
use withnav_harness::tools::fetch::destination::is_public;

const BODY: usize = 5 << 20;
const PATIENCE: Duration = Duration::from_secs(25);
/// Several sites answer nothing to a client that names no browser; this one says who it is too.
const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) Bosco (personal assistant)";
const REDIRECTS: usize = 6;

#[derive(Debug, PartialEq)]
pub(super) enum Failed {
    /// Nothing usable came back.
    Silent(String),
    Status(u16, String),
    /// The answer sends to this address, outside what is allowed.
    Elsewhere(String),
    /// The address is on the owner's own network, and he was not asked.
    Home(String),
}

#[derive(Debug)]
pub(super) struct Answer {
    pub url: String,
    pub kind: String,
    pub body: Vec<u8>,
}

/// Which addresses a request may go to.
pub(super) enum Door<'a> {
    /// The origins the owner approved, wherever they are.
    Approved(&'a [String]),
    /// The public web, and the origins of the home network the owner agreed to beside it.
    Public(&'a [String]),
}

/// The site of an address, as the owner would say it.
pub(super) fn site(url: &str) -> &str {
    origin(url)
        .unwrap_or(url)
        .split_once("://")
        .map_or(url, |(_, host)| host)
}

/// Whether an app may reach `address` unasked: what `fetch` may, less the 6to4 relay anycast and
/// every IPv6 spelling of an IPv4 address (mapped, NAT64, 6to4).
fn open_to_apps(address: IpAddr) -> bool {
    is_public(address)
        && match address {
            IpAddr::V4(v4) => !matches!(v4.octets(), [192, 88, 99, _]),
            IpAddr::V6(v6) => {
                v6.to_ipv4_mapped().is_none()
                    && !matches!(
                        v6.segments(),
                        [0x64, 0xff9b, 0, 0, 0, 0, _, _] | [0x2002, ..]
                    )
            }
        }
}

/// The public addresses of `url`'s host, so that the request goes to one that was looked at.
async fn public_addresses(url: &reqwest::Url) -> Result<Vec<SocketAddr>, Failed> {
    let host = url.host_str().unwrap_or_default();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let port = url.port_or_known_default().unwrap_or(443);
    let found: Vec<SocketAddr> = match bare.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((bare, port))
            .await
            .map_err(|_| Failed::Silent("site introuvable".to_owned()))?
            .collect(),
    };
    let public: Vec<SocketAddr> = found
        .into_iter()
        .filter(|address| open_to_apps(address.ip()))
        .collect();
    if public.is_empty() {
        return Err(Failed::Home(url.origin().ascii_serialization()));
    }
    Ok(public)
}

pub(super) async fn get(
    url: &str,
    headers: &[(String, String)],
    door: &Door<'_>,
) -> Result<Answer, Failed> {
    let silent = |error: reqwest::Error| {
        Failed::Silent(
            if error.is_timeout() {
                "rien en 25 s"
            } else if error.is_connect() {
                "serveur injoignable"
            } else {
                "connexion coupée"
            }
            .to_owned(),
        )
    };
    let mut url = reqwest::Url::parse(url)
        .map_err(|error| Failed::Silent(format!("not an address: {error}")))?;
    let first = url.origin();
    for _ in 0..REDIRECTS {
        let mut client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(PATIENCE)
            .user_agent(AGENT);
        if let Door::Public(home) = door
            && !within(home, url.as_str())
        {
            let addresses = public_addresses(&url).await?;
            client = client.resolve_to_addrs(url.host_str().unwrap_or_default(), &addresses);
        }
        let mut request = client
            .build()
            .map_err(silent)?
            .get(url.clone())
            .header("accept-language", "fr,en;q=0.8")
            .header(
                "accept",
                "application/json, application/atom+xml, application/rss+xml, text/html;q=0.9, */*;q=0.8",
            );
        // A redirect to another site does not carry the secret of the first.
        if url.origin() == first {
            for (name, value) in headers {
                request = request.header(name, value);
            }
        }
        let mut answer = request.send().await.map_err(silent)?;
        if answer.status().is_redirection()
            && let Some(to) = answer
                .headers()
                .get("location")
                .and_then(|to| to.to_str().ok())
                .and_then(|to| url.join(to).ok())
        {
            if let Door::Approved(stay) = door
                && !within(stay, to.as_str())
            {
                return Err(Failed::Elsewhere(to.to_string()));
            }
            url = to;
            continue;
        }
        let status = answer.status().as_u16();
        let kind = answer
            .headers()
            .get("content-type")
            .and_then(|kind| kind.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(silent)? {
            body.extend_from_slice(&chunk);
            if body.len() > BODY {
                return Err(Failed::Silent("réponse de plus de 5 Mio".to_owned()));
            }
        }
        if status >= 400 {
            let start = String::from_utf8_lossy(&body).chars().take(300).collect();
            return Err(Failed::Status(status, start));
        }
        return Ok(Answer {
            url: url.to_string(),
            kind,
            body,
        });
    }
    Err(Failed::Silent("trop de redirections".to_owned()))
}

/// What came of a request that was to leave.
pub(super) enum Posted {
    /// Nothing was written on the network.
    NotSent(String),
    /// It left, or may have, and nothing readable came back.
    Unknown(String),
    Answered {
        status: u16,
        /// Where a redirection sends, which is not followed.
        location: Option<String>,
        body: Result<Vec<u8>, String>,
    },
}

/// Sends one request, once: no redirection is followed, nothing is tried again.
pub(super) async fn send(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<(&str, Vec<u8>)>,
) -> Posted {
    let built = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(PATIENCE)
        .user_agent(AGENT)
        .build();
    let (Ok(client), Ok(method)) = (built, reqwest::Method::from_bytes(method.as_bytes())) else {
        return Posted::NotSent("requête impossible".to_owned());
    };
    let mut request = client.request(method, url);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    if let Some((kind, body)) = body {
        request = request.header("content-type", kind).body(body);
    }
    let mut answer = match request.send().await {
        Ok(answer) => answer,
        // A connection that was never made, TLS included, carried nothing.
        Err(error) if error.is_connect() || error.is_builder() => {
            return Posted::NotSent("serveur injoignable".to_owned());
        }
        Err(error) if error.is_timeout() => return Posted::Unknown("rien en 25 s".to_owned()),
        Err(_) => return Posted::Unknown("connexion coupée".to_owned()),
    };
    let status = answer.status().as_u16();
    let location = answer
        .headers()
        .get("location")
        .map(|to| String::from_utf8_lossy(to.as_bytes()).into_owned());
    let mut read = Vec::new();
    let body = loop {
        match answer.chunk().await {
            Ok(Some(chunk)) if read.len() + chunk.len() <= BODY => read.extend_from_slice(&chunk),
            Ok(Some(_)) => break Err("réponse de plus de 5 Mio".to_owned()),
            Ok(None) => break Ok(read),
            Err(_) => break Err("réponse coupée".to_owned()),
        }
    };
    Posted::Answered {
        status,
        location,
        body,
    }
}

/// The text of a file or a page: UTF-8, or Windows-1252 as French banks still write their CSV,
/// without its byte order mark.
pub(super) fn letters(body: &[u8]) -> String {
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    std::str::from_utf8(body).map_or_else(
        |_| {
            body.iter()
                .map(|byte| match byte {
                    0x80 => '€',
                    0x85 => '…',
                    0x91 => '‘',
                    0x92 => '’',
                    0x93 => '“',
                    0x94 => '”',
                    0x96 => '–',
                    0x97 => '—',
                    0x8c => 'Œ',
                    0x9c => 'œ',
                    byte => char::from(*byte),
                })
                .collect()
        },
        str::to_owned,
    )
}

/// The JSON text of what a program receives: JSON as it came, a feed as `{title, items}`, else the
/// text. `form` "text" keeps the text whatever it is, "markdown" makes a page readable.
pub(super) fn decode(text: &str, form: Option<&str>) -> Result<String, String> {
    let as_text = |text: &str| Value::from(text).to_string();
    match form {
        Some("text") => return Ok(as_text(text)),
        Some("markdown") => return Ok(as_text(&markdown(text))),
        Some(form) => return Err(format!("form is \"text\" or \"markdown\", not \"{form}\"")),
        None => {}
    }
    let start = text.trim_start();
    if start.starts_with(['{', '[']) && serde_json::from_str::<IgnoredAny>(text).is_ok() {
        return Ok(text.to_owned());
    }
    if start.starts_with('<')
        && let Some(feed) = feed(start)
    {
        return Ok(feed.to_string());
    }
    Ok(as_text(text))
}

fn markdown(html: &str) -> String {
    htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "noscript", "svg", "iframe", "head"])
        .build()
        .convert(html)
        .unwrap_or_else(|_| html.to_owned())
}

fn plain(html: &str) -> String {
    let text = if html.contains('<') {
        markdown(html)
    } else {
        html.to_owned()
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(2_000).collect()
}

/// RSS, RDF and Atom, as `{title, items: [{title, url, date, text}]}`.
fn feed(text: &str) -> Option<Value> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let document = roxmltree::Document::parse_with_options(text, options).ok()?;
    let root = document.root_element();
    if !matches!(root.tag_name().name(), "rss" | "feed" | "RDF") {
        return None;
    }
    let said = |node: roxmltree::Node, names: &[&str]| -> Option<String> {
        names.iter().find_map(|name| {
            let child = node.children().find(|c| c.tag_name().name() == *name)?;
            let text: String = child
                .descendants()
                .filter(roxmltree::Node::is_text)
                .filter_map(|text| text.text())
                .collect();
            Some(text.trim().to_owned())
        })
    };
    let items: Vec<Value> = document
        .descendants()
        .filter(|node| matches!(node.tag_name().name(), "item" | "entry"))
        .map(|node| {
            let link = node
                .children()
                .filter(|child| child.tag_name().name() == "link")
                .find(|link| {
                    matches!(link.attribute("rel"), None | Some("alternate"))
                        && link.attribute("href").is_some()
                })
                .and_then(|link| link.attribute("href").map(str::to_owned))
                .or_else(|| said(node, &["link", "id", "guid"]));
            json!({
                "title": plain(&said(node, &["title"]).unwrap_or_default()),
                "url": link,
                "date": said(node, &["published", "pubDate", "date", "updated"]).map(|d| instant(&d)),
                "text": plain(&said(node, &["encoded", "summary", "description", "content"]).unwrap_or_default()),
            })
        })
        .collect();
    let head = root
        .children()
        .find(|child| child.tag_name().name() == "channel")
        .unwrap_or(root);
    Some(json!({"title": said(head, &["title"]), "items": items}))
}

/// A feed's date as RFC 3339 in UTC, or as it was written when it is neither of the two forms.
fn instant(written: &str) -> String {
    let mail = written.replace("GMT", "+0000").replace("UTC", "+0000");
    time::OffsetDateTime::parse(written, &Rfc3339)
        .or_else(|_| time::OffsetDateTime::parse(&mail, &Rfc2822))
        .ok()
        .and_then(|at| {
            at.to_offset(time::UtcOffset::UTC)
                .replace_nanosecond(0)
                .ok()
        })
        .and_then(|at| at.format(&Rfc3339).ok())
        .unwrap_or_else(|| written.to_owned())
}

/// Spawns `router` on a loopback port the OS picks and returns its address.
#[cfg(test)]
pub(super) async fn serve_loopback(router: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::response::Redirect;
    use axum::routing::get as route;

    use super::*;

    // Given the address forms `fetch` takes and an app never did: the 6to4 relay anycast, and an
    //   IPv4 address spelled as mapped, NAT64 or 6to4
    // When an app asks for one, directly or through a redirection
    // Then it is refused as outside the public web, with nothing sent
    #[tokio::test]
    async fn an_app_refuses_the_address_forms_fetch_takes() {
        for form in [
            "192.88.99.1",
            "[::ffff:8.8.8.8]",
            "[64:ff9b::808:808]",
            "[2002:808:808::1]",
        ] {
            let url = format!("http://{form}/");
            let refused = get(&url, &[], &Door::Public(&[])).await.unwrap_err();
            assert!(matches!(refused, Failed::Home(_)), "{form}: {refused:?}");

            let server =
                Router::new().route("/", route(move || async move { Redirect::temporary(&url) }));
            let home = format!("http://{}", serve_loopback(server).await);
            let agreed = [home.clone()];
            let refused = get(&home, &[], &Door::Public(&agreed)).await.unwrap_err();
            assert!(matches!(refused, Failed::Home(_)), "{form}: {refused:?}");
        }
    }

    // Given an RSS feed and an Atom one, as sites write them
    // When each is decoded
    // Then a program gets its items with whole links, dates in one form and text without tags
    #[test]
    fn a_feed_becomes_items_with_dates_in_one_form() {
        let rss = "<rss><channel><title>T</title><item><title>A &amp; B</title><link>https://a/1</link><pubDate>Tue, 22 Dec 2026 08:00:00 GMT</pubDate><description>&lt;p&gt;Hi&lt;/p&gt;</description></item></channel></rss>";
        let read: Value = serde_json::from_str(&decode(rss, None).unwrap()).unwrap();
        assert_eq!(
            read["items"][0],
            json!({"title": "A & B", "url": "https://a/1", "date": "2026-12-22T08:00:00Z", "text": "Hi"})
        );
        let atom = "<?xml version=\"1.0\"?><feed xmlns=\"http://www.w3.org/2005/Atom\"><entry><title>X</title><link rel=\"self\" href=\"https://s\"/><link href=\"https://a\"/><updated>2026-12-22T08:00:00+01:00</updated></entry></feed>";
        let read: Value = serde_json::from_str(&decode(atom, None).unwrap()).unwrap();
        assert_eq!(read["items"][0]["url"], "https://a");
    }

    // Given JSON, broken JSON and an old CSV of a bank
    // When each is decoded
    // Then JSON keeps the order of its keys, the rest is text, and the accents are right
    #[test]
    fn json_is_kept_as_it_came_and_the_rest_is_text() {
        assert_eq!(
            decode("{\"b\": 1, \"a\": 2}", None).unwrap(),
            "{\"b\": 1, \"a\": 2}"
        );
        assert_eq!(decode("{\"b\": ", None).unwrap(), "\"{\\\"b\\\": \"");
        assert_eq!(letters(b"D\xe9bit;12,50 \x80"), "Débit;12,50 €");
        assert_eq!(letters("\u{feff}Débit".as_bytes()), "Débit");
        assert!(decode("", Some("html")).is_err());
    }

    // Given a server of the home network
    // When Bosco looks at it without the owner's word, then with it, and when an
    //   approved program reads it
    // Then the first is refused before any request, and the two others are answered
    #[tokio::test]
    async fn the_home_network_needs_the_owners_word() {
        let server = Router::new().route("/", route(|| async { "ici" }));
        let home = format!("http://{}", serve_loopback(server).await);
        let refused = get(&home, &[], &Door::Public(&[])).await.unwrap_err();
        assert_eq!(refused, Failed::Home(home.clone()));
        let allowed = [home.clone()];
        assert_eq!(
            get(&home, &[], &Door::Public(&allowed)).await.unwrap().body,
            b"ici"
        );
        assert_eq!(
            get(&home, &[], &Door::Approved(&allowed))
                .await
                .unwrap()
                .body,
            b"ici"
        );
    }

    // Given an approved site that sends to another one
    // When a program reads it with its secret
    // Then the other one is never asked, unless it is approved too, and then without the secret
    #[tokio::test]
    async fn a_redirect_leaves_neither_the_reach_nor_with_a_secret() {
        let told = |headers: HeaderMap| async move {
            headers.get("x-key").map_or("rien", |_| "secret").to_owned()
        };
        let other = format!(
            "http://{}",
            serve_loopback(Router::new().route("/", route(told))).await
        );
        let to = other.clone();
        let server = Router::new()
            .route(
                "/away",
                route(move || async move { Redirect::temporary(&to) }),
            )
            .route("/here", route(told));
        let first = format!("http://{}", serve_loopback(server).await);
        let key = [("x-key".to_owned(), "abc".to_owned())];
        let away = format!("{first}/away");
        let alone = [first.clone()];
        let refused = get(&away, &key, &Door::Approved(&alone)).await.unwrap_err();
        assert!(matches!(refused, Failed::Elsewhere(to) if to.starts_with(&other)));
        let both = [first.clone(), other];
        assert_eq!(
            get(&away, &key, &Door::Approved(&both)).await.unwrap().body,
            b"rien"
        );
        let here = format!("{first}/here");
        assert_eq!(
            get(&here, &key, &Door::Approved(&both)).await.unwrap().body,
            b"secret"
        );
    }
}
