//! What the owner reads of his apps: the list, one app, what a proposal shows, its
//! exports and the pictures it names.

use super::shown::held;
use super::*;
use bosco_core::app::Access;
use bosco_engine::apps::{APPROVE_ERASE, APPROVE_KEPT, ProposedApp};

/// Data the owner may take away: an app's, or what a removal set aside.
pub enum Kept<'a> {
    App(&'a str),
    Aside(&'a str),
}

impl Apps {
    /// Every app in service, suspended or proposed.
    pub fn list(&self) -> Result<Vec<AppItem>, String> {
        let known = self.engine.known_apps().map_err(why)?;
        Ok(known
            .into_iter()
            .map(|known| {
                let state = match (known.version, known.suspended) {
                    (None, _) => "proposed",
                    (_, true) => "suspended",
                    _ => "active",
                };
                let running = known.version.and_then(|_| self.running(&known.id).ok());
                let triggers = running
                    .as_ref()
                    .map_or_else(Vec::new, |running| self.triggers(running));
                let manifest = running.map(|running| running.manifest);
                let title = manifest
                    .as_ref()
                    .map_or(known.title.clone(), |m| m.title.clone());
                // Its page reads itself again when a workflow has written in its data.
                let written = manifest
                    .as_ref()
                    .filter(|m| m.tools.iter().any(|t| t.workflow == Some(Access::Write)))
                    .and_then(|_| Data::existing(&self.data(&known.id)).ok())
                    .and_then(|data| u64::try_from(data.written_by_workflows()).ok());
                AppItem {
                    written,
                    triggers,
                    id: known.id,
                    state: state.to_owned(),
                    version: known.version.and_then(|v| u64::try_from(v).ok()),
                    reason: known.reason,
                    proposal: known.proposal,
                    views: manifest
                        .as_ref()
                        .map(|manifest| {
                            let mut all = views(manifest);
                            for view in &mut all {
                                view.held = held(manifest);
                            }
                            all
                        })
                        .unwrap_or_default(),
                    drops: manifest.as_ref().map(drops).unwrap_or_default(),
                    title,
                }
            })
            .collect())
    }

    pub fn detail(&self, id: &str) -> Result<Option<AppDetail>, String> {
        let Some(item) = self.list()?.into_iter().find(|item| item.id == id) else {
            return Ok(None);
        };
        let abilities = self
            .running(id)
            .map(|running| {
                let mut all = rules::abilities(&running.manifest, &running.tools, &|persona| {
                    self.engine.persona_model(persona)
                });
                all.extend(self.used_by(id, Some(&running.manifest), false));
                all
            })
            .unwrap_or_default();
        let tables = Data::existing(&self.data(id))
            .map(|mut data| data.tables())
            .unwrap_or_default();
        Ok(Some(AppDetail {
            item,
            abilities,
            tables,
            versions: self.engine.app_versions(id).map_err(why)?,
            copies: copies_in(&self.copies(id)),
            silenced: self.silenced(id)?,
        }))
    }

    /// `None` when nothing of it writes to him.
    fn silenced(&self, id: &str) -> Result<Option<bool>, String> {
        let writes = self.running(id).is_ok_and(|running| {
            running
                .manifest
                .triggers
                .iter()
                .any(|trigger| trigger.writes)
        });
        if !writes {
            return Ok(None);
        }
        let silenced = self.engine.silenced(id);
        silenced.map(Some).map_err(why)
    }

    /// The owner silences its messages, or takes them again; its triggers go on either way.
    pub async fn silence(&self, id: &str, silenced: bool) -> Result<(), String> {
        self.serving(id)?;
        let done = self.engine.silence_app(id, silenced).await;
        done.map_err(why)
    }

    /// What the open proposal `id` offers now: the change to his data is read on the data of now,
    /// the workflows and models are those of now. `None` when it is no app's proposal.
    pub(crate) async fn offered(self: &Arc<Self>, id: &str) -> Result<Option<Offer>, String> {
        let proposed = self.engine.proposed_app(id);
        let Some(mut proposed) = proposed.map_err(why)? else {
            return Ok(None);
        };
        let mut blocked = None;
        if let (Some(_), Some(files)) = (proposed.base, &proposed.files) {
            let manifest = rules::read(&proposed.id, files).map_err(|faults| unreadable(&faults));
            let data = match manifest {
                Ok(manifest) => {
                    let version = Running::unapproved(&proposed.id, files.clone(), manifest);
                    self.forecast(&version).await
                }
                Err(why) => Err(why),
            };
            match data {
                Ok(data) => proposed.evidence.data = data,
                Err(why) => blocked = Some(why),
            }
        }
        // The folder he could take back may have been erased since.
        if let Some(folder) = &proposed.aside
            && self.set_aside(folder).is_err()
        {
            proposed.options.retain(|option| option != APPROVE_KEPT);
            proposed.evidence.data = None;
        }
        let choices = proposed
            .options
            .iter()
            .map(|option| (option.clone(), label(option, &proposed.options)))
            .collect();
        Ok(Some(Offer {
            app: self.shown(proposed),
            choices,
            blocked,
        }))
    }

    fn shown(&self, proposed: ProposedApp) -> ShownApp {
        let read = |files: &Option<Files>| {
            let files = files.as_ref()?;
            rules::read(&proposed.id, files).ok()
        };
        let (new, old) = (read(&proposed.files), read(&proposed.old));
        let (new_files, old_files) = (
            proposed.files.clone().unwrap_or_default(),
            proposed.old.clone().unwrap_or_default(),
        );
        let change = match (&old, &new) {
            (Some(old), Some(new)) => rules::change(
                rules::Version {
                    manifest: old,
                    tools: &proposed.old_tools,
                    files: &old_files,
                },
                rules::Version {
                    manifest: new,
                    tools: &proposed.tools,
                    files: &new_files,
                },
            ),
            _ => rules::Change::default(),
        };
        let models = |persona: &str| self.engine.persona_model(persona);
        let mut abilities = change.warnings;
        if let Some(manifest) = &new {
            abilities.extend(rules::abilities(manifest, &proposed.tools, &models));
        }
        if new.is_some() || proposed.files.is_none() {
            // What it would break comes first: he reads it before he presses.
            for used in self.used_by(&proposed.id, new.as_ref(), true) {
                if used.warn {
                    abilities.insert(0, used);
                } else {
                    abilities.push(used);
                }
            }
        }
        let names: std::collections::BTreeSet<&String> =
            new_files.keys().chain(old_files.keys()).collect();
        ShownApp {
            id: proposed.id.clone(),
            title: proposed.title.clone(),
            version: u64::try_from(proposed.version).unwrap_or_default(),
            base_version: proposed.base.and_then(|v| u64::try_from(v).ok()),
            sentence: proposed.sentence.clone(),
            hash: proposed.hash,
            removal: proposed.files.is_none(),
            abilities,
            added: change.added,
            dropped: change.dropped,
            files: names
                .into_iter()
                .filter(|name| {
                    proposed.files.is_none() || new_files.get(*name) != old_files.get(*name)
                })
                .map(|name| FileChange {
                    name: name.clone(),
                    text: new_files.get(name).cloned(),
                    old: old_files.get(name).cloned(),
                })
                .collect(),
            evidence: proposed.evidence,
        }
    }

    /// Where the data to take away is, and its app's id.
    fn kept_file(&self, of: Kept<'_>) -> Result<(PathBuf, String), String> {
        match of {
            Kept::App(id) => {
                self.running(id)?;
                Ok((self.data(id), id.to_owned()))
            }
            Kept::Aside(folder) => {
                let (at, id) = self.set_aside(folder)?;
                Ok((at.join(super::aside::DATA), id))
            }
        }
    }

    /// The data as one SQLite file, without waiting for a page.
    pub async fn export(self: &Arc<Self>, of: Kept<'_>) -> Result<Vec<u8>, String> {
        let (from, id) = self.kept_file(of)?;
        let file = self.reading(&id).await;
        let bench = self.bench()?;
        blocking(file, move || bench.exported(&from)).await
    }

    /// One table of it as CSV, with the comma decimal and the semicolon a French spreadsheet
    /// opens directly.
    pub async fn export_table(
        self: &Arc<Self>,
        of: Kept<'_>,
        table: &str,
    ) -> Result<String, String> {
        let (from, id) = self.kept_file(of)?;
        let file = self.reading(&id).await;
        let table = table.to_owned();
        blocking(file, move || Data::read(&from)?.csv(&table)).await
    }

    fn media(&self) -> PathBuf {
        self.dirs.data_dir.join("app-media")
    }

    /// `value` with the address of every picture replaced by a name of Bosco's own: the owner's
    /// browser never asks a stranger's server, which would learn when he looks. An address outside
    /// `origins`, those of the version shown, is never asked either: its picture is a word.
    pub(super) fn pictures(&self, mut value: Value, origins: &[String]) -> Value {
        fn walk(value: &mut Value, name: &mut impl FnMut(&str) -> String) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(|item| walk(item, name)),
                Value::Object(fields) => {
                    for (key, value) in fields.iter_mut() {
                        match value {
                            Value::String(url) if key == "image" => *url = name(url),
                            value => walk(value, name),
                        }
                    }
                }
                _ => {}
            }
        }
        let media = self.media();
        walk(&mut value, &mut |url| {
            if !url.starts_with("http") {
                // What a program writes itself is no picture of Bosco's.
                return String::new();
            }
            if !rules::within(origins, url) {
                return WITHHELD.to_owned();
            }
            use sha2::Digest;
            // The origins are part of the name: another version asks again, within its own.
            let picture = json!({"url": url, "origins": origins}).to_string();
            let key = hex::encode(sha2::Sha256::digest(picture.as_bytes()))[..32].to_owned();
            let path = media.join(format!("{key}.json"));
            if !path.exists() {
                let kept = crate::dirs::create_private(&media)
                    .map_err(std::io::Error::other)
                    .and_then(|()| fs::write(&path, &picture));
                if let Err(error) = kept {
                    tracing::warn!(%error, "a picture's address was not kept");
                }
            }
            format!("media:{key}")
        });
        value
    }

    /// The picture named `key`, fetched the first time it is looked at, inside the origins of the
    /// version that showed it, wherever its site sends.
    pub async fn picture(&self, key: &str) -> Option<(String, Vec<u8>)> {
        #[derive(serde::Deserialize)]
        struct Picture {
            url: String,
            origins: Vec<String>,
        }
        if key.len() != 32 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let dir = self.media();
        let (body, kind) = (
            dir.join(format!("{key}.bin")),
            dir.join(format!("{key}.kind")),
        );
        if let (Ok(body), Ok(kind)) = (fs::read(&body), fs::read_to_string(&kind)) {
            return Some((kind, body));
        }
        let picture = fs::read(dir.join(format!("{key}.json"))).ok()?;
        let picture: Picture = serde_json::from_slice(&picture).ok()?;
        if !rules::within(&picture.origins, &picture.url) {
            return None;
        }
        let door = reach::Door::Approved(&picture.origins);
        let answer = reach::get(&picture.url, &[], &door).await.ok()?;
        let said = answer
            .kind
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let shown = [
            "image/png",
            "image/jpeg",
            "image/webp",
            "image/gif",
            "image/avif",
        ];
        if !shown.contains(&said.as_str()) {
            return None;
        }
        let _ = fs::write(&body, &answer.body).and_then(|()| fs::write(&kind, &said));
        Some((said, answer.body))
    }
}

/// An app's proposal as the owner sees it now.
pub(crate) struct Offer {
    pub app: ShownApp,
    /// Each answer that accepts, with its button.
    pub choices: Vec<(String, &'static str)>,
    /// Why it can no longer be accepted as it is.
    pub blocked: Option<String>,
}

/// The button of the answer `option`, among `all` the proposal offers.
fn label(option: &str, all: &[String]) -> &'static str {
    let offers = |one: &str| all.iter().any(|option| option == one);
    match option {
        APPROVE_TRIED => "Approuver, avec les données déjà lues",
        APPROVE_KEPT => "Approuver, avec les données mises de côté",
        APPROVE_ERASE => "Retirer et effacer ses données",
        _ if offers(APPROVE_ERASE) => "Retirer, garder ses données de côté",
        _ if offers(APPROVE_KEPT) => "Approuver, en repartant de zéro",
        _ if offers(APPROVE_TRIED) => "Approuver, sans les données déjà lues",
        _ => "Approuver",
    }
}

/// The name of a picture whose address the owner has not approved; the page writes a word there.
const WITHHELD: &str = "media:withheld";

fn views(manifest: &Manifest) -> Vec<ViewItem> {
    manifest
        .views
        .iter()
        .filter_map(|view| {
            Some(ViewItem {
                held: false,
                html: view.html.is_some(),
                name: view.name.clone(),
                title: view.title.clone().unwrap_or_else(|| manifest.title.clone()),
                place: match view.place? {
                    Place::Bar => "bar",
                    Place::Today => "today",
                }
                .to_owned(),
                icon: manifest.icon.clone(),
                color: manifest.color.clone(),
            })
        })
        .collect()
}

fn drops(manifest: &Manifest) -> Vec<ToolItem> {
    manifest
        .tools
        .iter()
        .filter(|tool| tool.input.iter().any(|input| input.kind == Kind::File))
        .map(|tool| ToolItem {
            name: tool.name.clone(),
            label: tool.label.clone(),
            description: tool.description.clone(),
            fields: tool.input.iter().map(rules::Input::field).collect(),
        })
        .collect()
}
