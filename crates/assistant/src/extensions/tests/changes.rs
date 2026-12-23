//! What a card says of the data: the rows a program brings by itself, and what a new version does
//! to those the owner has. In a trial, a second version deleted a stored operation while its card
//! said « Vos données restent » (2026-12-23).

use assistant_api::extension::{DataEffect, ExtensionCard};

use super::super::proposal::By;
use super::*;

/// The garden with `step` added to its schema.
fn stepped(step: &str) -> Files {
    let mut files = garden();
    let schema = format!("{}-- step 2\n{step}\n", files[SCHEMA]);
    files.insert(SCHEMA.into(), schema);
    files
}

/// The same, with a page that reads no table: only the data is looked at.
fn bare(step: &str) -> Files {
    let mut files = stepped(step);
    let program = "def page(plant=None):\n    return {'title': 'J', 'summary': 'Vu', 'blocks': []}\ndef today():\n    pass\ndef water(id, day):\n    pass\ndef add(name, every, place):\n    pass\ndef import_list(file):\n    pass\n";
    let test = r#"{"title": "Une page", "steps": [{"call": "page", "expect": {"shows": "Vu"}}]}"#;
    files.insert(PROGRAM.into(), program.into());
    files.insert("tests/week.json".into(), test.into());
    files
}

async fn proposed(home: &Home, files: &Files) -> (ExtensionCard, CardItem) {
    home.draft(files);
    let card = home
        .extensions
        .propose_draft("garden", "Range vos plantes.", By::Owner)
        .await
        .unwrap();
    (
        home.extensions.card(&card.card_id).unwrap().unwrap(),
        home.engine.card(&card.card_id).unwrap().unwrap(),
    )
}

fn texts(data: &DataEffect) -> Vec<&str> {
    data.changes
        .iter()
        .map(|change| change.text.as_str())
        .collect()
}

/// Why an approval was refused.
fn refused(answered: CardAnswered) -> String {
    match answered {
        CardAnswered::Rejected(why) => why[0].message.clone(),
        other => panic!("{other:?}"),
    }
}

const NOTHING: &str = "L’installation ne retire ni ne modifie aucune ligne.";
const KEPT: &str = "Une copie de vos données d’avant ce changement est gardée.";

// Given a first version whose schema writes rows by itself
// When it is proposed untried, then after a trial added a plant, and approved without that trial
// Then the card says how many rows come from the program and in which table, offers the trial's
//   data only once a trial left some, and he starts with exactly the rows of the program
#[tokio::test]
async fn the_rows_a_program_brings_are_allowed_and_said() {
    let home = Home::new();
    let seeded = bare(
        "CREATE TABLE soil(name TEXT);\nINSERT INTO soil VALUES ('terreau'), ('sable');\nINSERT INTO plant(name, place, every) VALUES ('Exemple', 'salon', 3);",
    );
    let said = [
        "« plant » : 1 ligne, écrite par le programme et non lue chez vous.",
        "« soil » : 2 lignes, écrites par le programme et non lues chez vous.",
    ];
    let (shown, card) = proposed(&home, &seeded).await;
    let data = shown.evidence.data.unwrap();
    assert_eq!(data.title, "Des lignes viennent du programme lui-même");
    assert_eq!(texts(&data), said);
    assert!(!shown.evidence.tried);
    assert_eq!(card.options, [APPROVE]);
    let empty = shown.evidence.shows.iter().find(|s| s.from == "empty");
    assert_eq!(
        empty.unwrap().label,
        "Au début, avec les seules lignes du programme"
    );

    let mut files = seeded.clone();
    let add =
        "    sql(\"INSERT INTO plant(name, place, every) VALUES(?, ?, ?)\", name, place, every)\n";
    let program = files[PROGRAM].replace(
        "def add(name, every, place):\n    pass\n",
        &format!("def add(name, every, place):\n{add}"),
    );
    files.insert(PROGRAM.into(), program);
    home.draft(&files);
    let draft = home.extensions.draft("garden").unwrap();
    let path = home.extensions.trial(&draft, false).await.unwrap();
    let args = json!({"name": "Thym", "every": 4, "place": "balcon"});
    let call = Some(Writes::new("try:1".to_owned(), "add", &args));
    let state = drafts::trial(&home.dirs, "garden");
    let done = home
        .extensions
        .real(&draft, "add", args, call, path, Some(&state))
        .await;
    done.result.unwrap();
    let (shown, card) = proposed(&home, &files).await;
    assert!(shown.evidence.tried);
    assert_eq!(texts(&shown.evidence.data.unwrap()), said);
    assert_eq!(card.options, [APPROVE_TRIED, APPROVE]);
    home.answer(&card, APPROVE).await;
    assert_eq!(home.rows(), 1);
    // They are his from then on: a later version does not bring them again, nor say so.
    let (shown, _) = proposed(&home, &seeded).await;
    assert_eq!(shown.evidence.data, None);
}

// Given a garden of three plants, and versions that delete, rewrite, rebuild, drop or only add
// When each is proposed
// Then its card says table by table what goes, first, with the rows themselves, then what changes
//   and what comes; a deletion with an insertion is not hidden by equal counts, and a row that only
//   has another number is not said to go
#[tokio::test]
async fn a_new_version_says_what_it_does_to_each_table() {
    let home = Home::new();
    home.approve(garden()).await;
    for name in ["Basilic", "Menthe", "Thym"] {
        home.add(name).await;
    }
    let watered = json!({"id": 1, "day": "2026-12-01"});
    home.press("water", watered, "water").await.unwrap();
    let menthe = "id : 2 · name : Menthe · place : salon · every : 3";
    let rebuilt = "CREATE TABLE again(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, place TEXT NOT NULL, every INTEGER NOT NULL);
        INSERT INTO again(name, place, every) SELECT name, place, every FROM plant WHERE id <> 2 ORDER BY id;
        CREATE TABLE kept AS SELECT * FROM watering; DROP TABLE watering; DROP TABLE plant;
        ALTER TABLE again RENAME TO plant; ALTER TABLE kept RENAME TO watering;";
    for (step, said, rows) in [
        (
            "DELETE FROM plant WHERE id = 2;",
            vec!["« plant » : 1 ligne retirée."],
            vec![menthe],
        ),
        (
            "DELETE FROM plant WHERE id = 2; INSERT INTO plant VALUES (9, 'Ortie', 'salon', 3);",
            vec![
                "« plant » : 1 ligne retirée.",
                "« plant » : 1 ligne ajoutée.",
            ],
            vec![menthe],
        ),
        (
            "UPDATE plant SET every = 5 WHERE id = 2;",
            vec!["« plant » : 1 ligne modifiée ou remplacée."],
            vec!["every : 3 → 5 · id : 2 · name : Menthe · place : salon"],
        ),
        (
            rebuilt,
            vec![
                "« plant » : 1 ligne retirée.",
                "« plant » : 1 ligne garde son contenu mais change de numéro.",
            ],
            vec![
                menthe,
                "id : 3 → 2 · name : Thym · place : salon · every : 3",
            ],
        ),
        (
            "ALTER TABLE plant DROP COLUMN place; ALTER TABLE plant ADD COLUMN note TEXT; CREATE TABLE soil(name TEXT); DROP TABLE watering;",
            vec![
                "La table « watering » n’est plus là ; elle avait 1 ligne.",
                "« plant » : la colonne « place » n’est plus là ; elle avait 3 valeurs.",
                "« plant » : nouvelle colonne « note ».",
                "Nouvelle table « soil », vide.",
            ],
            vec!["plant : 1 · day : 1er décembre 2026"],
        ),
        (
            "CREATE TABLE soil(name TEXT); INSERT INTO soil VALUES ('sable');",
            vec![NOTHING, "Nouvelle table « soil », avec 1 ligne."],
            vec![],
        ),
        (
            "CREATE INDEX by_place ON plant(place);",
            vec![NOTHING],
            vec![],
        ),
    ] {
        let (shown, _) = proposed(&home, &bare(step)).await;
        let data = shown.evidence.data.unwrap();
        assert_eq!(data.title, "Ce que cette version change dans vos données");
        let (last, first) = data.changes.split_last().unwrap();
        assert_eq!(last.text, KEPT);
        let first: Vec<&str> = first.iter().map(|change| change.text.as_str()).collect();
        assert_eq!(first, said, "{step}");
        let shown: Vec<&String> = data
            .changes
            .iter()
            .flat_map(|change| &change.rows)
            .collect();
        assert_eq!(shown, rows, "{step}");
        assert_eq!(home.rows(), 3, "nothing is touched before his answer");
    }
}

// Given twelve plants, a table without a key, a version that empties both, and one that writes more
//   rows than Bosco compares
// When each is proposed
// Then five of the rows are shown with how many there are, a table where a changed row cannot be
//   told from another says so, and so does the one that was not compared
#[tokio::test]
async fn a_long_loss_is_counted_and_what_was_not_compared_is_said() {
    let home = Home::new();
    let mut first = garden();
    let schema = format!("{}CREATE TABLE log(day TEXT, what TEXT);\n", first[SCHEMA]);
    first.insert(SCHEMA.into(), schema.clone());
    let program = first[PROGRAM].replace(
        "def add(name, every, place):\n",
        "def add(name, every, place):\n    if name == \"Plante 0\":\n        sql(\"INSERT INTO log VALUES('2026-11-02', 'semis')\")\n",
    );
    first.insert(PROGRAM.into(), program);
    home.approve(first.clone()).await;
    for at in 0..12 {
        home.add(&format!("Plante {at}")).await;
    }
    let mut second = first.clone();
    let steps = format!("{schema}-- step 2\nDELETE FROM plant;\nUPDATE log SET what = 'taille';\n");
    second.insert(SCHEMA.into(), steps);
    let (shown, _) = proposed(&home, &second).await;
    let data = shown.evidence.data.unwrap();
    assert_eq!(
        texts(&data),
        [
            "« log » : 1 ligne retirée. Cette table n’a pas de clé : une ligne modifiée y compte comme retirée puis ajoutée.",
            "« plant » : 12 lignes retirées. Les 5 premières :",
            "« log » : 1 ligne ajoutée.",
            KEPT,
        ]
    );
    assert_eq!(
        data.changes[0].rows,
        ["day : 2 novembre 2026 · what : semis"]
    );
    assert_eq!(data.changes[1].rows.len(), 5);
    assert!(data.changes[0].warn && !data.changes[2].warn);
    let many = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 100001)";
    let steps = format!("{schema}-- step 2\nINSERT INTO log {many} SELECT x, 'copie' FROM n;\n");
    second.insert(SCHEMA.into(), steps);
    let (shown, _) = proposed(&home, &second).await;
    let change = shown.evidence.data.unwrap().changes.remove(0);
    assert!(
        change.warn && change.text.contains("ne les a pas comparées"),
        "{change:?}"
    );
}

// Given a card that says a version removes the plants watered every nine days, one of them there
// When another such plant comes before his answer, then a card is made again and only a plant it
//   does not touch is added
// Then the first approval is refused in plain words with everything as it was, and the second is
//   done, the new plant kept
#[tokio::test]
async fn an_approval_does_only_what_its_card_said() {
    let home = Home::new();
    home.approve(garden()).await;
    let add = async |name: &str, every: i64| {
        let with = json!({"name": name, "every": every, "place": "salon"});
        home.press("add", with, name).await.unwrap();
    };
    add("Menthe", 9).await;
    let files = stepped("DELETE FROM plant WHERE every = 9;");
    let (_, card) = proposed(&home, &files).await;
    add("Sauge", 9).await;
    let why = refused(home.answer(&card, APPROVE).await);
    assert!(
        why.contains("Vos données ont changé depuis cette carte")
            && why.contains("Rien n’a été fait"),
        "{why}"
    );
    let active = home.engine.active_extension("garden").unwrap().unwrap();
    assert_eq!((active.version, home.rows()), (1, 2));
    assert!(home.page().await.error.is_none());

    let (shown, card) = proposed(&home, &files).await;
    assert_eq!(
        texts(&shown.evidence.data.unwrap())[0],
        "« plant » : 2 lignes retirées."
    );
    add("Thym", 3).await;
    let answered = home.answer(&card, APPROVE).await;
    assert!(
        matches!(answered, CardAnswered::Answered(_)),
        "{answered:?}"
    );
    assert_eq!(home.rows(), 1);
}

// Given a card that never said that a row goes
// When the owner approves it
// Then it is refused: a silent card removes nothing
#[tokio::test]
async fn a_card_that_says_nothing_removes_nothing() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let files = stepped("DELETE FROM plant;");
    let card = home.propose(Some(files), &[APPROVE]).await;
    refused(home.answer(&card, APPROVE).await);
    assert_eq!(home.rows(), 1);
}

// Given a card that goes back to the first version, whose copy has one plant
// When a plant is added before his answer
// Then the way back is refused too: it would set aside a row its card did not name
#[tokio::test]
async fn a_way_back_does_only_what_its_card_said() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    home.approve(second()).await;
    let back = home.extensions.propose_back("garden", 1).await.unwrap();
    let card = home.engine.card(&back).unwrap().unwrap();
    home.add("Menthe").await;
    refused(home.answer(&card, APPROVE).await);
    assert_eq!(home.rows(), 2);
}

// Given a garden with one plant, and a card whose step copies the plants into a new table
// When a plant is added before the owner approves
// Then the approval is refused and both plants are still there: the card said one row would be
//   copied, and two would have been (2026-12-23)
#[tokio::test]
async fn a_count_the_card_shows_is_compared_again() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Thym").await;
    let copying = bare("CREATE TABLE archive AS SELECT * FROM plant;");
    let (shown, card) = proposed(&home, &copying).await;
    let said = texts(&shown.evidence.data.unwrap()).join(" ");
    assert!(said.contains("« archive », avec 1 ligne"), "{said}");
    home.add("Menthe").await;
    let why = refused(home.answer(&card, APPROVE).await);
    assert!(why.contains("Vos données ont changé"), "{why}");
    assert_eq!(home.rows(), 2);
}

// Given a first version whose schema writes a row, tried with a value the Coordinator typed
// When it is proposed
// Then the note to the Coordinator says « without the trial data »: the owner does not start empty,
//   he starts with the program's rows
#[tokio::test]
async fn starting_without_trial_data_is_not_called_empty_when_rows_come_with_the_program() {
    let home = Home::new();
    let mut files = bare("INSERT INTO plant(name, place, every) VALUES ('Exemple', 'salon', 3);");
    let add =
        "    sql(\"INSERT INTO plant(name, place, every) VALUES(?, ?, ?)\", name, place, every)\n";
    let program = files[PROGRAM].replace(
        "def add(name, every, place):\n    pass\n",
        &format!("def add(name, every, place):\n{add}"),
    );
    files.insert(PROGRAM.into(), program);
    home.draft(&files);
    let draft = home.extensions.draft("garden").unwrap();
    let path = home.extensions.trial(&draft, false).await.unwrap();
    let args = json!({"name": "Thym", "every": 4, "place": "balcon"});
    let call = Some(Writes::new("try:1".to_owned(), "add", &args));
    let mut state = drafts::trial(&home.dirs, "garden");
    state.made_up = true;
    drafts::keep_trial(&home.dirs, "garden", &state).unwrap();
    let done = home
        .extensions
        .real(&draft, "add", args, call, path, Some(&state))
        .await;
    done.result.unwrap();
    let proposed = home
        .extensions
        .propose_draft("garden", "Range vos plantes.", By::Owner)
        .await
        .unwrap();
    assert!(
        proposed.note.contains("without the trial data"),
        "{}",
        proposed.note
    );
    assert!(!proposed.note.contains("start empty"), "{}", proposed.note);
}
