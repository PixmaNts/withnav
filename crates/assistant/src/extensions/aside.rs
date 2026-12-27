//! The data set aside: what the owner sees of it, takes away, erases, and takes back.
//!
//! `data/extensions-removed/<id>-<day>/data.sqlite` is one removal. It is taken back only as the
//! app is installed again: a copy is brought to the version's shape, and the folder stays as it is.

use assistant_api::extension::{AsideItem, DataChange, DataEffect};
use assistant_core::display::words;
use assistant_core::time::zone::Zone;

use super::changes::lines;
use super::files::copy_unchanged;
use super::*;

const DATA: &str = "data.sqlite";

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

impl Extensions {
    /// The folder `folder` names and its extension's id.
    pub(super) fn set_aside(&self, folder: &str) -> Result<(PathBuf, String), String> {
        let gone = "Ces données ne sont plus gardées de côté.";
        let id = id_of(folder).ok_or(gone)?;
        let at = self.aside().join(folder);
        if !at.is_dir() {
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
            if !at.is_dir() {
                continue;
            }
            let former = self.former(id)?;
            let there = known
                .iter()
                .find(|item| item.id == id && item.version.is_some());
            let mut data = Data::read(&at.join(DATA)).ok();
            let version = data.as_ref().and_then(Data::version);
            all.push(AsideItem {
                id: id.to_owned(),
                version: version.and_then(|version| u64::try_from(version).ok()),
                title: version
                    .and_then(|version| self.titled(id, version))
                    .unwrap_or_else(|| id.to_owned()),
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
            .filter(|version| version.state == "accepted")
            .filter_map(|version| i64::try_from(version.version).ok())
            .collect();
        approved.sort_unstable();
        Ok(approved.into_iter().rev().find(|version| {
            let old = self.engine.extension_version(id, *version);
            old.ok().flatten().is_some_and(|old| readable(old).is_ok())
        }))
    }

    fn titled(&self, id: &str, version: i64) -> Option<String> {
        let old = self.engine.extension_version(id, version).ok()??;
        Some(readable(old).ok()?.manifest.title)
    }

    /// The data set aside in `folder` as one SQLite file.
    pub async fn aside_export(self: &Arc<Self>, folder: &str) -> Result<Vec<u8>, String> {
        let (at, id) = self.set_aside(folder)?;
        let file = self.reading(&id).await;
        let bench = self.bench()?;
        blocking(file, move || {
            let to = bench.path("export.sqlite");
            copy_unchanged(&at.join(DATA), &to)?;
            fs::read(to).map_err(|error| error.to_string())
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
        let file = self.reading(&id).await;
        let table = table.to_owned();
        let work = move || Data::read(&at.join(DATA))?.csv(&table);
        blocking(file, work)
            .await
            .map_err(|_| "the export stopped".to_owned())?
    }

    /// Erases it for good: the owner's press alone, never a model's.
    pub async fn aside_erase(self: &Arc<Self>, folder: &str) -> Result<(), String> {
        let (_, id) = self.set_aside(folder)?;
        let file = self.alone(&id).await;
        let (this, folder) = (Arc::clone(self), folder.to_owned());
        blocking(file, move || {
            let (at, _) = this.set_aside(&folder)?;
            fs::remove_dir_all(at)
                .map_err(|error| format!("Ces données n’ont pas pu être effacées : {error}"))
        })
        .await
        .map_err(|_| "l’effacement s’est arrêté".to_owned())?
    }

    /// Makes at `next` the data a version of `id` with these `files` has from the data in
    /// `folder`, and tells what that holds. Blocking.
    pub(super) fn take_back(
        &self,
        id: &str,
        files: &Files,
        folder: &str,
        next: &Path,
    ) -> Result<DataEffect, String> {
        let (at, of) = self.set_aside(folder)?;
        if of != id {
            return Err("Ces données sont celles d’une autre extension.".to_owned());
        }
        let schema = files.get(SCHEMA).map_or("", String::as_str);
        let steps = rules::steps(schema)?;
        erase(next);
        copy_unchanged(&at.join(DATA), next)?;
        let had = Data::existing(next)?.applied()?;
        if had.len() > steps.len() {
            erase(next);
            return Err("Ces données ont une forme plus récente que celle que cette version connaît : Bosco ne les reprend pas.".to_owned());
        }
        if had.iter().zip(&steps).any(|(had, now)| had != now) {
            erase(next);
            return Err("Les étapes déjà appliquées à ces données diffèrent de celles de cette version : Bosco ne les reprend pas.".to_owned());
        }
        let done = Data::open(next)?.migrate(schema);
        done.map_err(|why| {
            format!("Ces données ne peuvent pas prendre la forme de cette version : {why}")
        })?;
        let line = |text: String| DataChange {
            text,
            ..DataChange::default()
        };
        let mut changes: Vec<DataChange> = Data::read(next)?
            .tables()
            .into_iter()
            .map(|(name, rows)| line(format!("« {name} » : {}.", lines(rows))))
            .collect();
        if had.len() < steps.len() {
            changes.push(line("Elles viennent d’une forme plus ancienne : Bosco leur applique, sur une copie, les étapes de cette version.".to_owned()));
        }
        changes.push(line(
            "Si vous repartez de zéro, elles restent de côté.".to_owned(),
        ));
        let (_, zone) = self.engine.owner_zone();
        Ok(DataEffect {
            title: format!(
                "Les données mises de côté le {}, si vous les reprenez",
                when(folder, id, zone)
            ),
            changes,
            digest: None,
        })
    }

    /// The set-aside data the owner may take back as a version of `id` with these `files` is put in
    /// service again: the folder `named`, or else the newest this version can read. Blocking.
    pub(super) fn kept_data(
        &self,
        id: &str,
        files: &Files,
        named: Option<&str>,
    ) -> Result<Option<(String, DataEffect)>, String> {
        let bench = self.bench()?;
        let next = bench.path("back.sqlite");
        if let Some(folder) = named {
            let effect = self.take_back(id, files, folder, &next)?;
            return Ok(Some((folder.to_owned(), effect)));
        }
        let all = self.aside_list()?;
        Ok(all
            .into_iter()
            .filter(|item| item.id == id)
            .find_map(|item| {
                let effect = self.take_back(id, files, &item.folder, &next).ok()?;
                Some((item.folder, effect))
            }))
    }

    /// Proposes to install the app of `folder` again, with that data as one of his two choices;
    /// the proposal's id.
    pub async fn propose_restore(self: &Arc<Self>, folder: &str) -> Result<String, String> {
        let (_, id) = self.set_aside(folder)?;
        if self.approved(&id)? {
            return Err("L’extension est en service : ses données de côté se téléchargent ou s’effacent, et ne se reprennent que lorsque vous la remettez.".to_owned());
        }
        let version = self.former(&id)?.ok_or(
            "Bosco n’a plus de version de cette extension qu’il sache lire : demandez au Coordinateur de la réécrire.",
        )?;
        let sentence = format!("Revient à la version {version}.");
        let new = self.going_back(&id, version, Some(folder), &sentence, None);
        self.send(new.await?)
            .await
            .map(|(question_id, _)| question_id)
    }
}
