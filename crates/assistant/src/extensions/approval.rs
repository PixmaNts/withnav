//! An approval, on the side of the data: the next file made on a copy, put in place once the engine
//! has recorded the owner's answer; and the cards that go back to a version or take one away.

use assistant_api::extension::{DataEffect, Evidence};
use serde::{Deserialize, Serialize};

use super::aside::Origin;
use super::*;

/// What the engine's record of an approval leaves to do on the files, written before it answers.
/// The engine and the files cannot change in one step: at a stop between them, this says what was
/// under way, and the version the engine holds says whether he approved it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Unfinished {
    version: i64,
    work: Work,
    /// Where the data about to be set aside comes from.
    #[serde(default)]
    from: Option<Origin>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Work {
    /// The data made ready takes the place of the one there, which is kept.
    Put,
    /// The same, and the one there is set aside under this name.
    Swap(String),
    /// The folder is set aside under this name.
    Aside(String),
    /// The folder goes for good.
    Erase,
}

const UNFINISHED: &str = ".unfinished-";

fn unfinished_at(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{UNFINISHED}{id}.json"))
}

fn write_down(root: &Path, id: &str, todo: &Unfinished) -> std::io::Result<()> {
    use std::io::Write;
    let to = unfinished_at(root, id);
    let staged = to.with_extension("new");
    let mut file = fs::File::create(&staged)?;
    file.write_all(&serde_json::to_vec(todo)?)?;
    file.sync_all()?;
    fs::rename(&staged, &to)?;
    // The name of the file too must be there after a power cut.
    fs::File::open(root)?.sync_all()
}

impl Extensions {
    /// Makes the data of `approval` beside the one in place. Blocking; the caller holds the file.
    fn make(&self, approval: &Approval) -> Result<(), String> {
        let id = approval.id.as_str();
        let Some(files) = &approval.files else {
            return Ok(());
        };
        crate::dirs::create_private(&self.dir(id)).map_err(|error| error.to_string())?;
        let schema = files.get(SCHEMA).map_or("", String::as_str);
        let next = self.next(id, approval.version);
        erase(&next);
        if let Some(folder) = &approval.aside {
            let data = self
                .bring_back((id, files), folder, &next)
                .inspect_err(|_| {
                    erase(&next);
                })?;
            if data.digest != approval.compared {
                erase(&next);
                return Err("Vos données, ou celles gardées de côté, ont changé depuis cette carte. Rien n’a été fait : demandez une nouvelle carte.".to_owned());
            }
            return Ok(());
        }
        if approval.base.is_some() {
            let effect = self.follow(id, &self.data(id), schema, &next)?;
            // Compared again on the data of now: he approved the sentences of the card, and a row
            // that came since could go too, or stay when he read that it goes.
            if effect.and_then(|effect| effect.digest) != approval.compared {
                erase(&next);
                return Err("Vos données ont changé depuis cette carte : elle ne dit plus exactement ce qui serait retiré ou modifié. Rien n’a été fait : demandez une nouvelle carte.".to_owned());
            }
            return Ok(());
        }
        if approval.option == APPROVE_TRIED {
            const CHANGED: &str = "Les données déjà lues ne sont plus celles que cette carte vous a montrées. Rien n’a changé : redemandez la carte au Coordinateur, ou approuvez sans les données déjà lues.";
            let frozen = approval.trial.as_deref().ok_or(CHANGED)?;
            let from = drafts::proposed(&self.dirs, id, frozen);
            fs::copy(&from, &next).map_err(|_| CHANGED)?;
            if digest(&next)? != frozen {
                erase(&next);
                return Err(CHANGED.to_owned());
            }
        }
        shaped(&next, schema)
    }

    /// Makes at `next` the data a version with this `schema` would have, from the owner's at
    /// `live`, and tells what that changes; nothing when the version knows the data as it is. The
    /// card is made of it on a copy, and the approval does it again. Blocking.
    fn follow(
        &self,
        id: &str,
        live: &Path,
        schema: &str,
        next: &Path,
    ) -> Result<Option<DataEffect>, String> {
        let steps = rules::steps(schema)?.len();
        let had = Data::existing(live)?.applied()?.len();
        let (_, zone) = self.engine.owner_zone();
        if had <= steps {
            copy(live, next)?;
            shaped(next, schema)?;
            if had == steps {
                return Ok(None);
            }
            return Ok(Some(changes::compare(live, next, zone)?.of_a_change()));
        }
        let old = self.copy_with(id, steps).ok_or(
            "Il n’y a plus de copie des données dans la forme que cette version connaît ; demandez plutôt une nouvelle version sans ce qui ne va pas.",
        )?;
        copy(&old, next)?;
        shaped(next, schema)?;
        let name = old.file_name().unwrap_or_default().to_string_lossy();
        let day = name.get(..10).unwrap_or_default();
        let compared = changes::compare(live, next, zone)?;
        Ok(Some(compared.of_a_return(day, zone)))
    }

    /// What putting `version` in service now would do to the owner's data, tried on a copy of it.
    pub(super) async fn forecast(
        self: &Arc<Self>,
        version: &Running,
    ) -> Result<Option<DataEffect>, String> {
        let file = self.locks(&version.id).file.read_owned().await;
        holding(file, async {
            let live = self.live(&version.id)?;
            let (this, version) = (Arc::clone(self), version.clone());
            blocking(move || {
                // His buttons go on writing meanwhile: both sides come from one copy.
                let bench = this.bench()?;
                let (before, after) = (bench.path("before.sqlite"), bench.path("after.sqlite"));
                drop(Data::existing(&live)?);
                copy(&live, &before)?;
                this.follow(&version.id, &before, version.schema(), &after)
            })
            .await
            .map_err(|_| "la comparaison des données s’est arrêtée".to_owned())?
        })
        .await
    }

    /// Writes down what `approval` will do to the files once the engine has recorded it.
    fn announce(&self, approval: &Approval) -> Result<(), String> {
        let work = if approval.aside.is_some() {
            Work::Swap(self.aside_name(&approval.id))
        } else if approval.files.is_some() {
            Work::Put
        } else if approval.option == APPROVE_ERASE {
            Work::Erase
        } else {
            Work::Aside(self.aside_name(&approval.id))
        };
        let todo = Unfinished {
            version: approval.version,
            work,
            from: approval
                .base
                .and_then(|base| self.origin_of(&approval.id, base)),
        };
        write_down(&self.root(), &approval.id, &todo)
            .map_err(|error| format!("Bosco n’a pas pu noter ce qu’il va faire : {error}"))
    }

    /// The extensions something was under way for.
    pub(super) fn unfinished_ids(&self) -> Vec<String> {
        let names = fs::read_dir(self.root()).into_iter().flatten().flatten();
        names
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter_map(|name| {
                let id = name.strip_prefix(UNFINISHED)?.strip_suffix(".json")?;
                Some(id.to_owned())
            })
            .collect()
    }

    /// What was under way for `id`, and whether the owner's approval of it is recorded.
    fn unfinished(&self, id: &str) -> Result<Option<(Unfinished, bool)>, String> {
        let bytes = match fs::read(unfinished_at(&self.root(), id)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let todo: Unfinished = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let approved = self.engine.approved_extension(id);
        let approved = approved.map_err(|error| error.to_string())? == Some(todo.version);
        Ok(Some((todo, approved)))
    }

    /// Refuses to touch the data of `id` while an approval is not finished on it.
    pub(super) fn settled(&self, id: &str) -> Result<(), String> {
        match self.unfinished(id)? {
            Some((_, true)) => {
                Err("Bosco n’a pas fini de mettre en place ce que vous avez approuvé".to_owned())
            }
            _ => Ok(()),
        }
    }

    /// Finishes what is left for `id`, alone on its data; at once when nothing is.
    pub(super) async fn catch_up(self: &Arc<Self>, id: &str) -> Result<(), String> {
        if self.unfinished(id)?.is_none() {
            return Ok(());
        }
        let locks = self.locks(id);
        let write = locks.write.lock_owned().await;
        let file = locks.file.write_owned().await;
        let (this, name) = (Arc::clone(self), id.to_owned());
        holding((write, file), async {
            blocking(move || this.finish(&name)).await
        })
        .await
        .unwrap_or_else(|_| Err("la mise en place s’est arrêtée".to_owned()))
        .map_err(|why| {
            format!("Bosco n’a pas fini de mettre en place ce que vous avez approuvé : {why}")
        })
    }

    /// Does what [`Unfinished`] says for `id` when its approval is recorded, and drops what was
    /// made ready when it is not. Each part may be done already: a stop in the middle leaves the
    /// rest to the next time. Blocking; the caller holds the file.
    pub(super) fn finish(&self, id: &str) -> Result<(), String> {
        let Some((todo, approved)) = self.unfinished(id)? else {
            return Ok(());
        };
        let root = self.root();
        let words = |error: std::io::Error| error.to_string();
        let _moment = Moment::shared(&root).map_err(words)?;
        let dir = self.dir(id);
        if approved {
            if matches!(todo.work, Work::Aside(_) | Work::Erase) {
                crate::apps::forget(&self.dirs.data_dir, id)?;
                self.troubles().retain(|(of, _), _| of != id);
            }
            match &todo.work {
                Work::Put => {
                    let next = self.next(id, todo.version);
                    if next.exists() {
                        let kept = self.kept(id, todo.version)?;
                        replace(&next, &self.data(id), Some(&kept)).map_err(words)?;
                    }
                    let _ = fs::remove_file(dir.join("shown.json"));
                }
                Work::Swap(name) => {
                    let next = self.next(id, todo.version);
                    if next.exists() {
                        let to = self.aside().join(name);
                        crate::dirs::create_private(&to).map_err(|error| error.to_string())?;
                        Self::keep_origin(&to, todo.from.as_ref())?;
                        // Stopped between the two moves, the one there is gone already and this
                        // only puts the new one in.
                        replace(&next, &self.data(id), Some(&to.join("data.sqlite")))
                            .map_err(words)?;
                    }
                    let _ = fs::remove_file(dir.join("shown.json"));
                }
                Work::Aside(name) if dir.exists() => {
                    let aside = self.aside();
                    crate::dirs::create_private(&aside).map_err(|error| error.to_string())?;
                    Self::keep_origin(&dir, todo.from.as_ref())?;
                    fs::rename(&dir, aside.join(name)).map_err(words)?;
                }
                Work::Erase if dir.exists() => fs::remove_dir_all(&dir).map_err(words)?,
                Work::Aside(_) | Work::Erase => {}
            }
            if !matches!(todo.work, Work::Swap(_)) {
                drafts::forget(&self.dirs, id);
            }
        }
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("next-") {
                let _ = fs::remove_file(entry.path());
            }
        }
        fs::remove_file(unfinished_at(&root, id)).map_err(words)
    }

    /// The newest kept copy of the data that has had exactly `steps` steps.
    fn copy_with(&self, id: &str, steps: usize) -> Option<PathBuf> {
        let copies = self.copies(id);
        copies_in(&copies)
            .into_iter()
            .rev()
            .map(|name| copies.join(name))
            .find(|path| {
                Data::open(path)
                    .and_then(|data| data.applied())
                    .is_ok_and(|had| had.len() == steps)
            })
    }

    /// Version `version` of `id`, to be proposed again with the tools it was approved with, and what
    /// its card shows of the data.
    pub(super) async fn going_back(
        self: &Arc<Self>,
        id: &str,
        version: i64,
    ) -> Result<(Running, Evidence), String> {
        let now = self
            .engine
            .active_extension(id)
            .map_err(|error| error.to_string())?;
        if now.is_some_and(|now| now.version == version) {
            return Err(format!("la version {version} est déjà en service"));
        }
        let old = self
            .engine
            .extension_version(id, version)
            .map_err(|error| error.to_string())?
            .filter(|old| !old.files.is_empty())
            .ok_or_else(|| format!("il n’y a pas de version {version}"))?;
        let approved = self
            .engine
            .extension_versions(id)
            .map_err(|error| error.to_string())?
            .iter()
            .any(|known| i64::try_from(known.version) == Ok(version) && known.state == "approved");
        if !approved {
            return Err(format!("vous n’avez jamais approuvé la version {version}"));
        }
        let old = readable(old)?;
        // A removed one is installed again: there is no data in place to tell of.
        let in_service = self.engine.active_extension(id);
        let data = match in_service.map_err(|error| error.to_string())? {
            Some(_) => self.forecast(&old).await?,
            None => None,
        };
        let evidence = Evidence {
            data,
            ..Evidence::default()
        };
        Ok((old, evidence))
    }

    /// What the card of a removal shows, whoever asked for it.
    pub(super) fn leaving(&self) -> Evidence {
        Evidence {
            data: Some(changes::removal(&self.aside())),
            ..Evidence::default()
        }
    }

    /// Puts a card before the owner that brings version `version` back; the card's id.
    pub async fn propose_back(self: &Arc<Self>, id: &str, version: i64) -> Result<String, String> {
        let (old, evidence) = self.going_back(id, version).await?;
        self.send(assistant_engine::extensions::NewExtension {
            id: id.to_owned(),
            title: old.manifest.title,
            files: Some(old.files),
            tools: old.tools,
            trial: None,
            sentence: format!("Revient à la version {version}."),
            evidence,
            options: vec![assistant_engine::cards::APPROVE.to_owned()],
            aside: None,
            prepared_on: None,
            conversation: None,
        })
        .await
        .map(|(card_id, _)| card_id)
    }

    /// Puts a card before the owner that takes `id` away, its data set aside or erased as he
    /// answers; the card's id.
    pub async fn propose_removal(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let known = self
            .list()?
            .into_iter()
            .find(|item| item.id == id && item.version.is_some());
        let title = known.ok_or("cette extension n’est pas en service")?.title;
        self.send(assistant_engine::extensions::NewExtension {
            id: id.to_owned(),
            title,
            files: None,
            tools: Pins::new(),
            trial: None,
            sentence: "Ses pages et ses cartes disparaissent.".to_owned(),
            evidence: self.leaving(),
            options: vec![
                assistant_engine::cards::APPROVE.to_owned(),
                APPROVE_ERASE.to_owned(),
            ],
            aside: None,
            prepared_on: None,
            conversation: None,
        })
        .await
        .map(|(card_id, _)| card_id)
    }
}

/// Gives the data at `at` the steps of `schema` it has not had.
fn shaped(at: &Path, schema: &str) -> Result<(), String> {
    let done = Data::open(at)?.migrate(schema);
    done.map(|_| ()).map_err(|why| {
        format!("Vos données ne peuvent pas prendre cette forme, rien n’a changé : {why}")
    })
}

/// An approval whose data is ready: it holds every call of the extension, and a backup, until the
/// engine has answered.
struct Ready {
    extensions: Arc<Extensions>,
    id: String,
    _draft: OwnedMutexGuard<()>,
    _write: OwnedMutexGuard<()>,
    _file: OwnedRwLockWriteGuard<()>,
    _moment: Moment,
}

impl Prepared for Ready {
    fn commit(self: Box<Self>) {
        if let Err(why) = self.extensions.finish(&self.id) {
            tracing::error!(
                id = self.id,
                why,
                "the data of an approved extension did not follow yet; nothing runs on it until it does"
            );
        }
    }
}
// Dropped without a commit, what was made ready stays with its note: the answer may still be on its
// way into the engine when the request that carried it is gone. The next use of the extension reads
// what the engine recorded, and finishes it or drops it.

/// The engine's port, over the host's extensions.
pub(crate) struct Port(pub Weak<Extensions>);

impl ExtensionHost for Port {
    fn prepare(&self, approval: Approval) -> PreparedFuture<'_> {
        Box::pin(async move {
            let extensions = self.0.upgrade().ok_or("Bosco s’arrête")?;
            let locks = extensions.locks(&approval.id);
            let draft = locks.draft.lock_owned().await;
            let write = locks.write.lock_owned().await;
            let file = locks.file.write_owned().await;
            // The guards go with the work and come back with what it made: see `blocking`.
            let made = blocking(move || {
                let root = extensions.root();
                crate::dirs::create_private(&root).map_err(|error| error.to_string())?;
                let moment = Moment::shared(&root).map_err(|error| error.to_string())?;
                extensions.finish(&approval.id)?;
                extensions.make(&approval)?;
                extensions.announce(&approval)?;
                Ok::<_, String>(Ready {
                    extensions,
                    id: approval.id,
                    _draft: draft,
                    _write: write,
                    _file: file,
                    _moment: moment,
                })
            });
            let ready = made.await.map_err(|_| "la préparation s’est arrêtée")??;
            Ok(Box::new(ready) as Box<dyn Prepared>)
        })
    }
}
