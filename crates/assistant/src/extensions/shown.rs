//! What an app's views show: the last reading of each, and the keys its page of the bar calls new.
//!
//! `shown.json` keeps those readings. A view only reads; a failed reading leaves the last good
//! display, dated. Who asks decides when a view is read again: the `match` of `show`.

use std::collections::{BTreeMap, BTreeSet};

use assistant_api::apps::AppsSeen;
use assistant_core::extension::{Access, PROGRAM};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use super::*;

/// The least a failed reading waits before the bar tries it again, in seconds.
const AFTER_FAILURE: i64 = 15 * 60;

/// Who asks for a view.
enum Asker {
    /// The owner, or Bosco for him; `again` when he asks to read it anew.
    Opening { again: bool },
    /// The bar, every minute, for its badges.
    Bar,
}

/// The last reading of a view.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Last {
    /// What it showed, and the version it was read on.
    #[serde(flatten)]
    shown: ViewShown,
    /// When it was read, in seconds.
    read: i64,
    /// The writes the data had then, and those among them of workflows.
    calls: i64,
    workflows: i64,
    /// It named something new once: from then on the bar reads it too.
    news: bool,
}

impl Extensions {
    /// One view as the owner opens it.
    pub async fn view(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        again: bool,
    ) -> Result<ViewShown, String> {
        self.show(id, name, with, Asker::Opening { again }).await
    }

    /// The keys each page of the bar names as new now. No model is called.
    pub async fn news(self: &Arc<Self>) -> Result<BTreeMap<String, Vec<String>>, String> {
        let mut reading = JoinSet::new();
        for item in self.list()? {
            if item.state != "active" {
                continue;
            }
            for view in item.views.into_iter().filter(|view| view.place == "bar") {
                let (this, id) = (Arc::clone(self), item.id.clone());
                reading.spawn(async move {
                    // One reading for the badges at a time: devices asking together share it.
                    let one = this.locks(&id).news;
                    let _one = one.lock().await;
                    let shown = this.show(&id, &view.name, &Map::new(), Asker::Bar).await;
                    (format!("{id}/{}", view.name), shown)
                });
            }
        }
        let read = reading.join_all().await;
        Ok(read
            .into_iter()
            .filter_map(|(page, shown)| Some((page, shown.ok()?.new?)))
            .collect())
    }

    async fn show(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        asker: Asker,
    ) -> Result<ViewShown, String> {
        let file = Arc::new(self.reading(id).await);
        let app = self.serving(id)?;
        let view = app
            .manifest
            .view(name)
            .ok_or_else(|| format!("elle n’a pas de vue « {name} »"))?;
        let args = arguments(&view.input, with).map_err(|faults| faults.join(" ; "))?;
        let data = Data::existing(&self.data(id))?;
        let (calls, workflows) = (data.calls(), data.written_by_workflows());
        drop(data);

        let path = self.dir(id).join("shown.json");
        let key = format!("{name} {args}");
        let last = kept(&path).remove(&key).unwrap_or_default();
        let version = u64::try_from(app.version).unwrap_or_default();
        let read = self.engine.current_time_ms() / 1000;
        let young = |within: i64| (0..within).contains(&(read - last.read));
        let unchanged = last.shown.version == version && last.calls == calls;
        let failed = last.shown.error.is_some();
        let keep_last = match asker {
            // A view without a rhythm is read at each opening, and a failure is tried again.
            Asker::Opening { again } => {
                !again && !failed && unchanged && view.every.is_some_and(young)
            }
            // The bar asks every minute: a site must not be asked as often.
            Asker::Bar => {
                let source = app.files.get(PROGRAM).map_or("", String::as_str);
                // What a workflow wrote is not sent outside by the bar: it waits for the owner.
                let waits_for_him =
                    last.workflows != workflows && held(&app.manifest, source, name);
                let not_yet = if failed {
                    young(view.every.unwrap_or_default().max(AFTER_FAILURE))
                        || view.every.is_none() && unchanged
                } else {
                    unchanged && view.every.is_none_or(young)
                };
                !last.news || waits_for_him || not_yet
            }
        };
        if keep_last {
            return Ok(last.shown);
        }

        let call = Call::new(&app, name, args, self.now(), None);
        let data = self.data(id);
        let world = Real::new(self, &call, &data, false).await;
        let done = self.run(call, data, world, Arc::clone(&file)).await;
        let made = done.result.and_then(|mut value| {
            let data = check::page_data(&mut value, Some(view))?;
            let value = self.pictures(value, &app.manifest.reach.fetch);
            Ok(ViewShown {
                version,
                display: check::shown(&value, &app.manifest)?,
                new: check::news(&value)?,
                data,
                at: Some(self.now()),
                error: None,
            })
        });
        let entry = Last {
            news: last.news || made.as_ref().is_ok_and(|shown| shown.new.is_some()),
            shown: made.unwrap_or_else(|why| ViewShown {
                version,
                error: Some(why),
                ..last.shown
            }),
            read,
            calls,
            workflows,
        };
        keep(&path, key, entry.clone());
        Ok(entry.shown)
    }

    /// Keeps the keys a page showed, if the version that showed them is still the one there: an
    /// old device answering after a removal would bring the erased keys back. The data is held as
    /// for a reading, so that no removal passes between the check and the write.
    pub(crate) async fn seen(
        &self,
        opened: &AppsSeen,
        there: impl FnOnce() -> Option<BTreeSet<String>>,
    ) -> Result<bool, String> {
        // Only a view of an extension names keys.
        let Some((id, _)) = opened.page.split_once('/') else {
            return Ok(true);
        };
        let _file = self.reading(id).await;
        let shows = self
            .running(id)
            .is_ok_and(|app| u64::try_from(app.version) == Ok(opened.version));
        if !shows {
            return Ok(true);
        }
        crate::apps::mark_seen(&self.dirs.data_dir, opened, there)
    }
}

/// Whether the view `name` is not read by itself after a workflow wrote: an extension a workflow
/// writes in, and a view that can reach outside, by its code or by the pictures Bosco fetches for
/// it. What a step kept could leave in an address with nobody acting.
pub(super) fn held(manifest: &Manifest, source: &str, name: &str) -> bool {
    manifest
        .tools
        .iter()
        .any(|tool| tool.workflow == Some(Access::Write))
        && (!manifest.reach.fetch.is_empty() || rules::reaches_outside(source, name).is_some())
}

/// The readings kept at `path`, by view and inputs.
fn kept(path: &Path) -> BTreeMap<String, Last> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Keeps a reading. Losing one costs a reading, so a failure is only logged.
fn keep(path: &Path, key: String, entry: Last) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = kept(path);
    if all.len() > 60 {
        // Which views name something new is not forgotten with the displays.
        all.retain(|_, entry| entry.news);
        if all.len() > 60 {
            all.clear();
        }
    }
    all.insert(key, entry);
    let staged = path.with_extension("new");
    let written = serde_json::to_vec(&all)
        .map_err(std::io::Error::other)
        .and_then(|text| fs::write(&staged, text))
        .and_then(|()| fs::rename(&staged, path));
    if let Err(error) = written {
        tracing::warn!(%error, "the display of an extension was not kept");
    }
}
