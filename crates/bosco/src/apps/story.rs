//! What a test may say. The owner reads « essais réussis » on the proposal: one that asserts nothing,
//! or that finds « 42 » in « -42 € », would lie to him (review of 2026-12-23).

use std::collections::BTreeMap;

use bosco_n1_worker::call::Raise;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};
use time::format_description::well_known::Rfc3339;

use super::call::Outside;
use super::reach;

/// One test file: calls and queries in order, on one database that starts empty.
pub(super) struct Story {
    pub title: Option<String>,
    pub steps: Vec<Step>,
}

pub(super) enum Step {
    Query(Query),
    Call(Box<Played>),
}

impl Step {
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Query(_) => "sql",
            Self::Call(played) => &played.call,
        }
    }
}

/// A query on the data, and the rows it must give.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    pub sql: String,
    pub rows: Vec<Map<String, Value>>,
}

/// One call of a view, a tool or a trigger, with what the outside answers during it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Played {
    pub call: String,
    #[serde(default)]
    pub args: Map<String, Value>,
    pub now: Option<String>,
    #[serde(default)]
    pub fetch: Answers,
    #[serde(default)]
    pub tool: Answers,
    #[serde(default)]
    pub send: Answers,
    /// What the model says, or how it fails, in a step that runs a trigger.
    pub answer: Option<Value>,
    pub trouble: Option<String>,
    #[serde(default, deserialize_with = "expectation")]
    pub expect: Expect,
}

/// What the outside answers, by what is asked.
pub(super) type Answers = BTreeMap<String, Answer>;

#[derive(Deserialize)]
#[serde(from = "Value")]
pub(super) enum Answer {
    Timeout,
    Status(i64),
    Text(String),
    Json(Value),
}

impl From<Value> for Answer {
    fn from(said: Value) -> Self {
        if said.get("$timeout").is_some() {
            return Self::Timeout;
        }
        if let Some(status) = said.get("$status").and_then(Value::as_i64) {
            return Self::Status(status);
        }
        match said {
            Value::String(text) => Self::Text(text),
            other => Self::Json(other),
        }
    }
}

impl Answer {
    /// What the program receives of it from `from`.
    pub(super) fn given(&self, from: &str, form: Option<&str>) -> Outside {
        match self {
            Self::Timeout => Err((Raise::Timeout, format!("pas de réponse de {from}"))),
            Self::Status(status) => Err((Raise::Os, format!("HTTP {status} de {from}"))),
            Self::Text(text) => reach::decode(text, form).map_err(|why| (Raise::Value, why)),
            Self::Json(value) => Ok(value.to_string()),
        }
    }
}

/// What a step expects of what was shown or said.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Expect {
    #[serde(deserialize_with = "one_or_many")]
    pub shows: Vec<Word>,
    #[serde(deserialize_with = "one_or_many")]
    pub hides: Vec<Word>,
    #[serde(deserialize_with = "one_or_many")]
    pub order: Vec<Word>,
    #[serde(deserialize_with = "one_or_many")]
    pub says: Vec<Word>,
    #[serde(deserialize_with = "one_or_many")]
    pub buttons: Vec<String>,
    pub none: bool,
    pub raises: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "shows, hides, order and says take a text, or a list of texts"
)]
pub(super) enum Word {
    Text(String),
    Number(Number),
}

impl Expect {
    /// Whether it asserts something; an error or nothing leaves nothing else to look at.
    fn asserts(&self) -> Result<bool, String> {
        let words = [&self.shows, &self.hides, &self.order, &self.says];
        let looks = words.iter().any(|words| !words.is_empty()) || !self.buttons.is_empty();
        let alone = self.none || self.raises.is_some();
        if alone && (looks || self.none && self.raises.is_some()) {
            return Err("expect: none and raises stand alone".to_owned());
        }
        Ok(looks || alone)
    }
}

/// An object and nothing else: serde would also read a struct from a list, field by field.
fn object<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    let object: Map<String, Value> =
        serde_json::from_value(value).map_err(|error| error.to_string())?;
    serde_path_to_error::deserialize(Value::Object(object)).map_err(|error| error.to_string())
}

fn expectation<'de, D: Deserializer<'de>>(from: D) -> Result<Expect, D::Error> {
    object(Value::deserialize(from)?).map_err(D::Error::custom)
}

/// One word, or a list of them; a blank one says nothing.
fn one_or_many<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    from: D,
) -> Result<Vec<T>, D::Error> {
    let all = match Value::deserialize(from)? {
        Value::Array(all) => all,
        one => vec![one],
    };
    all.into_iter()
        .filter(|word| word.as_str().is_none_or(|text| !text.trim().is_empty()))
        .map(|word| serde_json::from_value(word).map_err(D::Error::custom))
        .collect()
}

/// The step written as `step`, and whether it asserts something.
fn step(step: Map<String, Value>) -> Result<(Step, bool), String> {
    let query = step.contains_key("sql");
    let step = Value::Object(step);
    if query {
        return Ok((Step::Query(object(step)?), true));
    }
    let played: Played = object(step)?;
    let instant = |now: &str| time::OffsetDateTime::parse(now, &Rfc3339).is_ok();
    if played.now.as_deref().is_some_and(|now| !instant(now)) {
        return Err("now is an instant such as \"2026-12-23T07:30:00+01:00\"".to_owned());
    }
    let asserts = played.expect.asserts()?;
    Ok((Step::Call(Box::new(played)), asserts))
}

/// The story `text` writes, or everything wrong with it, each with its step. One that asserts
/// nothing is wrong too.
pub(super) fn read(file: &str, text: &str) -> Result<Story, Vec<String>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Written {
        title: Option<String>,
        steps: Vec<Map<String, Value>>,
    }
    let written: Written = serde_json::from_str(text)
        .map_err(|error| error.to_string())
        .and_then(object)
        .map_err(|why| vec![format!("{file}: {why}")])?;
    let (mut steps, mut faults, mut asserts) = (Vec::new(), Vec::new(), false);
    for (at, one) in written.steps.into_iter().enumerate() {
        match step(one) {
            Ok((one, does)) => {
                asserts |= does;
                steps.push(one);
            }
            Err(why) => faults.push(format!("{file}, step {}: {why}", at + 1)),
        }
    }
    if faults.is_empty() && !asserts {
        faults.push(format!(
            "{file}: it asserts nothing: say under \"expect\" what must come out"
        ));
    }
    if !faults.is_empty() {
        return Err(faults);
    }
    Ok(Story {
        title: written.title,
        steps,
    })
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
