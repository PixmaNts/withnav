//! `assistant seed-demo`: demonstration data in a home made for it, never in the owner's data.

use std::path::PathBuf;
use std::time::SystemTime;

use assistant_engine::demo;
use serde::Serialize;

use crate::AssistantDirs;

/// What `seed-demo` prints.
#[derive(Debug, Serialize)]
pub struct DemoSeeded {
    pub engine_db: PathBuf,
    pub tasks_created: usize,
    pub cards_created: usize,
    pub workflows_created: usize,
    pub events_admitted: usize,
    pub runs_finished: usize,
}

/// Seed `dirs` with the engine's demonstration tasks, card and workflows, and run the
/// demonstration event through both workflows.
///
/// A home whose data folder is missing or empty becomes a demo home (a `demo-home` marker file);
/// a home already holding anything else without that marker is refused, so the owner's real
/// data never receives demonstration records. The engine checks the marker again at its write
/// entry and refuses while `assistant serve` holds the home. Seeding again adds nothing.
pub async fn seed(dirs: AssistantDirs) -> anyhow::Result<DemoSeeded> {
    dirs.check_apart_from_withnav()?;
    let marker = dirs.demo_marker();
    if !marker.is_file() {
        let holds_data = match std::fs::read_dir(&dirs.data_dir) {
            Ok(mut entries) => entries.next().is_some(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        anyhow::ensure!(
            !holds_data,
            "{} already holds data and is not a demo home; seed-demo only writes into an empty home, which it marks as a demo home",
            dirs.data_dir.display()
        );
        dirs.create()?;
        std::fs::write(
            &marker,
            "This home holds demonstration data written by `assistant seed-demo`.\n",
        )?;
    }
    let report = demo::seed(&dirs.engine_db(), SystemTime::now()).await?;
    Ok(DemoSeeded {
        engine_db: dirs.engine_db(),
        tasks_created: report.tasks_created,
        cards_created: report.cards_created,
        workflows_created: report.workflows_created,
        events_admitted: report.events_admitted,
        runs_finished: report.runs_finished,
    })
}
