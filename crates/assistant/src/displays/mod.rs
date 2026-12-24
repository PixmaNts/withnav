//! Drawn answers, and what the owner keeps of them.
//!
//! A persona draws with [`tool`]; the answer is the call's own result in the conversation, so it is
//! drawn live, after a reload and after a restart, with nothing stored beside it. The owner alone
//! keeps one, in one of three ways: a dated copy, the same figures read again without a model, or
//! his question asked again. Only what can be read without him is read again ([`reads`]), and what
//! a kept display shows is replaced whole or not at all ([`refresh`]).

pub(crate) mod reads;
pub(crate) mod refresh;
pub mod tool;

use std::collections::BTreeMap;
use std::sync::Arc;

use assistant_api::display::Answer;
use assistant_api::web::{
    AnswerRef, Diagnostic, KeepOffer, KeepRequest, KeepWay, KeptDisplay, OfferedRead, RhythmRequest,
};
use assistant_core::display::{self, Read, tool_name};
use assistant_engine::{EngineError, KeepDisplay, Rhythm};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use withnav_client_api::event::EventEnvelope;
use withnav_harness::session::Service;

use crate::persona_host::HostCore;
use crate::personas::Persona;

/// A call that answered, as its conversation tells it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Done {
    pub id: String,
    pub tool: String,
    pub args: Value,
    pub output: String,
    pub metadata: Value,
}

/// The calls made since the owner's last words, and those words.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Turn {
    pub question: String,
    pub done: Vec<Done>,
}

impl Turn {
    /// The turn the events end in, or up to and including the one that answered call `until`.
    pub(crate) fn of(events: &[EventEnvelope], until: Option<&str>) -> Self {
        let mut turn = Self::default();
        let mut asked: BTreeMap<&str, (&str, &Value)> = BTreeMap::new();
        for event in events {
            let payload = &event.payload;
            match event.kind.as_str() {
                // An answer to a question of the persona goes on with the same request.
                "message.received"
                    if payload["answer"].is_null()
                        && payload["source"]
                            .as_str()
                            .is_some_and(withnav_client_api::command::is_captain_source) =>
                {
                    turn = Self {
                        question: payload["content"].as_str().unwrap_or_default().to_owned(),
                        done: vec![],
                    };
                }
                "tool.pre_call" => {
                    if let (Some(id), Some(name)) =
                        (payload["tool_call_id"].as_str(), payload["name"].as_str())
                    {
                        asked.insert(id, (name, &payload["args"]));
                    }
                }
                "tool.post_call" if payload["status"] == "ok" => {
                    let id = payload["tool_call_id"].as_str().unwrap_or_default();
                    let Some((tool, args)) = asked.get(id) else {
                        continue;
                    };
                    turn.done.push(Done {
                        id: id.to_owned(),
                        tool: (*tool).to_owned(),
                        args: (*args).clone(),
                        output: payload["output"].as_str().unwrap_or_default().to_owned(),
                        metadata: payload["metadata"].clone(),
                    });
                    if until == Some(id) {
                        break;
                    }
                }
                _ => {}
            }
        }
        turn
    }

    /// What was read, named as a display names it: every call but the ones that only serve the
    /// conversation. `seals`: [`reads::seals`] of the outside tools among them.
    pub(crate) fn reads(&self, seals: &BTreeMap<String, String>) -> Vec<Answered> {
        let done: Vec<&Done> = self
            .done
            .iter()
            .filter(|done| !reads::HOUSEKEEPING.contains(&done.tool.as_str()))
            .collect();
        let several = |tool: &str| done.iter().filter(|done| done.tool == tool).count() > 1;
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        done.iter()
            .map(|done| {
                let rank = seen.entry(&done.tool).or_default();
                *rank += 1;
                let name = if several(&done.tool) {
                    format!("{}#{rank}", done.tool)
                } else {
                    done.tool.clone()
                };
                Answered {
                    call: ReadCall {
                        name,
                        tool: done.tool.clone(),
                        args: done.args.clone(),
                        seal: seals.get(&done.tool).cloned(),
                    },
                    data: data_of(&done.output, done.metadata.get("mcp_structured")),
                    output: done.output.clone(),
                }
            })
            .collect()
    }
}

/// A read as it is stored to be made again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReadCall {
    pub name: String,
    pub tool: String,
    pub args: Value,
    /// For an outside tool its server declares read-only: the fingerprint of that server and of
    /// the declaration, as they were when the answer was drawn. None for any other tool.
    #[serde(default)]
    pub seal: Option<String>,
}

/// A read and its answer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Answered {
    pub call: ReadCall,
    /// What the answer holds, when it is data.
    pub data: Option<Value>,
    pub output: String,
}

/// The data of an answer: the one its text is, as the model read it, else what the server gave
/// beside a text for people.
pub(crate) fn data_of(output: &str, structured: Option<&Value>) -> Option<Value> {
    serde_json::from_str::<Value>(output)
        .ok()
        .filter(|value| value.is_object() || value.is_array())
        .or_else(|| structured.filter(|value| !value.is_null()).cloned())
}

/// What makes a new display of a kept one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Recipe {
    pub question: String,
    /// The display as the model wrote it, its blocks still naming their reads.
    pub layout: Value,
    pub reads: Vec<ReadCall>,
}

/// Reads `authored` with the answers of its turn, or every problem found in it.
pub(crate) fn read(
    authored: &Value,
    answered: &[Answered],
) -> Result<display::Filled, Vec<Diagnostic>> {
    let reads: Vec<Read> = answered
        .iter()
        .map(|read| Read {
            name: &read.call.name,
            held: reads::held(read),
        })
        .collect();
    display::fill(authored, &reads)
}

/// The conversation could not be read: nothing is known of what it holds.
#[derive(Debug)]
pub(crate) struct Unread;

/// The answer `source` names, with the request that led to it and what was read for it: `None`
/// when there is no such drawn answer now.
async fn turn_of(
    core: &HostCore,
    source: &AnswerRef,
) -> Result<Option<(Persona, Turn, Vec<Answered>, Answer)>, Unread> {
    let Some(persona) = core.live.current().persona(&source.persona).cloned() else {
        return Ok(None);
    };
    let Some(service) = core.service(&persona) else {
        return Ok(None);
    };
    let events = events(&service, &source.conversation).await?;
    Ok(drawn_answer(persona, &events, source))
}

fn drawn_answer(
    persona: Persona,
    events: &[EventEnvelope],
    source: &AnswerRef,
) -> Option<(Persona, Turn, Vec<Answered>, Answer)> {
    let turn = Turn::of(events, Some(&source.call));
    let call = turn
        .done
        .last()
        .filter(|call| call.id == source.call && call.tool == tool::DISPLAY)?;
    let answer = serde_json::from_value(call.metadata["display"].clone()).ok()?;
    let seals = serde_json::from_value(call.metadata["seals"].clone()).unwrap_or_default();
    let answered = turn.reads(&seals);
    Some((persona, turn, answered, answer))
}

/// What `conversation` holds; nothing for a name no conversation can have.
pub(crate) async fn events(
    service: &Service,
    conversation: &str,
) -> Result<Vec<EventEnvelope>, Unread> {
    let Ok(id) = conversation.parse() else {
        return Ok(Vec::new());
    };
    match service
        .history()
        .replay(id, None, i64::MAX.unsigned_abs())
        .await
    {
        Ok(events) => Ok(events),
        Err(error) => {
            tracing::warn!(%error, "a conversation could not be read for its display");
            Err(Unread)
        }
    }
}

/// How the answer `source` can be kept; `None` when there is none.
pub(crate) async fn offer(
    core: &Arc<HostCore>,
    source: &AnswerRef,
) -> Result<Option<(KeepOffer, Answer, Recipe)>, Unread> {
    let Some((persona, turn, answered, answer)) = turn_of(core, source).await? else {
        return Ok(None);
    };
    let Some(layout) = turn.done.last().map(|call| call.args.clone()) else {
        return Ok(None);
    };
    let kept = display::values_only(&layout);
    let mut refusals = BTreeMap::new();
    for read in &answered {
        if let Err(why) = reads::again(core, &persona, &read.call).await {
            refusals.insert(read.call.name.as_str(), why);
        }
    }
    let way = |name: String, reads: Vec<&ReadCall>, closed: Option<String>| {
        let why = closed.or_else(|| {
            let mut refused = reads.iter().map(|read| refusals.get(read.name.as_str()));
            refused.find_map(|why| why.cloned())
        });
        KeepWay {
            possible: why.is_none(),
            name,
            reads: match why {
                None => reads.into_iter().map(offered).collect(),
                Some(_) => vec![],
            },
            why,
        }
    };
    let calls = || answered.iter().map(|read| &read.call);
    let named = named_reads(&layout);
    let neutral = kept.as_ref().map(|(layout, _)| &layout["title"]);
    let neutral = neutral.and_then(Value::as_str).unwrap_or_default();
    let recomputed = way(
        neutral.to_owned(),
        calls().filter(|call| named.contains(&call.name)).collect(),
        kept.is_none().then(|| {
            "Bosco n’a pris lui-même aucun chiffre de cette réponse : tout vient du modèle.".into()
        }),
    );
    let question = turn.question.trim();
    let closed = if answered.is_empty() {
        Some("Rien n’a été lu pour répondre : le modèle n’aurait rien de nouveau à dire.".into())
    } else {
        reads::may_draw(core, &persona, &layout).await.err()
    };
    let asked = way(title_of(question), calls().collect(), closed);
    // Nothing the model wrote would be lost: its figures alone are the answer. Else its words
    // matter, and only the model can write new ones.
    let whole = answer.reads.iter().all(Option::is_some);
    let best = match (recomputed.possible, asked.possible) {
        (true, _) if whole => "recomputed",
        (_, true) => "asked",
        _ => "as_is",
    };
    let (preview, gone) = match kept {
        Some((layout, gone)) if recomputed.possible => (
            read(&layout, &answered)
                .ok()
                .map(|filled| values(filled, answer.at.clone())),
            gone,
        ),
        _ => (None, vec![]),
    };
    let recipe = Recipe {
        question: turn.question.clone(),
        layout,
        reads: calls().cloned().collect(),
    };
    let offer = KeepOffer {
        name: answer.display.title.clone(),
        question: question.to_owned(),
        best: best.to_owned(),
        recomputed,
        asked,
        model_calls: refresh::STEPS,
        gone,
        preview,
    };
    Ok(Some((offer, answer, recipe)))
}

/// The owner's question as a name: its first line, at most as long as a name.
fn title_of(question: &str) -> String {
    let line = question.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= display::limits::TITLE {
        return line.to_owned();
    }
    let kept: String = line.chars().take(display::limits::TITLE - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The answer of figures alone, read at `at`: no one composed it, and the owner's name for it
/// stands above.
pub(crate) fn values(filled: display::Filled, at: String) -> Answer {
    let mut display = filled.display;
    display.title.clear();
    display.summary.clear();
    Answer {
        display,
        reads: filled.reads,
        author: String::new(),
        model: String::new(),
        at,
    }
}

/// The reads the blocks of `layout` name.
pub(crate) fn named_reads(layout: &Value) -> Vec<String> {
    let blocks = layout["blocks"].as_array().into_iter().flatten();
    blocks
        .filter_map(|block| block["from"]["read"].as_str().map(str::to_owned))
        .collect()
}

fn offered(call: &ReadCall) -> OfferedRead {
    let words = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let arguments: Vec<String> = call
        .args
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| format!("{name} : {}", words(value)))
        .collect();
    let arguments = arguments.join(" · ");
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    // « 2026-10 », alone or in a longer date.
    let dated = arguments
        .split(|c: char| !c.is_ascii_digit() && c != '-')
        .any(|word| {
            word.split_once('-').is_some_and(|(year, rest)| {
                year.len() == 4 && digits(year) && rest.get(..2).is_some_and(digits)
            })
        });
    OfferedRead {
        tool: call.tool.clone(),
        arguments,
        dated,
    }
}

/// What a request to keep an answer came to.
pub(crate) enum Kept {
    Yes(Box<KeptDisplay>),
    /// No such drawn answer now.
    Missing,
    /// Its conversation could not be read: to try again.
    Unread,
}

/// Keeps an answer as the owner asked.
///
/// # Errors
/// [`EngineError::Invalid`] naming each refused field, the way he chose among them when this
/// answer cannot be kept that way.
pub(crate) async fn keep(core: &Arc<HostCore>, request: KeepRequest) -> Result<Kept, EngineError> {
    let (offer, mut answer, mut recipe) = match offer(core, &request.source).await {
        Ok(Some(found)) => found,
        Ok(None) => return Ok(Kept::Missing),
        Err(Unread) => return Ok(Kept::Unread),
    };
    let refused = |path: &str, message: String| {
        EngineError::Invalid(vec![Diagnostic {
            code: "invalid_display".into(),
            path: path.into(),
            step_id: None,
            message,
        }])
    };
    let way = match request.mode.as_str() {
        "recomputed" => Some(&offer.recomputed),
        "asked" => Some(&offer.asked),
        _ => None,
    };
    if let Some(KeepWay {
        possible: false,
        why,
        ..
    }) = way
    {
        return Err(refused("mode", why.clone().unwrap_or_default()));
    }
    if let Some(question) = &request.question {
        recipe.question.clone_from(question);
    }
    let recipe = match request.mode.as_str() {
        "recomputed" => {
            answer = offer.preview.ok_or_else(|| {
                refused("mode", "this answer holds no figure to read again".into())
            })?;
            let named = named_reads(&recipe.layout);
            recipe.reads.retain(|read| named.contains(&read.name));
            Some(recipe)
        }
        "asked" => Some(recipe),
        _ => None,
    };
    let rhythm = request
        .rhythm
        .as_ref()
        .map(|rhythm| {
            rhythm_of(rhythm).ok_or_else(|| {
                refused(
                    "rhythm",
                    "every hour, every day at HH:MM, or every week on a day at HH:MM".into(),
                )
            })
        })
        .transpose()?;
    let kept = core
        .engine
        .keep_display(KeepDisplay {
            name: request.name,
            place: request.place,
            mode: request.mode,
            answer,
            question: recipe
                .as_ref()
                .map(|recipe| recipe.question.clone())
                .unwrap_or_default(),
            recipe: recipe.map(|recipe| serde_json::to_value(recipe).unwrap_or_default()),
            source: request.source,
            rhythm,
        })
        .await?;
    Ok(Kept::Yes(Box::new(kept)))
}

/// The days as a request names them, from Sunday as a cron expression counts them.
pub(crate) const DAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

pub(crate) fn rhythm_of(asked: &RhythmRequest) -> Option<Rhythm> {
    let time = || {
        let minutes = crate::telegram::hh_mm_minutes(asked.at.as_deref()?)?;
        Some((
            u8::try_from(minutes / 60).ok()?,
            u8::try_from(minutes % 60).ok()?,
        ))
    };
    match (asked.every.as_str(), &asked.day) {
        ("hour", None) if asked.at.is_none() => Some(Rhythm::Hourly),
        ("day", None) => time().map(|(hour, minute)| Rhythm::Daily { hour, minute }),
        ("week", Some(day)) => {
            let day = u8::try_from(DAYS.iter().position(|name| name == day)?).ok()?;
            time().map(|(hour, minute)| Rhythm::Weekly { day, hour, minute })
        }
        _ => None,
    }
}

/// What a read is called in a sentence for the owner: « y (x) ».
pub(crate) fn named(tool: &str) -> String {
    format!("« {} »", tool_name(tool))
}

#[cfg(test)]
mod tests;
