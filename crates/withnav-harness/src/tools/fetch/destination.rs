//! Where a `fetch` nobody watches may go: every address of every hop is judged by the host's
//! [`FetchGuard`], and the connection is made to the very addresses that were judged.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// What a host says of one address a call is about to request, redirects included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchVerdict {
    /// A written rule allows it. `names_host`: that rule writes this exact host, without a
    /// wildcard, which alone lets the call reach a destination that is not public.
    Allowed { names_host: bool },
    /// No written rule allows it.
    NeedsRule,
    /// Refused whatever rule is added; why.
    Refused(String),
    /// The rules or the caller's rights cannot be read now; why.
    Unavailable(String),
}

/// A host's decision on each request of a `fetch` made with nobody to ask.
pub trait FetchGuard: Send + Sync {
    /// Judges the full `url`, as the permission rules spell it.
    fn check<'a>(&'a self, url: &'a str) -> futures::future::BoxFuture<'a, FetchVerdict>;

    /// Whether a redirect to another origin is followed to `target`, which is then judged as
    /// any address.
    fn follows(&self, _target: &reqwest::Url) -> bool {
        false
    }
}

#[cfg(feature = "test-support")]
static STAND_INS: std::sync::Mutex<Vec<(String, SocketAddr)>> = std::sync::Mutex::new(Vec::new());

/// Serves the host name `host` from `address`, as a public one, to a host's integration tests:
/// they reach no public site.
#[cfg(feature = "test-support")]
pub fn stand_in(host: &str, address: SocketAddr) {
    STAND_INS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((host.to_owned(), address));
}

pub(super) fn stood_in(_host: &str) -> Option<SocketAddr> {
    #[cfg(feature = "test-support")]
    return STAND_INS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(host, _)| host == _host)
        .map(|(_, address)| *address);
    #[cfg(not(feature = "test-support"))]
    None
}

/// Whether `address` is a host of the public internet: not this machine, a private or shared
/// network, a link, a cloud's metadata service, a multicast group or a reserved range. An IPv6
/// address that carries an IPv4 one (mapped, NAT64, 6to4) is judged as the address it leads to.
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(a == 0
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_documentation()
        // Shared by a carrier's customers (100.64.0.0/10), and one cloud's metadata.
        || (a == 100 && (64..128).contains(&b))
        // Protocol assignments, and another cloud's metadata.
        || (a, b, c) == (192, 0, 0)
        // Benchmarks between network devices.
        || (a == 198 && (18..20).contains(&b))
        // Multicast, reserved and broadcast.
        || a >= 224
        // Azure's host services answer their machines at this otherwise public address.
        || address == Ipv4Addr::new(168, 63, 129, 16))
}

fn public_v6(address: Ipv6Addr) -> bool {
    let s = address.segments();
    let carried = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        public_v4(Ipv4Addr::new(a, b, c, d))
    };
    if let Some(v4) = address.to_ipv4_mapped() {
        return public_v4(v4);
    }
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return carried(s[6], s[7]);
    }
    if s[0] == 0x2002 {
        return carried(s[1], s[2]);
    }
    // Only 2000::/3 is given to public hosts; inside it, protocol assignments (Teredo among
    // them) and the two documentation ranges are not.
    s[0] & 0xe000 == 0x2000
        && !(s[0] == 0x2001 && s[1] < 0x200)
        && !(s[0] == 0x2001 && s[1] == 0xdb8)
        && !(s[0] == 0x3fff && s[1] < 0x1000)
}

/// Answers every name with the addresses already judged, so a second resolution can never lead a
/// connection elsewhere.
pub(super) struct Judged(pub(super) Vec<SocketAddr>);

impl reqwest::dns::Resolve for Judged {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let addresses: reqwest::dns::Addrs = Box::new(self.0.clone().into_iter());
        Box::pin(std::future::ready(Ok(addresses)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given addresses of every kind that is not a host of the public internet, spelled as IPv4,
    //   as IPv6 and as IPv4 carried by IPv6, then public ones
    // When each is judged
    // Then only the last are public
    #[test]
    fn only_a_host_of_the_public_internet_is_public() {
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.100.100.200",
            "127.0.0.1",
            "127.8.8.8",
            "168.63.129.16",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.192",
            "192.0.2.1",
            "192.168.1.10",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "2002:7f00:1::1",
            "2001::1",
            "2001:db8::1",
            "3fff::1",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
            "2001:4860:4860::8888",
            "2606:4700:4700::1111",
        ] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
    }
}
