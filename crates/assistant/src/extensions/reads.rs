//! What the owner reads of his extensions: the list, one extension, its card, its exports and the
//! pictures it names.

use super::*;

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
                let manifest = known
                    .version
                    .and_then(|_| self.running(&known.id).ok())
                    .map(|running| running.manifest);
                let title = manifest
                    .as_ref()
                    .map_or(known.title.clone(), |m| m.title.clone());
                ExtensionItem {
                    id: known.id,
                    state: state.to_owned(),
                    version: known.version.and_then(|v| u64::try_from(v).ok()),
                    reason: known.reason,
                    card_id: known.card_id,
                    views: manifest.as_ref().map(views).unwrap_or_default(),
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
            .map(|running| rules::abilities(&running.manifest, None))
            .unwrap_or_default();
        let data = self.data(id);
        let tables = if data.exists() {
            Data::open(&data)
                .map(|mut data| data.tables())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(Some(ExtensionDetail {
            item,
            abilities,
            tables,
            versions: self
                .engine
                .extension_versions(id)
                .map_err(|error| error.to_string())?,
            copies: copies_in(&self.copies(id)),
        }))
    }

    /// All a card of an extension shows; `None` when `card_id` is not one, or when what it shows
    /// is no longer what it was made of.
    pub fn card(&self, card_id: &str) -> Result<Option<ExtensionCard>, String> {
        let Some(proposed) = self
            .engine
            .proposed_extension(card_id)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let read = |files: &Option<Files>| {
            let files = files.as_ref()?;
            rules::read(&proposed.id, files).ok()
        };
        let (new, old) = (read(&proposed.files), read(&proposed.old));
        let has = new.as_ref().map(rules::rights).unwrap_or_default();
        let had = old.as_ref().map(rules::rights).unwrap_or_default();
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
        let names: std::collections::BTreeSet<&String> =
            new_files.keys().chain(old_files.keys()).collect();
        Ok(Some(ExtensionCard {
            card_id: proposed.card_id.clone(),
            id: proposed.id.clone(),
            title: proposed.title.clone(),
            version: u64::try_from(proposed.version).unwrap_or_default(),
            base_version: proposed.base.and_then(|v| u64::try_from(v).ok()),
            sentence: proposed.sentence.clone(),
            removal: proposed.files.is_none(),
            abilities: new
                .as_ref()
                .map(|m| rules::abilities(m, None))
                .unwrap_or_default(),
            added: if old.is_some() {
                apart(&has, &had)
            } else {
                Vec::new()
            },
            dropped: if new.is_some() {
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
        }))
    }

    /// The data of `id` as one SQLite file, without waiting for a page.
    pub async fn export(self: &Arc<Self>, id: &str) -> Result<Vec<u8>, String> {
        self.running(id)?;
        let _file = self.locks(id).file.read_owned().await;
        let (from, bench) = (self.data(id), self.bench()?);
        tokio::task::spawn_blocking(move || bench.exported(&from))
            .await
            .map_err(|_| "the export stopped".to_owned())?
    }

    /// One table of `id` as CSV, with the comma decimal and the semicolon a French spreadsheet
    /// opens directly.
    pub async fn export_table(self: &Arc<Self>, id: &str, table: &str) -> Result<String, String> {
        self.running(id)?;
        let _file = self.locks(id).file.read_owned().await;
        let (from, table) = (self.data(id), table.to_owned());
        tokio::task::spawn_blocking(move || Data::open(&from)?.csv(&table))
            .await
            .map_err(|_| "the export stopped".to_owned())?
    }

    fn media(&self) -> PathBuf {
        self.dirs.data_dir.join("extension-media")
    }

    /// `value` with the address of every picture replaced by a name of Bosco's own: the owner's
    /// browser never asks a stranger's server, which would learn when he looks.
    pub(super) fn pictures(&self, mut value: Value) -> Value {
        fn walk(value: &mut Value, name: &mut impl FnMut(&str) -> String) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(|item| walk(item, name)),
                Value::Object(fields) => {
                    for (key, value) in fields.iter_mut() {
                        match value {
                            Value::String(url) if key == "image" && url.starts_with("http") => {
                                *url = name(url);
                            }
                            value => walk(value, name),
                        }
                    }
                }
                _ => {}
            }
        }
        let media = self.media();
        walk(&mut value, &mut |url| {
            use sha2::Digest;
            let key = hex::encode(sha2::Sha256::digest(url.as_bytes()))[..32].to_owned();
            let path = media.join(format!("{key}.url"));
            if !path.exists() {
                let kept = crate::dirs::create_private(&media)
                    .map_err(std::io::Error::other)
                    .and_then(|()| fs::write(&path, url));
                if let Err(error) = kept {
                    tracing::warn!(%error, "a picture's address was not kept");
                }
            }
            format!("media:{key}")
        });
        value
    }

    /// The picture named `key`, fetched the first time it is looked at.
    pub async fn picture(&self, key: &str) -> Option<(String, Vec<u8>)> {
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
        let url = fs::read_to_string(dir.join(format!("{key}.url"))).ok()?;
        let answer = reach::get(&url, &[], &reach::Door::Public(&[]))
            .await
            .ok()?;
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

fn views(manifest: &Manifest) -> Vec<ViewItem> {
    manifest
        .views
        .iter()
        .filter_map(|view| {
            Some(ViewItem {
                name: view.name.clone(),
                title: view.title.clone().unwrap_or_else(|| manifest.title.clone()),
                place: match view.place? {
                    Place::Bar => "bar",
                    Place::Today => "today",
                }
                .to_owned(),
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
