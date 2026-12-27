//! One press of a button, from the page or a conversation: what it was already known to have done,
//! the owner's answer to what it asked, then the call.

use std::sync::Arc;

use assistant_api::extension::SendAsk;
use assistant_core::extension::{Manifest, arguments};
use assistant_engine::extensions::{ActionMade, ActionState};
use serde_json::{Map, Value, json};

use super::acting::{self, Act, Question};
use super::call::Writes;
use super::data::Data;
use super::given::From;
use super::{Extensions, check, token};

/// What a tool of an extension answered.
#[derive(Debug, PartialEq)]
pub enum Pressed {
    Said(String),
    Shown(Box<assistant_api::display::Display>),
    /// Nothing left and nothing was kept: what would leave, for the owner to decide.
    Ask(Box<SendAsk>),
    /// Something left, and Bosco's own words are the only true ones.
    Warned(String),
    /// Something left and was answered: Bosco's sentence, and apart from it the extension's answer.
    Sent {
        note: String,
        answer: Box<Pressed>,
    },
}

/// The owner's answer to the question of a press.
#[derive(Clone, Debug)]
pub struct Agree {
    /// The question he answers.
    pub question: String,
    pub send: bool,
    /// Do not ask again for this button.
    pub never: bool,
}

impl Extensions {
    /// What a button does. `call` names this press: the same one sent twice, after a reply that
    /// was lost, is done once. `shown` is the version of the page it was pressed on.
    pub async fn press(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        call: &str,
        shown: i64,
    ) -> Result<Pressed, String> {
        self.pressed(id, name, with, call, shown, From::Page, None)
            .await
    }

    /// [`Extensions::press`] with the owner's answer to the question it asked.
    pub async fn answer(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        call: &str,
        shown: i64,
        agree: Agree,
    ) -> Result<Pressed, String> {
        self.pressed(id, name, with, call, shown, From::Page, Some(agree))
            .await
    }

    #[expect(clippy::too_many_arguments, reason = "one press as it was made")]
    pub(super) async fn pressed(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        call: &str,
        shown: i64,
        from: From,
        agree: Option<Agree>,
    ) -> Result<Pressed, String> {
        // In the order an approval takes them: the other way round, each would wait for the other.
        let locks = self.locks(id);
        let write = locks.write.lock_owned().await;
        let file = locks.file.read_owned().await;
        let held = Arc::new((write, file));
        async {
            let version = match self.serving(id) {
                Ok(version) => version,
                // Removed or suspended since: what this press sent is still said.
                Err(why) => {
                    let made = self.made(id, &format!("press:{call}"))?.ok_or(why)?;
                    return Ok(Pressed::Warned(match made.state {
                        ActionState::Done => acting::received(&made),
                        _ => acting::warning(&made, Some(true)),
                    }));
                }
            };
            // What was asked, as it was sent: a file by its reference, which serves once.
            let asked = json!([shown, with]);
            let writes = Writes::new(format!("press:{call}"), name, &asked);
            // What already left is looked at first: whatever changed since, it is not sent again.
            let made = self.made(id, &writes.id)?;
            if made.as_ref().is_some_and(|made| made.what != writes.what) {
                return Err(format!(
                    "the call {} was already made with something else",
                    writes.id
                ));
            }
            if let Some(made) = &made
                && !was_answered(made.state)
            {
                let kept = Data::existing(&self.data(id))?
                    .earlier(&writes)?
                    .map(|_| true);
                return Ok(Pressed::Warned(acting::warning(made, kept)));
            }
            if let Some(value) = Data::existing(&self.data(id))?.earlier(&writes)? {
                return told(self, value, &version.manifest, made.as_ref());
            }
            if let Some(made) = made {
                return Ok(Pressed::Warned(match made.state {
                    ActionState::Done => acting::unkept(&made),
                    _ => acting::warning(&made, None),
                }));
            }
            let at = std::time::Instant::now();
            let waiting = self
                .questions
                .of(id, &writes.id, at)
                .filter(|q| q.what == writes.what && q.version == version.version);
            if agree.as_ref().is_some_and(|agree| !agree.send) {
                self.questions.take(id, &writes.id, at);
                return Ok(Pressed::Said(String::new()));
            }
            if shown != version.version {
                return Err(
                    "La page a changé : regardez-la de nouveau, puis recommencez.".to_owned(),
                );
            }
            // The page sent its press twice: the same question, not another run.
            if agree.is_none()
                && let Some(question) = &waiting
            {
                return Ok(Pressed::Ask(Box::new(question.ask.clone())));
            }
            let tool = version
                .manifest
                .tool(name)
                .ok_or_else(|| format!("elle n’a pas d’action « {name} »"))?;
            let waiting = waiting.and_then(|_| self.questions.take(id, &writes.id, at));
            let answered = waiting
                .as_ref()
                .zip(agree.as_ref())
                .filter(|(question, agree)| question.id == agree.question);
            let agreed = answered.map(|(question, _)| question.record.clone());
            let never = answered.is_some_and(|(_, agree)| agree.never);
            // The second run has what the first had: its files, which serve once, and its time.
            let (args, files, now) = match waiting {
                Some(question) => (question.args, question.files, question.now),
                None => {
                    let takes = !version.manifest.reach.files.is_empty();
                    let (with, files, tokens) = self.given_files(&tool.input, with, from, takes)?;
                    let args =
                        arguments(&tool.input, &with).map_err(|faults| faults.join(" ; "))?;
                    self.take_given(&tokens)?;
                    (args, files, self.now())
                }
            };
            let act = (from == From::Page).then(|| Act {
                engine: self.engine.clone(),
                extension: id.to_owned(),
                version: version.version,
                button: name.to_owned(),
                named: (version.manifest.title.clone(), tool.label.clone()),
                call: writes.id.clone(),
                what: writes.what.clone(),
                answering: agree.is_some(),
                agreed,
                never,
                asked: None,
                sent: None,
            });
            let done = self
                .run_real(
                    &version,
                    name,
                    args.clone(),
                    (Some(writes.clone()), Some(from), files.clone()),
                    self.data(id),
                    None,
                    act.map(|act| (act, now.clone())),
                    Arc::clone(&held),
                )
                .await;
            if let Some(record) = done.asked {
                let ask = record.ask(
                    token(),
                    &version.manifest.title,
                    &tool.label,
                    agree.is_some(),
                );
                let question = Question {
                    id: ask.id.clone(),
                    extension: id.to_owned(),
                    call: writes.id,
                    what: writes.what,
                    version: version.version,
                    now,
                    args,
                    files,
                    record,
                    ask: ask.clone(),
                    until: at,
                };
                self.questions.put(question, std::time::Instant::now());
                return Ok(Pressed::Ask(Box::new(ask)));
            }
            // The record says what left, whatever the program or its process made of it.
            let made = self.made(id, &writes.id)?;
            if let Some(made) = &made
                && (!was_answered(made.state) || done.result.is_err())
            {
                let kept = Some(done.result.is_ok());
                return Ok(Pressed::Warned(acting::warning(made, kept)));
            }
            told(self, done.result?, &version.manifest, made.as_ref())
        }
        .await
    }

    fn made(&self, id: &str, call: &str) -> Result<Option<ActionMade>, String> {
        self.engine
            .extension_action(id, call)
            .map_err(|error| error.to_string())
    }
}

/// [`said`]; after a request that left, Bosco says so beside the answer, which is the program's and
/// may say the contrary.
fn told(
    extensions: &Extensions,
    value: Value,
    manifest: &Manifest,
    made: Option<&ActionMade>,
) -> Result<Pressed, String> {
    let answer = said(extensions, value, manifest);
    let Some(made) = made else {
        return answer;
    };
    let target = acting::target_words(&made.target);
    let note = if made.state == ActionState::Moved {
        format!(
            "Bosco : la demande a été reçue par {target}, qui a répondu par une redirection. Bosco ne la suit pas : rien ne dit qu’elle ait été faite."
        )
    } else if let Some(status) = made.status {
        format!(
            "Bosco : la demande a été reçue par {target}, qui a répondu par un succès ({status})."
        )
    } else {
        format!("Bosco : la demande a été reçue par {target}, qui a répondu.")
    };
    Ok(match answer {
        Ok(answer) => Pressed::Sent {
            note,
            answer: Box::new(answer),
        },
        // What was received stays as true as it was: a redirection is not « done ».
        Err(_) => {
            let said = if made.state == ActionState::Moved {
                format!(
                    "{} a reçu la demande et répondu par une redirection, que Bosco ne suit pas : vérifiez là-bas si elle a été faite.",
                    acting::capital(&target)
                )
            } else {
                acting::received(made)
            };
            Pressed::Warned(format!(
                "{said} La réponse du bouton ne peut pas être affichée."
            ))
        }
    })
}

/// The other side received it and said so.
fn was_answered(state: ActionState) -> bool {
    matches!(state, ActionState::Done | ActionState::Moved)
}

/// What a tool returned: a display, or a sentence.
fn said(extensions: &Extensions, value: Value, manifest: &Manifest) -> Result<Pressed, String> {
    Ok(match value {
        Value::Null => Pressed::Said(String::new()),
        Value::String(text) => Pressed::Said(assistant_core::display::dated(&text)),
        value if value.is_object() => {
            match check::shown(&extensions.pictures(value, &manifest.reach.fetch), manifest)? {
                Some(display) => Pressed::Shown(Box::new(display)),
                None => Pressed::Said(String::new()),
            }
        }
        other => Pressed::Said(other.to_string()),
    })
}
