//! The HTML page an extension may bring for a view of the bar: one file that holds everything it
//! uses. This is not the wall around it (Bosco serves it under a policy without any network): it
//! tells the author, with the line, what would silently not load.

/// Tags that load or show another document.
const TAGS: [&str; 6] = ["iframe", "frame", "object", "embed", "link", "base"];
/// Attributes that name something to load or to go to.
const LOADS: [&str; 7] = [
    "src",
    "srcset",
    "href",
    "xlink:href",
    "action",
    "formaction",
    "poster",
];
/// The names of XML vocabularies, which nothing loads.
const NAMESPACE: &str = "http://www.w3.org/";

/// What is wrong with `html`, one line of the file each.
pub(super) fn faults(html: &str) -> Vec<String> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let line_of = |at: usize| html[..at].bytes().filter(|byte| *byte == b'\n').count() + 1;
    let mut say = |at: usize, what: &str| {
        let line = line_of(at);
        if !out.iter().any(|(had, _)| *had == line) {
            out.push((
                line,
                format!("page.html, line {line}: {what}; the page holds everything it uses, as data: or inline"),
            ));
        }
    };
    let lower = html.to_ascii_lowercase();
    for scheme in ["http://", "https://", "ws://", "wss://"] {
        for (at, _) in lower.match_indices(scheme) {
            if !lower[at..].starts_with(NAMESPACE) {
                say(at, "it names an address outside");
            }
        }
    }
    for (at, _) in lower.match_indices("@import") {
        say(at, "@import loads another file");
    }
    // As written: `new URL(…)` in a script is not the style's `url(…)`.
    for (at, _) in html.match_indices("url(") {
        let inner = lower[at + 4..].trim_start_matches([' ', '"', '\'']);
        let before = html[..at].chars().next_back();
        if before.is_none_or(|c| !c.is_alphanumeric())
            && !inner.starts_with("data:")
            && !inner.starts_with('#')
            && !inner.starts_with(')')
        {
            say(at, "url() loads another file");
        }
    }
    tags(&lower, &mut say);
    out.sort_by_key(|(line, _)| *line);
    out.truncate(12);
    out.into_iter().map(|(_, fault)| fault).collect()
}

/// Walks the markup, leaving the text of `<script>` and `<style>` aside.
fn tags(lower: &str, say: &mut impl FnMut(usize, &str)) {
    let bytes = lower.as_bytes();
    let space = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_whitespace);
    let mut at = 0;
    while let Some(open) = lower[at..].find('<').map(|found| at + found) {
        if lower[open..].starts_with("<!--") {
            at = lower[open..]
                .find("-->")
                .map_or(lower.len(), |end| open + end + 3);
            continue;
        }
        let mut end = open + 1;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-') {
            end += 1;
        }
        let name = &lower[open + 1..end];
        if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            at = open + 1;
            continue;
        }
        if TAGS.contains(&name) {
            say(open, &format!("<{name}> is not for a page"));
        }
        at = end;
        // Its attributes, up to the `>` that is not inside a value.
        while at < bytes.len() && bytes[at] != b'>' {
            if space(at) || bytes[at] == b'/' {
                at += 1;
                continue;
            }
            let start = at;
            while at < bytes.len() && !space(at) && !matches!(bytes[at], b'=' | b'>' | b'/') {
                at += 1;
            }
            let attribute = &lower[start..at];
            while space(at) {
                at += 1;
            }
            if bytes.get(at) != Some(&b'=') {
                at = at.max(start + 1);
                continue;
            }
            at += 1;
            while space(at) {
                at += 1;
            }
            let quote = bytes.get(at).copied().filter(|c| matches!(c, b'"' | b'\''));
            let value_start = at + usize::from(quote.is_some());
            let mut stop = value_start;
            while stop < bytes.len()
                && match quote {
                    Some(quote) => bytes[stop] != quote,
                    None => !space(stop) && bytes[stop] != b'>',
                }
            {
                stop += 1;
            }
            let value = lower.get(value_start..stop).unwrap_or_default().trim();
            at = stop + usize::from(quote.is_some());
            if LOADS.contains(&attribute)
                && !(value.is_empty() || value.starts_with('#') || value.starts_with("data:"))
            {
                say(
                    start,
                    &format!("{attribute}=\"…\" loads or opens something outside the page"),
                );
            }
            if attribute == "http-equiv" {
                say(start, "<meta http-equiv> is not for a page");
            }
        }
        if name == "script" || name == "style" {
            let close = format!("</{name}");
            at = lower[at.min(lower.len())..]
                .find(&close)
                .map_or(lower.len(), |found| at + found);
        }
    }
}
