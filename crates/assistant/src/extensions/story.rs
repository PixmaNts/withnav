//! What a test may say. The owner reads « essais réussis » on the proposal: one that asserts nothing,
//! or that finds « 42 » in « -42 € », would lie to him (review of 2026-12-23).

use serde_json::{Map, Value};

/// What a step expects of what was shown or said.
const EXPECTED: [&str; 7] = [
    "shows", "hides", "order", "says", "buttons", "none", "raises",
];
/// `answer` and `trouble` stand for the model in a step that runs a rendez-vous.
const CALL: [&str; 9] = [
    "call", "args", "now", "fetch", "tool", "send", "answer", "trouble", "expect",
];
const QUERY: [&str; 2] = ["sql", "rows"];

/// The words `expect` names under `name`: one, or a list. A blank one says nothing.
pub(super) fn words<'a>(expect: &'a Value, name: &str) -> Vec<&'a Value> {
    let all = match &expect[name] {
        Value::Null => &[],
        Value::Array(all) => all.as_slice(),
        one => std::slice::from_ref(one),
    };
    all.iter()
        .filter(|word| word.as_str().is_none_or(|text| !text.trim().is_empty()))
        .collect()
}

fn unknown(value: &Map<String, Value>, known: &[&str]) -> Option<String> {
    let key = value.keys().find(|key| !known.contains(&key.as_str()))?;
    Some(format!(
        "\"{key}\" is not a key here; they are {}",
        known.join(", ")
    ))
}

/// Why `expect` is not one, or whether it asserts something.
fn expected(expect: &Value) -> Result<bool, String> {
    let Some(entries) = expect.as_object() else {
        return Err(format!(
            "expect is an object that holds any of {}",
            EXPECTED.join(", ")
        ));
    };
    if let Some(why) = unknown(entries, &EXPECTED) {
        return Err(format!("expect: {why}"));
    }
    let mut asserts = false;
    for name in ["shows", "hides", "order", "says", "buttons"] {
        let text = |word: &Value| word.is_string() || word.is_number() && name != "buttons";
        let good = match entries.get(name) {
            None => continue,
            Some(Value::Array(all)) => all.iter().all(text),
            Some(one) => text(one),
        };
        if !good {
            return Err(format!("expect: {name} is a text, or a list of texts"));
        }
        asserts |= !words(expect, name).is_empty();
    }
    for (name, good, says, wants) in [
        (
            "none",
            expect["none"].is_boolean(),
            expect["none"] == true,
            "true",
        ),
        (
            "raises",
            expect["raises"].is_string(),
            expect["raises"].is_string(),
            "a part of the error's text",
        ),
    ] {
        if !entries.contains_key(name) {
            continue;
        }
        if !good {
            return Err(format!("expect: {name} is {wants}, or is left out"));
        }
        if says && entries.len() > 1 {
            return Err(format!(
                "expect: {name} stands alone: there is nothing else to look at then"
            ));
        }
        asserts |= says;
    }
    Ok(asserts)
}

/// Why `step` is not one, or whether it asserts something.
fn step(step: &Value) -> Result<bool, String> {
    let Some(entries) = step.as_object() else {
        return Err("a step is an object".to_owned());
    };
    match (entries.contains_key("call"), entries.contains_key("sql")) {
        (true, true) => {
            return Err("a step is either a call or a query, not both".to_owned());
        }
        (false, true) => {
            if let Some(why) = unknown(entries, &QUERY) {
                return Err(why);
            }
            let rows = entries.get("rows").and_then(Value::as_array);
            if !step["sql"].is_string()
                || !rows.is_some_and(|rows| rows.iter().all(Value::is_object))
            {
                return Err(
                    "a query is \"sql\", a text, and \"rows\", the list of rows it must give"
                        .to_owned(),
                );
            }
            return Ok(true);
        }
        _ => {}
    }
    if let Some(why) = unknown(entries, &CALL) {
        return Err(why);
    }
    if !step["call"].is_string() {
        return Err("\"call\" names a view or a tool".to_owned());
    }
    for name in ["args", "fetch", "tool", "send"] {
        if entries.get(name).is_some_and(|value| !value.is_object()) {
            return Err(format!("{name} is an object"));
        }
    }
    let good = |now: &Value| {
        now.as_str().is_some_and(|now| {
            let form = &time::format_description::well_known::Rfc3339;
            time::OffsetDateTime::parse(now, form).is_ok()
        })
    };
    if entries.get("now").is_some_and(|now| !good(now)) {
        return Err("now is an instant such as \"2026-12-23T07:30:00+01:00\"".to_owned());
    }
    match entries.get("expect") {
        None => Ok(false),
        Some(expect) => expected(expect),
    }
}

/// Everything wrong with the test `file`, each with its step. One that asserts nothing is wrong
/// too.
pub(super) fn read(file: &str, test: &Value) -> Result<(), Vec<String>> {
    let mut out = Vec::new();
    let Some(entries) = test.as_object() else {
        return Err(vec![format!("{file}: a test is an object with \"steps\"")]);
    };
    if let Some(why) = unknown(entries, &["title", "steps"]) {
        out.push(format!("{file}: {why}"));
    }
    if entries.get("title").is_some_and(|title| !title.is_string()) {
        out.push(format!("{file}: title is a text"));
    }
    let Some(steps) = test["steps"].as_array().filter(|steps| !steps.is_empty()) else {
        out.push(format!("{file}: \"steps\" is a list of calls, not empty"));
        return Err(out);
    };
    let mut asserts = false;
    for (at, one) in steps.iter().enumerate() {
        match step(one) {
            Ok(does) => asserts |= does,
            Err(why) => out.push(format!("{file}, step {}: {why}", at + 1)),
        }
    }
    if out.is_empty() && !asserts {
        out.push(format!(
            "{file}: it asserts nothing: say under \"expect\" what must come out"
        ));
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Where `word` ends in `text`, from the byte `from` on: a figure is found whole, with its sign,
/// never inside another one.
pub(super) fn find(text: &str, word: &str, from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(found) = text[at..].find(word).map(|found| at + found) {
        let end = found + word.len();
        if whole(&text[..found], word, &text[end..]) {
            return Some(end);
        }
        at = found + word.chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Whether `rest` goes on with a group of three digits, as « 1 042 » does after its « 1 ».
fn group(rest: &str) -> bool {
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits == 3
}

fn whole(before: &str, word: &str, after: &str) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    if digit(word.chars().next()) {
        let mut back = before.chars().rev();
        let (last, one_more) = (back.next(), back.next());
        let inside = match last {
            Some(c) if c.is_ascii_digit() => true,
            Some(',' | '.') => digit(one_more),
            // A minus, but not the dash of a date or of a reference.
            Some('-' | '−') => !one_more.is_some_and(char::is_alphanumeric),
            Some(' ') => digit(one_more) && group(word),
            _ => false,
        };
        if inside {
            return false;
        }
    }
    if digit(word.chars().next_back()) {
        let mut next = after.chars();
        let inside = match next.next() {
            Some(c) if c.is_ascii_digit() => true,
            Some(',' | '.') => digit(next.next()),
            Some(' ') => group(&after[1..]),
            _ => false,
        };
        if inside {
            return false;
        }
    }
    true
}
