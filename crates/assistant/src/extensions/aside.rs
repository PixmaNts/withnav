//! The data set aside: what the owner sees of it, takes away, erases, and brings back.
//!
//! `data/extensions-removed/<id>-<day>/data.sqlite` is one removal, or the data another one
//! replaced. Bringing it back is a card like any change: the data is made on a copy, the present
//! one goes to a folder of its own at the approval, and the folder brought back stays as it was.

use assistant_api::extension::{AsideItem, DataChange, DataEffect, Evidence};
use assistant_core::display::words;
use assistant_core::time::zone::Zone;
use serde::{Deserialize, Serialize};

use super::changes::lines;
use super::files::copy_unchanged;
use super::*;

const DATA: &str = "data.sqlite";
/// Beside the data set aside: which program it came from. 0.13.0 wrote none.
const ORIGIN: &str = "origin.json";

/// The version and the program the data set aside comes from: an id may be used again by another
/// program, which would then read what the former one kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Origin {
    version: i64,
    title: String,
    program: String,
}

/// The files that run or shape the data; the tests do neither.
fn program(files: &Files) -> String {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    for (name, text) in files {
        if !name.starts_with("tests/") {
            hash.update(format!("{name:?}{text:?}"));
        }
    }
    hex::encode(hash.finalize())
}

fn linked(at: &Path) -> bool {
    fs::symlink_metadata(at).is_ok_and(|found| found.is_symlink())
}

/// Whether `at` is a folder of its own holding files of its own: a link would lead to another
/// extension's data, or anywhere.
fn own(at: &Path) -> bool {
    let files = [
        DATA,
        "data.sqlite-wal",
        "data.sqlite-shm",
        "data.sqlite-journal",
        ORIGIN,
    ];
    fs::symlink_metadata(at).is_ok_and(|found| found.is_dir())
        && !files.iter().any(|name| linked(&at.join(name)))
}

fn origin(at: &Path) -> Option<Origin> {
    serde_json::from_slice(&fs::read(at.join(ORIGIN)).ok()?).ok()
}

/// The id in a folder's name, `<id>-2026-12-24T10h00h00`; nothing for any other name, so that no
/// request ever names a folder outside [`super::aside`].
pub(super) fn id_of(folder: &str) -> Option<&str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let id = folder.char_indices().find_map(|(at, _)| {
        let day = folder.get(at..at + 12)?.as_bytes();
        let dated = day.iter().zip(b"-dddd-dd-ddT").all(|(has, is)| match is {
            b'd' => has.is_ascii_digit(),
            is => has == is,
        });
        dated.then(|| &folder[..at])
    })?;
    (folder.chars().all(plain) && rules::valid_id(id)).then_some(id)
}

/// The day and hour in a folder's name.
fn day_of(folder: &str, id: &str) -> String {
    let at = folder.get(id.len() + 1..).unwrap_or_default();
    at.get(..19).unwrap_or(at).replace('h', ":")
}

/// When `folder` was set aside, as the owner reads it: to the second, and numbered when two fell
/// in one, or he would erase one for the other.
fn when(folder: &str, id: &str, zone: &dyn Zone) -> String {
    let at = day_of(folder, id);
    let day = words(at.get(..10).unwrap_or(&at), zone);
    let hour = at.get(11..).unwrap_or_default();
    match folder.get(id.len() + 21..) {
        Some(n) => format!("{day} à {hour} (n° {n})"),
        None => format!("{day} à {hour}"),
    }
}

fn size(at: &Path) -> u64 {
    let entries = fs::read_dir(at).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(found) if found.is_dir() => size(&entry.path()),
            Ok(found) => found.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Every step, row and waiting collection of the data at `path`: what a card of a return is
/// bound to.
pub(super) fn content(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    Data::read(path)?.fingerprint(&mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

impl Extensions {
    /// The folder `folder` names and its extension's id.
    fn set_aside(&self, folder: &str) -> Result<(PathBuf, String), String> {
        let gone = "Ces données ne sont plus gardées de côté.";
        let id = id_of(folder).ok_or(gone)?;
        let at = self.aside().join(folder);
        if !own(&at) {
            return Err(gone.to_owned());
        }
        Ok((at, id.to_owned()))
    }

    /// A name no folder set aside has yet: a removal and a return may fall in one second.
    pub(super) fn aside_name(&self, id: &str) -> String {
        let day = format!("{id}-{}", self.now()[..19].replace(':', "h"));
        let mut name = day.clone();
        let mut n = 1;
        while self.aside().join(&name).exists() {
            n += 1;
            name = format!("{day}-{n}");
        }
        name
    }

    /// All that is set aside, the newest first. Blocking.
    pub fn aside_list(&self) -> Result<Vec<AsideItem>, String> {
        let known = self.list()?;
        let folders = match fs::read_dir(self.aside()) {
            Ok(folders) => folders,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("les données de côté ne se lisent pas : {error}")),
        };
        let mut all = Vec::new();
        for entry in folders.flatten() {
            let folder = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = id_of(&folder) else { continue };
            let at = entry.path();
            if !own(&at) {
                continue;
            }
            let former = self.former(id)?;
            let from = origin(&at);
            let there = known
                .iter()
                .find(|item| item.id == id && item.version.is_some());
            let mut data = Data::read(&at.join(DATA)).ok();
            all.push(AsideItem {
                id: id.to_owned(),
                version: from
                    .as_ref()
                    .and_then(|from| u64::try_from(from.version).ok()),
                title: from.map_or_else(|| id.to_owned(), |from| from.title),
                at: day_of(&folder, id),
                size: size(&at),
                tables: data.as_mut().map(Data::tables).unwrap_or_default(),
                state: there.map_or("none", |item| item.state.as_str()).to_owned(),
                reason: there.and_then(|item| item.reason.clone()),
                back: former
                    .filter(|_| there.is_none())
                    .and_then(|former| u64::try_from(former).ok()),
                folder,
            });
        }
        all.sort_by(|a, b| (&b.at, &b.folder).cmp(&(&a.at, &a.folder)));
        Ok(all)
    }

    /// The last version of `id` he approved that Bosco can still read.
    fn former(&self, id: &str) -> Result<Option<i64>, String> {
        let versions = self.engine.extension_versions(id);
        let mut approved: Vec<i64> = versions
            .map_err(|error| error.to_string())?
            .iter()
            .filter(|version| version.state == "approved")
            .filter_map(|version| i64::try_from(version.version).ok())
            .collect();
        approved.sort_unstable();
        Ok(approved.into_iter().rev().find(|version| {
            let old = self.engine.extension_version(id, *version);
            old.ok().flatten().is_some_and(|old| readable(old).is_ok())
        }))
    }

    /// The record of where the data of `id` comes from, under version `version`.
    pub(super) fn origin_of(&self, id: &str, version: i64) -> Option<Origin> {
        let old = self.engine.extension_version(id, version).ok()??;
        let running = readable(old).ok()?;
        Some(Origin {
            version,
            program: program(&running.files),
            title: running.manifest.title,
        })
    }

    /// Writes `from` beside the data in the folder `at`; without one, none stays there.
    pub(super) fn keep_origin(at: &Path, from: Option<&Origin>) -> Result<(), String> {
        let at = at.join(ORIGIN);
        match from {
            Some(from) => {
                let text = serde_json::to_vec(from).map_err(|error| error.to_string())?;
                crate::private_file::write_private(&at, &text)
            }
            None => {
                let _ = fs::remove_file(at);
                Ok(())
            }
        }
    }

    /// What the card of a return says of where the data comes from and where it could go.
    fn told_of(&self, at: &Path, version: &Running) -> Vec<DataChange> {
        let say = |text: String, warn| DataChange {
            text,
            warn,
            ..DataChange::default()
        };
        let mut told = Vec::new();
        match origin(at) {
            Some(from) => {
                told.push(say(
                    format!(
                        "Ces données viennent de « {} », version {}.",
                        assistant_core::display::visible(&from.title),
                        from.version
                    ),
                    false,
                ));
                if from.program != program(&version.files) {
                    told.push(say(
                        "Le programme en service n’est pas celui d’où viennent ces données : c’est lui qui les lira.".to_owned(),
                        true,
                    ));
                }
            }
            None => told.push(say(
                "L’origine de ces données est inconnue : Bosco n’a pas noté de quel programme elles viennent.".to_owned(),
                true,
            )),
        }
        let models = |persona: &str| self.engine.persona_model(persona);
        let all = rules::abilities(&version.manifest, &version.tools, &models);
        let about = if all.iter().any(|ability| ability.about == "risk") {
            "risk"
        } else {
            "none"
        };
        told.extend(
            all.into_iter()
                .filter(|ability| ability.about == about)
                .map(|ability| say(ability.text, ability.warn)),
        );
        told
    }

    /// The data set aside in `folder` as one SQLite file.
    pub async fn aside_export(self: &Arc<Self>, folder: &str) -> Result<Vec<u8>, String> {
        let (at, id) = self.set_aside(folder)?;
        let file = self.locks(&id).file.read_owned().await;
        let bench = self.bench()?;
        holding(file, async {
            blocking(move || {
                let to = bench.path("export.sqlite");
                copy_unchanged(&at.join(DATA), &to)?;
                fs::read(to).map_err(|error| error.to_string())
            })
            .await
        })
        .await
        .map_err(|_| "the export stopped".to_owned())?
    }

    /// One table of it as CSV.
    pub async fn aside_table(
        self: &Arc<Self>,
        folder: &str,
        table: &str,
    ) -> Result<String, String> {
        let (at, id) = self.set_aside(folder)?;
        let file = self.locks(&id).file.read_owned().await;
        let table = table.to_owned();
        let work = move || Data::read(&at.join(DATA))?.csv(&table);
        holding(file, async { blocking(work).await })
            .await
            .map_err(|_| "the export stopped".to_owned())?
    }

    /// Erases it for good: the owner's press alone, never a model's.
    pub async fn aside_erase(self: &Arc<Self>, folder: &str) -> Result<(), String> {
        let (_, id) = self.set_aside(folder)?;
        let file = self.locks(&id).file.write_owned().await;
        let (this, folder) = (Arc::clone(self), folder.to_owned());
        holding(file, async {
            blocking(move || {
                let (at, _) = this.set_aside(&folder)?;
                // A backup under way copies a whole folder or none of it.
                let _moment = Moment::shared(&this.root()).map_err(|error| error.to_string())?;
                fs::remove_dir_all(at)
                    .map_err(|error| format!("Ces données n’ont pas pu être effacées : {error}"))
            })
            .await
            .map_err(|_| "l’effacement s’est arrêté".to_owned())?
        })
        .await
    }

    /// Makes at `next` what the data in `folder` would be under `version`, and tells what that
    /// replaces. The card is made of it, and the approval does it again. Blocking; the caller
    /// holds the file.
    pub(super) fn bring_back(
        &self,
        version: (&str, &Files),
        folder: &str,
        next: &Path,
    ) -> Result<DataEffect, String> {
        let (id, files) = version;
        let (at, of) = self.set_aside(folder)?;
        if of != id {
            return Err("Ces données sont celles d’une autre extension.".to_owned());
        }
        let schema = files.get(SCHEMA).map_or("", String::as_str);
        let steps = rules::steps(schema)?;
        let manifest = rules::read(id, files).map_err(|faults| unreadable(&faults))?;
        erase(next);
        copy_unchanged(&at.join(DATA), next)?;
        let (had, mut waiting) = {
            let data = Data::existing(next)?;
            (data.applied()?, data.waiting()?)
        };
        if had.len() > steps.len() {
            erase(next);
            return Err("Ces données ont une forme plus récente que celle que la version en service connaît : Bosco ne les remet pas.".to_owned());
        }
        if had.iter().zip(&steps).any(|(had, now)| had != now) {
            erase(next);
            return Err("Les étapes déjà appliquées à ces données diffèrent de celles de la version en service : Bosco ne les remet pas.".to_owned());
        }
        let done = Data::open(next)?.migrate(schema);
        done.map_err(|why| {
            format!("Ces données ne peuvent pas prendre la forme de la version en service : {why}")
        })?;
        // The counts, what waits and the digest all come from one copy of the present data: a
        // rendez-vous may write between two readings.
        let bench = self.bench()?;
        let live = bench.path("present.sqlite");
        copy(&self.data(id), &live)?;
        waiting += Data::read(&live)?.waiting()?;
        use sha2::Digest;
        let digest = sha2::Sha256::digest(content(&at.join(DATA))? + &content(&live)?);

        let (now, back) = (Data::read(&live)?.tables(), Data::open(next)?.tables());
        let change = |text: String, warn| DataChange {
            text,
            warn,
            ..DataChange::default()
        };
        let mut names: Vec<&String> = now.iter().chain(&back).map(|(name, _)| name).collect();
        names.sort();
        names.dedup();
        let count = |tables: &[(String, i64)], name: &String| {
            let found = tables.iter().find(|(known, _)| known == name);
            lines(found.map_or(0, |(_, rows)| *rows))
        };
        let mut changes: Vec<DataChange> = names
            .into_iter()
            .map(|name| {
                let (old, new) = (count(&now, name), count(&back, name));
                let many = if old.ends_with('s') { "s" } else { "" };
                let text = format!("« {name} » : {old} aujourd’hui, remplacée{many} par {new}.");
                change(text, true)
            })
            .collect();
        if had.len() < steps.len() {
            changes.push(change("Elles viennent d’une forme plus ancienne : Bosco leur applique, sur une copie, les étapes de la version en service.".to_owned(), false));
        }
        changes.push(change(
            "Les données d’aujourd’hui sont mises de côté à leur tour, pas effacées.".to_owned(),
            false,
        ));
        if waiting > 0 {
            changes.push(change(
                if waiting > 1 {
                    format!("{waiting} collectes en attente ne seront pas publiées.")
                } else {
                    "1 collecte en attente ne sera pas publiée.".to_owned()
                },
                true,
            ));
        }
        if !manifest.meetings.is_empty() {
            changes.push(change("Les rendez-vous gardent leur heure. Ce qu’ils ont signalé depuis que ces données ont été mises de côté pourra être signalé de nouveau.".to_owned(), false));
        }
        Data::open(next)?.keep_bookkeeping(&live)?;
        Ok(DataEffect {
            title: "Ce que ce retour remplace".to_owned(),
            changes,
            digest: Some(hex::encode(digest)),
        })
    }

    /// Puts a card before the owner that brings `folder` back; the card's id.
    pub async fn propose_restore(self: &Arc<Self>, folder: &str) -> Result<String, String> {
        self.send_restore(folder, None)
            .await
            .map(|(card_id, _)| card_id)
    }

    /// The same, in the conversation that asked; the card's id and version.
    pub(super) async fn send_restore(
        self: &Arc<Self>,
        folder: &str,
        conversation: Option<String>,
    ) -> Result<(String, i64), String> {
        let new = self.prepared_restore(folder, conversation).await?;
        self.send(new).await
    }

    /// What the card of that return holds.
    pub(super) async fn prepared_restore(
        self: &Arc<Self>,
        folder: &str,
        conversation: Option<String>,
    ) -> Result<assistant_engine::extensions::NewExtension, String> {
        let (_, id) = self.set_aside(folder)?;
        self.catch_up(&id).await?;
        let file = self.locks(&id).file.read_owned().await;
        let (version, data) = holding(file, async {
            let known = self.engine.active_extension(&id);
            if known.map_err(|error| error.to_string())?.is_none() {
                return Err("L’extension n’est pas en service : demandez au Coordinateur de la réécrire, ou revenez à une version d’avant, puis redemandez ses données.".to_owned());
            }
            let version = self.serving(&id)?;
            let (this, folder) = (Arc::clone(self), folder.to_owned());
            blocking(move || {
                let bench = this.bench()?;
                let next = bench.path("back.sqlite");
                let mut data = this.bring_back((&version.id, &version.files), &folder, &next)?;
                let (at, _) = this.set_aside(&folder)?;
                data.changes.splice(0..0, this.told_of(&at, &version));
                Ok::<_, String>((version, data))
            })
            .await
            .map_err(|_| "la préparation s’est arrêtée".to_owned())?
        })
        .await?;
        let (_, zone) = self.engine.owner_zone();
        Ok(assistant_engine::extensions::NewExtension {
            sentence: format!(
                "Remet les données gardées de côté le {}.",
                when(folder, &id, zone)
            ),
            id,
            title: version.manifest.title,
            files: Some(version.files),
            tools: version.tools,
            trial: None,
            evidence: Evidence {
                data: Some(data),
                ..Evidence::default()
            },
            options: vec![assistant_engine::cards::APPROVE.to_owned()],
            conversation,
            aside: Some(folder.to_owned()),
            prepared_on: Some(version.version),
        })
    }
}
