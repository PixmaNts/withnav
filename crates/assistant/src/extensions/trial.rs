//! Trying a draft before its card: its files checked, the tables it is tried on, one call or one
//! run there, and what the owner let the trials do.
//!
//! Tables that hold anything of the owner's reach only what he already approved, and no trial
//! sends an acting call.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use assistant_api::display::Display;
use assistant_core::extension::{
    self as rules, Files, Kind, Manifest, Meeting, arguments, file_refusal,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::call::{Call, Done, Writes};
use super::check::{self, Checked, check};
use super::data::Data;
use super::files::{copy, gone};
use super::given::Giver;
use super::handover::{self, Held};
use super::meetings::{Outcome, Seen};
use super::real::{self, Real};
use super::{Draft, Extensions, Running, blocking, drafts};
use crate::AssistantDirs;
use crate::persona_host::PersonaHost;
use withnav_harness::session::Consent;

/// The tables a draft is tried on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tables {
    #[default]
    /// Begun as a copy of the owner's data, and kept from one try to the next.
    Copy,
    /// Empty at first: the way to try what he has not approved yet.
    Blank,
}

impl Tables {
    pub(super) fn path(self, dirs: &AssistantDirs, id: &str) -> PathBuf {
        drafts::dir(dirs, id).join(match self {
            Self::Copy => "trial.sqlite",
            Self::Blank => "blank.sqlite",
        })
    }
}

/// What Bosco knows of the trials of a draft. Without a record that can be read, everything counts
/// as his (observed 2026-12-23: a lost record freed private rows).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Record {
    /// Nothing of his went into the copy: a trial on it may reach what he has not approved.
    pub copy_free: bool,
    pub blank_free: bool,
    /// The copy keeps what a tool wrote of values the model typed: it is not all the owner's.
    pub made_up: bool,
    /// Where he let the trials go before any approval: an origin, and a secret shown there.
    pub allowed: BTreeSet<(String, Option<String>)>,
    /// The MCP tools that may act he let the trials use, with their declaration that day.
    pub acts: BTreeMap<String, String>,
    /// The tools he let the trials hand his files to, with their declaration that day.
    pub files: BTreeMap<String, String>,
    /// How each rendez-vous was tried.
    pub rehearsed: BTreeMap<String, Rehearsed>,
    /// A day, and the requests to a model the trials made that day.
    pub calls: (String, u32),
}

impl Record {
    /// Whether a trial on `on` holds what is the owner's: it then reaches only what he approved.
    pub(super) fn his(&self, on: Tables) -> bool {
        !match on {
            Tables::Copy => self.copy_free,
            Tables::Blank => self.blank_free,
        }
    }

    /// Something of his goes into the tables `on`: they stay his until begun again.
    pub(super) fn set_his(&mut self, on: Tables) {
        match on {
            Tables::Copy => self.copy_free = false,
            Tables::Blank => self.blank_free = false,
        }
    }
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

/// Notes that the tables `on` hold something of his, before a later call could send it to a new
/// address.
pub(super) fn mark(dirs: &AssistantDirs, id: &str, on: Tables) -> Result<(), String> {
    let mut record = record(dirs, id);
    if record.his(on) {
        return Ok(());
    }
    record.set_his(on);
    keep(dirs, id, &record)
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

/// The state of his machine is his too: a trial that reads it reaches nothing new.
fn reads_a_machine(manifest: &Manifest) -> bool {
    manifest.reach.machines().next().is_some()
}

pub(super) fn check_origin(origin: &str) -> Result<(), String> {
    if rules::origin(origin) != Some(origin) || origin.contains('*') {
        return Err(
            "origin is written \"https://host\" or \"http://host:port\", without a path".to_owned(),
        );
    }
    Ok(())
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

    /// The tables `on` of the draft, on its schema; begun again when asked, or when they cannot
    /// follow it, because a step nobody approved may still change. The caller holds the draft.
    pub(super) async fn tables(
        &self,
        draft: &Running,
        on: Tables,
        reset: bool,
    ) -> Result<PathBuf, String> {
        let id = &draft.id;
        let _file = self.reading(id).await;
        let path = on.path(&self.dirs, id);
        let migrate = || {
            Data::open(&path)
                .and_then(|mut data| data.migrate(draft.schema()))
                .map(|_| ())
        };
        if !reset && path.exists() && migrate().is_ok() {
            return Ok(path);
        }
        // Erased, then written down, then made: a stop or a failure between two of them must never
        // leave his rows in tables that their record calls empty of him (found by reading on
        // 2026-12-23).
        gone(&path).map_err(|error| {
            format!("what the last trial kept could not be erased, so nothing was tried: {error}")
        })?;
        let served = self.running(id).is_ok();
        let mut record = record(&self.dirs, id);
        match on {
            Tables::Copy => {
                record.made_up = false;
                record.copy_free = !served && !reads_a_machine(&draft.manifest);
            }
            Tables::Blank => record.blank_free = true,
        }
        keep(&self.dirs, id, &record)?;
        if on == Tables::Copy && served {
            copy(&self.data(id), &path)?;
        }
        migrate()?;
        Ok(path)
    }

    /// One call of a draft, for real, on its tables `on`, with the files of its inputs.
    pub(super) async fn on_trial(
        &self,
        call: Call,
        on: Tables,
        files: Vec<Held>,
        held: Draft,
    ) -> Done {
        let path = on.path(&self.dirs, &call.app.id);
        let world = Real::new(self, &call, Some(on)).await;
        let world = world.map(|world| Real { files, ..world });
        self.run(call, path, world, held).await
    }

    /// What a trial's call returned, as the owner would see it. No picture of a site he has not
    /// approved: his browser, or Bosco for him, would tell that site that he is there.
    pub(super) fn displayed(
        &self,
        draft: &Running,
        value: Value,
    ) -> Result<Option<Display>, String> {
        let approved = self
            .running(&draft.id)
            .map(|running| running.manifest.reach.fetch)
            .unwrap_or_default();
        check::shown(&self.pictures(value, &approved), &draft.manifest)
    }

    /// Calls one view or tool of the draft. The caller holds the draft.
    pub(super) async fn try_call(
        &self,
        draft: &Running,
        name: &str,
        args: &Map<String, Value>,
        on: Tables,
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
        self.tables(draft, on, reset).await?;
        let files: Vec<&str> = inputs
            .iter()
            .filter(|input| input.kind == Kind::File)
            .map(|input| input.name.as_str())
            .filter(|name| args.get(*name).is_some_and(|value| !value.is_null()))
            .collect();
        if on == Tables::Blank && !files.is_empty() {
            return Err(
                "a blank trial holds nothing of the owner's: give his files to a trial without blank"
                    .to_owned(),
            );
        }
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
        if !files.is_empty() {
            // Before the call: what it reads of his file is in the tables from then on.
            mark(&self.dirs, &draft.id, on)?;
        }
        let writes = tool.then(|| Writes::new(format!("try:{}", super::token()), name, &with));
        let call = Call::new(draft, name, with, self.now(), writes);
        let done = self.on_trial(call, on, given, Arc::clone(&held)).await;
        // Noted once it is kept. A blank trial's card shows nothing of its data.
        if typed && on == Tables::Copy && done.result.is_ok() {
            let mut record = record(&self.dirs, &draft.id);
            record.made_up = true;
            keep(&self.dirs, &draft.id, &record)?;
        }
        Ok(done)
    }

    /// One run of a rendez-vous of the draft, noted for the card however it ends: how it ended, in
    /// the words the card repeats, and what it saw.
    pub(super) async fn rehearse(
        self: &Arc<Self>,
        draft: Running,
        meeting: Meeting,
        on: Tables,
        reset: bool,
        held: Draft,
    ) -> Result<(String, Seen), String> {
        self.tables(&draft, on, reset).await?;
        let run = self.trial_run(draft, meeting, on, held);
        let mut seen = Seen::default();
        let outcome = run.go(&mut seen).await;
        let came = match &outcome {
            Ok(Outcome::Nothing) => {
                "rien à publier : la collecte n’a rien rendu, aucun modèle n’a été appelé."
                    .to_owned()
            }
            Ok(Outcome::Published) if run.meeting.model.is_some() => {
                "le modèle a répondu et le résultat a été publié dans les données d’essai."
                    .to_owned()
            }
            Ok(Outcome::Published) => {
                "le résultat a été publié dans les données d’essai.".to_owned()
            }
            Ok(Outcome::Trouble(why)) | Err(why) => why.clone(),
            Ok(Outcome::Superseded | Outcome::Paused) => "arrêté avant la fin.".to_owned(),
        };
        // By what the tables hold now, whatever the trial was started with.
        let id = &run.app.id;
        let mut record = record(&self.dirs, id);
        let without = if record.his(on) {
            ""
        } else {
            ", sans vos données"
        };
        let had = record
            .rehearsed
            .entry(run.meeting.name.clone())
            .or_default();
        had.runs += 1;
        had.calls += seen.calls;
        had.of = digest_of(&run.app.files);
        had.came = format!("Dernier essai{without} : {came}");
        keep(&self.dirs, id, &record)?;
        outcome?;
        Ok((came, seen))
    }

    /// Whether the tool `name` only reads and what its server declares of it, when `question`
    /// is the one Bosco has the owner answer about it.
    pub(super) async fn asked_tool(
        &self,
        id: &str,
        name: &str,
        question: Option<&str>,
    ) -> Result<(bool, String), String> {
        let tools = self.tools().await;
        let tool = tools
            .get(name)
            .ok_or_else(|| format!("no tool \"{name}\" answers now"))?;
        let (read_only, declaration) = tool.declared();
        // He answered the words he read: they must be Bosco's.
        let asked = if read_only {
            // Nothing else is asked for a tool that only reads: this is about his files.
            handover::question(id, name)
        } else {
            real::question(id, name)
        };
        if question.map(spelled) != Some(spelled(&asked)) {
            return Err(if read_only {
                format!(
                    "nothing is allowed: {name} is read-only, so the only thing to ask him is whether his files are handed to it. Ask with question = \"{asked}\""
                )
            } else {
                format!(
                    "nothing is allowed: the question he read was not Bosco's. Ask again with question = \"{asked}\""
                )
            });
        }
        Ok((read_only, declaration.to_owned()))
    }

    /// The owner answered `question` about the MCP tool `name`: the trials of `id` may use it, or,
    /// when it only reads, hand it his files. Returns whether it only reads.
    pub(super) async fn allow_tool(
        &self,
        id: &str,
        name: &str,
        question: Option<&str>,
    ) -> Result<bool, String> {
        let _draft = self.drafting(id).await;
        let (read_only, declaration) = self.asked_tool(id, name, question).await?;
        let mut record = record(&self.dirs, id);
        let agreed = if read_only {
            &mut record.files
        } else {
            &mut record.acts
        };
        agreed.insert(name.to_owned(), declaration);
        keep(&self.dirs, id, &record)?;
        Ok(read_only)
    }

    /// The owner agreed that the trials of `id` reach `origin`, showing it `secret` if one is named.
    pub(super) async fn allow_origin(
        &self,
        id: &str,
        origin: &str,
        secret: Option<&str>,
    ) -> Result<(), String> {
        check_origin(origin)?;
        let _draft = self.drafting(id).await;
        let mut record = record(&self.dirs, id);
        let pair = (origin.to_owned(), secret.map(str::to_owned));
        record.allowed.insert(pair);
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
            let allowed = record(&self.dirs, &id).allowed;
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
        let grants = real::Grants::new(id, "", running.as_ref(), Some((had, Tables::Copy)));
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
