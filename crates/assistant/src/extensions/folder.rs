//! An extension written in the owner's editor: checked, then handed to the Bosco of its home.

use super::*;

/// Checks the extension in `folder` as `bosco ext check` does, without a running Bosco: what its
/// tests drew, or its faults. Its id is the one its manifest gives.
pub fn check_folder(dirs: &AssistantDirs, folder: &Path) -> Result<Vec<String>, Vec<String>> {
    let one = |why: String| vec![why];
    let files = drafts::read(folder).map_err(|error| one(error.to_string()))?;
    let id = drafts::id_in(&files).map_err(one)?;
    let worker = crate::n1::HostTransform::next_to_exe()
        .worker()
        .map_err(one)?;
    let bench = check::Bench::new(&std::env::temp_dir(), &worker).map_err(one)?;
    let live = root(dirs).join(&id).join("data.sqlite");
    let checked = check::check(&bench, &id, &files, Some(&live));
    if !checked.faults.is_empty() {
        return Err(checked.faults);
    }
    let shows = checked.shows.iter().map(|show| {
        format!(
            "--- {} ({})\n{}",
            show.label,
            show.view,
            check::as_text(&show.display, bench.zone)
        )
    });
    let weak = checked.unproven.iter();
    let weak = weak.map(|title| format!("--- {title}: this test asserts nothing"));
    Ok(shows.chain(weak).collect())
}

/// Hands the extension in `folder` to the Bosco that serves this home, and waits for its card.
/// `None` when no Bosco answered in time: the card comes at its next start.
pub fn propose_folder(
    dirs: &AssistantDirs,
    folder: &Path,
    sentence: &str,
    patience: Duration,
) -> Result<Option<String>, Vec<String>> {
    check_folder(dirs, folder)?;
    let one = |why: String| vec![why];
    let files = drafts::read(folder).map_err(|error| one(error.to_string()))?;
    let id = drafts::id_in(&files).map_err(one)?;
    let request = proposal::InboxRequest {
        id,
        sentence: sentence.to_owned(),
    };
    let asked = drafts::ask(dirs, &request, &files).map_err(one)?;
    let until = std::time::Instant::now() + patience;
    while std::time::Instant::now() < until {
        if let Some(answer) = drafts::take_answer(&asked) {
            return match (answer.card_id, answer.error) {
                (Some(card), _) => Ok(Some(card)),
                (None, why) => Err(one(why.unwrap_or_default())),
            };
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(None)
}
