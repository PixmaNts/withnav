//! An approval, on the side of the data: the next file made on a copy, put in place once the engine
//! has recorded the owner's answer; and the cards that go back to a version or take one away.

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
        let steps = rules::steps(schema)?;
        if approval.base.is_some() {
            let live = self.data(id);
            let had = Data::open(&live)?.applied()?;
            if had.len() > steps.len() {
                let old = self.copy_with(id, steps.len()).ok_or(
                    "Il n’y a plus de copie des données dans la forme que cette version connaît.",
                )?;
                copy(&old, &next)?;
            } else {
                copy(&live, &next)?;
            }
        } else if approval.option == APPROVE_TRIED {
            copy(&drafts::proposed(&self.dirs, id, approval.version), &next)?;
        }
        Data::open(&next)?.migrate(schema).map_err(|why| {
            format!("Vos données ne peuvent pas prendre cette forme, rien n’a changé : {why}")
        })?;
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

    /// The title and the files of version `version` of `id`, to be proposed again, and what that
    /// would take from the data: nothing when the version knows today's data, else the rows added
    /// since the copy it can read, counted table by table.
    pub(super) fn going_back(
        &self,
        id: &str,
        version: i64,
    ) -> Result<(String, Files, Vec<String>), String> {
        let now = self
            .engine
            .active_extension(id)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("il n’y a pas d’extension « {id} » en service"))?;
        if now.version == version {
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
        let steps = rules::steps(old.schema())?;
        let mut data = Data::open(&self.data(id))?;
        let had = data.applied()?;
        if steps.len() >= had.len() {
            return Ok((old.manifest.title, old.files, Vec::new()));
        }
        let copy = self.copy_with(id, steps.len()).ok_or(
            "il n’y a plus de copie des données dans la forme que cette version connaît ; demandez plutôt une nouvelle version sans ce qui ne va pas",
        )?;
        let name = copy
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let day = name.get(..10).unwrap_or_default().to_owned();
        let before: HashMap<String, i64> = Data::open(&copy)?.tables().into_iter().collect();
        let mut losses = vec![format!(
            "Cette version ne connaît pas la forme actuelle des données : elles reviennent à leur copie du {day}. Les données d’aujourd’hui sont mises de côté, pas effacées."
        )];
        for (table, rows) in data.tables() {
            match before.get(&table) {
                None => losses.push(format!(
                    "« {table} » : ses {rows} lignes ne seront plus lues."
                )),
                Some(had) if *had != rows => losses.push(format!(
                    "« {table} » : {rows} lignes aujourd’hui, {had} dans la copie."
                )),
                Some(_) => {}
            }
        }
        Ok((old.manifest.title, old.files, losses))
    }

    /// Puts a card before the owner that brings version `version` back; the card's id.
    pub async fn propose_back(self: &Arc<Self>, id: &str, version: i64) -> Result<String, String> {
        let (title, files, losses) = self.going_back(id, version)?;
        self.send(assistant_engine::extensions::NewExtension {
            id: id.to_owned(),
            title,
            files: Some(files),
            sentence: format!("Revient à la version {version}."),
            evidence: assistant_api::extension::Evidence {
                losses,
                ..Default::default()
            },
            options: vec![assistant_engine::cards::APPROVE.to_owned()],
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
            sentence: "Ses pages et ses cartes disparaissent.".to_owned(),
            evidence: assistant_api::extension::Evidence::default(),
            options: vec![
                assistant_engine::cards::APPROVE.to_owned(),
                APPROVE_ERASE.to_owned(),
            ],
            conversation: None,
        })
        .await
        .map(|(card_id, _)| card_id)
    }

    /// What the approval recorded by the engine changes in the folders.
    fn activated(&self, approval: &Approval) {
        let id = approval.id.as_str();
        let done = if approval.files.is_some() {
            self.running(id).and_then(|running| self.settle(&running))
        } else if approval.option == APPROVE_ERASE {
            fs::remove_dir_all(self.dir(id)).map_err(|error| error.to_string())
        } else {
            let aside = self.dirs.data_dir.join("extensions-removed");
            let to = aside.join(format!("{id}-{}", self.now()[..19].replace(':', "h")));
            crate::dirs::create_private(&aside)
                .map_err(|error| error.to_string())
                .and_then(|()| fs::rename(self.dir(id), to).map_err(|error| error.to_string()))
        };
        if let Err(why) = done {
            // Finished at the next start: the next data file is still beside the old one.
            tracing::error!(
                id,
                why,
                "the data of an approved extension did not follow yet"
            );
        }
        drafts::forget(&self.dirs, id);
    }
}

/// An approval whose data is ready: it holds every call of the extension, and a backup, until the
/// engine has answered.
struct Ready {
    extensions: Arc<Extensions>,
    approval: Approval,
    _write: OwnedMutexGuard<()>,
    _file: OwnedRwLockWriteGuard<()>,
    _moment: Moment,
    done: bool,
}

impl Prepared for Ready {
    fn commit(mut self: Box<Self>) {
        self.extensions.activated(&self.approval);
        self.done = true;
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        if !self.done {
            let next = self
                .extensions
                .next(&self.approval.id, self.approval.version);
            erase(&next);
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
            let write = locks.write.lock_owned().await;
            let file = locks.file.write_owned().await;
            let made = tokio::task::spawn_blocking(move || {
                let root = extensions.root();
                crate::dirs::create_private(&root).map_err(|error| error.to_string())?;
                let moment = Moment::shared(&root).map_err(|error| error.to_string())?;
                extensions.make(&approval)?;
                Ok::<_, String>((extensions, approval, moment))
            });
            let (extensions, approval, moment) =
                made.await.map_err(|_| "la préparation s’est arrêtée")??;
            Ok(Box::new(Ready {
                extensions,
                approval,
                _write: write,
                _file: file,
                _moment: moment,
                done: false,
            }) as Box<dyn Prepared>)
        })
    }
}
