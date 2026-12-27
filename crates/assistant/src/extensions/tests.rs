//! The life of an extension through the engine's own proposals, with the author's guide as the
//! extension: what the model copies must do what the guide says.

use assistant_api::display::Block;
use assistant_api::extension::{Evidence, ShownExtension};
use assistant_engine::extensions::{APPROVE, APPROVE_ERASE};

use assistant_engine::extensions::NewExtension;

use super::call::Writes;
use super::given::Giver;
use super::*;

/// One function of `draft` on its trial data, on the real outside.
async fn trial_call(
    home: &Home,
    draft: &Running,
    function: &str,
    args: Value,
    writes: Option<Writes>,
) -> Done {
    let apps = &home.extensions;
    let call = Call::new(draft, function, args, apps.now(), writes);
    let held = apps.drafting(&draft.id).await;
    apps.on_trial(call, Vec::new(), held).await
}

/// The fenced block that follows the line naming `file` in the author's guides.
fn block(file: &str) -> String {
    let guide = concat!(
        include_str!("../../assets/skills/extension-authoring/SKILL.md"),
        include_str!("../../assets/skills/extension-triggers/SKILL.md"),
        include_str!("../../assets/skills/extension-pages/SKILL.md")
    );
    let (_, after) = guide.split_once(&format!("\n`{file}`")).expect(file);
    let (_, code) = after.split_once("```").unwrap();
    let (_, code) = code.split_once('\n').unwrap();
    code.split_once("\n```").unwrap().0.to_owned() + "\n"
}

/// The guide's garden, without the weather: a test asks nothing of the web.
pub(super) fn garden() -> Files {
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

/// A proposal read by the owner: its answers and what it shows of the app.
pub(super) struct ProposalSeen {
    pub(super) id: String,
    pub(super) options: Vec<String>,
    pub(super) app: ShownExtension,
}

pub(super) struct Home {
    _dir: tempfile::TempDir,
    pub(super) dirs: AssistantDirs,
    pub(super) engine: Engine,
    pub(super) extensions: Arc<Extensions>,
}

impl Home {
    pub(super) fn new() -> Self {
        Self::with_clock(Arc::new(assistant_engine::ports::clock::SystemClock))
    }

    pub(super) fn with_clock(clock: Arc<dyn assistant_engine::ports::clock::Clock>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(dir.path()).unwrap();
        dirs.create().unwrap();
        let engine = Engine::open_with_clock(dirs.engine_db(), clock).unwrap();
        engine.set_personas(["coordinator"]);
        let worker = crate::n1::test_worker().worker();
        let extensions = Arc::new(Extensions::new(&dirs, engine.clone(), worker));
        engine.set_extensions(Arc::new(Port(Arc::downgrade(&extensions))));
        let folder = dir.path().join("personas/coordinator");
        fs::create_dir_all(&folder).unwrap();
        extensions.folder.set(folder).unwrap();
        Self {
            _dir: dir,
            dirs,
            engine,
            extensions,
        }
    }

    pub(super) async fn propose(&self, files: Option<Files>, options: &[&str]) -> ProposalSeen {
        let new = NewExtension {
            id: "garden".into(),
            title: "Jardin".into(),
            files,
            tools: Pins::new(),
            trial: None,
            sentence: "Suit vos plantes.".into(),
            evidence: Evidence::default(),
            options: options.iter().map(|o| (*o).to_owned()).collect(),
            aside: None,
            conversation: None,
        };
        let (id, _) = self.engine.propose_extension(new).await.unwrap();
        self.proposal(&id).await
    }

    /// The proposal `id` as the owner reads it now.
    pub(super) async fn proposal(&self, id: &str) -> ProposalSeen {
        let offer = self.extensions.offered(id).await.unwrap().unwrap();
        ProposalSeen {
            id: id.to_owned(),
            options: offer
                .choices
                .into_iter()
                .map(|(option, _)| option)
                .collect(),
            app: offer.app,
        }
    }

    /// His answer to what he read.
    pub(super) async fn answer(&self, proposal: &ProposalSeen, option: &str) -> Result<(), String> {
        self.extensions
            .accept(&proposal.id, option, &proposal.app)
            .await
    }

    pub(super) async fn approve(&self, files: Files) {
        let proposal = self.propose(Some(files), &[APPROVE]).await;
        assert_eq!(self.answer(&proposal, APPROVE).await, Ok(()));
    }

    async fn press(&self, tool: &str, with: Value, call: &str) -> Result<Pressed, String> {
        let with = with.as_object().unwrap();
        let active = self.engine.active_extension("garden").unwrap();
        let version = active.map_or(1, |active| active.version);
        self.extensions
            .press("garden", tool, with, call, version, given::Giver::Page)
            .await
    }

    /// Writes `files` as the draft of the garden.
    pub(super) fn draft(&self, files: &Files) {
        let at = drafts::dir(&self.dirs, "garden").join("files");
        crate::dirs::create_private(at.parent().unwrap()).unwrap();
        drafts::write(&at, files).unwrap();
    }

    /// The owner attaches `text` as `name` to a conversation of the Coordinator.
    pub(super) fn attach(&self, name: &str, text: &str) -> String {
        let folder = self.extensions.folder.get().unwrap();
        let path = format!("pieces-jointes/2026-12-23/{name}");
        fs::create_dir_all(folder.join("pieces-jointes/2026-12-23")).unwrap();
        fs::write(folder.join(&path), text).unwrap();
        received(&self.dirs, folder, &path, text.as_bytes()).unwrap();
        path
    }

    pub(super) async fn add(&self, name: &str) {
        let with = json!({"name": name, "every": 3, "place": "salon"});
        self.press("add", with, name).await.unwrap();
    }

    async fn page(&self) -> ViewShown {
        self.extensions
            .view("garden", "page", &Map::new(), false)
            .await
            .unwrap()
    }

    pub(super) fn rows(&self) -> i64 {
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

// Given the guide's digest, word for word
// When Bosco checks it
// Then its rendez-vous runs in its story and the same title is told once
#[tokio::test]
async fn the_guides_digest_passes_its_own_checks() {
    let home = Home::new();
    let bench = home.extensions.bench().unwrap();
    let files: Files = [
        "extension.toml",
        "main.py",
        "schema.sql",
        "tests/twice.json",
    ]
    .into_iter()
    .map(|file| (file.to_owned(), block(&format!("digest: {file}"))))
    .collect();
    let checked = check::check(&bench, "digest", &files, None);
    assert_eq!(checked.faults, Vec::<String>::new());
    assert_eq!(checked.passed, ["Le même titre n’est dit qu’une fois"]);
}

// Given the guide's statement example, word for word
// When Bosco checks it
// Then the file a tool reads and the CSV give the same line once
#[tokio::test]
async fn the_guides_statement_passes_its_own_checks() {
    let home = Home::new();
    let bench = home.extensions.bench().unwrap();
    let files: Files = ["extension.toml", "main.py", "schema.sql", "tests/pdf.json"]
        .into_iter()
        .map(|file| (file.to_owned(), block(&format!("statement: {file}"))))
        .collect();
    let checked = check::check(&bench, "accounts", &files, None);
    assert_eq!(checked.faults, Vec::<String>::new());
    assert_eq!(checked.passed, ["Un relevé en PDF, puis en CSV"]);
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
// Then its rows are kept, the file given twice adds nothing, one drop serves one press, and a PDF
//   is refused in plain words to an extension that has no tool to read it
#[tokio::test]
async fn a_dropped_file_is_read_by_a_button() {
    let home = Home::new();
    home.approve(garden()).await;
    let csv = "nom;jours\nThym;4\nAlo\u{e8}s;9\n"
        .chars()
        .map(|c| c as u8)
        .collect::<Vec<_>>();
    for (call, part) in [("a", "2 de plus"), ("b", "0 de plus")] {
        let token = home.extensions.drop_file("liste.csv", &csv).unwrap();
        let said = home
            .press("import_list", json!({"file": token}), call)
            .await
            .unwrap();
        assert!(
            matches!(&said, Pressed::Said(text) if text.contains(part)),
            "{said:?}"
        );
        // Sent again after a lost reply: the same answer, without the file. Under another name,
        // the file is no longer there.
        let again = home
            .press("import_list", json!({"file": token}), call)
            .await
            .unwrap();
        assert_eq!(again, said);
        let other = format!("{call}-other");
        let gone = home
            .press("import_list", json!({"file": token}), &other)
            .await;
        assert!(gone.unwrap_err().contains("déposez-le de nouveau"));
    }
    assert_eq!(home.rows(), 2);
    let gone = home
        .press("import_list", json!({"file": "rien"}), "c")
        .await
        .unwrap_err();
    assert!(gone.contains("déposez-le de nouveau"), "{gone}");
    let token = home
        .extensions
        .drop_file("releve.pdf", b"%PDF-1.7")
        .unwrap();
    let refused = home
        .press("import_list", json!({"file": token}), "pdf")
        .await
        .unwrap_err();
    assert!(refused.contains("aucun outil déclaré"), "{refused}");
    // Refused before anything ran, the drop is still there: the same words, not « gone ».
    let again = home
        .press("import_list", json!({"file": token}), "pdf-again")
        .await
        .unwrap_err();
    assert_eq!(again, refused);
}

// Given what a stop between the two renames of a write leaves: the old draft set aside, no new one
// When the draft is read, then written again
// Then the old one is read, and the new one replaces it whole
#[tokio::test]
async fn a_draft_a_stop_set_aside_is_read_again() {
    let home = Home::new();
    home.draft(&garden());
    let at = drafts::dir(&home.dirs, "garden").join("files");
    fs::rename(&at, at.with_extension("old")).unwrap();
    assert_eq!(home.extensions.draft_files("garden").unwrap(), garden());
    home.draft(&second());
    assert_eq!(home.extensions.draft_files("garden").unwrap(), second());
    assert!(!at.with_extension("old").exists());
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
    let proposal = home.propose(Some(second()), &[APPROVE]).await;
    home.engine
        .settle_proposal(&proposal.id, "refused")
        .await
        .unwrap();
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
    let proposal = home.proposal(&back).await.app;
    let data = proposal.evidence.data.unwrap();
    assert_eq!(data.title, "Ce que ce retour change pour vos données");
    assert!(
        data.changes[0].text.contains("mises de côté, pas effacées"),
        "{data:?}"
    );
    assert_eq!(data.changes[1].text, "« plant » : 1 ligne retirée.");
    assert!(data.changes[1].rows[0].contains("Menthe"), "{data:?}");
    assert_eq!(home.rows(), 2);
    let item = home.proposal(&back).await;
    home.answer(&item, APPROVE).await.unwrap();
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
    let proposal = home.propose(Some(files), &[APPROVE]).await;
    let why = home.answer(&proposal, APPROVE).await.unwrap_err();
    assert!(why.contains("rien n’a changé"), "{why}");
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

// Given a table with no primary key, from which a row was deleted
// When its data is copied
// Then every row keeps its rowid: a page that kept one still points to the same row, which
//   `VACUUM INTO` does not promise (2026-12-23)
#[test]
fn a_copy_keeps_the_rows_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("a.sqlite"), dir.path().join("b.sqlite"));
    let db = rusqlite::Connection::open(&from).unwrap();
    db.execute_batch(
        "CREATE TABLE note(text TEXT); INSERT INTO note VALUES ('a'), ('b'), ('c');
         DELETE FROM note WHERE text = 'b';",
    )
    .unwrap();
    drop(db);
    let rows = |at: &std::path::Path| -> Vec<(i64, String)> {
        let db = rusqlite::Connection::open(at).unwrap();
        db.prepare("SELECT rowid, text FROM note ORDER BY rowid")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    copy(&from, &to).unwrap();
    assert_eq!(rows(&to), [(1, "a".to_owned()), (3, "c".to_owned())]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&to).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let broken = dir.path().join("broken.sqlite");
    fs::write(
        &broken,
        "not a database, and long enough to be read as a header",
    )
    .unwrap();
    assert!(copy(&broken, &to).is_err());
    assert!(!to.exists());
}

// Given an extension whose id is the name of the folder of temporary copies, its data, and a copy
//   a stop left in that folder
// When Bosco backs itself up and the backup is restored
// Then the extension's data is there and the copy is not
#[test]
fn a_backup_leaves_out_the_temporary_copies_alone() {
    let dir = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(&dir.path().join("home")).unwrap();
    dirs.create().unwrap();
    let write = |place: &str| {
        let at = dirs.data_dir.join(place);
        crate::dirs::create_private(at.parent().unwrap()).unwrap();
        fs::write(at, "kept").unwrap();
    };
    write("extensions/extension-handover/note");
    write("extension-handover/call/releve.pdf");
    let report = crate::backup::backup(dirs.clone(), &dir.path().join("copy")).unwrap();
    let home = dir.path().join("restored");
    crate::restore::restore(&report.directory, &home).unwrap();
    let restored = AssistantDirs::under(&home).unwrap().data_dir;
    assert!(
        restored
            .join("extensions/extension-handover/note")
            .is_file()
    );
    assert!(!restored.join("extension-handover").exists());
}

// Given data of an extension in service, of a removed one and of a draft's trials, each with a
//   table without an integer key from which a row was deleted
// When Bosco backs itself up
// Then every copy keeps the rows' identity, as the data in place has it
#[test]
fn a_backup_keeps_the_rows_identity_of_every_extensions_data() {
    let dir = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(dir.path()).unwrap();
    dirs.create().unwrap();
    let kept = [
        "extensions/garden/data.sqlite",
        "extensions-removed/old/data.sqlite",
        "extension-drafts/garden/trial.sqlite",
    ];
    for place in kept {
        let at = dirs.data_dir.join(place);
        crate::dirs::create_private(at.parent().unwrap()).unwrap();
        let db = rusqlite::Connection::open(at).unwrap();
        db.execute_batch(
            "CREATE TABLE note(text TEXT); INSERT INTO note VALUES ('a'), ('b'), ('c');
             DELETE FROM note WHERE text = 'b';
             CREATE TABLE gone(bytes BLOB); INSERT INTO gone VALUES (zeroblob(100000));
             DROP TABLE gone;",
        )
        .unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let report = crate::backup::backup(dirs.clone(), &out.path().join("copy")).unwrap();
    for place in kept {
        let db = rusqlite::Connection::open(report.directory.join("data").join(place)).unwrap();
        let rows: Vec<i64> = db
            .prepare("SELECT rowid FROM note ORDER BY rowid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(rows, [1, 3], "{place}");
        // The pages as they are: `VACUUM INTO` renumbers only sometimes, but always rebuilds.
        let free = db.query_row("PRAGMA freelist_count", [], |row| row.get::<_, i64>(0));
        assert!(free.unwrap() > 0, "{place}");
    }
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
        let proposal = home.proposal(&id).await;
        assert_eq!(proposal.options, [APPROVE, APPROVE_ERASE]);
        let shown = home.proposal(&id).await.app;
        assert!(shown.removal);
        // He reads where it goes, and where to find it again.
        let data = shown.evidence.data.unwrap();
        assert!(
            data.changes[0].text.contains(&*aside.to_string_lossy())
                && data.changes[0].text.contains("« Données de côté »"),
            "{data:?}"
        );
        home.answer(&proposal, option).await.unwrap();
        assert!(home.extensions.list().unwrap().is_empty());
        assert!(!home.extensions.dir("garden").exists());
        assert_eq!(fs::read_dir(&aside).unwrap().count(), left);
    }
    home.approve(garden()).await;
    assert_eq!(home.rows(), 0);
}

// Given a home where no extension was ever approved, and a draft
// When its tool is tried for real, then its page
// Then what the tool wrote is kept in the trials' data and shown: the first extension of a home is
//   tried before any folder of approved ones exists (its Coordinator was stopped there, 2026-12-23)
#[tokio::test]
async fn the_first_draft_of_a_home_can_be_tried() {
    let home = Home::new();
    home.draft(&garden());
    let draft = home.extensions.draft("garden").unwrap();
    home.extensions.trial_data(&draft, false).await.unwrap();
    let args = json!({"name": "Thym", "every": 4, "place": "balcon"});
    let call = Some(Writes::new("try:1".to_owned(), "add", &args));
    let done = trial_call(&home, &draft, "add", args, call).await;
    assert_eq!(done.result, Ok(json!("Thym est suivie.")));
    let args = json!({"plant": null});
    let done = trial_call(&home, &draft, "page", args, None).await;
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

// Given a view that names what it calls new
// When it is read
// Then the page gets at most 200 keys, each once; a view that names none gets none, and a key
//   over 80 characters or something that is not a list of texts is a fault of the program
#[tokio::test]
async fn a_view_names_what_is_new_in_a_bounded_list_of_keys() {
    let home = Home::new();
    let with = |new: &str| {
        let mut files = garden();
        let program = files[PROGRAM].replace(
            "def page(plant=None):\n",
            &format!("def page(plant=None):\n    return {{{new}\"title\": \"Jardin\", \"summary\": \"s\", \"blocks\": []}}\n"),
        );
        files.insert(PROGRAM.into(), program);
        files.retain(|name, _| !name.starts_with("tests/"));
        files
    };
    home.approve(with("")).await;
    assert_eq!(home.page().await.new, None);
    home.approve(with(
        "\"new\": [\"a\", \"a\", \"x\" * 80] + [str(i) for i in range(300)], ",
    ))
    .await;
    let new = home.page().await.new.unwrap();
    assert_eq!(new.len(), 200);
    assert_eq!(new[..3], ["a".to_owned(), "x".repeat(80), "0".to_owned()]);
    for wrong in ["[1]", "[\"x\" * 81]", "[\"\"]"] {
        home.approve(with(&format!("\"new\": {wrong}, "))).await;
        assert_eq!(
            home.page().await.error.as_deref(),
            Some("new: a list of keys, each a text of 1 to 80 characters"),
            "{wrong}"
        );
    }
}

/// A page that shows the instant of its reading, and a test that names the hour.
fn dated_garden() -> Files {
    Files::from([
        (
            "extension.toml".to_owned(),
            "id = \"garden\"\ntitle = \"Relevé\"\napi = 1\n[views.page]\nplace = \"bar\"\n"
                .to_owned(),
        ),
        (
            PROGRAM.to_owned(),
            "def page():\n    return {\"title\": \"Relevé\", \"summary\": \"Un relevé.\", \"blocks\": [{\"type\": \"list\", \"items\": [{\"title\": \"Dernier relevé\", \"value\": now()}]}]}\n"
                .to_owned(),
        ),
        (
            "tests/heure.json".to_owned(),
            r#"{"title": "L’heure du relevé", "steps": [{"call": "page", "now": "2026-06-08T09:00:00+02:00", "expect": {"shows": ["8 juin 2026 à 09:00"]}}]}"#
                .to_owned(),
        ),
    ])
}

// Given an extension whose test names an hour, approved by an owner who then moves to Tokyo
// When Bosco starts for the first time since the approval
// Then its test is read as it was written and it stays in service
#[tokio::test]
async fn a_change_of_zone_does_not_suspend_an_extension_whose_test_names_an_hour() {
    let home = Home::new();
    home.approve(dated_garden()).await;
    home.engine.set_owner_zone("Asia/Tokyo").await.unwrap();
    Arc::clone(&home.extensions).start().await;
    let known = home.engine.known_extensions().unwrap();
    assert!(!known[0].suspended, "{:?}", known[0].reason);
}

// Given an owner in Tokyo
// When the same draft is checked by `bosco ext check` and for its proposal
// Then both find the same faults
#[tokio::test]
async fn ext_check_and_the_proposal_read_the_tests_alike() {
    let home = Home::new();
    home.engine.set_owner_zone("Asia/Tokyo").await.unwrap();
    let files = dated_garden();
    let worker = crate::n1::test_worker().worker().unwrap();
    let alone = check::Bench::new(&std::env::temp_dir(), &worker).unwrap();
    let by_command = check::check(&alone, "garden", &files, None).faults;
    let by_proposal = home.extensions.checked("garden", &files).await.unwrap();
    assert_eq!(by_command, by_proposal.faults);
}

// Given a dropped file, and a press that names it with an argument the tool does not know
// When the press is refused, then made again as it should be
// Then the file is still there to be read
#[tokio::test]
async fn a_press_refused_for_its_arguments_keeps_the_dropped_file() {
    let home = Home::new();
    home.approve(garden()).await;
    let token = home
        .extensions
        .drop_file("liste.csv", b"nom;jours\nMenthe;4\n")
        .unwrap();
    let with = json!({"file": token, "autre": 1});
    assert!(home.press("import_list", with, "c").await.is_err());
    let done = home.press("import_list", json!({"file": token}), "d").await;
    assert!(done.is_ok(), "{done:?}");
}

mod aside;
mod changes;
mod guards;
mod news;
mod refusals;
mod stops;
mod trials;
mod triggers;

// Given the statements of the other tests, as UTF-8 and as French banks write them, then bytes
//   that are no text past the first kilobytes, without a zero, and ones with a control character
// When each is given
// Then the first read as before, and the others are no text
#[test]
fn a_file_is_text_only_when_the_whole_of_it_is() {
    let text = |bytes: &[u8]| {
        given::given("releve.csv", bytes)
            .unwrap()
            .value
            .get("text")
            .map(|text| text.as_str().unwrap().to_owned())
    };
    let windows = b"Libell\xe9;Montant\r\nAlo\xe8s;12\x80;\x93ok\x94\t\n";
    assert_eq!(
        text(windows).unwrap(),
        "Libellé;Montant\r\nAloès;12€;“ok”\t\n"
    );
    assert_eq!(
        text("\u{feff}nom;jours\nThym;4\n".as_bytes()).unwrap(),
        "nom;jours\nThym;4\n"
    );
    let long = "a;b\n".repeat(2_000).into_bytes();
    for tail in [&b"\x00"[..], b"\x01\x02", b"\xff\x1b"] {
        let mut bytes = long.clone();
        bytes.extend_from_slice(tail);
        assert_eq!(text(&bytes), None, "{tail:?}");
    }
    assert_eq!(text(b"PK\x03\x04\x14\xff\x06rest"), None);
}

// Given files waiting from the page, and a tool that takes two files at once
// When more bytes of text than may wait are dropped, then two large files are given to one call
// Then the oldest are gone, and the call is refused
#[test]
fn texts_count_and_the_files_of_a_call_are_bounded() {
    let home = Home::new();
    let text = vec![b'a'; MAX_GIVEN];
    let inputs: Vec<rules::Input> = ["one", "two"]
        .into_iter()
        .map(|name| rules::Input {
            name: name.to_owned(),
            label: None,
            kind: Kind::File,
            optional: true,
        })
        .collect();
    let take = |with: Value| {
        let with = with.as_object().unwrap().clone();
        home.extensions
            .given_files(&inputs, &with, given::Giver::Page, true)
    };
    let tokens: Vec<String> = (0..14)
        .map(|_| home.extensions.drop_file("a.csv", &text).unwrap())
        .collect();
    let gone = take(json!({"one": tokens[0]})).err().unwrap();
    assert!(gone.contains("déposez-le de nouveau"), "{gone}");
    assert!(take(json!({"one": tokens[13]})).is_ok());
    let large = vec![0; 6_000_000];
    let one = home.extensions.drop_file("a.pdf", &large).unwrap();
    let two = home.extensions.drop_file("b.pdf", &large).unwrap();
    let why = take(json!({"one": one, "two": two})).err().unwrap();
    assert!(why.contains("dépassent 10 Mo ensemble"), "{why}");
}

// What the model copies from the guide of the pages is accepted, and draws.
#[test]
fn the_example_page_of_the_guide_is_a_good_extension() {
    let files: Files = ["extension.toml", "main.py", "page.html"]
        .into_iter()
        .map(|file| (file.to_owned(), block(&format!("page: {file}"))))
        .collect();
    let manifest = assistant_core::extension::read("trip", &files).unwrap();
    assert_eq!(manifest.views[0].html.as_deref(), Some("page.html"));
}
