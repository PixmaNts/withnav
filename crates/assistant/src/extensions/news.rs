//! What the pages of the bar call new, for their badges.

use assistant_core::extension::PROGRAM;
use std::collections::{BTreeMap, BTreeSet};

use assistant_api::apps::AppsSeen;
use tokio::task::JoinSet;

use super::*;

/// The least a failed reading waits before the bar tries it again, in seconds.
const AFTER_FAILURE: i64 = 15 * 60;

impl Extensions {
    /// The keys each page of the bar names as new now. Only a view that has named some at one of
    /// the owner's readings is run again, and no model is called.
    pub async fn news(self: &Arc<Self>) -> Result<BTreeMap<String, Vec<String>>, String> {
        let mut reading = JoinSet::new();
        for item in self.list()? {
            if item.state != "active" {
                continue;
            }
            for view in item.views.into_iter().filter(|view| view.place == "bar") {
                let (this, id) = (Arc::clone(self), item.id.clone());
                reading.spawn(async move {
                    let new = this.news_of(&id, &view.name).await;
                    (format!("{id}/{}", view.name), new)
                });
            }
        }
        let read = reading.join_all().await;
        Ok(read
            .into_iter()
            .filter_map(|(page, new)| Some((page, new?)))
            .collect())
    }

    /// Keeps the keys a page showed, if the installation that showed them is still the one there:
    /// an old device answering after a removal would bring the erased keys back. The data is held
    /// as for a reading, so that no removal passes between the check and the write.
    pub(crate) async fn seen(
        self: &Arc<Self>,
        opened: &AppsSeen,
        there: impl FnOnce() -> Option<BTreeSet<String>>,
    ) -> Result<bool, String> {
        // Only a view of an extension names keys.
        let Some((id, _)) = opened.page.split_once('/') else {
            return Ok(true);
        };
        if !rules::valid_id(id) {
            return Ok(true);
        }
        let _file = self.locks(id).file.read_owned().await;
        let install = self
            .live(id)
            .and_then(|path| Data::existing(&path)?.install());
        if install.ok().as_ref() != Some(&opened.install) {
            return Ok(true);
        }
        crate::apps::mark_seen(&self.dirs.data_dir, opened, there)
    }

    /// A view with a rhythm is read by that rhythm. One without is read at each opening of its
    /// page, so here it is read again only when its data changed: the bar asks every minute, and
    /// its site must not be asked as often.
    async fn news_of(self: &Arc<Self>, id: &str, name: &str) -> Option<Vec<String>> {
        let one = self.locks(id).news;
        let _one = one.lock().await;
        let version = self.serving(id).ok()?;
        let view = version.manifest.view(name)?;
        let args = arguments(&view.input, &Map::new()).ok()?;
        let had = shown_before(&self.dir(id).join("shown.json"))[format!("{name} {args}")].clone();
        if had["news"] != true {
            return None;
        }
        let data = Data::existing(&self.data(id)).ok()?;
        let source = version.files.get(PROGRAM).map_or("", String::as_str);
        // What a workflow wrote is not sent outside by the bar: it waits for the owner.
        if super::reads::held(&version.manifest, source, name)
            && had["workflows"] != json!(data.written_by_workflows())
        {
            return serde_json::from_value(had["new"].clone()).ok()?;
        }
        let calls = data.calls();
        let same = had["stamp"] == json!([version.version, calls]);
        let age = self.engine.current_time_ms() / 1000 - had["read"].as_i64().unwrap_or_default();
        let recent = |within: i64| (0..within).contains(&age);
        let wait = if had["error"].is_null() {
            same && view.every.is_none_or(recent)
        } else {
            recent(view.every.unwrap_or_default().max(AFTER_FAILURE))
                || view.every.is_none() && same
        };
        if wait {
            return serde_json::from_value(had["new"].clone()).ok()?;
        }
        self.view(id, name, &Map::new(), false).await.ok()?.new
    }
}
