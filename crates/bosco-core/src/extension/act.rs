//! `[reach] act`: the requests an extension may send, each a method and an address up to its path,
//! and whether an address a program wrote is one of them. Only the address exactly as it travels is
//! compared: anything a client or a server could read as another path is refused.

use url::Url;

use super::manifest::origin;

/// The methods that change something.
const METHODS: [&str; 4] = ["POST", "PUT", "PATCH", "DELETE"];

/// One declared request.
#[derive(Clone, Debug, PartialEq)]
pub struct Sends {
    pub method: String,
    /// `https://host[:port]/path`; a segment written `*` stands for any one segment.
    pub url: String,
}

impl Sends {
    /// `METHOD https://host/path`, or `None` when it is not written so.
    pub fn read(text: &str) -> Option<Self> {
        let (method, url) = text.split_once(' ')?;
        let origin = origin(url)?;
        let path = url.get(origin.len()..)?;
        let whole = METHODS.contains(&method)
            && (origin.starts_with("https://") || origin.starts_with("http://"))
            && !origin.contains('*')
            && origin.to_lowercase() == origin
            && path.starts_with('/')
            && !path.contains('?')
            && segments(path).all(|(s, last)| {
                s == "*" || !s.contains('*') && (one_segment(s) || last && s.is_empty())
            })
            && as_sent(url);
        whole.then(|| Self {
            method: method.to_owned(),
            url: url.to_owned(),
        })
    }

    /// Whether `url`, its query aside, is this address.
    pub fn covers(&self, method: &str, url: &str) -> bool {
        let (Some(declared), Some(asked)) = (origin(&self.url), origin(url)) else {
            return false;
        };
        if method != self.method || declared != asked || !as_sent(url) {
            return false;
        }
        let path = url[asked.len()..].split('?').next().unwrap_or_default();
        let declared = self.url[declared.len()..].split('/');
        path.split('/').count() == declared.clone().count()
            && declared
                .zip(path.split('/'))
                .all(|(had, now)| had == now || had == "*" && one_segment(now))
    }
}

/// The segments of `path`, which starts with `/`, and whether each is the last.
fn segments(path: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut all = path.split('/').skip(1).peekable();
    std::iter::from_fn(move || all.next().map(|s| (s, all.peek().is_none())))
}

/// Whether `url` is written as it travels, with no name before its host and no fragment: a client
/// that would rewrite it (a case, a default port, `..`, a space) sends another address than read.
fn as_sent(url: &str) -> bool {
    Url::parse(url).is_ok_and(|parsed| {
        parsed.as_str() == url
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none()
    })
}

/// Whether `segment` is one name for any server: not empty, no parameter after `;`, and nothing
/// that decodes into a separator, a dot segment or a second encoding.
fn one_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    let mut decoded = Vec::with_capacity(segment.len());
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            decoded.push(byte);
            continue;
        }
        let hex = |b: Option<u8>| b.and_then(|b| char::from(b).to_digit(16));
        let (Some(high), Some(low)) = (hex(bytes.next()), hex(bytes.next())) else {
            return false;
        };
        let byte = u8::try_from(high * 16 + low).unwrap_or_default();
        if byte == b'%' || byte.is_ascii_control() {
            return false;
        }
        decoded.push(byte);
    }
    !decoded.is_empty()
        && !matches!(decoded.as_slice(), b"." | b"..")
        && !decoded.iter().any(|b| matches!(b, b'/' | b'\\' | b';'))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given declarations that are not a method and a whole address
    // When each is read
    // Then none is accepted
    #[test]
    fn a_request_is_declared_exactly() {
        for bad in [
            "https://a.example/x",
            "GET https://a.example/x",
            "post https://a.example/x",
            "POST https://a.example",
            "POST https://*.example.org/x",
            "POST https://A.example/x",
            "POST https://a.example:443/x",
            "POST https://u@a.example/x",
            "POST https://a.example/x?y=1",
            "POST https://a.example/x#y",
            "POST https://a.example/x*",
            "POST https://a.example/**",
            "POST https://a.example/x/../y",
            "POST ftp://a.example/x",
            "POST https://a.example/x y",
            "POST https://a.example/public/..%2Fadmin",
            "POST https://a.example/public//admin",
            "POST https://a.example/public/..;x/admin",
            "POST https://a.example/a%2Fb",
            "POST https://a.example/a%252e",
        ] {
            assert_eq!(Sends::read(bad), None, "{bad}");
        }
        for good in [
            "DELETE https://a.example/",
            "PATCH http://nas:8080/a/*/b",
            "POST https://a.example/a%20b/c/",
        ] {
            assert!(Sends::read(good).is_some(), "{good}");
        }
    }
}
