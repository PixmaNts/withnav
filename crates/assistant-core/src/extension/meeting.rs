//! A rendez-vous: a function that collects at an hour, at most one model step answering in a
//! closed form, and a function that publishes. All of it is in the manifest, so the owner approves
//! the instruction and the form with the code.

use serde_json::{Map, Value};
use toml::{Table, Value as Toml};

/// The rendez-vous one extension may declare.
pub const MAX_MEETINGS: usize = 4;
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
pub struct Meeting {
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
/// The messages one extension may send him in an hour, so that one cannot use up the hour of the
/// others.
pub const MESSAGES_AN_HOUR: usize = 2;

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
    pub answer: Form,
    /// The persona whose model answers.
    pub persona: String,
}

/// The closed form of an answer: nothing but what it names.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    Text,
    Integer,
    Number,
    Flag,
    Choice(Vec<String>),
    List(Box<Form>),
    Object(Vec<(String, Form, bool)>),
}

/// The most items of a list and characters of a text an answer may hold.
const ITEMS: usize = 50;
const TEXT: usize = 2_000;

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

    pub fn runs_a_day(&self) -> u32 {
        match *self {
            Self::Every { hours } => 24 / u32::from(hours.max(1)),
            _ => 1,
        }
    }
}

impl Meeting {
    /// The most requests to a model in one day: each run of the clock and two the owner asks for,
    /// each with its one retry.
    pub fn calls_a_day(&self) -> u32 {
        self.model
            .as_ref()
            .map_or(0, |_| 2 * (self.when.runs_a_day() + 2))
    }
}

impl Form {
    fn read(value: &Toml) -> Option<(Self, bool)> {
        Some(match value {
            Toml::String(kind) => {
                let (kind, optional) = kind
                    .strip_suffix('?')
                    .map_or((kind.as_str(), false), |kind| (kind, true));
                let form = match kind {
                    "string" => Self::Text,
                    "integer" => Self::Integer,
                    "number" => Self::Number,
                    "boolean" => Self::Flag,
                    _ => return None,
                };
                (form, optional)
            }
            Toml::Array(all) => match all.as_slice() {
                [one] => (Self::List(Box::new(Self::read(one)?.0)), false),
                many if many.len() > 1 => {
                    let choices = many
                        .iter()
                        .map(|choice| choice.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()?;
                    (Self::Choice(choices), false)
                }
                _ => return None,
            },
            Toml::Table(fields) if !fields.is_empty() => {
                let mut out = Vec::new();
                for (name, value) in fields {
                    let (form, optional) = Self::read(value)?;
                    out.push((name.clone(), form, optional));
                }
                (Self::Object(out), false)
            }
            _ => return None,
        })
    }

    pub(super) fn object(value: &Toml) -> Option<Self> {
        match Self::read(value)? {
            (form @ Self::Object(_), _) => Some(form),
            _ => None,
        }
    }

    /// The form as the model is shown it.
    pub fn described(&self) -> Value {
        match self {
            Self::Text => "string".into(),
            Self::Integer => "integer".into(),
            Self::Number => "number".into(),
            Self::Flag => "boolean".into(),
            Self::Choice(all) => format!("one of: {}", all.join(" | ")).into(),
            Self::List(of) => Value::Array(vec![of.described()]),
            Self::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(name, form, optional)| {
                        let key = if *optional {
                            format!("{name}?")
                        } else {
                            name.clone()
                        };
                        (key, form.described())
                    })
                    .collect::<Map<_, _>>(),
            ),
        }
    }

    /// `value` as the form has it, every optional key present; the first thing wrong otherwise.
    pub fn check(&self, at: &str, value: &Value) -> Result<Value, String> {
        let wrong = |what: &str| Err(format!("{at}: {what}"));
        match (self, value) {
            (Self::Text, Value::String(text)) if text.chars().count() <= TEXT => Ok(value.clone()),
            (Self::Text, _) => wrong("a text of at most 2000 characters was expected"),
            (Self::Integer, Value::Number(n)) if n.is_i64() => Ok(value.clone()),
            (Self::Integer, _) => wrong("a whole number was expected"),
            (Self::Number, Value::Number(_)) => Ok(value.clone()),
            (Self::Number, _) => wrong("a number was expected"),
            (Self::Flag, Value::Bool(_)) => Ok(value.clone()),
            (Self::Flag, _) => wrong("true or false was expected"),
            (Self::Choice(all), Value::String(said)) if all.contains(said) => Ok(value.clone()),
            (Self::Choice(_), _) => wrong("one of the choices was expected"),
            (Self::List(of), Value::Array(items)) if items.len() <= ITEMS => items
                .iter()
                .enumerate()
                .map(|(i, item)| of.check(&format!("{at}[{i}]"), item))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            (Self::List(_), _) => wrong("a list of at most 50 items was expected"),
            (Self::Object(fields), Value::Object(given)) => {
                if let Some(other) = given
                    .keys()
                    .find(|key| !fields.iter().any(|(name, _, _)| name == *key))
                {
                    return wrong(&format!("the key \"{other}\" is not in the form"));
                }
                let mut out = Map::new();
                for (name, form, optional) in fields {
                    let value = match given.get(name) {
                        None | Some(Value::Null) if *optional => Value::Null,
                        None => return wrong(&format!("the key \"{name}\" is missing")),
                        Some(value) => form.check(&format!("{at}.{name}"), value)?,
                    };
                    out.insert(name.clone(), value);
                }
                Ok(Value::Object(out))
            }
            (Self::Object(_), _) => wrong("an object was expected"),
        }
    }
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

/// When a `[meetings.<name>]` runs, or what is wrong with it.
pub(super) fn when(table: &Table) -> Result<When, &'static str> {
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
