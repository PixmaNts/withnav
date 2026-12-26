//! An approval, on the side of the data: the next file made on a copy, put in place once the engine
//! has recorded the owner's answer; and the cards that go back to a version or take one away.
//!
//! The file made ready is named by its version, `next-<v>.sqlite`, or `swap-<v>.sqlite` when the
//! data in place is to be set aside: a stop between the answer and the rename leaves all the start
//! needs to finish it.

use assistant_api::extension::{DataEffect, Evidence};

use super::*;

impl Extensions {
    /// Makes the data of `approval` beside the one in place. Blocking; the caller holds the file.
    fn make(&self, approval: &Approval) -> Result<(), String> {
        let id = approval.id.as_str();
        let Some(files) = &approval.files else {
            return Ok(());
        };
        crate::dirs::create_private(&self.dir(id)).map_err(|error| error.to_string())?;
        let schema = files.get(SCHEMA).map_or("", String::as_str);
        let next = if approval.aside.is_some() {
            self.swap(id, approval.version)
        } else {
            self.next(id, approval.version)
        };
        erase(&next);
        if let Some(folder) = &approval.aside {
            self.bring_back((id, files), folder, &next)
                .inspect_err(|_| erase(&next))?;
        } else if approval.base.is_some() {
            let effect = self.follow(id, &self.data(id), schema, &next)?;
            // Compared again on the data of now: he approved the sentences of the card, and a row
            // that came since could go too, or stay when he read that it goes.
            if effect.and_then(|effect| effect.digest) != approval.compared {
                erase(&next);
                return Err("Vos données ont changé depuis cette carte : elle ne dit plus exactement ce qui serait retiré ou modifié. Rien n’a été fait : demandez une nouvelle carte.".to_owned());
            }
        } else {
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
            shaped(&next, schema)?;
        }
        Data::open(&next)?.set_version(approval.version)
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
            let live = self.data(&version.id);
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

    /// What the owner's answer leaves to do on the files, once the engine has recorded it.
    fn follow_answer(&self, approval: &Approval) -> Result<(), String> {
        let id = approval.id.as_str();
        if approval.files.is_some() {
            return self.put_in_place(id, approval.version);
        }
        crate::apps::forget(&self.dirs.data_dir, id)?;
        self.troubles().retain(|(of, _), _| of != id);
        let dir = self.dir(id);
        if dir.exists() {
            let gone = if approval.option == APPROVE_ERASE {
                fs::remove_dir_all(&dir)
            } else {
                let aside = self.aside();
                crate::dirs::create_private(&aside).map_err(|error| error.to_string())?;
                fs::rename(&dir, aside.join(self.aside_name(id)))
            };
            gone.map_err(|error| error.to_string())?;
        }
        drafts::forget(&self.dirs, id);
        Ok(())
    }

    /// Puts in place the data made ready for version `version`, the one the owner approved; nothing
    /// when none waits. Blocking; the caller holds the file.
    pub(super) fn put_in_place(&self, id: &str, version: i64) -> Result<(), String> {
        let words = |error: std::io::Error| error.to_string();
        let (next, swap) = (self.next(id, version), self.swap(id, version));
        if next.exists() {
            let kept = self.kept(id, version)?;
            replace(&next, &self.data(id), Some(&kept)).map_err(words)?;
            drafts::forget(&self.dirs, id);
        } else if swap.exists() {
            // Gone already when a stop fell between the two renames: no empty folder is made.
            let aside = if self.data(id).exists() {
                let to = self.aside().join(self.aside_name(id));
                crate::dirs::create_private(&to).map_err(|error| error.to_string())?;
                Some(to.join("data.sqlite"))
            } else {
                None
            };
            replace(&swap, &self.data(id), aside.as_deref()).map_err(words)?;
        } else {
            return Ok(());
        }
        let _ = fs::remove_file(self.dir(id).join("shown.json"));
        Ok(())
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
    approval: Approval,
    _draft: OwnedMutexGuard<()>,
    _write: OwnedMutexGuard<()>,
    _file: OwnedRwLockWriteGuard<()>,
    _moment: Moment,
}

impl Prepared for Ready {
    fn commit(self: Box<Self>) {
        if let Err(why) = self.extensions.follow_answer(&self.approval) {
            tracing::error!(
                id = self.approval.id,
                why,
                "the files of an approved extension did not follow; the next start puts its data in place"
            );
        }
    }
}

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
                extensions.make(&approval)?;
                Ok::<_, String>(Ready {
                    extensions,
                    approval,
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
