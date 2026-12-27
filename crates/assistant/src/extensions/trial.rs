//! Trying a draft before its proposal: its files checked, the data it is tried on, one call or one
//! run there, and what the owner let the trials reach.
//!
//! A trial reaches what the version in service was approved for and what the owner accepted for the
//! trials, nothing else, and sends no acting call.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use assistant_api::display::Display;
use assistant_core::extension::{self as rules, Files, Kind, Trigger, arguments, file_refusal};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::call::{Call, Done, Writes};
use super::check::{self, Checked, check};
use super::data::Data;
use super::files::{copy, gone};
use super::given::Giver;
use super::handover::{self, Held};
use super::real::{self, Real};
use super::triggers::{Outcome, Seen};
use super::{Draft, Extensions, Running, blocking, drafts};
use crate::AssistantDirs;
use crate::persona_host::PersonaHost;
use withnav_harness::session::Consent;

/// What Bosco knows of the trials of a draft. Without one, he has accepted nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Record {
    /// The data keeps what a tool wrote of values the model typed: it is not all the owner's.
    pub made_up: bool,
    /// The addresses he accepted for the trials, and a secret shown there.
    pub origins: BTreeSet<(String, Option<String>)>,
    /// The MCP tools he accepted, with their declaration that day.
    pub tools: BTreeMap<String, String>,
    /// The personas whose model he accepted to read the trials.
    pub personas: BTreeSet<String>,
    /// How each rendez-vous was tried.
    pub rehearsed: BTreeMap<String, Rehearsed>,
    /// A day, and the requests to a model the trials made that day.
    pub calls: (String, u32),
}

/// One thing he is asked to let the trials reach with his data.
#[derive(Clone, Copy, Debug)]
pub(super) enum Ask<'a> {
    Origin {
        origin: &'a str,
        secret: Option<&'a str>,
    },
    Tool(&'a str),
    Persona(&'a str),
}

/// The trials of one rendez-vous of a draft.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Rehearsed {
    pub runs: u32,
    pub calls: u32,
    /// The files of the last one ([`digest_of`]), and what came of it.
    pub of: String,
    pub came: String,
}

pub(super) fn record(dirs: &AssistantDirs, id: &str) -> Record {
    fs::read(drafts::dir(dirs, id).join("trial.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn keep(dirs: &AssistantDirs, id: &str, record: &Record) -> Result<(), String> {
    let dir = drafts::dir(dirs, id);
    crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    crate::private_file::write_atomically(&dir.join("trial.json"), &bytes)
        .map_err(|error| error.to_string())
}

/// The requests to a model the trials of one extension may make in a day.
pub(super) const TRIAL_CALLS: u32 = 10;

/// Counts one request of a trial of `id` on the day `day`; `false` once the day's are made. The
/// caller holds the draft.
pub(super) fn count_call(dirs: &AssistantDirs, id: &str, day: &str) -> Result<bool, String> {
    let mut record = record(dirs, id);
    if record.calls.0 != day {
        record.calls = (day.to_owned(), 0);
    }
    if record.calls.1 >= TRIAL_CALLS {
        return Ok(false);
    }
    record.calls.1 += 1;
    keep(dirs, id, &record)?;
    Ok(true)
}

/// Names one set of files: a rendez-vous tried on other files says nothing of these.
pub(super) fn digest_of(files: &Files) -> String {
    use sha2::Digest;
    let mut all = sha2::Sha256::new();
    for (name, text) in files {
        all.update(format!("{name}\0{}\0{text}", text.len()));
    }
    hex::encode(all.finalize())
}

/// A sentence as the model copies it: it writes apostrophes and spaces its own way, and a refusal
/// after the owner accepted would ask him twice.
fn spelled(text: &str) -> String {
    let kept = |c: &char| !c.is_whitespace() && !matches!(c, '\'' | '’');
    text.chars().filter(kept).collect()
}

impl Extensions {
    pub(super) fn draft_files(&self, id: &str) -> Result<Files, String> {
        let at = drafts::standing(drafts::dir(&self.dirs, id).join("files"));
        drafts::read(&at).map_err(|error| format!("the draft cannot be read: {error}"))
    }

    pub(super) fn active_files(&self, id: &str) -> Files {
        self.running(id)
            .map(|running| running.files)
            .unwrap_or_default()
    }

    /// The draft of `id`, ready to run, or its faults.
    pub(super) fn draft(&self, id: &str) -> Result<Running, String> {
        let files = self.draft_files(id)?;
        if files.is_empty() {
            return Err(format!(
                "there is no draft of \"{id}\": write it with extension_write"
            ));
        }
        let manifest = rules::read(id, &files)
            .map_err(|faults| format!("the draft has faults:\n- {}", faults.join("\n- ")))?;
        Ok(Running::unapproved(id, files, manifest))
    }

    /// Changes the draft of `id`, begun from the version in service: whole files, `None` removing
    /// one, then exact replacements. Then checks it. The caller holds the draft.
    pub(super) async fn write_draft(
        self: &Arc<Self>,
        id: &str,
        restart: bool,
        whole: Vec<(String, Option<String>)>,
        edits: &[[&str; 3]],
    ) -> Result<Checked, String> {
        let mut files = self.draft_files(id)?;
        if files.is_empty() || restart {
            files = self.active_files(id);
        }
        for (name, text) in whole {
            if let Some(why) = file_refusal(&name) {
                return Err(why);
            }
            match text {
                None => files.remove(&name),
                Some(text) => files.insert(name, text),
            };
        }
        for (at, [file, old, new]) in edits.iter().enumerate() {
            let text = files
                .get_mut(*file)
                .ok_or_else(|| format!("edits[{at}]: no file \"{file}\" in the draft"))?;
            match text.matches(old).count() {
                1 if !old.is_empty() => *text = text.replacen(old, new, 1),
                count => {
                    return Err(format!(
                        "edits[{at}]: \"old\" is found {count} times in {file}, it must be once; nothing was written"
                    ));
                }
            }
        }
        if files.values().map(String::len).sum::<usize>() > rules::MAX_BYTES {
            return Err("an extension is at most 256 KiB".to_owned());
        }
        let dir = drafts::dir(&self.dirs, id);
        crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
        drafts::write(&dir.join("files"), &files)?;
        self.checked(id, &files).await
    }

    pub(super) async fn checked(
        self: &Arc<Self>,
        id: &str,
        files: &Files,
    ) -> Result<Checked, String> {
        // What reading alone can tell needs no process, nor the owner's data.
        if let Err(faults) = rules::read(id, files) {
            return Ok(Checked {
                faults,
                ..Checked::default()
            });
        }
        let extensions = Arc::clone(self);
        let file = extensions.reading(id).await;
        let live = match extensions.running(id) {
            Ok(_) => Some(extensions.data(id)),
            Err(_) => None,
        };
        let (id, files) = (id.to_owned(), files.clone());
        blocking(file, move || {
            let bench = extensions.bench()?;
            Ok(check(&bench, &id, &files, live.as_deref()))
        })
        .await
        .map_err(|_| "the check stopped".to_owned())?
    }

    /// The data the draft is tried on, kept from one try to the next: a copy of the owner's when
    /// the app is in service. Begun again when asked, or when it cannot follow the draft's schema,
    /// because a step nobody approved may still change. The caller holds the draft.
    pub(super) async fn trial_data(&self, draft: &Running, reset: bool) -> Result<PathBuf, String> {
        let id = &draft.id;
        let _file = self.reading(id).await;
        let path = drafts::data(&self.dirs, id);
        let migrate = || {
            Data::open(&path)
                .and_then(|mut data| data.migrate(draft.schema()))
                .map(|_| ())
        };
        if !reset && path.exists() && migrate().is_ok() {
            return Ok(path);
        }
        gone(&path).map_err(|error| {
            format!("what the last trial kept could not be erased, so nothing was tried: {error}")
        })?;
        let mut record = record(&self.dirs, id);
        record.made_up = false;
        keep(&self.dirs, id, &record)?;
        if self.running(id).is_ok() {
            copy(&self.data(id), &path)?;
        }
        migrate()?;
        Ok(path)
    }

    /// One call of a draft, for real, on its trial data, with the files of its inputs.
    pub(super) async fn on_trial(&self, call: Call, files: Vec<Held>, held: Draft) -> Done {
        let path = drafts::data(&self.dirs, &call.app.id);
        let world = Real::new(self, &call, true).await;
        let world = world.map(|world| Real { files, ..world });
        self.run(call, path, world, held).await
    }

    /// What a trial's call returned, as the owner would see it. No picture of a site he has not
    /// accepted: his browser, or Bosco for him, would tell that site that he is there.
    pub(super) fn displayed(
        &self,
        draft: &Running,
        value: Value,
    ) -> Result<Option<Display>, String> {
        let mut sites = self
            .running(&draft.id)
            .map(|running| running.manifest.reach.fetch)
            .unwrap_or_default();
        let accepted = record(&self.dirs, &draft.id).origins.into_iter();
        let accepted = accepted.map(|(origin, _)| origin);
        sites.extend(accepted.filter(|origin| draft.manifest.reach.covers(origin)));
        check::shown(&self.pictures(value, &sites), &draft.manifest)
    }

    /// Calls one view or tool of the draft. The caller holds the draft.
    pub(super) async fn try_call(
        &self,
        draft: &Running,
        name: &str,
        args: &Map<String, Value>,
        reset: bool,
        held: Draft,
    ) -> Result<Done, String> {
        let (inputs, tool) = match (draft.manifest.view(name), draft.manifest.tool(name)) {
            (Some(view), _) => (&view.input, false),
            (_, Some(tool)) => (&tool.input, true),
            _ => {
                return Err(format!(
                    "call names a view or a tool: {}",
                    draft.manifest.callables()
                ));
            }
        };
        self.trial_data(draft, reset).await?;
        let files: Vec<&str> = inputs
            .iter()
            .filter(|input| input.kind == Kind::File)
            .map(|input| input.name.as_str())
            .filter(|name| args.get(*name).is_some_and(|value| !value.is_null()))
            .collect();
        let takes = !draft.manifest.reach.files.is_empty();
        let (with, given, _) = self.given_files(inputs, args, Giver::Conversation, takes)?;
        let with =
            arguments(inputs, &with).map_err(|faults| format!("args: {}", faults.join("; ")))?;
        // One value the model types, beside a file or not, may be made up; a file is his own.
        let typed = tool
            && with
                .as_object()
                .into_iter()
                .flatten()
                .any(|(name, value)| !value.is_null() && !files.contains(&name.as_str()));
        let writes = tool.then(|| Writes::new(format!("try:{}", super::token()), name, &with));
        let call = Call::new(draft, name, with, self.now(), writes);
        let done = self.on_trial(call, given, Arc::clone(&held)).await;
        // Noted once it is kept.
        if typed && done.result.is_ok() {
            let mut record = record(&self.dirs, &draft.id);
            record.made_up = true;
            keep(&self.dirs, &draft.id, &record)?;
        }
        Ok(done)
    }

    /// One run of a rendez-vous of the draft, noted for the proposal however it ends: how it ended, in
    /// the words the proposal repeats, and what it saw.
    pub(super) async fn rehearse(
        self: &Arc<Self>,
        draft: Running,
        trigger: Trigger,
        reset: bool,
        held: Draft,
    ) -> Result<(String, Seen), String> {
        self.trial_data(&draft, reset).await?;
        let run = self.trial_run(draft, trigger, held);
        let mut seen = Seen::default();
        let outcome = run.go(&mut seen).await;
        let came = match &outcome {
            Ok(Outcome::Nothing) => {
                "rien à publier : la collecte n’a rien rendu, aucun modèle n’a été appelé."
                    .to_owned()
            }
            Ok(Outcome::Published) if run.trigger.model.is_some() => {
                "le modèle a répondu et le résultat a été publié dans les données d’essai."
                    .to_owned()
            }
            Ok(Outcome::Published) => {
                "le résultat a été publié dans les données d’essai.".to_owned()
            }
            Ok(Outcome::Trouble(why)) | Err(why) => why.clone(),
            Ok(Outcome::Superseded | Outcome::Paused) => "arrêté avant la fin.".to_owned(),
        };
        let id = &run.app.id;
        let mut record = record(&self.dirs, id);
        seen.withheld.dedup();
        let without = match seen.withheld.as_slice() {
            [] => String::new(),
            all => format!(", sans joindre {}", all.join(", ")),
        };
        let had = record
            .rehearsed
            .entry(run.trigger.name.clone())
            .or_default();
        had.runs += 1;
        had.calls += seen.calls;
        had.of = digest_of(&run.app.files);
        had.came = format!("Dernier essai{without} : {came}");
        keep(&self.dirs, id, &record)?;
        outcome?;
        Ok((came, seen))
    }

    /// Bosco's sentence about `ask`, which the owner answers, and for a tool what its server
    /// declares of it now.
    async fn sentence_of(&self, id: &str, ask: Ask<'_>) -> Result<(String, String), String> {
        let trials = format!("Les essais de l’extension « {id} » peuvent-ils");
        Ok(match ask {
            Ask::Origin { origin, secret } => {
                if rules::origin(origin) != Some(origin) || origin.contains('*') {
                    return Err(
                        "origin is written \"https://host\" or \"http://host:port\", without a path"
                            .to_owned(),
                    );
                }
                let shown = secret.map_or_else(String::new, |secret| {
                    format!(", en lui présentant le secret « {secret} »")
                });
                (
                    format!("{trials} joindre {origin} avec vos données{shown} ?"),
                    String::new(),
                )
            }
            Ask::Tool(name) => {
                let tools = self.tools().await;
                let tool = tools
                    .get(name)
                    .ok_or_else(|| format!("no tool \"{name}\" answers now"))?;
                let (read_only, declaration) = tool.declared();
                let sentence = if read_only {
                    format!(
                        "{trials} utiliser {} avec vos données et les fichiers que vous donnez ?",
                        real::tool_words(name)
                    )
                } else {
                    real::question(id, name)
                };
                (sentence, declaration.to_owned())
            }
            Ask::Persona(persona) => (
                format!("{trials} faire lire vos données au modèle du persona « {persona} » ?"),
                String::new(),
            ),
        })
    }

    /// Whether `question` is Bosco's about `ask`: he answers the words he read.
    pub(super) async fn checked_question(
        &self,
        id: &str,
        ask: Ask<'_>,
        question: Option<&str>,
    ) -> Result<String, String> {
        let (sentence, declaration) = self.sentence_of(id, ask).await?;
        if question.map(spelled) != Some(spelled(&sentence)) {
            return Err(format!(
                "nothing is allowed yet: he is asked in Bosco's words. Ask again with question = \"{sentence}\""
            ));
        }
        Ok(declaration)
    }

    /// The owner answered yes to `question`: the trials of `id` may reach what it names, as it was
    /// shown to him.
    pub(super) async fn agree(
        &self,
        id: &str,
        ask: Ask<'_>,
        question: Option<&str>,
    ) -> Result<(), String> {
        let _draft = self.drafting(id).await;
        let declaration = self.checked_question(id, ask, question).await?;
        let mut record = record(&self.dirs, id);
        match ask {
            Ask::Origin { origin, secret } => {
                let pair = (origin.to_owned(), secret.map(str::to_owned));
                record.origins.insert(pair);
            }
            Ask::Tool(name) => {
                record.tools.insert(name.to_owned(), declaration);
            }
            Ask::Persona(persona) => {
                record.personas.insert(persona.to_owned());
            }
        }
        keep(&self.dirs, id, &record)
    }

    /// The home addresses the owner agreed to: by an approval, or for the trials of a draft.
    pub(super) fn home_addresses(&self) -> Vec<String> {
        let mut home: Vec<String> = self
            .list()
            .unwrap_or_default()
            .iter()
            .filter_map(|item| self.running(&item.id).ok())
            .flat_map(|running| running.manifest.reach.fetch)
            .collect();
        for entry in fs::read_dir(drafts::root(&self.dirs))
            .into_iter()
            .flatten()
            .flatten()
        {
            let id = entry.file_name().to_string_lossy().into_owned();
            let allowed = record(&self.dirs, &id).origins;
            home.extend(allowed.into_iter().map(|(origin, _)| origin));
        }
        home
    }

    /// What the tool `name` makes of the file he gave at `path`, under the consent the trials of
    /// `id` need. `args` names the argument that takes it, as `{"as": …}`.
    pub(super) async fn look_through(
        &self,
        id: &str,
        name: &str,
        path: &str,
        mut args: Map<String, Value>,
    ) -> Result<String, String> {
        let file = self.given_path(path)?;
        let held = file.held.ok_or_else(|| {
            format!("{path} is a text: the program receives it as it is, look at it without tool")
        })?;
        let tools = self.tools().await;
        let tool = tools
            .get(name)
            .ok_or_else(|| handover::silent(name))?
            .clone();
        let had = record(&self.dirs, id);
        let running = self.running(id).ok();
        // No program runs here: only the right to hand the file over is asked.
        let grants = real::Grants::new(id, "", running.as_ref(), Some(had));
        let (read_only, declaration) = tool.declared();
        grants.file(name, read_only, declaration)?;
        let mut marks = 0;
        for value in args.values_mut() {
            if let Some(mark) = value
                .as_object_mut()
                .filter(|mark| mark.len() == 1 && mark.get("as").is_some_and(Value::is_string))
            {
                mark.insert("file".to_owned(), held.handle.clone().into());
                marks += 1;
            }
        }
        if marks != 1 {
            return Err("args: name the argument that takes the file, as {\"as\": \"base64\"} or {\"as\": \"path\"}".to_owned());
        }
        let _copies = handover::substitute(
            &self.dirs.data_dir,
            tool.runs_locally(),
            name,
            &mut args,
            std::slice::from_ref(&held),
        )
        .map_err(|(_, why)| why)?;
        let host = PersonaHost::from_core(self.core()?);
        let cancel = CancellationToken::new();
        let answer = real::granted(&host, &tool, args, &cancel, Consent::File).await?;
        handover::read(name, answer).map_err(|(_, why)| why)
    }
}
