//! A trigger: a function that collects at an hour, at most one model step answering in a
//! closed form, and a function that publishes. All of it is in the manifest, so the owner approves
//! the instruction and the form with the code.

use serde_json::{Map, Value};
use toml::{Table, Value as Toml};

use crate::n0;
use crate::n0::schema::Type;

/// The triggers one app may declare.
pub const MAX_TRIGGERS: usize = 4;
/// The hours "every" may hold: the ones that cut a day in equal parts, so that the sentence the
/// owner reads ("toutes les 6 heures") stays true across midnight.
const EVERY: [u8; 7] = [1, 2, 3, 4, 6, 8, 12];
const DAYS: [(&str, &str); 7] = [
    ("sunday", "dimanche"),
    ("monday", "lundi"),
    ("tuesday", "mardi"),
    ("wednesday", "mercredi"),
    ("thursday", "jeudi"),
    ("friday", "vendredi"),
    ("saturday", "samedi"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Trigger {
    pub name: String,
    pub title: String,
    pub when: When,
    /// The function that collects.
    pub before: String,
    /// The function that publishes.
    pub after: String,
    pub model: Option<ModelStep>,
    /// `message = true`: what `after` returns may hold one message for the owner.
    pub writes: bool,
}

/// The most characters of the title and of the text of a message for the owner.
pub const MESSAGE_TITLE: usize = 80;
pub const MESSAGE_TEXT: usize = 500;

/// The message of what `after` returned, `{"message": {"title": …, "text": …}}`: none when it
/// says nothing, what is wrong with it otherwise.
pub fn message(result: &Value) -> Result<Option<(String, String)>, String> {
    let Some(message) = result.get("message").filter(|message| !message.is_null()) else {
        return Ok(None);
    };
    let part = |key: &str, most: usize| {
        message
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| (1..=most).contains(&text.chars().count()))
            .map(str::to_owned)
            .ok_or_else(|| format!("message.{key} is 1 to {most} characters of text"))
    };
    Ok(Some((
        part("title", MESSAGE_TITLE)?,
        part("text", MESSAGE_TEXT)?,
    )))
}

/// In the owner's time zone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum When {
    Daily { hour: u8, minute: u8 },
    Weekly { day: u8, hour: u8, minute: u8 },
    Every { hours: u8 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelStep {
    pub instruction: String,
    /// The form of the answer, an object: the program receives nothing it does not name.
    pub answer: Type,
    /// The persona whose model answers.
    pub persona: String,
}

impl When {
    /// Five-field cron, read in the owner's zone by the engine's clock.
    pub fn cron(&self) -> String {
        match *self {
            Self::Daily { hour, minute } => format!("{minute} {hour} * * *"),
            Self::Weekly { day, hour, minute } => format!("{minute} {hour} * * {day}"),
            Self::Every { hours: 1 } => "0 * * * *".to_owned(),
            Self::Every { hours } => format!("0 */{hours} * * *"),
        }
    }

    /// The usual time between two occurrences, in milliseconds.
    pub fn period_ms(&self) -> i64 {
        let hours = match *self {
            Self::Daily { .. } => 24,
            Self::Weekly { .. } => 7 * 24,
            Self::Every { hours } => i64::from(hours),
        };
        hours * 3_600_000
    }

    pub fn words(&self) -> String {
        match *self {
            Self::Daily { hour, minute } => format!("chaque jour à {hour:02}:{minute:02}"),
            Self::Weekly { day, hour, minute } => format!(
                "chaque {} à {hour:02}:{minute:02}",
                DAYS[usize::from(day % 7)].1
            ),
            Self::Every { hours: 1 } => "toutes les heures".to_owned(),
            Self::Every { hours } => format!("toutes les {hours} heures, à partir de minuit"),
        }
    }

    pub(crate) fn runs_a_day(&self) -> u32 {
        match *self {
            Self::Every { hours } => 24 / u32::from(hours.max(1)),
            _ => 1,
        }
    }
}

impl Trigger {
    /// The most requests to a model in one day: each run of the clock and two the owner asks for,
    /// each with its one retry.
    pub fn calls_a_day(&self) -> u32 {
        self.model
            .as_ref()
            .map_or(0, |_| 2 * (self.when.runs_a_day() + 2))
    }
}

impl ModelStep {
    /// The form as the model is shown it.
    pub fn form(&self) -> Value {
        described(&self.answer)
    }

    /// `said` held to the form: what it does not name is dropped, and an optional key left out is
    /// null; the first thing wrong otherwise.
    pub fn answered(&self, said: &Value) -> Result<Value, String> {
        let held = n0::value::Value::from_json(said, &self.answer);
        let mut held = held
            .and_then(|held| held.to_json())
            .map_err(|why| why.message)?;
        complete(&mut held, &self.answer);
        Ok(held)
    }
}

fn described(form: &Type) -> Value {
    match form {
        Type::Str => "string".into(),
        Type::Int => "integer".into(),
        Type::Number => "number".into(),
        Type::Bool => "boolean".into(),
        Type::Enum(all) => format!("one of: {}", all.join(" | ")).into(),
        Type::List(of) => Value::Array(vec![described(of)]),
        Type::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, form)| match form {
                    Type::Optional(inner) => (format!("{name}?"), described(inner)),
                    form => (name.clone(), described(form)),
                })
                .collect::<Map<_, _>>(),
        ),
        other => other.describe().into(),
    }
}

/// Writes the keys `value` left out: a program reads every key of the form.
fn complete(value: &mut Value, form: &Type) {
    match (form, value) {
        (Type::Optional(inner), value) => complete(value, inner),
        (Type::List(of), Value::Array(all)) => all.iter_mut().for_each(|one| complete(one, of)),
        (Type::Object(fields), Value::Object(given)) => {
            for (name, form) in fields {
                complete(given.entry(name).or_insert(Value::Null), form);
            }
        }
        _ => {}
    }
}

/// The form a manifest writes: a kind (`?` at its end: optional), a list of choices, `[one]`, or
/// a table of names.
fn form(value: &Toml) -> Option<Type> {
    Some(match value {
        Toml::String(kind) => {
            let (kind, optional) = match kind.strip_suffix('?') {
                Some(kind) => (kind, true),
                None => (kind.as_str(), false),
            };
            let kind = match kind {
                "string" => Type::Str,
                "integer" => Type::Int,
                "number" => Type::Number,
                "boolean" => Type::Bool,
                _ => return None,
            };
            if optional { kind.optional() } else { kind }
        }
        Toml::Array(all) => match all.as_slice() {
            // An item is never optional: a list holds it or does not.
            [one] => Type::List(Box::new(match form(one)? {
                Type::Optional(inner) => *inner,
                of => of,
            })),
            many if many.len() > 1 => Type::Enum(
                many.iter()
                    .map(|choice| choice.as_str().map(str::to_owned))
                    .collect::<Option<_>>()?,
            ),
            _ => return None,
        },
        Toml::Table(fields) if !fields.is_empty() => Type::Object(
            fields
                .iter()
                .map(|(name, value)| Some((name.clone(), form(value)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

/// The form of an answer: a table of names.
pub(crate) fn answer_form(value: &Toml) -> Option<Type> {
    form(value).filter(|form| matches!(form, Type::Object(_)))
}

fn clock(text: &str) -> Option<(u8, u8)> {
    let (hour, minute) = text.split_once(':')?;
    let two = |part: &str| {
        (part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u8>().ok())
            .flatten()
    };
    let (hour, minute) = (two(hour)?, two(minute)?);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// When a `[triggers.<name>]` runs, or what is wrong with it.
pub(crate) fn when(table: &Table) -> Result<When, &'static str> {
    const SHAPE: &str = "write at = \"07:30\" (each day), with on = \"monday\" for each week, or every = \"6h\" (1h, 2h, 3h, 4h, 6h, 8h or 12h)";
    match (table.get("at"), table.get("on"), table.get("every")) {
        (None, None, Some(every)) => every
            .as_str()
            .and_then(|every| every.strip_suffix('h'))
            .and_then(|hours| hours.parse::<u8>().ok())
            .filter(|hours| EVERY.contains(hours))
            .map(|hours| When::Every { hours })
            .ok_or(SHAPE),
        (Some(at), on, None) => {
            let (hour, minute) = at.as_str().and_then(clock).ok_or(SHAPE)?;
            match on {
                None => Ok(When::Daily { hour, minute }),
                Some(on) => on
                    .as_str()
                    .and_then(|on| DAYS.iter().position(|(day, _)| *day == on))
                    .and_then(|day| u8::try_from(day).ok())
                    .map(|day| When::Weekly { day, hour, minute })
                    .ok_or(SHAPE),
            }
        }
        _ => Err(SHAPE),
    }
}
