//! What the pages of the bar call new, for their badges.

use std::collections::BTreeMap;

use tokio::task::JoinSet;

use super::*;

impl Extensions {
    /// The keys each page of the bar names as new now; a view that names none is not there.
    /// A view with a rhythm is read by that rhythm. One without is read at each opening of its
    /// page, so here it is read again only when its data changed: the bar asks every minute, and
    /// its site must not be asked as often. No model is called.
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

    async fn news_of(self: &Arc<Self>, id: &str, name: &str) -> Option<Vec<String>> {
        let version = self.serving(id).ok()?;
        let view = version.manifest.view(name)?;
        if view.every.is_none() {
            let args = arguments(&view.input, &Map::new()).ok()?;
            let had =
                shown_before(&self.dir(id).join("shown.json"))[format!("{name} {args}")].clone();
            let calls = Data::existing(&self.data(id)).ok()?.calls();
            if had["stamp"] == json!([version.version, calls]) {
                return serde_json::from_value(had["new"].clone()).ok()?;
            }
        }
        self.view(id, name, &Map::new(), false).await.ok()?.new
    }
}
