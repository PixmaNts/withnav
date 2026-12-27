//! What the owner reads of his extensions: the list, one extension, what a proposal shows, its
//! exports and the pictures it names.

use super::shown::held;
use super::*;
use assistant_core::extension::Access;
use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_KEPT, ProposedExtension};

impl Extensions {
    /// Every extension in service, suspended or proposed.
    pub fn list(&self) -> Result<Vec<ExtensionItem>, String> {
        let known = self
            .engine
            .known_extensions()
            .map_err(|error| error.to_string())?;
        Ok(known
            .into_iter()
            .map(|known| {
                let state = match (known.version, known.suspended) {
                    (None, _) => "proposed",
                    (_, true) => "suspended",
                    _ => "active",
                };
                let running = known.version.and_then(|_| self.running(&known.id).ok());
                let meetings = running
                    .as_ref()
                    .map_or_else(Vec::new, |running| self.meetings(running));
                let source = running
                    .as_ref()
                    .and_then(|running| running.files.get(PROGRAM).cloned());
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
                ExtensionItem {
                    written,
                    meetings,
                    id: known.id,
                    state: state.to_owned(),
                    version: known.version.and_then(|v| u64::try_from(v).ok()),
                    reason: known.reason,
                    proposal: known.proposal,
                    views: manifest
                        .as_ref()
                        .zip(source.as_deref())
                        .map(|(manifest, source)| {
                            let mut all = views(manifest);
                            for view in &mut all {
                                view.held = held(manifest, source, &view.name);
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

    pub fn detail(&self, id: &str) -> Result<Option<ExtensionDetail>, String> {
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
        Ok(Some(ExtensionDetail {
            item,
            abilities,
            tables,
            versions: self
                .engine
                .extension_versions(id)
                .map_err(|error| error.to_string())?,
            copies: copies_in(&self.copies(id)),
            silenced: self.silenced(id)?,
        }))
    }

    /// `None` when nothing of it writes to him.
    fn silenced(&self, id: &str) -> Result<Option<bool>, String> {
        let writes = self.running(id).is_ok_and(|running| {
            running
                .manifest
                .meetings
                .iter()
                .any(|meeting| meeting.writes)
        });
        if !writes {
            return Ok(None);
        }
        let silenced = self.engine.silenced(id);
        silenced.map(Some).map_err(|error| error.to_string())
    }

    /// The owner silences its messages, or takes them again; its rendez-vous go on either way.
    pub async fn silence(&self, id: &str, silenced: bool) -> Result<(), String> {
        self.serving(id)?;
        let done = self.engine.silence_extension(id, silenced).await;
        done.map_err(|error| error.to_string())
    }

    /// What the open proposal `id` offers now: the change to his data is read on the data of now,
    /// the workflows and models are those of now. `None` when it is no app's proposal.
    pub(crate) async fn offered(self: &Arc<Self>, id: &str) -> Result<Option<Offer>, String> {
        let proposed = self.engine.proposed_extension(id);
        let Some(mut proposed) = proposed.map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        let active = self.engine.active_extension(&proposed.id);
        let active = active.map_err(|error| error.to_string())?;
        let mut blocked = (active.map(|active| active.version) != proposed.base)
            .then(|| "la version en service a changé depuis qu’elle a été proposée".to_owned());
        if let (None, Some(_), Some(files)) = (&blocked, proposed.base, &proposed.files) {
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

    fn shown(&self, proposed: ProposedExtension) -> ExtensionCard {
        let read = |files: &Option<Files>| {
            let files = files.as_ref()?;
            rules::read(&proposed.id, files).ok()
        };
        let (new, old) = (read(&proposed.files), read(&proposed.old));
        let rights = |manifest: &Option<Manifest>, tools: &Pins| {
            let manifest = manifest.as_ref();
            manifest
                .map(|manifest| rules::rights(manifest, tools))
                .unwrap_or_default()
        };
        let has = rights(&new, &proposed.tools);
        let had = rights(&old, &proposed.old_tools);
        let apart = |all: &[String], from: &[String]| -> Vec<String> {
            all.iter()
                .filter(|right| !from.contains(right))
                .cloned()
                .collect()
        };
        let (new_files, old_files) = (
            proposed.files.clone().unwrap_or_default(),
            proposed.old.clone().unwrap_or_default(),
        );
        let models = |persona: &str| self.engine.persona_model(persona);
        let names: std::collections::BTreeSet<&String> =
            new_files.keys().chain(old_files.keys()).collect();
        ExtensionCard {
            id: proposed.id.clone(),
            title: proposed.title.clone(),
            version: u64::try_from(proposed.version).unwrap_or_default(),
            base_version: proposed.base.and_then(|v| u64::try_from(v).ok()),
            sentence: proposed.sentence.clone(),
            hash: proposed.hash,
            removal: proposed.files.is_none(),
            abilities: new
                .as_ref()
                .map(|manifest| {
                    let mut all = rules::abilities(manifest, &proposed.tools, &models);
                    if let Some(old) = &old {
                        all.splice(0..0, rules::renamed_meetings(old, manifest));
                    }
                    if let Some(old) = &old
                        && let Some(warning) =
                            rules::changed_program((old, &old_files), (manifest, &new_files))
                    {
                        all.insert(0, warning);
                    }
                    // What it would break comes first: he reads it before he presses.
                    for used in self.used_by(&proposed.id, Some(manifest), true) {
                        if used.warn {
                            all.insert(0, used);
                        } else {
                            all.push(used);
                        }
                    }
                    all
                })
                .unwrap_or_else(|| {
                    if proposed.files.is_none() {
                        self.used_by(&proposed.id, None, true)
                    } else {
                        Vec::new()
                    }
                }),
            added: if let (Some(old), Some(new)) = (&old, &new) {
                let mut added = apart(&has, &had);
                added.extend(rules::changed_meetings(old, new).0);
                added
            } else if old.is_some() {
                apart(&has, &had)
            } else {
                Vec::new()
            },
            dropped: if let (Some(old), Some(new)) = (&old, &new) {
                let mut dropped = apart(&had, &has);
                dropped.extend(rules::changed_meetings(old, new).1);
                dropped
            } else if new.is_some() {
                apart(&had, &has)
            } else {
                Vec::new()
            },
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

    /// The data of `id` as one SQLite file, without waiting for a page.
    pub async fn export(self: &Arc<Self>, id: &str) -> Result<Vec<u8>, String> {
        self.running(id)?;
        let file = self.reading(id).await;
        let (from, bench) = (self.data(id), self.bench()?);
        blocking(file, move || bench.exported(&from))
            .await
            .map_err(|_| "the export stopped".to_owned())?
    }

    /// One table of `id` as CSV, with the comma decimal and the semicolon a French spreadsheet
    /// opens directly.
    pub async fn export_table(self: &Arc<Self>, id: &str, table: &str) -> Result<String, String> {
        self.running(id)?;
        let file = self.reading(id).await;
        let (from, table) = (self.data(id), table.to_owned());
        let work = move || Data::existing(&from)?.csv(&table);
        blocking(file, work)
            .await
            .map_err(|_| "the export stopped".to_owned())?
    }

    fn media(&self) -> PathBuf {
        self.dirs.data_dir.join("extension-media")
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
    pub app: ExtensionCard,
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
