//! One press of a button, from the page or a conversation, and his answer to what it asked to
//! send. What a press already did is said again, never done again; a question waits in the engine,
//! through a restart, and the program runs again once he agrees.

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard, PoisonError};

use assistant_api::extension::SendAsk;
use assistant_core::extension::{Manifest, arguments};
use assistant_engine::extensions::{ActionMade, ActionState, KeptQuestion};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::acting::{self, Act, Leaving};
use super::call::{Call, Writes};
use super::data::Data;
use super::given::{From, GONE};
use super::handover::Held;
use super::real::Real;
use super::{Extensions, Locked, Running, check, token};

/// Answered, ignored, expired or withdrawn.
const NO_LONGER: &str = "Cette demande n’attend plus votre réponse.";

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

/// A send that waits for his answer, with what its press runs again with. The engine keeps it as
/// it is.
#[derive(Serialize, Deserialize)]
struct Waiting {
    tool: String,
    /// The digest of what was pressed.
    what: String,
    now: String,
    args: Value,
    /// The press was given files that are no text, which only the process that asked holds.
    files: bool,
    leaving: Leaving,
    ask: SendAsk,
}

/// What one run of a button's program is given.
struct Given {
    writes: Writes,
    args: Value,
    files: Vec<Held>,
    /// What `now()` gives: the second run has the time of the first.
    now: String,
    /// What he agreed to send, and whether he asked not to be asked again.
    agreed: Option<(Leaving, bool)>,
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
        self.pressed(id, name, with, call, shown, From::Page).await
    }

    pub(super) async fn pressed(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        call: &str,
        shown: i64,
        from: From,
    ) -> Result<Pressed, String> {
        let held = Arc::new(self.writing(id).await);
        // What was asked, as it was sent: a file by its reference, which serves once.
        let writes = Writes::new(format!("press:{call}"), name, &json!([shown, with]));
        let version = match self.serving(id) {
            Ok(version) => version,
            Err(why) => return self.gone(id, &writes, why),
        };
        if let Some(done) = self.already(&version, &writes)? {
            return Ok(done);
        }
        // The page sent its press twice: the same question, not another run.
        if let Some(ask) = self.asked(id, &writes)? {
            return Ok(Pressed::Ask(Box::new(ask)));
        }
        if shown != version.version {
            return Err("La page a changé : regardez-la de nouveau, puis recommencez.".to_owned());
        }
        let tool = version
            .manifest
            .tool(name)
            .ok_or_else(|| format!("elle n’a pas d’action « {name} »"))?;
        let takes = !version.manifest.reach.files.is_empty();
        let (with, files, tokens) = self.given_files(&tool.input, with, from, takes)?;
        let args = arguments(&tool.input, &with).map_err(|faults| faults.join(" ; "))?;
        self.take_given(&tokens)?;
        let given = Given {
            writes,
            args,
            files,
            now: self.now(),
            agreed: None,
        };
        // Only the owner's press on the page may send: a conversation has no gate.
        self.button(&version, name, given, from == From::Page, held)
            .await
    }

    /// His answer to the question `question`. `send` false covers « no » and « not now »: nothing
    /// leaves and the question ends.
    pub async fn answer(
        self: &Arc<Self>,
        question: &str,
        send: bool,
        never: bool,
    ) -> Result<Pressed, String> {
        let kept = self
            .engine
            .extension_question(question)
            .map_err(|error| error.to_string())?
            .ok_or(NO_LONGER)?;
        let waiting = read(&kept)?;
        let id = &kept.extension;
        let held = Arc::new(self.writing(id).await);
        let writes = Writes {
            id: kept.call,
            what: waiting.what,
            then: None,
        };
        let version = match self.serving(id) {
            Ok(version) => version,
            Err(why) => return self.gone(id, &writes, why),
        };
        if let Some(done) = self.already(&version, &writes)? {
            return Ok(done);
        }
        let first = self
            .engine
            .settle_extension_question(question)
            .await
            .map_err(|error| error.to_string())?;
        if !first {
            return Ok(Pressed::Said(format!("{NO_LONGER} Rien n’est parti.")));
        }
        let files = self.waiting_files().remove(question);
        if !send {
            return Ok(Pressed::Said("Rien n’est parti.".to_owned()));
        }
        if waiting.files && files.is_none() {
            return Err(GONE.to_owned());
        }
        let given = Given {
            writes,
            args: waiting.args,
            files: files.unwrap_or_default(),
            now: waiting.now,
            agreed: Some((waiting.leaving, never)),
        };
        self.button(&version, &waiting.tool, given, true, held)
            .await
    }

    /// What waits for his answer, oldest first.
    pub fn questions(&self) -> Result<Vec<SendAsk>, String> {
        let kept = self
            .engine
            .extension_questions()
            .map_err(|error| error.to_string())?;
        kept.iter()
            .map(|kept| {
                let waiting = read(kept)?;
                Ok(SendAsk {
                    lost: waiting.files && !self.waiting_files().contains_key(&kept.id),
                    ..waiting.ask
                })
            })
            .collect()
    }

    /// Runs the program of the button `name`, and says what came of it or what it wants to send.
    async fn button(
        self: &Arc<Self>,
        version: &Running,
        name: &str,
        given: Given,
        may_send: bool,
        held: Arc<Locked>,
    ) -> Result<Pressed, String> {
        let id = &version.id;
        let tool = version
            .manifest
            .tool(name)
            .ok_or_else(|| format!("elle n’a pas d’action « {name} »"))?;
        let changed = given.agreed.is_some();
        let (agreed, never) = given.agreed.unzip();
        let act = may_send.then(|| Act {
            engine: self.engine.clone(),
            extension: id.clone(),
            version: version.version,
            button: name.to_owned(),
            named: (version.manifest.title.clone(), tool.label.clone()),
            call: given.writes.id.clone(),
            what: given.writes.what.clone(),
            agreed,
            never: never.unwrap_or_default(),
            asked: None,
            sent: None,
        });
        let call = Call::new(
            version,
            name,
            given.args.clone(),
            given.now.clone(),
            Some(given.writes.clone()),
        );
        let world = Real::new(self, &call, None).await.map(|mut world| {
            world.files = given.files.clone();
            if let Some(act) = act {
                world.pressed(act);
            }
            world
        });
        let done = self
            .run(call, self.data(id), world, Arc::clone(&held))
            .await;
        let Some(record) = done.asked else {
            // The record says what left, whatever the program or its process made of it.
            let made = self.made(id, &given.writes.id)?;
            return self.told(&version.manifest, made, done.result);
        };
        let ask = record.ask(token(), &version.manifest.title, &tool.label, changed);
        let waiting = Waiting {
            tool: name.to_owned(),
            what: given.writes.what,
            now: given.now,
            args: given.args,
            files: !given.files.is_empty(),
            leaving: record.leaving,
            ask: ask.clone(),
        };
        let question = KeptQuestion {
            id: ask.id.clone(),
            extension: id.clone(),
            call: given.writes.id,
            press: serde_json::to_string(&waiting).map_err(|error| error.to_string())?,
        };
        self.engine
            .keep_extension_question(question)
            .await
            .map_err(|error| error.to_string())?;
        if waiting.files {
            self.waiting_files().insert(ask.id.clone(), given.files);
        }
        Ok(Pressed::Ask(Box::new(ask)))
    }

    fn waiting_files(&self) -> MutexGuard<'_, HashMap<String, Vec<Held>>> {
        self.waiting_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The question this press already waits on.
    fn asked(&self, id: &str, writes: &Writes) -> Result<Option<SendAsk>, String> {
        let kept = self
            .engine
            .extension_questions()
            .map_err(|error| error.to_string())?;
        let kept = kept
            .iter()
            .find(|kept| kept.extension == id && kept.call == writes.id);
        let waiting = kept.map(read).transpose()?;
        Ok(waiting
            .filter(|waiting| waiting.what == writes.what)
            .map(|waiting| waiting.ask))
    }

    /// What a press under this name already sent or wrote. Looked at first: whatever changed
    /// since, it is not done again.
    fn already(&self, version: &Running, writes: &Writes) -> Result<Option<Pressed>, String> {
        let made = self.made(&version.id, &writes.id)?;
        if made.as_ref().is_some_and(|made| made.what != writes.what) {
            return Err(format!(
                "the call {} was already made with something else",
                writes.id
            ));
        }
        let kept = Data::existing(&self.data(&version.id))?.earlier(writes)?;
        if made.is_none() && kept.is_none() {
            return Ok(None);
        }
        self.told(&version.manifest, made, kept.ok_or_else(String::new))
            .map(Some)
    }

    /// The extension was removed or suspended since: what this press sent is still said.
    fn gone(&self, id: &str, writes: &Writes, why: String) -> Result<Pressed, String> {
        let made = self.made(id, &writes.id)?.ok_or(why)?;
        Ok(Pressed::Warned(acting::outcome(&made)))
    }

    /// What he reads of a press: what left comes first, then what the program answered.
    fn told(
        &self,
        manifest: &Manifest,
        made: Option<ActionMade>,
        result: Result<Value, String>,
    ) -> Result<Pressed, String> {
        let Some(made) = made else {
            return said(self, result?, manifest);
        };
        // The other side received it and said so.
        let answered = matches!(made.state, ActionState::Done | ActionState::Moved);
        Ok(match result {
            // The program's answer may say the contrary: Bosco's sentence stands beside it.
            Ok(value) if answered => match said(self, value, manifest) {
                Ok(answer) => Pressed::Sent {
                    note: acting::note(&made),
                    answer: Box::new(answer),
                },
                Err(_) => Pressed::Warned(format!(
                    "{} La réponse du bouton ne peut pas être affichée.",
                    acting::outcome(&made)
                )),
            },
            result => Pressed::Warned(acting::warning(&made, result.is_ok())),
        })
    }

    fn made(&self, id: &str, call: &str) -> Result<Option<ActionMade>, String> {
        self.engine
            .extension_action(id, call)
            .map_err(|error| error.to_string())
    }
}

fn read(kept: &KeptQuestion) -> Result<Waiting, String> {
    serde_json::from_str(&kept.press).map_err(|error| error.to_string())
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
