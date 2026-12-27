//! An approval, on the side of the data: the next file made on a copy, put in place once the engine
//! has recorded the owner's answer; and the proposals that go back to a version or take one away.
//!
//! The file made ready is named by its version, `next-<v>.sqlite`: a stop between the answer and
//! the rename leaves all the start needs to finish it.

use assistant_api::extension::{DataEffect, Evidence, ShownExtension};
use assistant_engine::extensions::{APPROVE, APPROVE_ERASE, APPROVE_KEPT, NewExtension};

use super::proposal::install_options;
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
        let next = self.next(id, approval.version);
        erase(&next);
        if approval.option == APPROVE_KEPT {
            let folder = approval.aside.as_deref().unwrap_or_default();
            self.take_back(id, files, folder, &next)
                .inspect_err(|_| erase(&next))?;
        } else if approval.base.is_some() {
            let effect = self.follow(id, &self.data(id), schema, &next)?;
            // Compared again on the data of now: he approved the sentences he read, and a row that
            // came since could go too, or stay when he read that it goes.
            if effect.and_then(|effect| effect.digest) != approval.compared {
                erase(&next);
                return Err("Vos données viennent de changer : relisez ce que cette version y retire ou y modifie, puis répondez à nouveau. Rien n’a été fait.".to_owned());
            }
        } else {
            if approval.option == APPROVE_TRIED {
                const CHANGED: &str = "Les données déjà lues ne sont plus celles que cette proposition vous a montrées. Rien n’a changé : redemandez-la au Coordinateur, ou approuvez sans les données déjà lues.";
                let frozen = approval.trial.as_deref().ok_or(CHANGED)?;
                let from = drafts::proposed(&self.dirs, id, frozen);
                fs::copy(&from, &next).map_err(|_| CHANGED)?;
            }
            shaped(&next, schema)?;
        }
        Data::open(&next)?.set_version(approval.version)
    }

    /// Makes at `next` the data a version with this `schema` would have, from the owner's at
    /// `live`, and tells what that changes; nothing when the version knows the data as it is. The
    /// proposal is made of it on a copy, and the approval does it again. Blocking.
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
        let file = self.reading(&version.id).await;
        let live = self.data(&version.id);
        let (this, version) = (Arc::clone(self), version.clone());
        blocking(file, move || {
            // His buttons go on writing meanwhile: both sides come from one copy.
            let bench = this.bench()?;
            let (before, after) = (bench.path("before.sqlite"), bench.path("after.sqlite"));
            drop(Data::existing(&live)?);
            copy(&live, &before)?;
            this.follow(&version.id, &before, version.schema(), &after)
        })
        .await
        .map_err(|_| "la comparaison des données s’est arrêtée".to_owned())?
    }

    /// Accepts the proposal `id` with `choice`, one of its answers, `read` being what he was
    /// shown of it.
    pub(crate) async fn accept(
        &self,
        id: &str,
        choice: &str,
        read: &ShownExtension,
    ) -> Result<(), String> {
        let data = read.evidence.data.as_ref();
        let compared = data.and_then(|data| data.digest.clone());
        let accepted = self.engine.accept_extension(id, choice, compared).await;
        accepted.map_err(|error| error.to_string())?
    }

    /// What the owner's answer leaves to do on the files, once the engine has recorded it.
    fn follow_answer(&self, approval: &Approval) -> Result<(), String> {
        let id = approval.id.as_str();
        if approval.files.is_some() {
            return self.put_in_place(id, approval.version);
        }
        self.put_away(id, approval.option == APPROVE_ERASE)
    }

    /// Takes the data of a removed app out of the way, erased or set aside as he chose. Done
    /// again at the start for one a stop left in place.
    pub(super) fn put_away(&self, id: &str, erased: bool) -> Result<(), String> {
        crate::apps::forget(&self.dirs.data_dir, id)?;
        let dir = self.dir(id);
        if dir.exists() {
            let gone = if erased {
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
        let next = self.next(id, version);
        if !next.exists() {
            return Ok(());
        }
        let kept = self.kept(id, version)?;
        replace(&next, &self.data(id), Some(&kept)).map_err(|error| error.to_string())?;
        drafts::forget(&self.dirs, id);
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

    /// The proposal that puts version `version` of `id` in service again, with the tools it was
    /// approved with. For a removed app, its data set aside in `named`, or else the newest this
    /// version can read, is one of the two choices.
    pub(super) async fn going_back(
        self: &Arc<Self>,
        id: &str,
        version: i64,
        named: Option<&str>,
        sentence: &str,
        conversation: Option<String>,
    ) -> Result<NewExtension, String> {
        let now = self
            .engine
            .active_extension(id)
            .map_err(|error| error.to_string())?;
        if now.as_ref().is_some_and(|now| now.version == version) {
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
            .any(|known| i64::try_from(known.version) == Ok(version) && known.state == "accepted");
        if !approved {
            return Err(format!("vous n’avez jamais approuvé la version {version}"));
        }
        let old = readable(old)?;
        let (aside, data) = if now.is_some() {
            (None, self.forecast(&old).await?)
        } else {
            let file = self.reading(id).await;
            let (this, old, named) = (Arc::clone(self), old.clone(), named.map(str::to_owned));
            let kept = blocking(file, move || {
                this.kept_data(&old.id, &old.files, named.as_deref())
            })
            .await
            .map_err(|_| "la préparation s’est arrêtée".to_owned())??;
            kept.unzip()
        };
        Ok(NewExtension {
            id: id.to_owned(),
            title: old.manifest.title,
            options: install_options(aside.is_some(), None),
            files: Some(old.files),
            tools: old.tools,
            trial: None,
            sentence: sentence.to_owned(),
            evidence: Evidence {
                data,
                ..Evidence::default()
            },
            aside,
            conversation,
        })
    }

    /// What the proposal of a removal shows, whoever asked for it.
    pub(super) fn leaving(&self) -> Evidence {
        Evidence {
            data: Some(changes::removal(&self.aside())),
            ..Evidence::default()
        }
    }

    /// Proposes to bring version `version` back; the proposal's id.
    pub async fn propose_back(self: &Arc<Self>, id: &str, version: i64) -> Result<String, String> {
        let sentence = format!("Revient à la version {version}.");
        let new = self.going_back(id, version, None, &sentence, None).await?;
        self.send(new).await.map(|(proposal, _)| proposal)
    }

    /// Proposes to take `id` away, its data set aside or erased as he answers; the proposal's
    /// id.
    pub(super) fn removing(
        &self,
        id: &str,
        sentence: &str,
        conversation: Option<String>,
    ) -> Result<NewExtension, String> {
        let known = self
            .list()?
            .into_iter()
            .find(|item| item.id == id && item.version.is_some());
        let title = known.ok_or("cette extension n’est pas en service")?.title;
        Ok(NewExtension {
            id: id.to_owned(),
            title,
            files: None,
            tools: Pins::new(),
            trial: None,
            sentence: sentence.to_owned(),
            evidence: self.leaving(),
            options: vec![APPROVE.to_owned(), APPROVE_ERASE.to_owned()],
            aside: None,
            conversation,
        })
    }

    pub async fn propose_removal(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let new = self.removing(id, "Ses pages disparaissent.", None)?;
        self.send(new).await.map(|(proposal, _)| proposal)
    }
}

/// Gives the data at `at` the steps of `schema` it has not had.
fn shaped(at: &Path, schema: &str) -> Result<(), String> {
    let done = Data::open(at)?.migrate(schema);
    done.map(|_| ()).map_err(|why| {
        format!("Vos données ne peuvent pas prendre cette forme, rien n’a changé : {why}")
    })
}

/// An approval whose data is ready: it holds every call of the extension until the engine has
/// answered.
struct Ready {
    extensions: Arc<Extensions>,
    approval: Approval,
    _draft: Draft,
    _write: OwnedMutexGuard<()>,
    _file: OwnedRwLockWriteGuard<()>,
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
            let draft = extensions.drafting(&approval.id).await;
            let (write, file) = extensions.alone(&approval.id).await;
            // The guards go with the work and come back with what it made: see `blocking`.
            let made = blocking((), move || {
                extensions.make(&approval)?;
                Ok::<_, String>(Ready {
                    extensions,
                    approval,
                    _draft: draft,
                    _write: write,
                    _file: file,
                })
            });
            let ready = made.await.map_err(|_| "la préparation s’est arrêtée")??;
            Ok(Box::new(ready) as Box<dyn Prepared>)
        })
    }
}
