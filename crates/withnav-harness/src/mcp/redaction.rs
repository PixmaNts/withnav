//! Redact server text and structured values, and streaming bytes before ring eviction
//! (retaining incomplete secret prefixes).
use std::collections::VecDeque;

use serde_json::Value;

/// Every representation of `secret` a server can emit in text: the raw value, the value as
/// a JSON string body (newline, quote and backslash escaped), and the same with non-ASCII
/// characters `\u`-escaped, as Python's `json.dumps` writes by default.
fn forms(secret: &str) -> Vec<String> {
    let escaped = serde_json::to_string(secret).unwrap_or_default();
    let escaped = escaped
        .strip_prefix('"')
        .and_then(|e| e.strip_suffix('"'))
        .unwrap_or_default()
        .to_string();
    let mut ascii = String::new();
    for c in escaped.chars() {
        if c.is_ascii() {
            ascii.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                ascii.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    // JSON escapes are case-insensitive hexadecimal; cover both casings.
    let upper = upper_hex(&ascii);
    let mut forms = vec![secret.to_owned(), escaped, ascii, upper];
    forms.retain(|form| !form.is_empty());
    forms
}

fn upper_hex(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("\\u") {
        out.push_str(&rest[..start + 2]);
        let hex: String = rest[start + 2..].chars().take(4).collect();
        out.push_str(&hex.to_uppercase());
        rest = &rest[start + 2 + hex.len()..];
    }
    out.push_str(rest);
    out
}

/// Every form of every secret, longest first, so a shorter one never splits a longer one's
/// escaped form.
fn all_forms(secrets: &[String]) -> Vec<String> {
    let mut forms: Vec<String> = secrets
        .iter()
        .filter(|s| !s.is_empty())
        .flat_map(|s| forms(s))
        .collect();
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    forms.dedup();
    forms
}

/// Whether `rest`, where a text stops, could be the beginning of a secret.
fn begins_secret(rest: &[u8], forms: &[String]) -> bool {
    forms.iter().any(|form| form.as_bytes().starts_with(rest))
}

/// [`redact`] for a text that was cut short: a secret's beginning left at its end goes too.
pub fn redact_cut(text: &str, secrets: &[String]) -> String {
    let mut text = redact(text, secrets);
    let forms = all_forms(secrets);
    let longest = forms.first().map_or(0, String::len);
    let from = text.len().saturating_sub(longest);
    let dangling = (from..text.len()).find(|&at| begins_secret(&text.as_bytes()[at..], &forms));
    if let Some(mut at) = dangling {
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
        text.push_str("[redacted]");
    }
    text
}

pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_owned();
    for form in all_forms(secrets) {
        text = text.replace(&form, "[redacted]");
    }
    text
}

/// Redacts every string and object key of a JSON value before it is serialised, where a
/// secret is still in its raw form.
pub fn redact_value(value: &Value, secrets: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(redact(text, secrets)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| redact_value(v, secrets)).collect())
        }
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (redact(k, secrets), redact_value(v, secrets)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[derive(Default)]
pub struct StderrTail {
    pending: Vec<u8>,
    bytes: VecDeque<u8>,
}

impl StderrTail {
    /// Appends `bytes`, redacting every form of every secret that [`redact`] removes from
    /// tool output. A trailing piece that could still begin a secret form stays pending (at
    /// most the longest form's length) so a match split across reads is still caught; at
    /// `eof` a pending prefix is redacted, never published.
    pub fn push(&mut self, bytes: &[u8], secrets: &[String], eof: bool) {
        let secrets = &all_forms(secrets);
        self.pending.extend_from_slice(bytes);
        let mut offset = 0;
        let mut safe = vec![];
        while offset < self.pending.len() {
            let rest = &self.pending[offset..];
            if !eof
                && secrets
                    .iter()
                    .any(|s| rest.len() < s.len() && s.as_bytes().starts_with(rest))
            {
                break;
            } else if let Some(secret) = secrets
                .iter()
                .find(|s| !s.is_empty() && rest.starts_with(s.as_bytes()))
            {
                safe.extend_from_slice(b"[redacted]");
                offset += secret.len();
            } else if !eof
                && secrets
                    .iter()
                    .any(|s| !s.is_empty() && s.as_bytes().starts_with(rest))
            {
                break;
            } else if eof && begins_secret(rest, secrets) {
                safe.extend_from_slice(b"[redacted]");
                offset = self.pending.len();
            } else {
                safe.push(rest[0]);
                offset += 1;
            }
        }
        self.pending.drain(..offset);
        self.bytes.extend(safe);
        while self.bytes.len() > 64 * 1024 {
            self.bytes.pop_front();
        }
        let mut lines = self.bytes.iter().filter(|b| **b == b'\n').count();
        while lines > 200 {
            if self.bytes.pop_front() == Some(b'\n') {
                lines -= 1;
            }
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes.iter().copied().collect::<Vec<_>>()).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_escaped_and_structured_forms_are_redacted() {
        for secret in [
            "multi\nline-sentinel",
            "quote\"sentinel",
            "back\\slash-sentinel",
            "unicodé-sentinel",
        ] {
            let secrets = vec![secret.to_string()];
            let structured = json!({"k": secret, secret: [secret]});
            let redacted = serde_json::to_string(&redact_value(&structured, &secrets)).unwrap();
            assert!(!redacted.contains("sentinel"), "{redacted}");
            for text in [
                serde_json::to_string(&json!({"k": secret})).unwrap(),
                serde_json::to_string_pretty(&structured).unwrap(),
                format!("raw {secret} raw"),
            ] {
                assert!(!redact(&text, &secrets).contains("sentinel"), "{text}");
            }
        }
        let python = r#"{"token": "unicod\u00e9-sentinel"}"#;
        assert!(!redact(python, &["unicodé-sentinel".into()]).contains("sentinel"));
        let upper = r#"{"token": "unicod\u00E9-sentinel"}"#;
        assert!(!redact(upper, &["unicodé-sentinel".into()]).contains("sentinel"));
    }
    #[test]
    fn escaped_secrets_split_across_reads_eviction_and_eof_never_enter_tail() {
        let secret = "line\nquote\"back\\-tail-sentinel";
        let escaped = serde_json::to_string(secret).unwrap();
        let escaped = &escaped[1..escaped.len() - 1];
        let secrets = vec![secret.to_string()];
        let (head, rest) = escaped.split_at(7);
        // Split across two reads, right at the eviction boundary.
        let mut tail = StderrTail::default();
        tail.push(&vec![b'x'; 65534], &secrets, false);
        tail.push(head.as_bytes(), &secrets, false);
        assert!(
            !tail.text().contains(head),
            "an escaped prefix was published"
        );
        tail.push(rest.as_bytes(), &secrets, false);
        tail.push(b" retained", &secrets, false);
        assert!(
            tail.text().ends_with("[redacted] retained"),
            "{}",
            &tail.text()[65000..]
        );
        assert!(!tail.text().contains("sentinel"));
        // Many split reads, then eviction of everything before the marker.
        let mut tail = StderrTail::default();
        for byte in escaped.bytes() {
            tail.push(&[byte], &secrets, false);
        }
        tail.push(&vec![b'y'; 65530], &secrets, false);
        assert!(!tail.text().contains("sentinel"));
        assert!(!tail.text().contains("tail-sen"));
        // An escaped prefix still pending at EOF is not published.
        let mut tail = StderrTail::default();
        tail.push(head.as_bytes(), &secrets, false);
        tail.push(&escaped.as_bytes()[7..escaped.len() - 3], &secrets, true);
        assert!(!tail.text().contains("sentinel"), "{}", tail.text());
        assert!(!tail.text().contains("tail-sen"), "{}", tail.text());
    }

    #[test]
    fn secrets_split_at_read_and_eviction_boundaries_never_enter_tail() {
        let secrets = vec!["abcdefgh".into()];
        let mut tail = StderrTail::default();
        tail.push(&vec![b'x'; 65534], &secrets, false);
        tail.push(b"abc", &secrets, false);
        assert!(!tail.text().ends_with("abc"));
        tail.push(b"defgh retained", &secrets, false);
        assert!(tail.text().ends_with("[redacted] retained"));
        assert!(!tail.text().contains("abcdefgh"));
        tail.push(b"abc", &secrets, true);
        assert!(tail.text().ends_with("[redacted]"));
    }
}
