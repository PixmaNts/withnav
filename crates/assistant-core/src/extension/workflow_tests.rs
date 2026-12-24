//! A tool a workflow may call: what it declares, that it reaches nothing outside, and whether a
//! step of a workflow still fits it.

use serde_json::json;

use super::workflow::{Access, fit};
use super::{Files, Manifest};

const TOML: &str = r#"
id = "shelf"
title = "Étagère"
api = 1
[reach]
fetch = ["https://api.example.org"]
[views.page]
place = "bar"
[tools.kept]
label = "Ce qui est rangé"
description = "Les titres rangés."
workflow = "read"
[tools.add]
label = "Ranger"
description = "Range un livre."
workflow = "write"
input = { title = "string", pages = "integer", day = "date?" }
labels = { title = "Titre", pages = "Pages", day = "Jour" }
[tools.button]
label = "Rafraîchir"
description = "Lit le site."
"#;

const PROGRAM: &str = r#"
def page():
    return None

def kept():
    # fetch is only named in this comment, and "send" in a text.
    return {"titles": "send"}

def add(title, pages, day):
    store(title)
    return {"ok": True}

def store(title):
    sql("INSERT INTO book VALUES (?)", title)

def button():
    fetch("https://api.example.org/x")
"#;

fn read(toml: &str, program: &str) -> Result<Manifest, String> {
    let files = Files::from([
        ("extension.toml".to_owned(), toml.to_owned()),
        ("main.py".to_owned(), program.to_owned()),
    ]);
    super::read("shelf", &files).map_err(|faults| faults.join("\n"))
}

// Given a manifest that opens two tools to workflows, beside a button that reads the web
// When it is read
// Then each says what a workflow may do with it, and the button stays closed
#[test]
fn a_tool_is_open_to_workflows_only_when_it_says_so() {
    let manifest = read(TOML, PROGRAM).unwrap();
    let access = |name: &str| manifest.tool(name).unwrap().workflow;
    assert_eq!(access("kept"), Some(Access::Read));
    assert_eq!(access("add"), Some(Access::Write));
    assert_eq!(access("button"), None);
    let bad = TOML.replace("workflow = \"read\"", "workflow = \"both\"");
    assert!(
        read(&bad, PROGRAM)
            .unwrap_err()
            .contains("\"read\" or \"write\"")
    );
    let file = TOML.replace("pages = \"integer\"", "pages = \"file\"");
    assert!(read(&file, PROGRAM).unwrap_err().contains("no file"));
}

// Given workflow tools whose code reaches outside, directly, through a helper, or by another name
// When the manifest is read
// Then each is refused and names what it reaches
#[test]
fn a_tool_open_to_workflows_never_reaches_outside() {
    for (program, word) in [
        (
            PROGRAM.replace("store(title)\n    return", "fetch(title)\n    return"),
            "fetch",
        ),
        (
            PROGRAM.replace(
                "def store(title):\n",
                "def store(title):\n    helper(title)\n",
            ) + "\ndef helper(x):\n    send(x)\n",
            "send",
        ),
        (
            PROGRAM.replace("def page():", "go = tool\n\ndef page():"),
            "tool",
        ),
        (
            PROGRAM.replace(
                "return {\"titles\": \"send\"}",
                "return {\"titles\": f\"{fetch('x')}\"}",
            ),
            "fetch",
        ),
    ] {
        let said = read(TOML, &program).unwrap_err();
        assert!(
            said.contains("a workflow") && said.contains(&format!("{word}()")),
            "{word}: {said}"
        );
    }
}

// Given a step of a workflow that calls a tool
// When the tool is as it says, then gone, closed, of another access or of other inputs
// Then the step fits only the first, and each other is said in French
#[test]
fn a_step_fits_the_tool_it_was_written_for() {
    let manifest = read(TOML, PROGRAM).unwrap();
    let step = |name: &str, access: &str, arguments: serde_json::Value| json!({"server": "extension:shelf", "name": name, "access": access, "arguments": arguments});
    let taking = |toml: &str, takes: serde_json::Value| {
        let manifest = read(toml, PROGRAM).unwrap();
        let step = json!({"name": "add", "access": "write", "takes": takes,
            "arguments": {"title": "'a'", "pages": "1"}});
        fit(Some(&manifest), "shelf", &step)
    };
    let approved = json!({"title": "string", "pages": "integer"});
    assert_eq!(taking(TOML, approved.clone()), Ok(()));
    for (old, new, name) in [
        ("pages = \"integer\"", "pages = \"money\"", "pages"),
        (
            "title = \"string\", pages",
            "title = [\"a\", \"b\"], pages",
            "title",
        ),
    ] {
        let said = taking(&TOML.replace(old, new), approved.clone()).unwrap_err();
        assert!(
            said.contains(&format!("change ce qu’elle attend pour « {name} »")),
            "{said}"
        );
    }
    // A choice more, a new input he may leave out and another label change nothing of its meaning.
    let chosen = TOML.replace("title = \"string\", pages", "title = [\"'a'\"], pages");
    let wider = chosen.replace("[\"'a'\"]", "[\"'a'\", \"b\"]");
    let takes = json!({"title": ["'a'"], "pages": "integer"});
    assert_eq!(taking(&wider, takes.clone()), Ok(()));
    assert!(taking(&chosen.replace("[\"'a'\"]", "[\"b\"]"), takes).is_err());
    let more = TOML
        .replace("day = \"date?\" }", "day = \"date?\", note = \"string?\" }")
        .replace("day = \"Jour\" }", "day = \"Date\", note = \"Note\" }");
    assert_eq!(taking(&more, approved), Ok(()));
    let good = step("add", "write", json!({"title": "'a'", "pages": "1"}));
    assert_eq!(fit(Some(&manifest), "shelf", &good), Ok(()));
    let said = |step| fit(Some(&manifest), "shelf", &step).unwrap_err();
    assert!(said(step("drop", "write", json!({}))).contains("n’a plus d’action « drop »"));
    assert!(said(step("button", "write", json!({}))).contains("n’est plus ouverte aux workflows"));
    assert!(said(step("kept", "write", json!({}))).contains("ne fait plus que lire"));
    assert!(said(step("add", "read", json!({}))).contains("écrit maintenant"));
    assert!(said(step("add", "write", json!({"title": "'a'"}))).contains("« pages »"));
    let extra = json!({"title": "'a'", "pages": "1", "isbn": "'x'"});
    assert!(said(step("add", "write", extra)).contains("« isbn »"));
    let gone = fit(None, "shelf", &step("add", "write", json!({}))).unwrap_err();
    assert!(gone.contains("n’est pas en service"), "{gone}");
}
