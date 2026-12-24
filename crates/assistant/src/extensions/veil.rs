//! A secret never comes back to a program. Bosco adds it to the headers of a request; a server may
//! say it back, in its answer or in where it redirects, plainly or encoded. Whatever goes to the
//! program passes through here first.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE};

use super::call::Outside;

/// What stands where a secret was.
const VEILED: &str = "[secret]";
/// Shorter is no secret, and would be found everywhere.
pub(super) const SHORTEST: usize = 4;

#[derive(Default)]
pub(super) struct Veil(Vec<String>);

impl Veil {
    /// `values` as they were sent: each secret, and each header holding one.
    pub(super) fn new(values: Vec<String>) -> Self {
        let mut all = Vec::new();
        for value in values.into_iter().filter(|value| value.len() >= SHORTEST) {
            for coded in [STANDARD.encode(&value), URL_SAFE.encode(&value)] {
                all.push(coded.trim_end_matches('=').to_owned());
                all.push(coded);
            }
            all.push(value);
        }
        // The longest first: a part found first would leave the rest.
        all.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        all.dedup();
        Self(all)
    }

    /// `text` without any of them, each character of one written as it is, percent-encoded, or
    /// escaped as in JSON.
    pub(super) fn text(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let found = self.0.iter().find_map(|secret| written(rest, secret));
            match found {
                Some(length) => {
                    out.push_str(VEILED);
                    rest = &rest[length..];
                }
                None => {
                    out.push(first);
                    rest = &rest[first.len_utf8()..];
                }
            }
        }
        out
    }

    /// What a program receives, an error as well as an answer.
    pub(super) fn outside(&self, said: Outside) -> Outside {
        match said {
            Ok(text) => Ok(self.text(&text)),
            Err((raise, why)) => Err((raise, self.text(&why))),
        }
    }
}

/// How many bytes at the start of `text` write `secret`.
fn written(text: &str, secret: &str) -> Option<usize> {
    let mut at = 0;
    for wanted in secret.chars() {
        at += one(&text[at..], wanted)?;
    }
    Some(at)
}

/// How many bytes at the start of `text` write the character `wanted`.
fn one(text: &str, wanted: char) -> Option<usize> {
    let hex = |part: Option<&str>| part.and_then(|part| u32::from_str_radix(part, 16).ok());
    if text.starts_with('\\') {
        let slashes = text.len() - text.trim_start_matches('\\').len();
        let after = &text[slashes..];
        if after.starts_with('u') && hex(after.get(1..5)) == Some(u32::from(wanted)) {
            return Some(slashes + 5);
        }
        if after.starts_with(wanted) && wanted != '\\' {
            return Some(slashes + wanted.len_utf8());
        }
    }
    if text.starts_with('%') {
        let mut bytes = [0; 4];
        let mut at = 0;
        let encoded = wanted.encode_utf8(&mut bytes).bytes().all(|byte| {
            let same = text[at..].starts_with('%')
                && hex(text.get(at + 1..at + 3)) == Some(u32::from(byte));
            at += 3;
            same
        });
        if encoded {
            return Some(at);
        }
    }
    if wanted == ' ' && text.starts_with('+') {
        return Some(1);
    }
    text.starts_with(wanted).then(|| wanted.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a secret a server says back in several writings
    // When the text goes to a program
    // Then none of them keeps it, and the rest is as it was
    #[test]
    fn a_secret_is_found_however_it_is_written() {
        let veil = Veil::new(vec!["a b+/é".to_owned()]);
        for said in [
            "a b+/é",
            "a%20b%2B%2F%C3%A9",
            "a+b%2b\\/\\u00e9",
            "YSBiKy/DqQ==",
        ] {
            assert_eq!(veil.text(&format!("<{said}>")), "<[secret]>", "{said}");
        }
        assert_eq!(veil.text("a b, \\\\ and %zz é"), "a b, \\\\ and %zz é");
    }
}
