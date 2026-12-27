//! The data set aside: listed, taken away, erased, and taken back as its app is installed again.

use assistant_api::extension::AsideItem;

use assistant_engine::extensions::APPROVE_KEPT;

use super::*;

/// A garden with one plant, removed with its data kept.
async fn removed() -> (Home, AsideItem) {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let aside = remove(&home).await;
    (home, aside)
}

async fn remove(home: &Home) -> AsideItem {
    let id = home.extensions.propose_removal("garden").await.unwrap();
    let card = home.engine.card(&id).unwrap().unwrap();
    home.answer(&card, APPROVE).await;
    home.extensions.aside_list().unwrap().remove(0)
}

async fn restore_card(home: &Home, aside: &AsideItem) -> CardItem {
    let id = home.extensions.propose_restore(&aside.folder).await;
    home.engine.card(&id.unwrap()).unwrap().unwrap()
}

fn said(home: &Home, card: &CardItem) -> String {
    let data = home
        .extensions
        .card(&card.id)
        .unwrap()
        .unwrap()
        .evidence
        .data;
    let changes = data.unwrap().changes;
    changes
        .into_iter()
        .map(|change| change.text + "\n")
        .collect()
}

fn names(path: &Path) -> String {
    let mut data = Data::existing(path).unwrap();
    data.sql(
        "SELECT name FROM plant ORDER BY name",
        &[],
        data::Mode::Read,
    )
    .unwrap()
}

fn set_aside(home: &Home, aside: &AsideItem) -> PathBuf {
    home.extensions
        .aside()
        .join(&aside.folder)
        .join("data.sqlite")
}

// Given an extension removed with its data kept
// When the owner looks, takes a copy of it, then erases it
// Then he reads which extension, the day, the size and the rows of each table, has the rows as
//   SQLite and CSV, and then nothing is left; a name that is no such folder is refused
#[tokio::test]
async fn what_was_set_aside_is_listed_downloaded_and_erased() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let aside = remove(&home).await;
    assert_eq!(
        (aside.id.as_str(), aside.title.as_str()),
        ("garden", "Jardin")
    );
    assert_eq!(aside.at.len(), 19);
    assert!(aside.size > 4_000, "{}", aside.size);
    assert!(aside.tables.contains(&("plant".to_owned(), 1)));
    let bytes = home.extensions.aside_export(&aside.folder).await.unwrap();
    assert!(bytes.starts_with(b"SQLite format 3"));
    let csv = home.extensions.aside_table(&aside.folder, "plant").await;
    assert!(csv.unwrap().contains("\"Basilic\""));
    for wrong in [
        "..",
        "../extensions",
        "garden",
        "nothing-2026-01-01T00h00h00",
    ] {
        assert!(home.extensions.aside_erase(wrong).await.is_err(), "{wrong}");
    }
    home.extensions.aside_erase(&aside.folder).await.unwrap();
    assert!(home.extensions.aside_list().unwrap().is_empty());
    assert!(!set_aside(&home, &aside).exists());
}

// Given an extension removed with its data kept
// When he asks to have it back from that folder, and starts from zero, then asks again and takes
//   the data back
// Then the card counts the data and offers both, the first leaves it aside, the second brings it
//   back and keeps the folder, and an app in service takes none back
#[tokio::test]
async fn a_removed_app_comes_back_with_its_data_or_from_zero() {
    let (home, aside) = removed().await;
    assert_eq!((aside.state.as_str(), aside.back), ("none", Some(1)));
    let card = restore_card(&home, &aside).await;
    assert_eq!(card.options, [APPROVE_KEPT, APPROVE]);
    let text = said(&home, &card);
    assert!(text.contains("« plant » : 1 ligne."), "{text}");
    let message = crate::telegram::extension_text(&home.engine, &card);
    assert!(message.starts_with("Nouvelle extension"), "{message}");
    assert!(message.contains("Ce qu’elle peut faire"), "{message}");
    home.answer(&card, APPROVE).await;
    assert_eq!(home.rows(), 0);
    let why = home.extensions.propose_restore(&aside.folder).await;
    assert!(why.unwrap_err().contains("est en service"));
    home.add("Thym").await;
    remove(&home).await;
    let card = restore_card(&home, &aside).await;
    home.answer(&card, APPROVE_KEPT).await;
    assert_eq!(
        names(&home.extensions.data("garden")),
        r#"[{"name":"Basilic"}]"#
    );
    assert_eq!(home.extensions.aside_list().unwrap().len(), 2);
    assert_eq!(names(&set_aside(&home, &aside)), r#"[{"name":"Basilic"}]"#);
}

// Given data of one step set aside, then a version of two steps approved and removed
// When each is asked back
// Then the older data takes the missing step on a copy, data of a later shape is refused, and so
//   is data whose applied step differs, each with its reason
#[tokio::test]
async fn another_shape_is_followed_forward_or_refused() {
    let (home, aside) = removed().await;
    home.approve(second()).await;
    remove(&home).await;
    let card = restore_card(&home, &aside).await;
    home.answer(&card, APPROVE_KEPT).await;
    let applied = |path: &Path| Data::existing(path).unwrap().applied().unwrap().len();
    assert_eq!(applied(&home.extensions.data("garden")), 2);
    assert_eq!(
        applied(&set_aside(&home, &aside)),
        1,
        "the copy took the step"
    );
    remove(&home).await;

    let db = rusqlite::Connection::open(set_aside(&home, &aside)).unwrap();
    db.execute(
        "INSERT INTO _bosco_step VALUES (3, 'CREATE TABLE x(y);')",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO _bosco_step VALUES (2, 'x')", [])
        .unwrap();
    drop(db);
    let why = home.extensions.propose_restore(&aside.folder).await;
    assert!(why.unwrap_err().contains("forme plus récente"));
    let db = rusqlite::Connection::open(set_aside(&home, &aside)).unwrap();
    db.execute_batch(
        "DELETE FROM _bosco_step WHERE n > 1;
         UPDATE _bosco_step SET text = 'CREATE TABLE other(y);'",
    )
    .unwrap();
    drop(db);
    let why = home.extensions.propose_restore(&aside.folder).await;
    assert!(why.unwrap_err().contains("diffèrent"));
}

// Given the approval recorded and Bosco killed before the data taken back is in place
// When Bosco starts again
// Then it is in place
#[tokio::test]
async fn a_stop_after_the_approval_still_takes_the_data_back() {
    let (home, aside) = removed().await;
    let card = restore_card(&home, &aside).await;
    let again = home.killed();
    home.answer(&card, APPROVE_KEPT).await;
    assert!(!again.data("garden").exists());
    Arc::clone(&again).start().await;
    assert_eq!(names(&again.data("garden")), r#"[{"name":"Basilic"}]"#);
}

// Given an extension removed with its data kept, then another program installed under the same id
// When the owner lists what is set aside
// Then it is named by the title and the version its data came from
#[tokio::test]
async fn what_is_set_aside_says_which_version_its_data_came_from() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    remove(&home).await;
    let mut other = garden();
    let toml = other["extension.toml"].replace("Jardin", "Autre");
    other.insert("extension.toml".into(), toml);
    home.approve(other).await;
    let listed = home.extensions.aside_list().unwrap().remove(0);
    assert_eq!((listed.title.as_str(), listed.version), ("Jardin", Some(1)));
}

// Given data set aside in a plain journal
// When the owner lists, exports and asks it back
// Then reading changes not a byte
#[tokio::test]
async fn reading_what_is_set_aside_writes_nothing() {
    let (home, aside) = removed().await;
    let file = set_aside(&home, &aside);
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch("PRAGMA journal_mode = delete").unwrap();
    drop(db);
    let before = fs::read(&file).unwrap();
    home.extensions.aside_list().unwrap();
    home.extensions.aside_export(&aside.folder).await.unwrap();
    home.extensions
        .aside_table(&aside.folder, "plant")
        .await
        .unwrap();
    restore_card(&home, &aside).await;
    assert_eq!(fs::read(&file).unwrap(), before);
}
