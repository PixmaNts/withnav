//! What a button sends outside. Nothing leaves before it is written down in the engine, and it
//! leaves once per press; unless the owner said not to ask for this button, he reads all of it
//! first. A stop, a lost reply or a timeout after it left is an unknown outcome: it is said as
//! such and Bosco never sends it again.

use assistant_api::extension::{SendAsk, SendField, SendRequest, SendSecret};
use assistant_core::display::exact;
use assistant_engine::Engine;
use assistant_engine::extensions::{ActionMade, ActionState, NewAction, Start};
use assistant_n1_worker::call::Raise;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;
use withnav_harness::mcp::DirectOutcome;

use super::call::Outgoing;
use super::real::tool_words;

/// What leaves, byte for byte: the owner agrees to this and nothing else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Leaving {
    /// The tool, or `METHOD address`.
    pub target: String,
    /// What a standing word would cover: the tool, or the declared `METHOD address`.
    pub covers: String,
    /// How it was declared when the request was made.
    pub declaration: String,
    /// Everything that leaves, as it travels.
    pub wire: String,
}

/// One request about to leave, with how the owner reads it.
#[derive(Clone, Debug)]
pub(super) struct Record {
    pub leaving: Leaving,
    /// The wire, as the owner reads it: a name, a value, and whether that is data.
    pub shown: Vec<(String, Value, bool)>,
    /// The headers that carry a secret, by name and by the secret's name.
    pub secrets: Vec<SendSecret>,
}

impl Record {
    /// The arguments of a tool.
    pub(super) fn tool(name: &str, declaration: &str, args: &Map<String, Value>) -> Self {
        Self {
            leaving: Leaving {
                target: name.to_owned(),
                covers: name.to_owned(),
                declaration: declaration.to_owned(),
                wire: Value::Object(args.clone()).to_string(),
            },
            shown: args
                .iter()
                .map(|(name, value)| (name.clone(), value.clone(), !value.is_string()))
                .collect(),
            secrets: Vec::new(),
        }
    }

    /// A request of the extension's own, with the secrets its headers carry.
    pub(super) fn request(request: &Outgoing, secrets: Vec<SendSecret>) -> Self {
        let wire = json!({
            "method": request.method, "url": request.url,
            "body": request.body, "secrets": secrets,
        });
        Self {
            leaving: Leaving {
                target: format!("{} {}", request.method, request.url),
                covers: request.covers.clone(),
                declaration: "send".to_owned(),
                wire: wire.to_string(),
            },
            shown: request.shown.clone(),
            secrets,
        }
    }
}

/// « l’adresse POST https://… », or a tool in its own words.
pub(crate) fn target_words(target: &str) -> String {
    match target.split_once(' ') {
        Some((_, url)) if url.starts_with("http") => format!("l’adresse {target}"),
        _ => tool_words(target),
    }
}

impl Record {
    /// The question, with everything that leaves.
    pub(super) fn ask(&self, id: String, title: &str, button: &str, changed: bool) -> SendAsk {
        let fields = self
            .shown
            .iter()
            .map(|(name, value, data)| {
                let value = match value {
                    Value::String(text) if !data => exact(text),
                    // Its texts and names are written the same way; the layout is Bosco's.
                    other => format!("{:#}", exactly(other.clone())),
                };
                SendField {
                    name: exact(name),
                    value,
                    data: *data,
                }
            })
            .collect();
        let request = (self.leaving.declaration == "send").then(|| SendRequest {
            covers: exact(&self.leaving.covers),
            secrets: self
                .secrets
                .iter()
                .map(|carried| SendSecret {
                    header: exact(&carried.header),
                    secret: exact(&carried.secret),
                    before: exact(carried.before.trim()),
                    after: exact(carried.after.trim()),
                })
                .collect(),
        });
        SendAsk {
            id,
            extension: exact(title),
            button: exact(button),
            target: exact(&target_words(&self.leaving.target)),
            request,
            fields,
            changed,
            lost: false,
        }
    }
}

/// `value` with each of its texts and names as [`exact`] writes it.
fn exactly(value: Value) -> Value {
    match value {
        Value::String(text) => exact(&text).into(),
        Value::Array(items) => items.into_iter().map(exactly).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (exact(&name), exactly(value)))
                .collect(),
        ),
        other => other,
    }
}

/// The press under way, for the requests of its program.
pub(super) struct Act {
    pub engine: Engine,
    pub extension: String,
    pub version: i64,
    pub button: String,
    /// The extension's title and the button's label, for the list of what was allowed.
    pub named: (String, String),
    /// The name of the press, and the digest of what was pressed.
    pub call: String,
    pub what: String,
    /// The press answers a question: what the owner read and agreed to. Only that very content may
    /// then leave, never under a standing word (review of 2026-12-24).
    pub agreed: Option<Leaving>,
    /// He asked not to be asked again.
    pub never: bool,
    /// What he is asked about: the program stops there and keeps nothing.
    pub asked: Option<Record>,
    /// The request that left, as it was written down.
    pub sent: Option<NewAction>,
}

impl Act {
    /// Lets one request leave, once it is written down. An error is what the program sees raised.
    pub(super) fn leave(
        &mut self,
        runtime: &Handle,
        record: Record,
    ) -> Result<(), (Raise, String)> {
        let no = |why: &str| Err((Raise::Permission, format!("nothing was sent: {why}")));
        if self.sent.is_some() {
            return no("one press sends one request outside");
        }
        if self
            .agreed
            .as_ref()
            .is_some_and(|agreed| *agreed != record.leaving)
        {
            self.asked = Some(record);
            return no("the owner is asked first");
        }
        let action = NewAction {
            extension: self.extension.clone(),
            version: self.version,
            button: self.button.clone(),
            call: self.call.clone(),
            what: self.what.clone(),
            target: record.leaving.target.clone(),
            covers: record.leaving.covers.clone(),
            declaration: record.leaving.declaration.clone(),
            content: record.leaving.wire.clone(),
            agreed: self.agreed.is_some(),
            never: self.never.then(|| self.named.clone()),
        };
        match runtime.block_on(self.engine.start_extension_action(action.clone())) {
            Ok(Start::Send) => {
                self.sent = Some(action);
                Ok(())
            }
            Ok(Start::Ask) => {
                self.asked = Some(record);
                no("the owner is asked first")
            }
            Ok(Start::Already) => no("this press already sent a request"),
            Err(error) => {
                tracing::error!(%error, "the request of an extension could not be written down");
                Err((
                    Raise::Os,
                    "nothing was sent: Bosco could not write the request down".to_owned(),
                ))
            }
        }
    }

    /// Records what came of the request that left; `None` when it never did.
    pub(super) fn came(&self, runtime: &Handle, state: Option<ActionState>, status: Option<u16>) {
        let Some(action) = self.sent.clone() else {
            return;
        };
        let done = self.engine.end_extension_action(action, state, status);
        // Left as it was written, it reads as unknown, which sends nothing again.
        if let Err(error) = runtime.block_on(done) {
            tracing::error!(%error, "the outcome of an extension's request was not recorded");
        }
    }
}

/// What a tool's answer says of the request.
pub(super) fn of_tool(answer: &DirectOutcome) -> Option<ActionState> {
    match answer {
        DirectOutcome::NotSent => None,
        DirectOutcome::Unknown(_) => Some(ActionState::Unknown),
        DirectOutcome::Rejected(_) | DirectOutcome::Answered { is_error: true, .. } => {
            Some(ActionState::Error)
        }
        DirectOutcome::Answered { .. } => Some(ActionState::Done),
    }
}

/// « l’adresse … » at the start of a sentence.
fn capital(words: &str) -> String {
    words.replacen('l', "L", 1)
}

/// What came of a request that left: received, refused, or unknown. An address says only what its
/// status says: a 202 is « accepted », not « done ».
pub(super) fn outcome(made: &ActionMade) -> String {
    let target = target_words(&made.target);
    let unknown = |why: String| {
        format!(
            "Résultat inconnu : {why}. Bosco ne la renverra pas : vérifiez là-bas avant d’appuyer de nouveau."
        )
    };
    match made.state {
        ActionState::Done => {
            let status = made
                .status
                .map_or_else(String::new, |status| format!(" par un succès ({status})"));
            format!("{} a reçu la demande et répondu{status}.", capital(&target))
        }
        ActionState::Error => format!(
            "{} a reçu la demande et répondu par une erreur : vérifiez là-bas ce qui a été fait. Bosco ne la renverra pas.",
            capital(&target)
        ),
        ActionState::Unknown => unknown(format!(
            "une demande à {target} est partie ou allait partir, et Bosco n’a pas de réponse ; elle a peut-être été faite"
        )),
        ActionState::Moved => unknown(format!(
            "{target} a répondu par une redirection et Bosco ne la suit pas"
        )),
    }
}

/// [`outcome`], and when the button's data did not follow, that too. Nothing of it says that
/// nothing was done.
pub(super) fn warning(made: &ActionMade, kept: bool) -> String {
    let said = outcome(made);
    if kept {
        return said;
    }
    format!(
        "{said} Les données de l’extension n’ont peut-être pas été mises à jour : ne recommencez pas sans vérifier."
    )
}

/// Bosco's own sentence beside the answer of a button whose request was received.
pub(super) fn note(made: &ActionMade) -> String {
    if made.state == ActionState::Moved {
        return format!("Bosco : {}", outcome(made));
    }
    let status = made
        .status
        .map_or_else(String::new, |status| format!(" par un succès ({status})"));
    format!(
        "Bosco : la demande a été reçue par {}, qui a répondu{status}.",
        target_words(&made.target)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a request that left and whose button's data did not follow
    // When Bosco says what came of it
    // Then it does not claim that the data is up to date, nor that nothing was done
    #[test]
    fn data_that_did_not_follow_is_said() {
        for state in [ActionState::Done, ActionState::Unknown, ActionState::Error] {
            let made = ActionMade {
                what: String::new(),
                target: "maison__send".to_owned(),
                state,
                status: None,
            };
            assert!(!warning(&made, true).contains("mises à jour"));
            assert!(warning(&made, false).contains("n’ont peut-être pas été mises à jour"));
        }
    }

    // Given content that hides characters, reorders them, or is no text
    // When the question is written
    // Then every such character is shown by its code, and data is shown whole as data
    #[test]
    fn the_question_shows_all_that_leaves() {
        let long = "x".repeat(100_000);
        let args = serde_json::from_value(serde_json::json!({
            "text": format!("a\u{202e}b\u{200b}c\u{200d}d\u{e0041}e\nf{long}"),
            "list": ["g\u{2066}h"],
            " two  spaces\u{a0}": "",
        }))
        .unwrap();
        let record = Record::tool("maison__send", "", &args);
        let ask = record.ask("q".to_owned(), "No\u{202e}tes", "Sonner", false);
        assert_eq!(ask.extension, "No⟨U+202E⟩tes");
        let text = &ask.fields.iter().find(|f| f.name == "text").unwrap().value;
        assert_eq!(
            *text,
            format!("a⟨U+202E⟩b⟨U+200B⟩c⟨U+200D⟩d⟨U+E0041⟩e\nf{long}")
        );
        let named = "⟨U+0020⟩two⟨U+0020⟩⟨U+0020⟩spaces⟨U+00A0⟩";
        assert!(ask.fields.iter().any(|f| f.name == named), "{ask:?}");
        let list = ask.fields.iter().find(|f| f.name == "list").unwrap();
        assert!(list.data && list.value.contains("g⟨U+2066⟩h"), "{list:?}");
    }
}
