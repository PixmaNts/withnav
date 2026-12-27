//! An app version, or its removal, as `extension_propose`, the app's screens and `bosco ext
//! propose` propose it. The engine keeps it and puts the version in service as it settles it; what
//! the owner reads of it is read again each time.

use std::sync::Arc;

use assistant_api::web::ProposalItem;

use super::{Change, Choice, Content, Sheet};
use crate::persona_host::HostCore;

pub(super) const KIND: &str = assistant_engine::extensions::PROPOSAL;

/// What stands for the content of the engine's own proposal `item`.
pub(super) fn content(host: &HostCore, item: &ProposalItem) -> Content {
    let mut sheet = Sheet::default();
    // The app's page, once it is in service.
    let target = item.target.as_deref();
    sheet.link = target
        .filter(|id| matches!(host.engine.active_extension(id), Ok(Some(_))))
        .map(|id| format!("#page/{id}"));
    Content {
        sheet,
        change: Change::App(item.id.clone()),
    }
}

/// Adds what proposal `id` offers to `sheet`, and says why it can no longer be accepted.
pub(super) async fn show(host: &Arc<HostCore>, id: &str, sheet: &mut Sheet) -> Option<String> {
    match host.extensions.offered(id).await {
        Ok(Some(offer)) => {
            sheet.choices = offer
                .choices
                .iter()
                .map(|(option, label)| Choice::new(option, label))
                .collect();
            sheet.app = Some(Box::new(offer.app));
            offer.blocked
        }
        Ok(None) => Some("ce qui était proposé n’est plus là".to_owned()),
        Err(why) => Some(why),
    }
}

/// Accepts proposal `id` with `choice`, as `sheet` showed it.
pub(super) async fn apply(
    host: &HostCore,
    id: &str,
    sheet: &Sheet,
    choice: &str,
) -> Result<(), String> {
    let app = sheet.app.as_deref().ok_or("elle n’est plus lisible")?;
    host.extensions.accept(id, choice, app).await
}
