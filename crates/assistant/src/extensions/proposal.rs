//! From a draft to its card: the draft and the data of its trials, what the card shows of them, and
//! the drafts the owner writes in his own editor. One thing at a time is done on a draft: what a card
//! shows is what was checked, and the data it offers is the data it showed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_api::extension::{Evidence, Shown};
use assistant_core::extension::{self as rules, Files, Kind, Manifest, ToolPin, Tools as Pins};
use assistant_core::time::zone::Zone;
use assistant_engine::Proposal;
use assistant_engine::cards::APPROVE;
use assistant_engine::extensions::{APPROVE_TRIED, NewExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::check::{check, opened, shown};
use super::data::Data;
use super::files::{copy, gone};
use super::{Extensions, Running, blocking, changes, drafts, holding, total};

/// A draft put before the owner.
#[derive(Debug)]
pub(super) struct Proposed {
    pub card_id: String,
    pub version: i64,
    /// What the card offers him, for whoever proposed it.
    pub note: String,
}

/// Who proposes: a figure he can check is asked of the model, not of the owner.
pub(super) enum By<'a> {
    Conversation { id: &'a str, known_total: &'a Value },
    Owner,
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

    pub(super) async fn checked(
        self: &Arc<Self>,
        id: &str,
        files: &Files,
    ) -> Result<super::check::Checked, String> {
        // What reading alone can tell needs no process, nor the owner's data.
        if let Err(faults) = rules::read(id, files) {
            return Ok(super::check::Checked {
                faults,
                shows: Vec::new(),
                passed: Vec::new(),
                unproven: Vec::new(),
                seeds: Vec::new(),
            });
        }
        let extensions = Arc::clone(self);
        let file = extensions.locks(id).file.read_owned().await;
        holding(file, async {
            let live = match extensions.running(id) {
                Ok(_) => Some(extensions.live(id)?),
                Err(_) => None,
            };
            let (id, files) = (id.to_owned(), files.clone());
            blocking(move || {
                let bench = extensions.bench()?;
                Ok(check(&bench, &id, &files, live.as_deref()))
            })
            .await
            .map_err(|_| "the check stopped".to_owned())?
        })
        .await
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
        Ok(Running {
            id: id.to_owned(),
            version: 0,
            files,
            manifest,
            tools: Pins::new(),
        })
    }

    /// The trials' data on the draft's schema; begun again from the owner's when it cannot follow,
    /// because a step nobody approved may still change. The caller holds the draft.
    pub(super) async fn trial(&self, draft: &Running, reset: bool) -> Result<PathBuf, String> {
        let _file = self.locks(&draft.id).file.read_owned().await;
        let path = drafts::dir(&self.dirs, &draft.id).join("trial.sqlite");
        let migrate = || {
            Data::open(&path)
                .and_then(|mut data| data.migrate(draft.schema()))
                .map(|_| ())
        };
        if !reset && path.exists() && migrate().is_ok() {
            return Ok(path);
        }
        // Erased, then written down, then made: a stop or a failure between two of them must never
        // leave his rows in a trial that its record calls empty of him (found by reading on
        // 2026-12-23).
        gone(&path).map_err(left)?;
        let mut trial = drafts::trial(&self.dirs, &draft.id);
        trial.made_up = false;
        trial.his =
            trial.looked || self.running(&draft.id).is_ok() || reads_a_machine(&draft.manifest);
        drafts::keep_trial(&self.dirs, &draft.id, &trial)?;
        if self.running(&draft.id).is_ok() {
            copy(&self.live(&draft.id)?, &path)?;
        }
        migrate()?;
        Ok(path)
    }

    /// Tables for the trials of what the owner has not approved yet: empty of anything of his, so
    /// they may reach a new address until one of their calls keeps something private.
    pub(super) fn blank(&self, draft: &Running, reset: bool) -> Result<PathBuf, String> {
        let path = drafts::dir(&self.dirs, &draft.id).join(drafts::BLANK);
        let migrate = || {
            Data::open(&path)
                .and_then(|mut data| data.migrate(draft.schema()))
                .map(|_| ())
        };
        if reset || !path.exists() || migrate().is_err() {
            gone(&path).map_err(left)?;
            let mut trial = drafts::trial(&self.dirs, &draft.id);
            trial.blank_his = false;
            // Before the tables are there: without a record they count as the owner's.
            drafts::keep_trial(&self.dirs, &draft.id, &trial)?;
            migrate()?;
        }
        Ok(path)
    }

    /// The MCP tools of the draft as they are now, which the card binds: each must answer, and one
    /// that may act must be one the owner allowed by name.
    async fn pins(&self, draft: &Running, state: &drafts::Trial) -> Result<Pins, String> {
        let mut out = Pins::new();
        if draft.manifest.reach.read.is_empty() {
            return Ok(out);
        }
        let tools = self.tools().await;
        let approved = self
            .running(&draft.id)
            .map(|running| running.tools)
            .unwrap_or_default();
        for name in &draft.manifest.reach.read {
            let tool = tools.get(name).ok_or_else(|| {
                format!("the tool {name} does not answer now, so the owner cannot approve it as it is: propose when it does")
            })?;
            let (read_only, declaration) = tool.declared();
            let allowed = state.acts.get(name).is_some_and(|had| had == declaration)
                || approved
                    .get(name)
                    .is_some_and(|pin| pin.acts && pin.declaration == declaration);
            if !read_only && !allowed {
                return Err(format!(
                    "the tool {name} may act outside: its server does not declare it read-only. The owner allows it by name first, with extension_allow in a conversation"
                ));
            }
            if !read_only && draft.manifest.reach.files.contains(name) {
                return Err(format!(
                    "the tool {name} may act outside: his files are only handed to a tool its server declares read-only"
                ));
            }
            let pin = ToolPin {
                declaration: declaration.to_owned(),
                acts: !read_only,
            };
            out.insert(name.clone(), pin);
        }
        Ok(out)
    }

    /// The views of `draft` that have a place, on the real sources and the data at `path`; on blank
    /// tables, `only` those that were kept from a source.
    async fn drawn(
        self: &Arc<Self>,
        draft: &Running,
        path: &Path,
        state: &drafts::Trial,
        only: Option<&[String]>,
    ) -> Drawn {
        let mut out = Drawn::default();
        // No picture of an address he has not approved: his browser, or Bosco for him, would tell
        // that site that he is there.
        let approved = self
            .running(&draft.id)
            .map(|running| running.manifest.reach.fetch)
            .unwrap_or_default();
        let asked = |name: &String| only.is_none_or(|only| only.contains(name));
        let views = draft.manifest.views.iter();
        for view in views.filter(|view| view.place.is_some() && asked(&view.name)) {
            let done = self
                .real(
                    draft,
                    &view.name,
                    opened(view),
                    None,
                    path.to_owned(),
                    Some(state),
                )
                .await;
            let held = !done.withheld.is_empty();
            if held {
                out.held.push(view.name.clone());
            }
            for what in done.withheld {
                if !out.withheld.contains(&what) {
                    out.withheld.push(what);
                }
            }
            let display = done.result.and_then(|mut value| {
                super::check::page_data(&mut value, Some(view))?;
                shown(&self.pictures(value, &approved), &draft.manifest)
            });
            match display {
                Ok(None) => {}
                Ok(Some(display)) => out.shows.push(Shown {
                    label: "Avec vos vraies sources".to_owned(),
                    view: view.name.clone(),
                    from: if only.is_some() { "blank" } else { "real" }.to_owned(),
                    display,
                }),
                // It fails because Bosco kept it from its source: the blank page tells the rest.
                Err(_) if held => {}
                Err(why) => out.faults.push(format!("{}: {why}", view.name)),
            }
        }
        out
    }

    /// What the card shows of the draft: its views on the real sources and the trials' data, then
    /// the tests. And whether the trials left data.
    async fn evidence(
        self: &Arc<Self>,
        draft: &Running,
        by: &By<'_>,
    ) -> Result<(Evidence, bool), String> {
        let checked = self.checked(&draft.id, &draft.files).await?;
        if !checked.faults.is_empty() {
            return Err(format!(
                "the draft has faults:\n- {}",
                checked.faults.join("\n- ")
            ));
        }
        if checked.passed.is_empty() && checked.unproven.is_empty() {
            return Err("write at least one test in tests/ first: its result is what the owner sees on the card".to_owned());
        }
        let path = self.trial(draft, false).await?;
        let tried = self.left_something(draft, &path)?;
        let state = drafts::trial(&self.dirs, &draft.id);
        let Drawn {
            mut shows,
            mut faults,
            held,
            withheld,
        } = self.drawn(draft, &path, &state, None).await;
        // The figure he can check is one of his own page, not of an empty one.
        let real = shows.clone();
        if !held.is_empty() {
            let blank = drafts::Trial {
                his: false,
                ..state.clone()
            };
            let more = self
                .drawn(draft, &self.blank(draft, true)?, &blank, Some(&held))
                .await;
            shows.extend(more.shows);
            faults.extend(more.faults);
        }
        if !faults.is_empty() {
            return Err(format!(
                "its views fail on the real sources, so the owner would approve a broken page:\n- {}",
                faults.join("\n- ")
            ));
        }
        let totals = match by {
            By::Conversation { known_total, .. } => {
                let zone = self.engine.owner_zone().1;
                known(&draft.manifest, &real, known_total, tried, zone)?
            }
            By::Owner => Vec::new(),
        };
        shows.extend(checked.shows);
        let held: Vec<String> = crate::secrets::list(&self.dirs.config_dir)
            .map(|all| all.into_iter().map(|secret| secret.name).collect())
            .unwrap_or_default();
        let mut missing: Vec<String> = Vec::new();
        for header in &draft.manifest.reach.headers {
            if !held.contains(&header.secret) && !missing.contains(&header.secret) {
                missing.push(header.secret.clone());
            }
        }
        let data = if self.approved(&draft.id)? {
            self.forecast(draft).await?
        } else {
            changes::seeds(&checked.seeds)
        };
        let evidence = Evidence {
            shows,
            tests: checked.passed,
            unproven: checked.unproven,
            data,
            totals,
            rehearsals: {
                let files = drafts::digest_of(&draft.files);
                let meetings = draft.manifest.meetings.iter();
                meetings
                    .map(|meeting| {
                        rehearsed(&meeting.title, state.rehearsed.get(&meeting.name), &files)
                    })
                    .collect()
            },
            tried,
            made_up: state.made_up,
            withheld,
            missing_secrets: missing,
        };
        Ok((evidence, tried))
    }

    /// Whether a version is in service: its data is there, even when Bosco no longer reads its files.
    fn approved(&self, id: &str) -> Result<bool, String> {
        let active = self.engine.active_extension(id);
        active
            .map(|active| active.is_some())
            .map_err(|error| error.to_string())
    }

    /// Whether the trials left in the data at `path` more than the rows of the program itself:
    /// only then is there something « déjà lu » to start with.
    fn left_something(&self, draft: &Running, path: &Path) -> Result<bool, String> {
        let bench = self.bench()?;
        let own = bench.path("own.sqlite");
        Data::open(&own)?.migrate(draft.schema())?;
        let (_, zone) = self.engine.owner_zone();
        Ok(!changes::compare(&own, path, zone)?.nothing())
    }

    /// Puts the draft of `id` on a card. The caller holds the draft.
    pub(super) async fn propose_draft(
        self: &Arc<Self>,
        id: &str,
        sentence: &str,
        by: By<'_>,
    ) -> Result<Proposed, String> {
        let draft = self.draft(id)?;
        let active = self.active_files(id);
        if draft.files == active {
            return Err(
                "the draft is the version in service: there is nothing to propose".to_owned(),
            );
        }
        let tools = self.pins(&draft, &drafts::trial(&self.dirs, id)).await?;
        let (evidence, tried) = self.evidence(&draft, &by).await?;
        let first = !self.approved(id)?;
        // Frozen before the card is there: he approves the data it was made of, by its digest.
        let trial = (first && tried)
            .then(|| drafts::freeze(&self.dirs, id))
            .transpose()?;
        // The advised way first: with the trials' data when it is all his own.
        let options: &[&str] = match (first && tried, evidence.made_up) {
            (false, _) => &[APPROVE],
            (true, false) => &[APPROVE_TRIED, APPROVE],
            (true, true) => &[APPROVE, APPROVE_TRIED],
        };
        let mut note = String::new();
        if first && tried {
            note.push_str(if evidence.made_up && evidence.data.is_some() {
                " The trial data holds things you typed, so the card advises him to start without the trial data, with only the rows the program brings: if they are his, say so."
            } else if evidence.made_up {
                " The trial data holds things you typed, so the card advises him to start empty: if they are his, say so."
            } else {
                " He may start with what your trials read: he need not give his files again."
            });
        }
        let changes = evidence.data.iter().flat_map(|data| &data.changes);
        let goes: Vec<&str> = changes
            .filter(|change| change.warn)
            .map(|change| change.text.as_str())
            .collect();
        if !goes.is_empty() {
            note.push_str(&format!(
                " The card tells him what this does to the data he has: {} If you did not mean it, correct the step and propose again.",
                goes.join(" ")
            ));
        }
        if !evidence.missing_secrets.is_empty() {
            note.push_str(&format!(
                " It needs the secret(s) {}, which the owner writes in Administration › Secrets, never here.",
                evidence.missing_secrets.join(", ")
            ));
        }
        let new = NewExtension {
            id: id.to_owned(),
            title: draft.manifest.title,
            files: Some(draft.files),
            tools,
            trial: trial.clone(),
            sentence: sentence.to_owned(),
            evidence,
            options: options.iter().map(|option| (*option).to_owned()).collect(),
            aside: None,
            prepared_on: None,
            conversation: match by {
                By::Conversation { id, .. } => Some(id.to_owned()),
                By::Owner => None,
            },
        };
        let (card_id, version) = self.send(new).await?;
        drafts::thaw(&self.dirs, id, trial.as_deref());
        Ok(Proposed {
            card_id,
            version,
            note,
        })
    }

    pub(super) async fn send(&self, new: NewExtension) -> Result<(String, i64), String> {
        let proposed = self.engine.propose_extension(new).await;
        match proposed.map_err(|error| error.to_string())? {
            Proposal::Proposed { card, version, .. } => {
                Ok((card.id, i64::try_from(version).unwrap_or_default()))
            }
            Proposal::Invalid(why) => Err(why
                .into_iter()
                .map(|problem| problem.message)
                .collect::<Vec<_>>()
                .join("; ")),
        }
    }

    /// Proposes what the owner left in the inbox (`bosco ext propose`), and writes beside each what
    /// became of it. The program that writes there runs as Bosco's own user.
    pub async fn watch_inbox(self: Arc<Self>) {
        loop {
            for folder in drafts::inbox(&self.dirs) {
                let answer = match self.from_owner(&folder).await {
                    Ok(card_id) => InboxAnswer {
                        card_id: Some(card_id),
                        error: None,
                    },
                    Err(why) => InboxAnswer {
                        card_id: None,
                        error: Some(why),
                    },
                };
                drafts::answered(&folder, &answer);
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    async fn from_owner(self: &Arc<Self>, folder: &std::path::Path) -> Result<String, String> {
        let request: InboxRequest = std::fs::read(folder.join(drafts::REQUEST))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("the request cannot be read")?;
        if !rules::valid_id(&request.id) {
            return Err("the id of the extension is not one".to_owned());
        }
        let files = drafts::read(&folder.join("files")).map_err(|error| error.to_string())?;
        let draft = self.locks(&request.id).draft.lock_owned().await;
        let dir = drafts::dir(&self.dirs, &request.id);
        crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
        drafts::write(&dir.join("files"), &files)?;
        let proposed = self.propose_draft(&request.id, &request.sentence, By::Owner);
        Ok(holding(draft, proposed).await?.card_id)
    }
}

/// What `bosco ext propose` asks a running Bosco.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct InboxRequest {
    pub id: String,
    pub sentence: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct InboxAnswer {
    pub card_id: Option<String>,
    pub error: Option<String>,
}

/// What the card says of the trials of one rendez-vous.
fn rehearsed(title: &str, had: Option<&drafts::Rehearsed>, files: &str) -> String {
    let Some(had) = had else {
        return format!("« {title} » n’a pas été essayé avant cette carte.");
    };
    let many = |n: u32| if n > 1 { "s" } else { "" };
    let counts = format!(
        "{} essai{}, {} appel{} au modèle",
        had.runs,
        many(had.runs),
        had.calls,
        many(had.calls)
    );
    if had.of == files {
        format!("« {title} » : {counts}. {}", had.came)
    } else {
        format!("« {title} » : {counts}, aucun sur la version de cette carte.")
    }
}

/// What the views of a draft drew.
#[derive(Default)]
struct Drawn {
    shows: Vec<Shown>,
    faults: Vec<String>,
    /// The views that could not reach a source because of his data, and those sources.
    held: Vec<String>,
    withheld: Vec<String>,
}

/// The state of his machine is his too: a trial that reads it reaches nothing new.
/// Why a trial is not begun anew.
fn left(error: std::io::Error) -> String {
    format!("what the last trial kept could not be erased, so nothing was tried: {error}")
}

fn reads_a_machine(manifest: &Manifest) -> bool {
    manifest.reach.machines().next().is_some()
}

/// The figure the owner can compare with what he already knows; needed when the page shows figures
/// read in his files.
fn known(
    manifest: &Manifest,
    shows: &[Shown],
    said: &Value,
    tried: bool,
    zone: &dyn Zone,
) -> Result<Vec<String>, String> {
    let reads_files = manifest
        .tools
        .iter()
        .any(|tool| tool.input.iter().any(|input| input.kind == Kind::File));
    if !said.is_null() {
        return Ok(vec![total::sentence(shows, said, zone)?]);
    }
    if reads_files && tried && total::checkable(shows) {
        return Err("known_total is missing: name one figure of its page that he can compare with what he already knows, such as the total of one month on one account".to_owned());
    }
    Ok(Vec::new())
}
