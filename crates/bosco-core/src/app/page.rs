//! The HTML page an app may bring for a view of the bar: one file that holds everything it
//! uses. This is not the wall around it (Bosco serves it under a policy without any network): it
//! tells the author, with the line, what would silently not load.

/// The names of XML vocabularies, which nothing loads.
const NAMESPACE: &str = "http://www.w3.org/";

/// What is wrong with `html`, one line of the file each.
pub(crate) fn faults(html: &str) -> Vec<String> {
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
    for (at, _) in lower.match_indices("http-equiv") {
        say(at, "<meta http-equiv> is not for a page");
    }
    out.sort_by_key(|(line, _)| *line);
    out.truncate(12);
    out.into_iter().map(|(_, fault)| fault).collect()
}
