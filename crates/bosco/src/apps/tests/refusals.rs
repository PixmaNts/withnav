//! What a version may not be, found by its checks before any proposal: a program that outlives its own
//! transaction, a clock Bosco does not give, a test that is not one, a button that pretends.

use super::*;

const TOML: &str = "id = \"jardin\"\ntitle = \"Jardin\"\napi = 1\n[views.page]\nplace = \"bar\"\n[tools.add]\nlabel = \"Ajouter\"\ndescription = \"Ajoute.\"\n";
const LOAD: &str = "[tools.load]\nlabel = \"Importer\"\ndescription = \"Lit.\"\ninput = { file = \"file\" }\nlabels = { file = \"Relevé\" }\n";
const TABLE: &str = "-- step 1\nCREATE TABLE test(id INTEGER PRIMARY KEY);\n";
const PAGE: &str = "def page():\n    return {'title': 'Jardin', 'summary': 'Solde : -42 €', 'blocks': []}\ndef add():\n    pass\n";
const SEEN: &str = r#"{"steps": [{"call": "page", "expect": {"shows": "Solde"}}]}"#;

fn files(toml: &str, program: &str, schema: &str, test: &str) -> Files {
    Files::from([
        ("app.toml".into(), toml.into()),
        (PROGRAM.into(), program.into()),
        (SCHEMA.into(), schema.into()),
        ("tests/check.json".into(), test.into()),
    ])
}

fn faults(files: &Files) -> String {
    let home = Home::new();
    let bench = home.apps.bench().unwrap();
    check::check(&bench, "jardin", files, None)
        .faults
        .join("\n")
}

#[tokio::test]
async fn workflow_action_tests_cannot_use_recorded_outside_answers() {
    let toml = format!("{TOML}workflow = \"write\"\n[reach]\nfetch = [\"https://example.org\"]\n");
    let program = PAGE.replace(
        "    pass",
        "    fetch('https://example.org/')\n    return 'ok'",
    );
    let test = r#"{"steps": [{"call": "add", "fetch": {"*": "ok"}, "expect": {"says": "ok"}}]}"#;
    let said = faults(&files(&toml, &program, TABLE, test));
    assert!(
        said.contains("workflow action cannot reach outside"),
        "{said}"
    );
}

// Given a program that catches the error of a query which made SQLite end the transaction, then
//   writes again and fails
// When it is called
// Then no row stays, neither before nor after that query, and the author is told what ended it
#[tokio::test]
async fn a_transaction_that_sqlite_ended_ends_the_call() {
    let program = "def page():\n    return {'title': 'Jardin', 'summary': 'Vide', 'blocks': []}\ndef add():\n    sql('INSERT INTO test VALUES(1)')\n    try:\n        sql('INSERT OR ROLLBACK INTO test VALUES(1)')\n    except ValueError:\n        pass\n    sql('INSERT INTO test VALUES(2)')\n    raise ValueError('annuler')\n";
    let nothing = r#"{"steps": [{"call": "add", "expect": {"raises": "transaction"}}, {"sql": "SELECT * FROM test", "rows": []}]}"#;
    assert_eq!(faults(&files(TOML, program, TABLE, nothing)), "");
    // The same program without its own failure: what it wrote after is not kept either.
    let program = program.replace("    raise ValueError('annuler')\n", "    return 'fait'\n");
    assert_eq!(faults(&files(TOML, &program, TABLE, nothing)), "");
}

// Given a schema whose steps write a row
// When it is checked on an empty database
// Then it is no fault, and the rows of the program are counted apart
#[tokio::test]
async fn a_schema_may_bring_rows_of_its_own() {
    let seeded = format!("{TABLE}INSERT INTO test(id) VALUES(100);\n");
    let home = Home::new();
    let bench = home.apps.bench().unwrap();
    let checked = check::check(&bench, "jardin", &files(TOML, PAGE, &seeded, SEEN), None);
    assert_eq!(checked.faults, Vec::<String>::new());
    assert_eq!(checked.seeds, [("test".to_owned(), 1)]);
}

// Given queries and schemas that read SQLite's clock, one with the word « now » given as a value
// When they are checked with a test dated 2001
// Then each is refused by its name, whatever the way it is written
#[tokio::test]
async fn sqlite_gives_no_date_of_its_own() {
    let test = r#"{"steps": [{"call": "page", "now": "2001-01-01T12:00:00Z", "expect": {"shows": "2001"}}]}"#;
    for query in [
        "SELECT strftime (\"%Y-%m-%d\", ?) AS day', 'now",
        "SELECT date(?) AS day', 'now",
        "SELECT datetime(?, ''+1 day'') AS day', '2001-01-01",
        "SELECT CURRENT_DATE AS day",
        "SELECT /* x */ julianday(''n''||''ow'') AS day",
        "SELECT random() AS day",
    ] {
        let query = query.replace("''", "\\'");
        let program = PAGE.replace("'Solde : -42 €'", &format!("str(sql('{query}')[0]['day'])"));
        let said = faults(&files(TOML, &program, TABLE, test));
        assert!(said.contains("no clock"), "{query}: {said}");
    }
    for step in [
        "CREATE TABLE a(day TEXT DEFAULT CURRENT_DATE);",
        "CREATE TABLE a(day TEXT DEFAULT (date('now')));",
        "CREATE VIEW b AS SELECT unixepoch() AS at;",
        "CREATE TABLE a(day TEXT CHECK (day < date('now')));",
        "CREATE TABLE a(x, day TEXT AS (strftime('%Y', x)));",
    ] {
        let said = faults(&files(TOML, PAGE, &format!("{TABLE}{step}\n"), SEEN));
        assert!(said.contains("no clock"), "{step}: {said}");
    }
    // Other defaults are no date.
    let plain = "CREATE TABLE a(n INTEGER DEFAULT 0, t TEXT DEFAULT 'date', u TEXT DEFAULT x, v DEFAULT (1 + 2));";
    let said = faults(&files(TOML, PAGE, &format!("{TABLE}{plain}\n"), SEEN));
    assert_eq!(said, "");
}

// Given tests that are well written and assert nothing, one that does, and one that fails
// When they are checked
// Then a weak one is a fault of the draft, and a call that fails is a fault whatever the test
//   asserts
#[tokio::test]
async fn a_test_that_proves_nothing_is_a_fault() {
    let home = Home::new();
    let bench = home.apps.bench().unwrap();
    let played = |steps: &str| {
        let test = format!(r#"{{"title": "Une page", "steps": {steps}}}"#);
        let checked = check::check(&bench, "jardin", &files(TOML, PAGE, TABLE, &test), None);
        (checked.faults.join("\n"), checked.passed)
    };
    for weak in [
        r#"[{"call": "page"}]"#,
        r#"[{"call": "page", "expect": {}}]"#,
        r#"[{"call": "page", "expect": {"shows": ""}}]"#,
        r#"[{"call": "page", "expect": {"shows": []}}]"#,
        r#"[{"call": "page", "expect": {"hides": " "}}]"#,
        r#"[{"call": "page", "expect": {"none": false}}]"#,
    ] {
        let (said, passed) = played(weak);
        assert!(said.contains("asserts nothing"), "{weak}: {said}");
        assert_eq!(passed, Vec::<String>::new());
    }
    let good = r#"[{"call": "page"}, {"call": "page", "expect": {"shows": "Solde"}}]"#;
    assert_eq!(played(good), (String::new(), vec!["Une page".to_owned()]));
    let raises = PAGE.replace("    return {", "    raise ValueError('non')\n    return {");
    let weak = r#"{"steps": [{"call": "add"}]}"#;
    assert!(faults(&files(TOML, &raises, TABLE, weak)).contains("non"));
}

// Given tests that mix two kinds of step, name an unknown key, or hold a value of the wrong type
// When they are checked
// Then each is refused with its step
#[tokio::test]
async fn a_malformed_test_is_refused() {
    for (steps, part) in [
        (r#"[{"call": "page", "expect": false}]"#, "expect"),
        (r#"[{"call": "page", "expect": {"show": "a"}}]"#, "show"),
        (r#"[{"call": "page", "expect": {"shows": true}}]"#, "shows"),
        (r#"[{"call": "page", "expect": {"none": "oui"}}]"#, "none"),
        (
            r#"[{"call": "page", "expect": {"none": true, "shows": "a"}}]"#,
            "none",
        ),
        (
            r#"[{"call": "add", "expect": {"raises": "x", "says": "y"}}]"#,
            "raises",
        ),
        (
            r#"[{"call": "page", "expect": {"shows": "never"}, "sql": "SELECT 1 AS n", "rows": [{"n": 1}]}]"#,
            "unknown field",
        ),
        (r#"[{"sql": "SELECT 1 AS n"}]"#, "rows"),
        (r#"[{"sql": "SELECT 1 AS n", "rows": {"n": 1}}]"#, "rows"),
        (
            r#"[{"call": "page", "now": "hier", "expect": {"shows": "Solde"}}]"#,
            "now",
        ),
        (
            r#"[{"call": "page", "args": [], "expect": {"shows": "Solde"}}]"#,
            "args",
        ),
        (
            r#"[{"call": "page", "fetch": "x", "expect": {"shows": "Solde"}}]"#,
            "fetch",
        ),
        (r#"["page"]"#, "step"),
    ] {
        let said = faults(&files(
            TOML,
            PAGE,
            TABLE,
            &format!("{{\"steps\": {steps}}}"),
        ));
        assert!(
            said.contains("tests/check.json") && said.contains(part),
            "{steps}: {said}"
        );
    }
    for (test, part) in [
        (r#"{"steps": 3}"#, "steps"),
        (r#"{"steps": [], "name": "x"}"#, "name"),
    ] {
        let said = faults(&files(TOML, PAGE, TABLE, test));
        assert!(said.contains(part), "{said}");
    }
}

// Given a page that says « Solde : -42 € », and one with 1 042,50 €
// When tests look for figures
// Then only the whole figure with its sign is found there, never a part of it
#[tokio::test]
async fn a_figure_is_found_whole_with_its_sign() {
    let finds = |summary: &str, wanted: &str| {
        let program = PAGE.replace("Solde : -42 €", summary);
        let test = format!(r#"{{"steps": [{{"call": "page", "expect": {{"shows": {wanted}}}}}]}}"#);
        faults(&files(TOML, &program, TABLE, &test)).is_empty()
    };
    for (summary, wanted, found) in [
        ("Solde : -42 €", "\"42\"", false),
        ("Solde : -42 €", "42", false),
        ("Solde : -42 €", "\"-42\"", true),
        ("Solde : -42 €", "-42", true),
        ("Solde : 1\u{202f}042,50 €", "\"042,50\"", false),
        ("Solde : 1\u{202f}042,50 €", "\"1 042\"", false),
        ("Solde : 1\u{202f}042,50 €", "\"1 042,50 €\"", true),
        ("142 plantes", "\"42 plantes\"", false),
        ("142 plantes", "\"142 plantes\"", true),
        ("Le 2026-11-02", "\"11-02\"", true),
    ] {
        assert_eq!(finds(summary, wanted), found, "{wanted} in {summary}");
    }
}

// Given buttons that fill in a file by themselves, or give Bosco's own button other words
// When the view is checked
// Then both are refused: only the owner gives a file, and Bosco's button says what it does
#[tokio::test]
async fn a_button_neither_gives_a_file_nor_renames_bosco() {
    let with = |button: &str| {
        let program = format!(
            "{}def load(file):\n    return file['name']\n",
            PAGE.replace("'blocks': []", &format!("'blocks': [], 'do': [{button}]"))
        );
        faults(&files(&format!("{TOML}{LOAD}"), &program, TABLE, SEEN))
    };
    let said = with(
        "{'tool': 'load', 'with': {'file': {'name': 'x', 'text': 'x', 'path': 'pieces-jointes/old.csv'}}, 'label': 'Voir le détail'}",
    );
    assert!(
        said.contains("file") && said.contains("leave it out"),
        "{said}"
    );
    assert_eq!(with("{'tool': 'load'}"), "");
    let said = with("{'task': {'title': 'Autre chose'}, 'label': 'Voir le détail'}");
    assert!(said.contains("label"), "{said}");
    let said = with("{'task': {'title': 'Tailler', 'due': 'bientôt'}}");
    assert!(said.contains("due"), "{said}");
    assert_eq!(
        with("{'task': {'title': 'Tailler', 'due': '2027-02-01'}}"),
        ""
    );
}
