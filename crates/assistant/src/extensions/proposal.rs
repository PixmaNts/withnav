//! From a draft to its card: what the card shows of it, and the drafts the owner writes in his own
//! editor. One thing at a time is done on a draft: what a card shows is what was checked, and the
//! data it offers is the data it showed.

use std::path::Path;
use std::sync::Arc;

use assistant_api::extension::{Evidence, Shown};
use assistant_core::extension::{self as rules, ToolPin, Tools as Pins};
use assistant_engine::cards::APPROVE;
use assistant_engine::extensions::{APPROVE_KEPT, APPROVE_TRIED, NewExtension};
use serde::{Deserialize, Serialize};

use super::call::Call;
use super::check::opened;
use super::data::Data;
use super::trial;
use super::{Draft, Extensions, Running, blocking, changes, drafts};

/// A draft put before the owner.
#[derive(Debug)]
pub(super) struct Proposed {
    pub card_id: String,
    pub version: i64,
    /// What the card offers him, for whoever proposed it.
    pub note: String,
}

impl Extensions {
    /// The MCP tools of the draft as they are now, which the card binds: each must answer, and one
    /// that may act must be one the owner allowed by name.
    async fn pins(&self, draft: &Running, state: &trial::Record) -> Result<Pins, String> {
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
            let allowed = state.tools.get(name).is_some_and(|had| had == declaration)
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

    /// The views of `draft` that have a place, on the real sources and the trials' data.
    async fn drawn(&self, draft: &Running, held: &Draft) -> Drawn {
        let mut out = Drawn::default();
        let views = draft.manifest.views.iter();
        for view in views.filter(|view| view.place.is_some()) {
            let call = Call::new(draft, &view.name, opened(view), self.now(), None);
            let done = self.on_trial(call, Vec::new(), Arc::clone(held)).await;
            let kept_from_a_source = !done.withheld.is_empty();
            for what in done.withheld {
                if !out.withheld.contains(&what) {
                    out.withheld.push(what);
                }
            }
            let display = done.result.and_then(|mut value| {
                super::check::page_data(&mut value, Some(view))?;
                self.displayed(draft, value)
            });
            match display {
                Ok(None) => {}
                Ok(Some(display)) => out.shows.push(Shown {
                    label: "Avec vos vraies sources".to_owned(),
                    view: view.name.clone(),
                    from: "real".to_owned(),
                    display,
                }),
                // It fails because Bosco kept it from a source he has not accepted.
                Err(_) if kept_from_a_source => {}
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
        held: &Draft,
    ) -> Result<(Evidence, bool), String> {
        let checked = self.checked(&draft.id, &draft.files).await?;
        if !checked.faults.is_empty() {
            return Err(format!(
                "the draft has faults:\n- {}",
                checked.faults.join("\n- ")
            ));
        }
        if checked.passed.is_empty() {
            return Err("write at least one test in tests/ first: its result is what the owner sees on the card".to_owned());
        }
        let path = self.trial_data(draft, false).await?;
        let tried = self.left_something(draft, &path)?;
        let state = trial::record(&self.dirs, &draft.id);
        let Drawn {
            mut shows,
            faults,
            withheld,
        } = self.drawn(draft, held).await;
        if !faults.is_empty() {
            return Err(format!(
                "its views fail on the real sources, so the owner would approve a broken page:\n- {}",
                faults.join("\n- ")
            ));
        }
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
            data,
            rehearsals: {
                let files = trial::digest_of(&draft.files);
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
    pub(super) fn approved(&self, id: &str) -> Result<bool, String> {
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

    /// Puts the draft of `id` on a card, asked in `conversation` or from the owner's editor. The
    /// caller holds the draft.
    pub(super) async fn propose_draft(
        self: &Arc<Self>,
        id: &str,
        sentence: &str,
        conversation: Option<&str>,
        held: &Draft,
    ) -> Result<Proposed, String> {
        let draft = self.draft(id)?;
        let active = self.active_files(id);
        if draft.files == active {
            return Err(
                "the draft is the version in service: there is nothing to propose".to_owned(),
            );
        }
        let tools = self.pins(&draft, &trial::record(&self.dirs, id)).await?;
        let (mut evidence, tried) = self.evidence(&draft, held).await?;
        let first = !self.approved(id)?;
        let mut aside = None;
        if first {
            let file = self.reading(id).await;
            let (this, name, files) = (Arc::clone(self), id.to_owned(), draft.files.clone());
            let kept = blocking(file, move || this.kept_data(&name, &files, None))
                .await
                .map_err(|_| "la préparation s’est arrêtée".to_owned())??;
            if let Some((folder, effect)) = kept {
                aside = Some(folder);
                evidence.data = Some(effect);
            }
        }
        // Frozen before the card is there: he approves the data it was made of, by its digest.
        let trial = (first && tried)
            .then(|| drafts::freeze(&self.dirs, id))
            .transpose()?;
        let tried_data = (first && tried).then_some(evidence.made_up);
        let options = install_options(aside.is_some(), tried_data);
        let mut note = String::new();
        if aside.is_some() {
            note.push_str(" Data set aside when this app was removed exists: the card offers him to take it back or to start from zero.");
        }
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
            options,
            aside,
            conversation: conversation.map(str::to_owned),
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
            Ok((card, version)) => Ok((card.id, version)),
            Err(why) => Err(why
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
        let held = self.drafting(&request.id).await;
        let dir = drafts::dir(&self.dirs, &request.id);
        crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
        drafts::write(&dir.join("files"), &files)?;
        let proposed = self.propose_draft(&request.id, &request.sentence, None, &held);
        Ok(proposed.await?.card_id)
    }
}

/// The approvals a card that installs a version offers, the one Bosco advises first. `kept`:
/// set-aside data may be taken back. `tried`: the trials' data may start it, and whether part of
/// it was typed by the model.
pub(super) fn install_options(kept: bool, tried: Option<bool>) -> Vec<String> {
    let mut options = match tried {
        None => vec![APPROVE],
        Some(false) => vec![APPROVE_TRIED, APPROVE],
        Some(true) => vec![APPROVE, APPROVE_TRIED],
    };
    if kept {
        options.insert(0, APPROVE_KEPT);
    }
    options.into_iter().map(str::to_owned).collect()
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
fn rehearsed(title: &str, had: Option<&trial::Rehearsed>, files: &str) -> String {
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
    /// The sites and tools its views were kept from.
    withheld: Vec<String>,
}
