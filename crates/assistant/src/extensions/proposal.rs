//! From a draft to its card: the draft and the data of its trials, what the card shows of them, and
//! the drafts the owner writes in his own editor.

use std::sync::Arc;

use assistant_api::extension::{Evidence, Shown};
use assistant_core::extension::{self as rules, Files, Kind, Manifest, SCHEMA};
use assistant_engine::Proposal;
use assistant_engine::cards::APPROVE;
use assistant_engine::extensions::{APPROVE_TRIED, NewExtension};
use serde::{Deserialize, Serialize};

use super::check::{as_text, check, cut, folded, opened, shown};
use super::data::{Data, copy};
use super::{Extensions, Running, drafts};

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
    Conversation {
        id: &'a str,
        known_total: Option<&'a str>,
    },
    Owner,
}

/// The figures written in `text`, without the kinds of space they hold: « 2 418,54 € » and
/// « 2418.54 » are one.
fn figures(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut now = String::new();
    let folded = folded(text);
    let chars: Vec<char> = folded.chars().collect();
    for (at, c) in chars.iter().enumerate() {
        let next = chars.get(at + 1).is_some_and(char::is_ascii_digit);
        match c {
            c if c.is_ascii_digit() => now.push(*c),
            ' ' if !now.is_empty() && !now.contains('.') && grouped(&chars[at + 1..]) => {}
            ',' | '.' if !now.is_empty() && !now.contains('.') && next => now.push('.'),
            _ if !now.is_empty() => out.push(std::mem::take(&mut now)),
            _ => {}
        }
    }
    if !now.is_empty() {
        out.push(now);
    }
    out.iter()
        .map(|figure| match figure.split_once('.') {
            Some((whole, part)) => {
                let part = part.trim_end_matches('0');
                if part.is_empty() {
                    whole.to_owned()
                } else {
                    format!("{whole}.{part}")
                }
            }
            None => figure.clone(),
        })
        .collect()
}

/// Whether what follows a space is a group of three digits of the same number.
fn grouped(rest: &[char]) -> bool {
    rest.len() >= 3
        && rest[..3].iter().all(char::is_ascii_digit)
        && !rest.get(3).is_some_and(char::is_ascii_digit)
}

impl Extensions {
    pub(super) fn draft_files(&self, id: &str) -> Result<Files, String> {
        let at = drafts::dir(&self.dirs, id).join("files");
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
            });
        }
        let extensions = Arc::clone(self);
        let _file = extensions.locks(id).file.read_owned().await;
        let live = extensions.running(id).is_ok().then(|| extensions.data(id));
        let (id, files) = (id.to_owned(), files.clone());
        tokio::task::spawn_blocking(move || {
            let bench = extensions.bench()?;
            Ok(check(&bench, &id, &files, live.as_deref()))
        })
        .await
        .map_err(|_| "the check stopped".to_owned())?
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
        })
    }

    /// The trials' data on the draft's schema; begun again from the owner's when it cannot follow,
    /// because a step nobody approved may still change.
    pub(super) fn trial(&self, draft: &Running, reset: bool) -> Result<std::path::PathBuf, String> {
        let path = drafts::dir(&self.dirs, &draft.id).join("trial.sqlite");
        let schema = draft.files.get(SCHEMA).map_or("", String::as_str);
        let migrate = || {
            Data::open(&path)
                .and_then(|mut data| data.migrate(schema))
                .map(|_| ())
        };
        if !reset && path.exists() && migrate().is_ok() {
            return Ok(path);
        }
        let mut trial = drafts::trial(&self.dirs, &draft.id);
        trial.made_up = false;
        drafts::keep_trial(&self.dirs, &draft.id, &trial)?;
        if self.running(&draft.id).is_ok() {
            copy(&self.data(&draft.id), &path)?;
        } else {
            super::data::erase(&path);
        }
        migrate()?;
        Ok(path)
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
        if checked.passed.is_empty() {
            return Err("write at least one test in tests/ first: its result is what the owner sees on the card".to_owned());
        }
        let path = self.trial(draft, false)?;
        let rows: i64 = Data::open(&path)?
            .tables()
            .iter()
            .map(|(_, rows)| rows)
            .sum();
        let state = drafts::trial(&self.dirs, &draft.id);
        let (mut shows, mut faults) = (Vec::new(), Vec::new());
        for view in draft
            .manifest
            .views
            .iter()
            .filter(|view| view.place.is_some())
        {
            let allowed = Some(state.allowed.clone());
            let done = self
                .real(draft, &view.name, opened(view), None, path.clone(), allowed)
                .await;
            match done
                .result
                .and_then(|value| shown(&self.pictures(value), &draft.manifest))
            {
                Ok(None) => {}
                Ok(Some(display)) => shows.push(Shown {
                    label: "Avec vos vraies sources".to_owned(),
                    view: view.name.clone(),
                    from: "real".to_owned(),
                    display,
                }),
                Err(why) => faults.push(format!("{}: {why}", view.name)),
            }
        }
        if !faults.is_empty() {
            return Err(format!(
                "its views fail on the real sources, so the owner would approve a broken page:\n- {}",
                faults.join("\n- ")
            ));
        }
        let totals = match by {
            By::Conversation { known_total, .. } => {
                known(&draft.manifest, &shows, *known_total, rows > 0)?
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
        let evidence = Evidence {
            shows,
            tests: checked.passed,
            totals,
            tried: rows > 0,
            made_up: state.made_up,
            missing_secrets: missing,
            losses: Vec::new(),
        };
        Ok((evidence, rows > 0))
    }

    /// Puts the draft of `id` on a card.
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
        let (evidence, tried) = self.evidence(&draft, &by).await?;
        let first = active.is_empty();
        // The advised way first: with the trials' data when it is all his own.
        let options: &[&str] = match (first && tried, evidence.made_up) {
            (false, _) => &[APPROVE],
            (true, false) => &[APPROVE_TRIED, APPROVE],
            (true, true) => &[APPROVE, APPROVE_TRIED],
        };
        let mut note = String::new();
        if first && tried {
            note.push_str(if evidence.made_up {
                " The trial data holds things you typed, so the card advises him to start empty: if they are his, say so."
            } else {
                " He may start with what your trials read: he need not give his files again."
            });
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
            sentence: sentence.to_owned(),
            evidence,
            options: options.iter().map(|option| (*option).to_owned()).collect(),
            conversation: match by {
                By::Conversation { id, .. } => Some(id.to_owned()),
                By::Owner => None,
            },
        };
        let (card_id, version) = self.send(new).await?;
        if first && tried {
            drafts::freeze(&self.dirs, id, version)?;
        }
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
        let dir = drafts::dir(&self.dirs, &request.id);
        crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
        drafts::write(&dir.join("files"), &files)?;
        let proposed = self.propose_draft(&request.id, &request.sentence, By::Owner);
        Ok(proposed.await?.card_id)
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

/// The figure the owner can compare with what he already knows, checked against what the page
/// shows on his real data: the model names it, Bosco vouches for it.
fn known(
    manifest: &Manifest,
    shows: &[Shown],
    said: Option<&str>,
    tried: bool,
) -> Result<Vec<String>, String> {
    let reads_files = manifest
        .tools
        .iter()
        .any(|tool| tool.input.iter().any(|input| input.kind == Kind::File));
    let texts: Vec<String> = shows.iter().map(|show| as_text(&show.display)).collect();
    let said = said.map(str::trim).filter(|said| !said.is_empty());
    let Some(said) = said else {
        let figures = shows.iter().any(|show| {
            show.display.blocks.iter().any(|block| {
                matches!(
                    block,
                    assistant_api::display::Block::Chart(_)
                        | assistant_api::display::Block::Table(_)
                )
            })
        });
        return if reads_files && tried && figures {
            Err("known_total is missing: name one figure of its page that he can compare with what he already knows, such as the total of one month on one account".to_owned())
        } else {
            Ok(Vec::new())
        };
    };
    let shown: Vec<String> = texts.iter().flat_map(|text| figures(text)).collect();
    // The last figure is the total itself; those before it may be a day or a month.
    let total = figures(said).pop().ok_or("known_total holds no figure")?;
    if !shown.contains(&total) {
        return Err(format!(
            "known_total says {total}, which no view placed in the bar or on Aujourd'hui shows as it opens. Figures it shows: {}",
            cut(&shown.join(", "), 600)
        ));
    }
    Ok(vec![cut(said, 200)])
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given figures as a French page writes them, as a program gives them and inside dates
    // When they are compared
    // Then the same amount is one figure, and two numbers beside each other stay two
    #[test]
    fn a_total_is_the_same_however_it_is_written() {
        assert_eq!(figures("2\u{202f}418,54 €"), figures("2418.54"));
        assert_eq!(figures("Total : 1 903,170"), ["1903.17"]);
        assert_eq!(figures("novembre 2026 : 12 achats"), ["2026", "12"]);
        assert_eq!(figures("45,00 €"), figures("45"));
        assert!(figures("rien").is_empty());
    }
}
