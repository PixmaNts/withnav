//! How browsers reach the host from outside: the address they open, the proxies in front of it,
//! and what those proxies say of the client behind them
//! (docs/adr/0043-behind-a-trusted-proxy.md).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::str::FromStr;

use axum::http::{HeaderMap, HeaderName, header};

const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");

/// The two settings, from the command line or from `config/assistant.json`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublicAccess {
    /// As a browser writes it in `Origin`: no path, no default port, lowercase host.
    pub public_origin: Option<String>,
    pub trusted_proxies: Vec<Network>,
}

/// The origin `text` names, as a browser writes it.
pub fn parse_origin(text: &str) -> Result<String, String> {
    let wrong = || {
        "the public address must be https:// or http:// and a host, without a path, such as \
         https://assistant.example"
            .to_owned()
    };
    // The URL parser forgives a missing `//`, blanks and backslashes.
    if !["https://", "http://"]
        .iter()
        .any(|scheme| text.starts_with(scheme))
        || text.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(wrong());
    }
    let url = reqwest::Url::parse(text).map_err(|_| wrong())?;
    let bare = url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| !host.contains('*'));
    if !bare {
        return Err(wrong());
    }
    Ok(url.origin().ascii_serialization())
}

/// An address, or a CIDR range of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Network {
    base: IpAddr,
    prefix: u8,
}

/// The first `prefix` bits of `address`, the others zero.
fn masked(address: IpAddr, prefix: u8) -> IpAddr {
    match address {
        IpAddr::V4(v4) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            IpAddr::V4((u32::from(v4) & mask).into())
        }
        IpAddr::V6(v6) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            IpAddr::V6((u128::from(v6) & mask).into())
        }
    }
}

impl Network {
    fn contains(&self, address: IpAddr) -> bool {
        self.base.is_ipv4() == address.is_ipv4() && masked(address, self.prefix) == self.base
    }
}

impl FromStr for Network {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || {
            format!(
                "a trusted proxy must be an IP address or a CIDR range, such as 127.0.0.1 or \
                 172.18.0.0/16, not {text:?}"
            )
        };
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().map_err(|_| wrong())?;
        let bits = if address.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            // `parse` accepts a leading `+`.
            Some(prefix) if prefix.bytes().all(|b| b.is_ascii_digit()) => prefix
                .parse()
                .ok()
                .filter(|prefix| *prefix <= bits)
                .ok_or_else(wrong)?,
            Some(_) => return Err(wrong()),
            None => bits,
        };
        // An IPv4 client of an IPv6 socket is compared by its IPv4 address: so is a range.
        let (address, prefix) = match address.to_canonical() {
            v4 @ IpAddr::V4(_) if bits == 128 && prefix >= 96 => (v4, prefix - 96),
            _ => (address, prefix),
        };
        if prefix == 0 {
            return Err(format!(
                "a trusted proxy must not be a range that covers every address, such as {text:?}: \
                 anyone could then write the forwarded headers"
            ));
        }
        Ok(Self {
            base: masked(address, prefix),
            prefix,
        })
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.base)?;
        if self.prefix < if self.base.is_ipv4() { 32 } else { 128 } {
            write!(f, "/{}", self.prefix)?;
        }
        Ok(())
    }
}

/// `networks`, as one line for the owner.
pub fn listed(networks: &[Network]) -> String {
    let texts: Vec<_> = networks.iter().map(Network::to_string).collect();
    texts.join(", ")
}

/// Who sent a request, as far as it can be known.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Client {
    /// `None` only without a socket, in a test of the router.
    pub address: Option<IpAddr>,
    /// A trusted proxy says that the browser used HTTPS. Never proves who is asking.
    pub https: bool,
}

/// The client of a request received from `peer`. The forwarded headers count only when `peer` is
/// one of the `trusted` proxies: anyone can write them.
pub fn client(peer: Option<IpAddr>, headers: &HeaderMap, trusted: &[Network]) -> Client {
    // An IPv4 peer of an IPv6 socket is the same client.
    let peer = peer.map(|peer| peer.to_canonical());
    let Some(proxy) = peer.filter(|peer| trusted.iter().any(|network| network.contains(*peer)))
    else {
        return Client {
            address: peer,
            https: false,
        };
    };
    let listed = values(headers, &FORWARDED_FOR).map(|line| {
        let hops: Vec<_> = line.split(',').map(address).collect();
        walk(proxy, &hops, trusted).0
    });
    let standard = values(headers, &header::FORWARDED).map(|line| {
        let hops = forwarded(&line);
        let addresses: Vec<_> = hops.iter().map(|hop| hop.address).collect();
        let (address, at) = walk(proxy, &addresses, trusted);
        (address, at.and_then(|at| hops[at].https))
    });
    let address = match (listed, standard) {
        // A proxy that writes one header may pass the other as the client sent it, and which one
        // it writes is not known here: when they differ, neither is believed.
        (Some(listed), Some((standard, _))) if listed != standard => proxy,
        (Some(address), _) | (None, Some((address, _))) => address,
        (None, None) => proxy,
    };
    let scheme = values(headers, &FORWARDED_PROTO).and_then(|line| {
        Some(
            line.rsplit(',')
                .next()?
                .trim()
                .eq_ignore_ascii_case("https"),
        )
    });
    let https = match (scheme, standard.and_then(|(_, https)| https)) {
        (Some(one), Some(other)) => one && other,
        (one, other) => one.or(other).unwrap_or(false),
    };
    Client {
        address: Some(address),
        https,
    }
}

/// Every line of the header `name`, as the one list they form. `None` without any; a line that is
/// not text makes the whole unreadable.
fn values(headers: &HeaderMap, name: &HeaderName) -> Option<String> {
    let lines: Vec<_> = headers
        .get_all(name)
        .iter()
        .map(|value| value.to_str().unwrap_or(""))
        .collect();
    (!lines.is_empty()).then(|| lines.join(","))
}

/// The client in a list each proxy adds to on the right: the first address from the right that is
/// not a trusted proxy, with its place, or the leftmost one when all are. What cannot be read ends
/// the walk at the last proxy known.
fn walk(proxy: IpAddr, hops: &[Option<IpAddr>], trusted: &[Network]) -> (IpAddr, Option<usize>) {
    let mut last = (proxy, None);
    for (at, hop) in hops.iter().enumerate().rev() {
        let Some(hop) = hop else { break };
        last = (*hop, Some(at));
        if !trusted.iter().any(|network| network.contains(*hop)) {
            break;
        }
    }
    last
}

/// `203.0.113.7`, `203.0.113.7:4711`, `2001:db8::7` or `[2001:db8::7]:4711`.
fn address(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let address = if let Some(rest) = text.strip_prefix('[') {
        let (address, port) = rest.split_once(']')?;
        let port = port.strip_prefix(':').unwrap_or(port);
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        address.parse().ok()?
    } else {
        match text.parse::<IpAddr>() {
            Ok(address) => address,
            Err(_) => {
                let (address, port) = text.split_once(':')?;
                port.parse::<u16>().ok()?;
                address.parse::<Ipv4Addr>().ok()?.into()
            }
        }
    };
    Some(address.to_canonical())
}

/// One element of `Forwarded` (RFC 7239).
#[derive(Default)]
struct Hop {
    address: Option<IpAddr>,
    https: Option<bool>,
}

/// The elements of a `Forwarded` list. One quote never closed makes the whole unreadable: a client
/// could otherwise hide what the proxy added after it.
fn forwarded(line: &str) -> Vec<Hop> {
    let mut hops = vec![Hop::default()];
    let mut quoted = false;
    let mut pair = String::new();
    let mut characters = line.chars();
    loop {
        let character = characters.next();
        match character {
            Some('"') => quoted = !quoted,
            Some('\\') if quoted => pair.extend(characters.next()),
            Some(',' | ';') if !quoted => {
                read_pair(&pair, hops.last_mut().expect("never empty"));
                pair.clear();
                if character == Some(',') {
                    hops.push(Hop::default());
                }
            }
            Some(character) => pair.push(character),
            None => break,
        }
    }
    if quoted {
        return Vec::new();
    }
    read_pair(&pair, hops.last_mut().expect("never empty"));
    hops
}

fn read_pair(pair: &str, hop: &mut Hop) {
    let Some((name, value)) = pair.split_once('=') else {
        return;
    };
    match name.trim().to_ascii_lowercase().as_str() {
        "for" => hop.address = address(value),
        "proto" => hop.https = Some(value.trim().eq_ignore_ascii_case("https")),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(text: &str) -> Network {
        text.parse().unwrap()
    }

    // Given a proxy declared by its IPv4 address, its range or its IPv6 address
    // When it connects to an IPv4 or an IPv6 socket
    // Then it is recognised in both cases, and a neighbour outside the range is not
    #[test]
    fn a_proxy_is_recognised_on_both_kinds_of_socket() {
        let mut headers = HeaderMap::new();
        headers.insert(FORWARDED_FOR, "203.0.113.7".parse().unwrap());
        let real: IpAddr = "203.0.113.7".parse().unwrap();
        for (trusted, peer, believed) in [
            ("10.9.0.4", "10.9.0.4", true),
            ("10.9.0.4", "::ffff:10.9.0.4", true),
            ("::ffff:10.9.0.0/112", "10.9.0.4", true),
            ("10.9.0.0/16", "10.9.255.255", true),
            ("10.9.0.0/16", "10.10.0.0", false),
            ("2001:db8::/32", "2001:db8:ffff::1", true),
            ("2001:db8::/32", "2001:db9::1", false),
            ("::1", "127.0.0.1", false),
        ] {
            let peer: IpAddr = peer.parse().unwrap();
            let found = client(Some(peer), &headers, &[network(trusted)]);
            let expected = if believed { real } else { peer.to_canonical() };
            assert_eq!(found.address, Some(expected), "{trusted} {peer}");
        }
        assert_eq!(client(None, &headers, &[network("10.9.0.4")]).address, None);
    }

    // Given a list made of trusted addresses alone
    // When the client is looked for
    // Then it is the leftmost: a browser on the proxies' own network
    #[test]
    fn a_client_inside_the_trusted_range_is_the_leftmost() {
        let mut headers = HeaderMap::new();
        headers.insert(FORWARDED_FOR, "10.9.0.7, 10.9.0.5".parse().unwrap());
        let found = client(
            Some("10.9.0.4".parse().unwrap()),
            &headers,
            &[network("10.9.0.0/16")],
        );
        assert_eq!(found.address, Some("10.9.0.7".parse().unwrap()));
    }
}
