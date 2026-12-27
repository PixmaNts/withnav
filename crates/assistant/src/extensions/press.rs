//! One press of a button, from the page or a conversation, and his answer to what it asked to
//! send. What a press already did is said again, never done again; a question waits in the engine,
//! through a restart, until what came of his answer is known.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::{Arc, MutexGuard, PoisonError};

use assistant_api::extension::SendAsk;
use assistant_core::extension::{Manifest, arguments};
use assistant_engine::extensions::{ActionMade, ActionState, KeptQuestion};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::acting::{self, Act, Leaving};
use super::call::{Call, Writes};
use super::data::Data;
use super::given::{GONE, Giver};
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

/// One press as its program runs with it, the second time as the first.
#[derive(Serialize, Deserialize)]
struct Press {
    tool: String,
    args: Value,
    /// What `now()` gives.
    now: String,
}

/// A send that waits for his answer. The engine keeps it as it is.
#[derive(Serialize, Deserialize)]
struct Waiting {
    press: Press,
    /// The press was given files that are no text, which only the process that asked holds.
    files: bool,
    leaving: Leaving,
    ask: SendAsk,
}

/// What may leave during one run.
enum Gate {
    /// From a conversation: nothing.
    Shut,
    /// From the page: what his standing word covers, else he is asked.
    Open,
    /// His answer: what he read and agreed to, and whether to stop asking.
    Agreed(Leaving, bool),
}

impl Extensions {
    /// What a button does. `call` names this press: the same one sent twice, after a reply that
    /// was lost, is done once. `shown` is the version of the page it was pressed on.
    pub(crate) async fn press(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        call: &str,
        shown: i64,
        from: Giver,
    ) -> Result<Pressed, String> {
        let held = Arc::new(self.writing(id).await);
        // What was asked, as it was sent: a file by its reference, which serves once.
        let writes = Writes::new(format!("press:{call}"), name, &json!([shown, with]));
        let version = match self.entry(id, &writes)? {
            ControlFlow::Continue(version) => version,
            ControlFlow::Break(done) => return Ok(done),
        };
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
        let press = Press {
            tool: name.to_owned(),
            args,
            now: self.now(),
        };
        let gate = match from {
            Giver::Page => Gate::Open,
            Giver::Conversation => Gate::Shut,
        };
        self.button(&version, writes, press, files, gate, held)
            .await
    }

    /// His answer to the question `question`. `send` false covers « no » and « not now »: nothing
    /// leaves and the question ends. Else it ends once what came of the send is known: a run that
    /// sent nothing and failed leaves it waiting.
    pub async fn answer(
        self: &Arc<Self>,
        question: &str,
        send: bool,
        never: bool,
    ) -> Result<Pressed, String> {
        let id = self.question(question)?.extension;
        let held = Arc::new(self.writing(&id).await);
        // Read under the lock: the answer before this one may have ended it.
        let kept = self.question(question)?;
        if !send && kept.waits && self.made(&id, &kept.call)?.is_none() {
            self.settle(question).await?;
            return Ok(Pressed::Said("Rien n’est parti.".to_owned()));
        }
        let writes = Writes {
            id: kept.call.clone(),
            what: kept.what.clone(),
            then: None,
        };
        let version = match self.entry(&id, &writes)? {
            ControlFlow::Continue(version) => version,
            ControlFlow::Break(done) => {
                self.settle(question).await?;
                return Ok(done);
            }
        };
        if !kept.waits {
            return Ok(Pressed::Said(format!("{NO_LONGER} Rien n’est parti.")));
        }
        let waiting = read(&kept)?;
        let files = self.waiting_files().get(question).cloned();
        if waiting.files && files.is_none() {
            return Err(GONE.to_owned());
        }
        let gate = Gate::Agreed(waiting.leaving, never);
        let files = files.unwrap_or_default();
        let done = self
            .button(
                &version,
                writes,
                waiting.press,
                files,
                gate,
                Arc::clone(&held),
            )
            .await?;
        self.settle(question).await?;
        Ok(done)
    }

    /// What waits for his answer, oldest first, each with why it can no longer be sent when it
    /// cannot, and when it is dropped unanswered.
    pub fn questions(&self) -> Result<Vec<(SendAsk, String)>, String> {
        let mut asks = Vec::new();
        for kept in self.kept_questions()?.into_iter().filter(|kept| kept.waits) {
            let waiting = read(&kept)?;
            let over = match self.made(&kept.extension, &kept.call)? {
                // It left, and Bosco stopped before it could say what came of it.
                Some(made) => Some(acting::outcome(&made)),
                None => (waiting.files && !self.waiting_files().contains_key(&kept.id)).then(|| {
                    "Bosco a redémarré et n’a plus le fichier : déposez-le de nouveau sur la page de l’app."
                        .to_owned()
                }),
            };
            let ask = SendAsk {
                over,
                ..waiting.ask
            };
            asks.push((ask, kept.expires_at));
        }
        Ok(asks)
    }

    /// Runs the program of a button, and says what came of it or keeps what it wants to send.
    async fn button(
        self: &Arc<Self>,
        version: &Running,
        writes: Writes,
        press: Press,
        files: Vec<Held>,
        gate: Gate,
        held: Arc<Locked>,
    ) -> Result<Pressed, String> {
        let (id, name) = (&version.id, &press.tool);
        let tool = version
            .manifest
            .tool(name)
            .ok_or_else(|| format!("elle n’a pas d’action « {name} »"))?;
        let changed = matches!(gate, Gate::Agreed(..));
        let may_send = match gate {
            Gate::Shut => None,
            Gate::Open => Some((None, false)),
            Gate::Agreed(leaving, never) => Some((Some(leaving), never)),
        };
        let act = may_send.map(|(agreed, never)| Act {
            engine: self.engine.clone(),
            extension: id.clone(),
            version: version.version,
            button: name.clone(),
            named: (version.manifest.title.clone(), tool.label.clone()),
            call: writes.id.clone(),
            what: writes.what.clone(),
            agreed,
            never,
            asked: None,
            sent: None,
        });
        let call = Call::new(
            version,
            name,
            press.args.clone(),
            press.now.clone(),
            Some(writes.clone()),
        );
        let world = Real::new(self, &call, false).await.map(|mut world| {
            world.files = files.clone();
            if let Some(act) = act {
                world.pressed(act);
            }
            world
        });
        let done = self.run(call, self.data(id), world, held).await;
        let Some(record) = done.asked else {
            // The record says what left, whatever the program or its process made of it.
            let made = self.made(id, &writes.id)?;
            return self.told(&version.manifest, made, done.result);
        };
        let ask = record.ask(token(), &version.manifest.title, &tool.label, changed);
        let waiting = Waiting {
            files: !files.is_empty(),
            leaving: record.leaving,
            ask: ask.clone(),
            press,
        };
        let question = KeptQuestion {
            id: ask.id.clone(),
            extension: id.clone(),
            call: writes.id,
            what: writes.what,
            press: serde_json::to_string(&waiting).map_err(|error| error.to_string())?,
            waits: true,
            expires_at: String::new(),
        };
        self.engine
            .keep_extension_question(question)
            .await
            .map_err(|error| error.to_string())?;
        let kept = self.kept_questions()?;
        let mut all = self.waiting_files();
        if !files.is_empty() {
            all.insert(ask.id.clone(), files);
        }
        // Only what still waits holds its files.
        all.retain(|question, _| kept.iter().any(|had| had.waits && had.id == *question));
        Ok(Pressed::Ask(Box::new(ask)))
    }

    /// What a press under this name already did, said again whatever changed since; else the
    /// version that runs it.
    fn entry(&self, id: &str, writes: &Writes) -> Result<ControlFlow<Pressed, Running>, String> {
        let version = match self.serving(id) {
            Ok(version) => version,
            // Removed or suspended since: what this press sent is still said.
            Err(why) => {
                let made = self.made(id, &writes.id)?.ok_or(why)?;
                return Ok(ControlFlow::Break(Pressed::Warned(acting::outcome(&made))));
            }
        };
        let made = self.made(id, &writes.id)?;
        if made.as_ref().is_some_and(|made| made.what != writes.what) {
            return Err(format!(
                "the call {} was already made with something else",
                writes.id
            ));
        }
        let kept = Data::existing(&self.data(id))?.earlier(writes)?;
        if made.is_none() && kept.is_none() {
            return Ok(ControlFlow::Continue(version));
        }
        let done = self.told(&version.manifest, made, kept.ok_or_else(String::new));
        done.map(ControlFlow::Break)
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
        // Received, or sent elsewhere by the address: its answer says where.
        let answered = matches!(
            (made.state, made.status),
            (ActionState::Done, _) | (ActionState::Unknown, Some(_))
        );
        Ok(match result {
            // The program's answer may say the contrary: Bosco's sentence stands beside it.
            Ok(value) if answered => match said(self, value, manifest) {
                Ok(answer) => Pressed::Sent {
                    note: format!("Bosco : {}", acting::outcome(&made)),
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

    /// The questions not yet expired, settled or not.
    fn kept_questions(&self) -> Result<Vec<KeptQuestion>, String> {
        self.engine
            .extension_questions()
            .map_err(|error| error.to_string())
    }

    fn question(&self, id: &str) -> Result<KeptQuestion, String> {
        let kept = self
            .kept_questions()?
            .into_iter()
            .find(|kept| kept.id == id);
        kept.ok_or_else(|| NO_LONGER.to_owned())
    }

    /// The question this press already waits on.
    fn asked(&self, id: &str, writes: &Writes) -> Result<Option<SendAsk>, String> {
        let kept = self.kept_questions()?.into_iter().find(|kept| {
            kept.waits && kept.extension == id && kept.call == writes.id && kept.what == writes.what
        });
        kept.map(|kept| read(&kept).map(|waiting| waiting.ask))
            .transpose()
    }

    async fn settle(&self, question: &str) -> Result<(), String> {
        self.engine
            .settle_extension_question(question)
            .await
            .map_err(|error| error.to_string())?;
        self.waiting_files().remove(question);
        Ok(())
    }

    fn waiting_files(&self) -> MutexGuard<'_, HashMap<String, Vec<Held>>> {
        self.waiting_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
