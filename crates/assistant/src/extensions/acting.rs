//! What a button sends outside. Nothing leaves before it is written down in the engine, and it
//! leaves once per press; unless the owner said not to ask for this button, he reads all of it
//! first. A stop, a lost reply or a timeout after it left is an unknown outcome: it is said as
//! such and Bosco never sends it again.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use assistant_api::extension::{SendAsk, SendField, SendRequest, SendSecret};
use assistant_core::display::exact;
use assistant_engine::Engine;
use assistant_engine::extensions::{ActionMade, ActionState, NewAction, Start};
use assistant_n1_worker::call::Raise;
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;
use withnav_harness::mcp::DirectOutcome;

use super::call::Outgoing;
use super::handover::Held;
use super::real::tool_words;

/// How long a question waits for its answer.
const PATIENCE: Duration = Duration::from_secs(15 * 60);
/// The questions waiting at once, the oldest dropped first: each holds the files of its press.
const WAITING: usize = 8;

/// One request as it leaves: what the owner agrees to holds for these bytes only.
#[derive(Clone, Debug)]
pub(super) struct Record {
    /// The tool, or `METHOD address`.
    pub target: String,
    /// What a standing word would cover: the tool, or the declared `METHOD address`.
    pub covers: String,
    /// How it was declared when the request was made.
    pub declaration: String,
    /// Everything that leaves, as it travels.
    pub wire: String,
    /// The same, as the owner reads it: a name, a value, and whether that is data.
    pub shown: Vec<(String, Value, bool)>,
    /// The headers that carry a secret, by name and by the secret's name.
    pub secrets: Vec<SendSecret>,
    /// What those headers really held when he was asked.
    sealed: Sealed,
}

/// A digest of the header values of a request, their secrets inside: a secret changed between the
/// question and the answer is another request. Held in memory only, never written nor shown.
#[derive(Clone, Default, PartialEq)]
struct Sealed([u8; 32]);

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("…")
    }
}

impl PartialEq for Record {
    /// Byte for byte: what is written on the wire, not numbers that compare equal.
    fn eq(&self, other: &Self) -> bool {
        (&self.target, &self.covers, &self.declaration, &self.wire)
            == (
                &other.target,
                &other.covers,
                &other.declaration,
                &other.wire,
            )
            && self.sealed == other.sealed
    }
}

impl Record {
    /// The arguments of a tool.
    pub(super) fn tool(name: &str, declaration: &str, args: &Map<String, Value>) -> Self {
        Self {
            target: name.to_owned(),
            covers: name.to_owned(),
            declaration: declaration.to_owned(),
            wire: Value::Object(args.clone()).to_string(),
            shown: args
                .iter()
                .map(|(name, value)| (name.clone(), value.clone(), !value.is_string()))
                .collect(),
            secrets: Vec::new(),
            sealed: Sealed::default(),
        }
    }

    /// A request of the extension's own, with the secrets its headers carry.
    pub(super) fn request(
        request: &Outgoing,
        secrets: Vec<SendSecret>,
        headers: &[(String, String)],
    ) -> Self {
        use sha2::Digest;
        let sent = json!(headers).to_string();
        let wire = json!({
            "method": request.method, "url": request.url,
            "body": request.body, "secrets": secrets,
        });
        Self {
            target: format!("{} {}", request.method, request.url),
            covers: request.covers.clone(),
            declaration: "send".to_owned(),
            wire: wire.to_string(),
            shown: request.shown.clone(),
            secrets,
            sealed: Sealed(sha2::Sha256::digest(sent.as_bytes()).into()),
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
        let request = (self.declaration == "send").then(|| SendRequest {
            covers: exact(&self.covers),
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
            target: exact(&target_words(&self.target)),
            request,
            fields,
            changed,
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
    /// The press answers a question. Only the very content of that question may then leave: an
    /// answer to a question that is gone never leans on a standing word (review of 2026-12-24).
    pub answering: bool,
    /// What the owner read and agreed to send, and whether he asked not to be asked again.
    pub agreed: Option<Record>,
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
        if self.answering && self.agreed.as_ref() != Some(&record) {
            self.asked = Some(record);
            return no("the owner is asked first");
        }
        let action = NewAction {
            extension: self.extension.clone(),
            version: self.version,
            button: self.button.clone(),
            call: self.call.clone(),
            what: self.what.clone(),
            target: record.target.clone(),
            covers: record.covers.clone(),
            declaration: record.declaration.clone(),
            content: record.wire.clone(),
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

/// That a request was received and answered. An address says only what its status says: a 202 is
/// « accepted », not « done ».
pub(super) fn received(made: &ActionMade) -> String {
    let target = target_words(&made.target);
    match made.status {
        Some(status) => format!(
            "{} a reçu la demande et répondu par un succès ({status}).",
            capital(&target)
        ),
        None => format!("C’est fait : {target} a reçu la demande et répondu."),
    }
}

/// « l’adresse … » at the start of a sentence.
pub(super) fn capital(words: &str) -> String {
    words.replacen('l', "L", 1)
}

/// What the owner reads of a request that left and did not end in data kept. Nothing of it says
/// that nothing was done. `kept`: whether the button's changes were kept, `None` when its own
/// record is not there to say it, since it failed or thousands of presses have passed.
pub(super) fn warning(made: &ActionMade, kept: Option<bool>) -> String {
    let target = target_words(&made.target);
    let lost = match kept {
        Some(true) => "",
        Some(false) => " Les données de l’extension n’ont pas été mises à jour.",
        None => " Les données de l’extension n’ont peut-être pas été mises à jour.",
    };
    match made.state {
        ActionState::Unknown => format!(
            "Résultat inconnu : une demande à {target} est partie ou allait partir, et Bosco n’a pas de réponse. Elle a peut-être été faite. Bosco ne la renverra pas : vérifiez là-bas avant d’appuyer de nouveau.{lost}"
        ),
        ActionState::Error => format!(
            "{} a reçu la demande et répondu par une erreur : vérifiez là-bas ce qui a été fait. Bosco ne la renverra pas.{lost}",
            capital(&target)
        ),
        ActionState::Moved => format!(
            "{} a reçu la demande et répondu par une redirection, que Bosco ne suit pas : vérifiez là-bas si elle a été faite. Bosco ne la renverra pas.{lost}",
            capital(&target)
        ),
        ActionState::Done => format!(
            "{} Mais la suite a échoué : les données de l’extension n’ont pas été mises à jour. Ne recommencez pas sans vérifier.",
            received(made)
        ),
    }
}

/// A request that was answered, when the button's own answer is not there to be given again: it
/// failed after it, or thousands of presses have passed since.
pub(super) fn unkept(made: &ActionMade) -> String {
    format!(
        "{} Bosco n’a pas gardé la réponse du bouton, et les données de l’extension n’ont peut-être pas été mises à jour. Ne recommencez pas sans vérifier.",
        received(made)
    )
}

/// A question that waits for the owner, with what its press runs again with.
#[derive(Clone)]
pub(super) struct Question {
    pub id: String,
    pub extension: String,
    pub call: String,
    pub what: String,
    pub version: i64,
    pub now: String,
    pub args: Value,
    pub files: Vec<Held>,
    pub record: Record,
    pub ask: SendAsk,
    pub until: Instant,
}

/// Held in memory: a restart forgets the questions, and the next press asks again.
#[derive(Default)]
pub(super) struct Questions(Mutex<Vec<Question>>);

impl Questions {
    fn all(&self, now: Instant) -> std::sync::MutexGuard<'_, Vec<Question>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|question| question.until > now);
        all
    }

    pub(super) fn put(&self, mut question: Question, now: Instant) {
        question.until = now + PATIENCE;
        let mut all = self.all(now);
        all.retain(|had| (&had.extension, &had.call) != (&question.extension, &question.call));
        if all.len() >= WAITING {
            all.remove(0);
        }
        all.push(question);
    }

    /// The question of this press, left where it is: the page sent its press twice.
    pub(super) fn of(&self, extension: &str, call: &str, now: Instant) -> Option<Question> {
        let all = self.all(now);
        all.iter()
            .find(|q| q.extension == extension && q.call == call)
            .cloned()
    }

    /// Takes the question of this press: an answer serves once.
    pub(super) fn take(&self, extension: &str, call: &str, now: Instant) -> Option<Question> {
        let mut all = self.all(now);
        let at = all
            .iter()
            .position(|q| q.extension == extension && q.call == call)?;
        Some(all.remove(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a request that left and whose button's own record is gone since
    // When the owner asks again what became of it
    // Then Bosco does not claim that the data stayed as it was
    #[test]
    fn a_missing_record_is_no_proof_that_nothing_was_kept() {
        for state in [ActionState::Unknown, ActionState::Error] {
            let made = ActionMade {
                what: String::new(),
                target: "maison__send".to_owned(),
                state,
                status: None,
            };
            let said = |kept| warning(&made, kept);
            assert!(!said(Some(true)).contains("mises à jour"));
            assert!(said(Some(false)).contains("n’ont pas été mises à jour"));
            assert!(said(None).contains("n’ont peut-être pas été mises à jour"));
        }
    }

    // Given a question put to the owner
    // When it is answered in time, a second time, and after its time
    // Then only the first answer finds it
    #[test]
    fn an_agreement_holds_once_and_expires() {
        let record = Record::tool("maison__send", "d", &Map::new());
        let now = Instant::now();
        let question = Question {
            id: "q".to_owned(),
            extension: "notes".to_owned(),
            call: "press:a".to_owned(),
            what: "w".to_owned(),
            version: 1,
            now: "2026-12-24T10:00:00Z".to_owned(),
            args: Value::Null,
            files: Vec::new(),
            ask: record.ask("q".to_owned(), "Notes", "Sonner", false),
            record,
            until: now,
        };
        let questions = Questions::default();
        questions.put(question.clone(), now);
        assert!(questions.of("notes", "press:a", now).is_some());
        assert!(questions.take("notes", "press:a", now).is_some());
        assert!(questions.take("notes", "press:a", now).is_none());
        questions.put(question, now);
        let late = now + PATIENCE;
        assert!(questions.take("notes", "press:a", late).is_none());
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
