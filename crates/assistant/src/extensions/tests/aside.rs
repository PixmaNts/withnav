//! The data set aside: listed, taken away, erased, and brought back by a card.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use assistant_api::extension::AsideItem;

use super::*;

/// A garden with one plant, removed with its data kept, then installed again with two others.
async fn removed_and_back() -> (Home, AsideItem) {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let aside = remove(&home).await;
    home.approve(garden()).await;
    home.add("Menthe").await;
    home.add("Thym").await;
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

/// Why the answer was refused.
async fn refused(home: &Home, card: &CardItem) -> String {
    let answered = home
        .engine
        .answer_card(&card.id, &card.binding, APPROVE, Surface::Web)
        .await;
    format!("{answered:?}")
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

// Given data set aside and no extension of this id in service
// When he asks for it back, then goes back to the version Bosco still holds
// Then the first is refused saying what to do, and the second is a card that installs it again,
//   after which the data can be asked for
#[tokio::test]
async fn without_the_extension_in_service_a_former_version_comes_back_first() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let aside = remove(&home).await;
    assert_eq!((aside.state.as_str(), aside.back), ("none", Some(1)));
    let why = home.extensions.propose_restore(&aside.folder).await;
    assert!(why.unwrap_err().contains("n’est pas en service"));
    let id = home.extensions.propose_back("garden", 1).await.unwrap();
    let card = home.engine.card(&id).unwrap().unwrap();
    home.answer(&card, APPROVE).await;
    assert_eq!(home.rows(), 0);
    let now = home.extensions.aside_list().unwrap().remove(0);
    assert_eq!(now.state, "active");
    let card = restore_card(&home, &now).await;
    home.answer(&card, APPROVE).await;
    assert_eq!(home.rows(), 1);
}

// Given an extension with two plants and one plant set aside
// When he reads the card and approves it
// Then the card counted each table, the one plant is back, the two are set aside and not erased,
//   and what was brought back stays listed
#[tokio::test]
async fn the_card_counts_what_is_replaced_and_the_present_data_is_set_aside() {
    let (home, aside) = removed_and_back().await;
    let card = restore_card(&home, &aside).await;
    let text = said(&home, &card);
    assert!(
        text.contains("« plant » : 2 lignes aujourd’hui, remplacées par 1 ligne."),
        "{text}"
    );
    assert!(
        text.contains("mises de côté à leur tour, pas effacées"),
        "{text}"
    );
    let sentence = home.extensions.card(&card.id).unwrap().unwrap().sentence;
    let dated = sentence.starts_with("Remet les données gardées de côté le ");
    assert!(
        dated && !sentence.contains("T0") && !sentence.contains("-"),
        "{sentence}"
    );
    assert!(home.extensions.card(&card.id).unwrap().unwrap().restores);
    // Telegram says what is replaced, and nothing of rights or code, which do not change.
    let message = crate::telegram::extension_text(&home.engine, &card);
    assert!(
        message.starts_with("Remet des données de côté dans"),
        "{message}"
    );
    assert!(
        message.contains("remplacées par 1 ligne")
            && message.contains("La carte est aussi dans Bosco."),
        "{message}"
    );
    assert!(!message.contains("Ce qu’elle peut faire"), "{message}");
    assert_eq!(home.rows(), 2, "nothing before the approval");
    home.answer(&card, APPROVE).await;
    assert_eq!(
        names(&home.extensions.data("garden")),
        r#"[{"name":"Basilic"}]"#
    );
    let all = home.extensions.aside_list().unwrap();
    assert_eq!(all.len(), 2);
    let present = all.iter().find(|item| item.folder != aside.folder).unwrap();
    assert_eq!(
        names(&set_aside(&home, present)),
        r#"[{"name":"Menthe"},{"name":"Thym"}]"#
    );
}

// Given data of one step set aside, then a version of two steps in service, and the reverse
// When each is asked back
// Then the older data takes the missing step on a copy, data of a later shape is refused, and so
//   is data whose applied step differs, each with its reason
#[tokio::test]
async fn another_shape_is_followed_forward_or_refused() {
    let (home, aside) = removed_and_back().await;
    home.approve(second()).await;
    let card = restore_card(&home, &aside).await;
    home.answer(&card, APPROVE).await;
    let applied = |path: &Path| Data::existing(path).unwrap().applied().unwrap().len();
    assert_eq!(applied(&home.extensions.data("garden")), 2);
    assert_eq!(
        applied(&set_aside(&home, &aside)),
        1,
        "the copy took the step"
    );

    let later = home.extensions.aside_list().unwrap();
    let later = later
        .iter()
        .find(|item| item.folder != aside.folder)
        .unwrap();
    let id = home.extensions.propose_back("garden", 2).await;
    if let Ok(id) = id {
        let card = home.engine.card(&id).unwrap().unwrap();
        home.answer(&card, APPROVE).await;
    }
    let db = rusqlite::Connection::open(set_aside(&home, later)).unwrap();
    db.execute(
        "INSERT INTO _bosco_step VALUES (3, 'CREATE TABLE x(y);')",
        [],
    )
    .unwrap();
    drop(db);
    let why = home.extensions.propose_restore(&later.folder).await;
    assert!(why.unwrap_err().contains("forme plus récente"));
    let db = rusqlite::Connection::open(set_aside(&home, &aside)).unwrap();
    db.execute(
        "UPDATE _bosco_step SET text = 'CREATE TABLE other(y);' WHERE n = 1",
        [],
    )
    .unwrap();
    drop(db);
    let why = home.extensions.propose_restore(&aside.folder).await;
    assert!(why.unwrap_err().contains("diffèrent"));
}

// Given a card waiting
// When a plant is added, or the data set aside changes
// Then the approval is refused saying so, and nothing moves
#[tokio::test]
async fn the_card_is_bound_to_both_data() {
    let (home, aside) = removed_and_back().await;
    let card = restore_card(&home, &aside).await;
    home.add("Sauge").await;
    let why = refused(&home, &card).await;
    assert!(why.contains("ont changé depuis cette carte"), "{why}");
    assert_eq!(home.rows(), 3);
    let card = restore_card(&home, &aside).await;
    let db = rusqlite::Connection::open(set_aside(&home, &aside)).unwrap();
    db.execute("UPDATE plant SET name = 'Aneth'", []).unwrap();
    drop(db);
    let why = refused(&home, &card).await;
    assert!(why.contains("ont changé depuis cette carte"), "{why}");
    assert_eq!(home.rows(), 3);
    assert_eq!(home.extensions.aside_list().unwrap().len(), 1);
}

// Given the approval recorded and Bosco killed before, or between the two moves of the files
// When Bosco starts again
// Then the data brought back is in place and the former one set aside, both whole
#[tokio::test]
async fn a_stop_leaves_one_whole_data_or_the_other() {
    for moved in [false, true] {
        let (home, aside) = removed_and_back().await;
        let card = restore_card(&home, &aside).await;
        let again = home.killed();
        home.answer(&card, APPROVE).await;
        assert_eq!(
            names(&again.data("garden")),
            r#"[{"name":"Menthe"},{"name":"Thym"}]"#
        );
        if moved {
            // As a stop between the two renames leaves it.
            let note: Value = serde_json::from_slice(
                &fs::read(again.root().join(".unfinished-garden.json")).unwrap(),
            )
            .unwrap();
            let to = again.aside().join(note["work"]["swap"].as_str().unwrap());
            fs::create_dir_all(&to).unwrap();
            replace_away(&again.data("garden"), &to.join("data.sqlite"));
        }
        Arc::clone(&again).start().await;
        assert_eq!(names(&again.data("garden")), r#"[{"name":"Basilic"}]"#);
        let all = again.aside_list().unwrap();
        assert_eq!(all.len(), 2, "{moved}");
        let present = all.iter().find(|item| item.folder != aside.folder).unwrap();
        assert!(present.tables.contains(&("plant".to_owned(), 2)), "{moved}");
        assert!(again.unfinished_ids().is_empty());
    }
}

fn replace_away(from: &Path, to: &Path) {
    for end in ["", "-wal", "-shm"] {
        let with = |path: &Path| PathBuf::from(format!("{}{end}", path.display()));
        if with(from).exists() {
            fs::rename(with(from), with(to)).unwrap();
        }
    }
}

// Given set-aside data holding a collection waiting and an answer stored, and a present data that
//   ran later
// When it is brought back
// Then nothing of the past waits to be published, the runs go on from the highest number, the
//   day's model calls stay counted, and it is the same installation, so his pages keep what he saw
#[tokio::test]
async fn nothing_of_the_past_waits_to_be_told() {
    let home = Home::new();
    home.approve(garden()).await;
    let mut old = Data::existing(&home.extensions.data("garden")).unwrap();
    old.reserve("morning").unwrap();
    let db = rusqlite::Connection::open(home.extensions.data("garden")).unwrap();
    db.execute_batch(
        "INSERT INTO _bosco_collected(name, seen, at) VALUES ('morning', '1', '2026-01-01');
         UPDATE _bosco_meeting SET stage = 'answered', upto = 1, answer = '{}', consume = 1",
    )
    .unwrap();
    drop((old, db));
    let aside = remove(&home).await;
    home.approve(garden()).await;
    let mut present = Data::existing(&home.extensions.data("garden")).unwrap();
    for _ in 0..3 {
        present.reserve("morning").unwrap();
    }
    assert!(present.count_call("morning", "2026-12-24", 2).unwrap());
    let install = present.install().unwrap();
    drop(present);
    let card = restore_card(&home, &aside).await;
    assert!(said(&home, &card).contains("ne sera pas publiée"));
    home.answer(&card, APPROVE).await;
    let mut data = Data::existing(&home.extensions.data("garden")).unwrap();
    let state = data.meeting("morning").unwrap();
    assert_eq!(
        (state.stage.as_str(), state.waiting, state.run),
        ("idle", 0, 3)
    );
    assert_eq!(state.answer, None);
    assert!(data.count_call("morning", "2026-12-24", 2).unwrap());
    assert!(!data.count_call("morning", "2026-12-24", 2).unwrap());
    assert_eq!(data.install().unwrap(), install);
}

// Given a return prepared, and a new version of the program approved before its card is made
// When the card is sent
// Then it is refused: bound to the new version, it would have brought the old program back
#[tokio::test]
async fn a_return_prepared_on_another_version_makes_no_card() {
    let (home, aside) = removed_and_back().await;
    let prepared = home.extensions.prepared_restore(&aside.folder, None).await;
    home.approve(second()).await;
    let why = home.extensions.send(prepared.unwrap()).await.unwrap_err();
    assert!(why.contains("a changé pendant"), "{why}");
}

// Given a card waiting
// When a rendez-vous collects something, which changes no row of his tables
// Then the approval is refused, and what was collected still waits
#[tokio::test]
async fn a_collection_that_came_after_the_card_is_not_dropped_unsaid() {
    let (home, aside) = removed_and_back().await;
    let card = restore_card(&home, &aside).await;
    let db = rusqlite::Connection::open(home.extensions.data("garden")).unwrap();
    db.execute(
        "INSERT INTO _bosco_collected(name, seen, at) VALUES ('morning', '1', '2026-12-24')",
        [],
    )
    .unwrap();
    drop(db);
    let why = refused(&home, &card).await;
    assert!(why.contains("ont changé depuis cette carte"), "{why}");
    let data = Data::existing(&home.extensions.data("garden")).unwrap();
    assert_eq!(data.waiting().unwrap(), 1);
}

// Given data set aside, and another program installed under the same id with the same first step
// When the owner lists it and asks it back, then the same for data with no record of its origin
// Then the list and the card name where it comes from, say that the program is another one and
//   that it could send it outside; without a record, its origin is said unknown
#[tokio::test]
async fn the_card_says_where_the_data_comes_from_and_where_it_could_go() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let aside = remove(&home).await;
    let mut other = garden();
    let toml = other["extension.toml"].replace("Jardin", "Autre");
    other.insert("extension.toml".into(), toml);
    home.approve(other).await;
    let listed = home.extensions.aside_list().unwrap().remove(0);
    assert_eq!((listed.title.as_str(), listed.version), ("Jardin", Some(1)));
    let text = said(&home, &restore_card(&home, &aside).await);
    for part in [
        "Ces données viennent de « Jardin », version 1.",
        "Le programme en service n’est pas celui d’où viennent ces données",
        "pourrait partir vers",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // As 0.13.0 left it.
    let _ = fs::remove_file(
        home.extensions
            .aside()
            .join(&aside.folder)
            .join("origin.json"),
    );
    let listed = home.extensions.aside_list().unwrap().remove(0);
    assert_eq!((listed.title.as_str(), listed.version), ("garden", None));
    let text = said(&home, &restore_card(&home, &aside).await);
    assert!(
        text.contains("L’origine de ces données est inconnue"),
        "{text}"
    );
    assert!(text.contains("pourrait partir vers"), "{text}");
}

// Given folders set aside that are links, or whose data is one, and a file in its plain journal
// When the owner lists, exports and erases
// Then no link is followed, and reading changes not a byte
#[cfg(unix)]
#[tokio::test]
async fn links_are_refused_and_reading_writes_nothing() {
    use std::os::unix::fs::symlink;
    let (home, aside) = removed_and_back().await;
    let all = home.extensions.aside();
    let linked = "garden-2020-01-01T00h00h00";
    symlink(home.extensions.dir("garden"), all.join(linked)).unwrap();
    let inside = "garden-2020-01-02T00h00h00";
    fs::create_dir(all.join(inside)).unwrap();
    symlink(
        home.extensions.data("garden"),
        all.join(inside).join("data.sqlite"),
    )
    .unwrap();
    let file = set_aside(&home, &aside);
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch("PRAGMA journal_mode = delete").unwrap();
    drop(db);
    let before = fs::read(&file).unwrap();
    let listed = home.extensions.aside_list().unwrap();
    let folders: Vec<&str> = listed.iter().map(|item| item.folder.as_str()).collect();
    assert_eq!(folders, [aside.folder.as_str()]);
    for wrong in [linked, inside] {
        assert!(
            home.extensions.aside_export(wrong).await.is_err(),
            "{wrong}"
        );
        assert!(home.extensions.aside_table(wrong, "plant").await.is_err());
        assert!(home.extensions.propose_restore(wrong).await.is_err());
        assert!(home.extensions.aside_erase(wrong).await.is_err());
    }
    home.extensions.aside_export(&aside.folder).await.unwrap();
    home.extensions
        .aside_table(&aside.folder, "plant")
        .await
        .unwrap();
    restore_card(&home, &aside).await;
    assert_eq!(fs::read(&file).unwrap(), before);
}

/// What this thread holds of the heap, and the most it held.
struct Counting;

thread_local! {
    static HEAP: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
}

fn counted(bytes: isize) {
    let _ = HEAP.try_with(|heap| {
        let (held, most) = heap.get();
        heap.set((held + bytes, most.max(held + bytes)));
    });
}

// SAFETY: every request goes to the system's allocator as it came; only sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counted(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        counted(-(layout.size() as isize));
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

// Given thirty thousand small rows, the same written in two orders
// When what a card is bound to is computed
// Then it is one, another for a text in place of a number, and never holds the rows in memory
#[test]
fn what_a_card_is_bound_to_is_read_row_by_row() {
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str, order: &str| {
        let at = dir.path().join(name);
        drop(Data::open(&at).unwrap());
        let db = rusqlite::Connection::open(&at).unwrap();
        db.execute_batch(&format!(
            "CREATE TABLE line(n, label TEXT);
             WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 30000)
             INSERT INTO line SELECT x, 'ligne ' || x FROM c ORDER BY x {order};"
        ))
        .unwrap();
        at
    };
    let (up, down) = (make("up", "ASC"), make("down", "DESC"));
    HEAP.with(|heap| heap.set((0, 0)));
    let one = super::super::aside::content(&up).unwrap();
    let most = HEAP.with(|heap| heap.get().1);
    assert!(most < 1 << 20, "{most} bytes held");
    assert_eq!(super::super::aside::content(&down).unwrap(), one);
    let db = rusqlite::Connection::open(&down).unwrap();
    db.execute("UPDATE line SET n = '7' WHERE n = 7", [])
        .unwrap();
    assert_ne!(super::super::aside::content(&down).unwrap(), one);
}
