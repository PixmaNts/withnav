//! The life of an extension through the engine's own cards, with the author's guide as the
//! extension: what the model copies must do what the guide says.

use assistant_api::display::Block;
use assistant_api::extension::Evidence;
use assistant_api::web::CardItem;
use assistant_engine::cards::{APPROVE, REFUSE, Surface};
use assistant_engine::extensions::NewExtension;
use assistant_engine::{CardAnswered, Proposal};

use super::*;

/// The fenced block that follows the line naming `file` in the author's guide.
fn block(file: &str) -> String {
    let guide = include_str!("../../assets/skills/extension-authoring/SKILL.md");
    let (_, after) = guide.split_once(&format!("\n`{file}`")).expect(file);
    let (_, code) = after.split_once("```").unwrap();
    let (_, code) = code.split_once('\n').unwrap();
    code.split_once("\n```").unwrap().0.to_owned() + "\n"
}

/// The guide's garden, without the weather: a test asks nothing of the web.
fn garden() -> Files {
    let mut files = guide();
    let toml = block("extension.toml").replace("api.open-meteo.com", "meteo.invalid");
    files.insert("extension.toml".into(), toml);
    files.insert(
        PROGRAM.into(),
        block("main.py").replace("api.open-meteo.com", "meteo.invalid"),
    );
    files
}

fn guide() -> Files {
    ["extension.toml", "main.py", "schema.sql", "tests/week.json"]
        .into_iter()
        .map(|file| (file.to_owned(), block(file)))
        .collect()
}

struct Home {
    _dir: tempfile::TempDir,
    dirs: AssistantDirs,
    engine: Engine,
    extensions: Arc<Extensions>,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(dir.path()).unwrap();
        dirs.create().unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        let worker = crate::n1::test_worker().worker();
        let extensions = Arc::new(Extensions::new(&dirs, engine.clone(), worker));
        engine.set_extensions(Arc::new(Port(Arc::downgrade(&extensions))));
        Self {
            _dir: dir,
            dirs,
            engine,
            extensions,
        }
    }

    async fn propose(&self, files: Option<Files>, options: &[&str]) -> CardItem {
        let new = NewExtension {
            id: "garden".into(),
            title: "Jardin".into(),
            files,
            sentence: "Suit vos plantes.".into(),
            evidence: Evidence::default(),
            options: options.iter().map(|o| (*o).to_owned()).collect(),
            conversation: None,
        };
        match self.engine.propose_extension(new).await.unwrap() {
            Proposal::Proposed { card, .. } => *card,
            other => panic!("{other:?}"),
        }
    }

    async fn answer(&self, card: &CardItem, option: &str) -> CardAnswered {
        self.engine
            .answer_card(&card.id, &card.binding, option, Surface::Web)
            .await
            .unwrap()
    }

    async fn approve(&self, files: Files) {
        let card = self.propose(Some(files), &[APPROVE]).await;
        let answered = self.answer(&card, APPROVE).await;
        assert!(
            matches!(answered, CardAnswered::Answered(_)),
            "{answered:?}"
        );
    }

    async fn press(&self, tool: &str, with: Value, call: &str) -> Result<Pressed, String> {
        let with = with.as_object().unwrap();
        self.extensions.press("garden", tool, with, call).await
    }

    async fn add(&self, name: &str) {
        let with = json!({"name": name, "every": 3, "place": "salon"});
        self.press("add", with, name).await.unwrap();
    }

    async fn page(&self) -> ViewShown {
        self.extensions
            .view("garden", "page", &Map::new(), false)
            .await
            .unwrap()
    }

    fn rows(&self) -> i64 {
        let tables = self.extensions.detail("garden").unwrap().unwrap().tables;
        tables.iter().find(|(name, _)| name == "plant").unwrap().1
    }
}

// Given the example of the author's guide, word for word
// When Bosco checks it
// Then it has no fault and its story passes: a model copies what works
#[tokio::test]
async fn the_guides_example_passes_its_own_checks() {
    let home = Home::new();
    let bench = home.extensions.bench().unwrap();
    let checked = check::check(&bench, "garden", &guide(), None);
    assert_eq!(checked.faults, Vec::<String>::new());
    assert_eq!(checked.passed, ["Une semaine au jardin"]);
    assert!(checked.shows.iter().any(|show| show.from == "empty"));
}

// Given the example with a wrong figure in its story, an address outside its reach, a view that
//   writes and one with a misspelt field
// When each is checked
// Then the fault is named where it is, with what was shown instead
#[tokio::test]
async fn a_check_names_the_fault_and_what_was_shown() {
    let home = Home::new();
    let bench = home.extensions.bench().unwrap();
    let faults = |file: &str, old: &str, new: &str| {
        let mut files = guide();
        let text = &files[file];
        assert!(text.contains(old), "{old}");
        files.insert(file.into(), text.replacen(old, new, 1));
        check::check(&bench, "garden", &files, None)
            .faults
            .join("\n")
    };
    let said = faults("tests/week.json", "2 plantes suivies", "9 plantes suivies");
    assert!(
        said.contains("does not show \"9 plantes suivies\"") && said.contains("it shows:"),
        "{said}"
    );
    let said = faults(
        "extension.toml",
        "https://api.open-meteo.com",
        "https://other.example",
    );
    assert!(said.contains("outside the reach"), "{said}");
    let said = faults(
        "main.py",
        "    counts = sql(",
        "    sql(\"DELETE FROM plant\")\n    counts = sql(",
    );
    assert!(said.contains("a view only reads"), "{said}");
    let said = faults(
        "main.py",
        "\"summary\": \"Aucune plante",
        "\"sumary\": \"Aucune plante",
    );
    assert!(
        said.contains("sumary") && said.contains("empty database"),
        "{said}"
    );
}

// Given an approved garden
// When plants are added, one of them twice with the same call, and its page is opened then
//   touched
// Then the call sent twice counted once, the page says that the weather did not answer without
//   hiding the plants, and the touch shows one plant without writing anything
#[tokio::test]
async fn an_extension_in_service_writes_reads_and_opens_its_detail() {
    let home = Home::new();
    home.approve(garden()).await;
    let empty = home.page().await.display.unwrap();
    assert_eq!(
        empty.summary,
        "Aucune plante pour le moment : ajoutez la première."
    );
    home.add("Basilic").await;
    let with = json!({"name": "Basilic", "every": 3, "place": "salon"});
    let again = home.press("add", with, "Basilic").await.unwrap();
    assert_eq!(again, Pressed::Said("Basilic est suivie.".into()));
    assert_eq!(home.rows(), 1);
    let shown = home.page().await;
    assert_eq!(shown.error, None);
    let display = shown.display.unwrap();
    assert!(
        display.summary.starts_with("1 plantes suivies"),
        "{}",
        display.summary
    );
    assert!(
        matches!(&display.blocks[0], Block::Text(text) if text.text.contains("Météo indisponible"))
    );
    let with = json!({"plant": 1});
    let detail = home
        .extensions
        .view("garden", "page", with.as_object().unwrap(), false)
        .await
        .unwrap();
    assert_eq!(detail.display.unwrap().title, "Basilic");
    // A program keeps its dates as 2026-11-02; the owner reads them in French, a button's answer too.
    let with = json!({"name": "Semis du 2026-11-02", "every": 3, "place": "salon"});
    let said = home.press("add", with, "dated").await.unwrap();
    assert_eq!(
        said,
        Pressed::Said("Semis du 2 novembre 2026 est suivie.".into())
    );
    let refused = home
        .press(
            "add",
            json!({"name": "x", "every": 0, "place": "salon"}),
            "c",
        )
        .await;
    assert!(refused.unwrap_err().contains("au moins un jour"));
    let refused = home.press("add", json!({"name": "x"}), "d").await;
    assert!(refused.unwrap_err().contains("every is missing"));
}

// Given a file dropped on the page
// When a button reads it
// Then its rows are kept, the file given twice adds nothing, and a PDF is refused in plain words
#[tokio::test]
async fn a_dropped_file_is_read_by_a_button() {
    let home = Home::new();
    home.approve(garden()).await;
    let csv = "nom;jours\nThym;4\nAlo\u{e8}s;9\n"
        .chars()
        .map(|c| c as u8)
        .collect::<Vec<_>>();
    let token = home.extensions.drop_file("liste.csv", &csv).unwrap();
    for (call, part) in [("a", "2 de plus"), ("b", "0 de plus")] {
        let said = home
            .press("import_list", json!({"file": token}), call)
            .await
            .unwrap();
        assert!(
            matches!(&said, Pressed::Said(text) if text.contains(part)),
            "{said:?}"
        );
    }
    assert_eq!(home.rows(), 2);
    let gone = home
        .press("import_list", json!({"file": "rien"}), "c")
        .await
        .unwrap_err();
    assert!(gone.contains("déposez-le de nouveau"), "{gone}");
    let refused = home
        .extensions
        .drop_file("releve.pdf", b"%PDF-1.7")
        .unwrap_err();
    assert!(refused.contains("CSV"), "{refused}");
}

fn second() -> Files {
    let mut files = garden();
    let schema = format!(
        "{}-- step 2\nALTER TABLE plant ADD COLUMN note TEXT;\n",
        files[SCHEMA]
    );
    files.insert(SCHEMA.into(), schema);
    files
}

// Given a garden in service with one plant
// When a second version with one more step is refused, then approved, then the first is proposed
//   again and approved
// Then a refusal leaves everything as it was, the change keeps the plant and a copy, going back
//   says beforehand which rows the old form does not have, and today's data is set aside
#[tokio::test]
async fn a_change_of_schema_keeps_a_copy_and_the_way_back_says_what_it_takes() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let card = home.propose(Some(second()), &[APPROVE]).await;
    home.answer(&card, REFUSE).await;
    assert_eq!(
        home.engine
            .active_extension("garden")
            .unwrap()
            .unwrap()
            .version,
        1
    );
    home.approve(second()).await;
    assert_eq!(home.rows(), 1);
    let detail = home.extensions.detail("garden").unwrap().unwrap();
    assert_eq!((detail.item.version, detail.copies.len()), (Some(3), 1));
    home.add("Menthe").await;

    let back = home.extensions.propose_back("garden", 1).await.unwrap();
    let card = home.extensions.card(&back).unwrap().unwrap();
    let said = card.evidence.losses.join("\n");
    assert!(
        said.contains("« plant » : 2 lignes aujourd’hui, 1 dans la copie"),
        "{said}"
    );
    assert_eq!(home.rows(), 2);
    let item = home.engine.card(&back).unwrap().unwrap();
    home.answer(&item, APPROVE).await;
    assert_eq!(home.rows(), 1);
    assert_eq!(
        home.extensions
            .detail("garden")
            .unwrap()
            .unwrap()
            .copies
            .len(),
        2
    );
    assert!(home.page().await.error.is_none());
    let refused = home.extensions.propose_back("garden", 2).await.unwrap_err();
    assert!(refused.contains("jamais approuvé"), "{refused}");
}

// Given a garden whose data cannot take the new step
// When the owner approves it
// Then he reads why, the version and the data are as before, and the page still opens
#[tokio::test]
async fn a_step_that_fails_on_his_data_changes_nothing() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let mut files = garden();
    let schema = format!("{}-- step 2\nCREATE TABLE plant(x);\n", files[SCHEMA]);
    files.insert(SCHEMA.into(), schema);
    let card = home.propose(Some(files), &[APPROVE]).await;
    match home.answer(&card, APPROVE).await {
        CardAnswered::Rejected(why) => {
            assert!(why[0].message.contains("rien n’a changé"), "{why:?}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        home.engine
            .active_extension("garden")
            .unwrap()
            .unwrap()
            .version,
        1
    );
    assert_eq!(home.rows(), 1);
    assert!(home.page().await.error.is_none());
}

// Given an approval recorded by the engine, and Bosco stopped before the data took its place
// When Bosco starts again
// Then the change is finished from the file made ready, and nothing of the owner's is lost
#[tokio::test]
async fn a_stop_between_the_answer_and_the_data_is_finished_at_the_next_start() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let live = home.extensions.data("garden");
    let next = home.extensions.next("garden", 2);
    copy(&live, &next).unwrap();
    Data::open(&next)
        .unwrap()
        .migrate(&second()[SCHEMA])
        .unwrap();
    // The engine records the approval while the host does nothing, as if it had been killed.
    struct Killed;
    impl Prepared for Killed {
        fn commit(self: Box<Self>) {}
    }
    impl ExtensionHost for Killed {
        fn prepare(&self, _: Approval) -> PreparedFuture<'_> {
            Box::pin(async { Ok(Box::new(Killed) as Box<dyn Prepared>) })
        }
    }
    home.engine.set_extensions(Arc::new(Killed));
    home.approve(second()).await;
    let worker = crate::n1::test_worker().worker();
    let again = Arc::new(Extensions::new(&home.dirs, home.engine.clone(), worker));
    Arc::clone(&again).start().await;
    let detail = again.detail("garden").unwrap().unwrap();
    assert_eq!(detail.item.state, "active", "{:?}", detail.item.reason);
    assert_eq!(home.rows(), 1);
    assert_eq!(Data::open(&live).unwrap().applied().unwrap().len(), 2);
    assert!(!next.exists());
}

// Given an extension whose data file was damaged while Bosco was stopped
// When Bosco starts
// Then the start goes on, the extension is suspended with a reason, its page says so, and once the
//   file is back it is in service again
#[tokio::test]
async fn a_broken_extension_is_suspended_and_named() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let live = home.extensions.data("garden");
    let good = home.dirs.data_dir.join("good.sqlite");
    copy(&live, &good).unwrap();
    erase(&live);
    fs::write(&live, "ceci n’est pas une base").unwrap();
    Arc::clone(&home.extensions).start().await;
    let item = home.extensions.list().unwrap().remove(0);
    assert_eq!(item.state, "suspended");
    assert!(
        item.reason
            .unwrap()
            .contains("Ses données ne s’ouvrent pas")
    );
    let refused = home
        .extensions
        .view("garden", "page", &Map::new(), false)
        .await
        .unwrap_err();
    assert!(refused.contains("suspendue"), "{refused}");
    fs::copy(&good, &live).unwrap();
    home.extensions.retry("garden").await.unwrap();
    assert_eq!(home.extensions.list().unwrap()[0].state, "active");
    assert_eq!(home.rows(), 1);
}

// Given a garden in service
// When its removal is approved with the data kept, and another time with the data erased
// Then nothing of it is in service either way, and only the first left its data aside
#[tokio::test]
async fn a_removal_asks_about_the_data() {
    let home = Home::new();
    let aside = home.dirs.data_dir.join("extensions-removed");
    for (option, left) in [(APPROVE, 1), (APPROVE_ERASE, 1)] {
        home.approve(garden()).await;
        home.add("Basilic").await;
        let id = home.extensions.propose_removal("garden").await.unwrap();
        let card = home.engine.card(&id).unwrap().unwrap();
        assert_eq!(card.options, [APPROVE, APPROVE_ERASE]);
        assert!(home.extensions.card(&id).unwrap().unwrap().removal);
        home.answer(&card, option).await;
        assert!(home.extensions.list().unwrap().is_empty());
        assert!(!home.extensions.dir("garden").exists());
        assert_eq!(fs::read_dir(&aside).unwrap().count(), left);
    }
    home.approve(garden()).await;
    assert_eq!(home.rows(), 0);
}

// Given trials that left data and the card that showed it
// When the owner approves with that data
// Then the extension starts with it, and the draft is forgotten
#[tokio::test]
async fn a_first_version_may_start_with_what_the_trials_read() {
    let home = Home::new();
    let draft = drafts::dir(&home.dirs, "garden");
    crate::dirs::create_private(&draft).unwrap();
    let mut trial = Data::open(&draft.join("trial.sqlite")).unwrap();
    trial.migrate(&garden()[SCHEMA]).unwrap();
    trial
        .sql(
            "INSERT INTO plant(name, place, every) VALUES ('Thym', 'balcon', 4)",
            &[],
            data::Mode::Write,
        )
        .unwrap();
    drop(trial);
    let card = home
        .propose(Some(garden()), &[APPROVE_TRIED, APPROVE])
        .await;
    drafts::freeze(&home.dirs, "garden", 1).unwrap();
    home.answer(&card, APPROVE_TRIED).await;
    assert_eq!(home.rows(), 1);
    assert!(!draft.exists());
}

// Given a home where no extension was ever approved, and a draft
// When its tool is tried for real, then its page
// Then what the tool wrote is kept in the trials' data and shown: the first extension of a home is
//   tried before any folder of approved ones exists (its Coordinator was stopped there, 2026-12-23)
#[tokio::test]
async fn the_first_draft_of_a_home_can_be_tried() {
    let home = Home::new();
    let files = drafts::dir(&home.dirs, "garden").join("files");
    crate::dirs::create_private(files.parent().unwrap()).unwrap();
    drafts::write(&files, &garden()).unwrap();
    let draft = home.extensions.draft("garden").unwrap();
    let path = home.extensions.trial(&draft, false).unwrap();
    let allowed = Some(drafts::Allowed::default());
    let args = json!({"name": "Thym", "every": 4, "place": "balcon"});
    let call = Some("try:1".to_owned());
    let done = home
        .extensions
        .real(&draft, "add", args, call, path.clone(), allowed.clone())
        .await;
    assert_eq!(done.result, Ok(json!("Thym est suivie.")));
    let args = json!({"plant": null});
    let done = home
        .extensions
        .real(&draft, "page", args, None, path, allowed)
        .await;
    let page = done.result.unwrap();
    assert!(
        page["summary"]
            .as_str()
            .unwrap()
            .starts_with("1 plantes suivies"),
        "{page}"
    );
}

// Given a garden in service with a plant
// When its data is exported whole and as a table
// Then the first opens as SQLite with the plant, and the second as a French spreadsheet reads it
#[tokio::test]
async fn the_data_leaves_as_sqlite_or_csv() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let bytes = home.extensions.export("garden").await.unwrap();
    assert!(bytes.starts_with(b"SQLite format 3\0"));
    let csv = home
        .extensions
        .export_table("garden", "plant")
        .await
        .unwrap();
    assert_eq!(
        csv,
        "\u{feff}\"id\";\"name\";\"place\";\"every\"\r\n1;\"Basilic\";\"salon\";3\r\n"
    );
    let refused = home.extensions.export_table("garden", "_bosco_call").await;
    assert!(refused.is_err());
}
