//! A workflow's step on an extension, through the real server: what the two cards say, what a run
//! writes, a write made once across a crash, and a version that no longer fits.

use std::time::Duration;

use serde_json::{Value, json};

use super::*;

const TOML: &str = r#"
id = "notes"
title = "Étagère"
api = 1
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
input = { title = "string" }
labels = { title = "Titre" }
"#;

const PROGRAM: &str = r#"
def page():
    rows = sql("SELECT text FROM note ORDER BY id")
    return {"title": "Étagère", "summary": str(len(rows)),
            "blocks": [{"type": "list", "items": [{"title": r["text"]} for r in rows]}]}

def kept():
    return {"titles": ", ".join([r["text"] for r in sql("SELECT text FROM note ORDER BY id")])}

def add(title):
    if title == "huge":
        sql("INSERT INTO note(text) VALUES (?)", title)
        return {"count": 0, "junk": "x" * 70000}
    sql("INSERT INTO note(text) VALUES (?)", title)
    return {"count": len(sql("SELECT id FROM note"))}
"#;

fn step(id: &str, name: &str, access: &str, arguments: Value, result: Value) -> Value {
    let takes: serde_json::Map<String, Value> = arguments
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| (name.clone(), json!("string")))
        .collect();
    json!({"id": id, "tool": {"server": "extension:notes", "name": name, "access": access,
        "arguments": arguments, "takes": takes, "result": result}})
}

/// A workflow that reads what is kept, then adds one title made of it.
fn workflow(id: &str, title: &str) -> String {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60}, "outputs": {"titles": {"type": "string"}},
        "steps": [
            step("before", "kept", "read", json!({}), json!({"titles": {"type": "string"}})),
            step("put", "add", "write", json!({"title": title}), json!({"count": {"type": "integer"}})),
            {"id": "fin", "output": {"titles": "before.titles"}}
        ]
    })
    .to_string()
}

struct Shelf {
    home: Home,
    talk: Talk,
}

impl Shelf {
    async fn new() -> Self {
        let mcp = support::mcp_server().await;
        let (home, mut talk) = talking_to_notes(&mcp, &[support::SEARCH]).await;
        talk.write(TOML, PROGRAM, "page", json!({})).await;
        talk.approve().await;
        Self { home, talk }
    }

    /// The pending card, once `tool` proposed something.
    async fn card(&mut self) -> Value {
        let cards = self.talk.bosco.get("/api/v1/cards?state=pending").await;
        cards["items"][0].clone()
    }

    async fn answer(&mut self, card: &Value) {
        let id = card["id"].as_str().unwrap_or_else(|| panic!("{card}"));
        let option = if card.to_string().contains("\"approve\"") {
            "approve"
        } else {
            "approve_tried"
        };
        let answer = json!({"option": option, "binding": card["binding"]});
        let (status, said) = self
            .talk
            .bosco
            .post(&format!("/api/v1/cards/{id}/answer"), answer.to_string())
            .await;
        assert_eq!(status, 200, "{said}");
    }

    async fn propose(&mut self, definition: &str) -> String {
        self.talk
            .call("workflow_propose", json!({"definition": definition}))
            .await
    }

    async fn install(&mut self, id: &str, title: &str) -> Value {
        let said = self.propose(&workflow(id, title)).await;
        let card = self.card().await;
        assert!(card["id"].is_string(), "{said}");
        let change = self
            .talk
            .bosco
            .get(&format!("/api/v1/cards/{}", card["id"].as_str().unwrap()))
            .await;
        self.answer(&card).await;
        change
    }

    fn stop(&mut self) {
        let _ = self.talk.bosco.child.kill();
        let _ = self.talk.bosco.child.wait();
    }

    fn engine_sql(&self, sql: &str) {
        rusqlite::Connection::open(self.home.data().join("engine.db"))
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    /// Bosco again, with a new conversation of the Coordinator.
    async fn start(&mut self) {
        self.talk.bosco = self.home.serve();
        let (status, made) = self
            .talk
            .bosco
            .post("/api/v1/personas/coordinator/conversations", "{}")
            .await;
        assert_eq!(status, 200, "{made}");
        self.talk.id = made["session_id"].as_str().unwrap().to_owned();
        self.talk.seen = 0;
    }

    async fn run_of(&mut self, id: &str, reference: &str) -> Value {
        self.run(id, reference).await
    }

    /// Gives the workflow its note, and its finished run.
    async fn run(&mut self, id: &str, reference: &str) -> Value {
        self.talk
            .call(
                "workflow_run_note",
                json!({"workflow": id, "reference": reference, "text": "go"}),
            )
            .await;
        for _ in 0..300 {
            let runs = self.talk.bosco.get("/api/v1/runs").await;
            let done = runs["items"].as_array().unwrap().iter().find(|run| {
                run["workflow_id"] == id
                    && !matches!(run["state"].as_str(), Some("queued" | "running" | "held"))
            });
            if let Some(run) = done {
                return run.clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the run of {id} never ended");
    }

    async fn titles(&mut self) -> Vec<String> {
        let page = self.talk.bosco.page().await;
        let items = page["display"]["blocks"][0]["items"].as_array();
        items
            .into_iter()
            .flatten()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn detail(&mut self) -> Value {
        self.talk.bosco.get("/api/v1/extensions/notes").await
    }

    async fn change_extension(&mut self, toml: &str, program: &str) -> Value {
        self.talk.write(toml, program, "page", json!({})).await;
        let args = json!({"id": "notes", "sentence": "Des notes."});
        self.talk.call("extension_propose", args).await;
        let card = self.card().await;
        let shown = self
            .talk
            .bosco
            .get(&format!(
                "/api/v1/cards/{}/extension",
                card["id"].as_str().unwrap()
            ))
            .await;
        self.answer(&card).await;
        shown
    }
}

fn abilities(all: &Value) -> Vec<String> {
    all["abilities"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| a["text"].as_str().unwrap().to_owned())
        .collect()
}

// Given an extension whose tools are open to workflows
// When a workflow that reads and writes in it is proposed, approved and run twice
// Then each card says who reads and writes what, each run writes once, and the page, which tells
//   that it was written, shows it
#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_reads_and_writes_in_an_extension() {
    let mut s = Shelf::new().await;
    let change = s.install("veille", "'premier'").await;
    let definition = change["change"]["definition"].as_str().unwrap();
    assert!(definition.contains("\"access\": \"write\""), "{change}");
    let said = change.to_string();
    assert!(
        said.contains("lit dans l’extension notes (action kept), puis écrit dans l’extension notes (action add)"),
        "{said}"
    );
    let detail = s.detail().await;
    let shown = abilities(&detail);
    for line in [
        "Le workflow « veille » lit ses données (action « kept »).",
        "Le workflow « veille » écrit dans ses données (action « add »).",
        "Un workflow que vous approuvez peut écrire dans ses données avec l’action « Ranger », sans rien envoyer à l’extérieur.",
    ] {
        assert!(shown.contains(&line.to_owned()), "{shown:#?}");
    }
    let before = s.talk.bosco.get("/api/v1/extensions").await["items"][0]["written"].clone();
    assert_eq!(s.titles().await, [""; 0]);

    let run = s.run("veille", "n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    let after = s.talk.bosco.get("/api/v1/extensions").await["items"][0]["written"].clone();
    assert!(after.as_u64() > before.as_u64(), "{before} {after}");
    assert_eq!(s.titles().await, ["premier"]);
    assert_eq!(s.run("veille", "n2").await["state"], "succeeded");
    assert_eq!(s.titles().await, ["premier", "premier"]);
    // No written rule decides an extension's tool: the approval does.
    let rights = s.talk.bosco.get("/api/v1/admin/rights").await;
    assert!(
        rights["workflows"]
            .to_string()
            .contains("extension:notes/add"),
        "{rights}"
    );

    // Withdrawn, it writes no more.
    let withdraw = json!({"kind": "tool", "target": "extension:notes/add"}).to_string();
    let (status, said) = s
        .talk
        .bosco
        .post("/api/v1/admin/rights/workflows/veille/withdraw", withdraw)
        .await;
    assert_eq!(status, 204, "{said}");
    assert_eq!(s.run("veille", "n3").await["state"], "failed");
    assert_eq!(s.titles().await.len(), 2);
}

// Given a run that stopped after its write was kept and before the engine recorded the answer
// When Bosco starts again and takes the run back
// Then the step is made again, answers the same, and nothing more is written
#[tokio::test(flavor = "multi_thread")]
async fn a_write_is_kept_once_across_a_stop() {
    let mut s = Shelf::new().await;
    s.install("veille", "'premier'").await;
    let run = s.run("veille", "n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(s.titles().await, ["premier"]);
    let _ = s.talk.bosco.child.kill();
    let _ = s.talk.bosco.child.wait();
    // As a stop between the two commits leaves it: the rows are in the extension, the engine
    // still says « dispatching » under a claim that has expired.
    let db = rusqlite::Connection::open(s.home.data().join("engine.db")).unwrap();
    db.execute_batch(
        "DELETE FROM node_result WHERE node_id IN ('put','fin');
         DELETE FROM output; DELETE FROM effect WHERE node_id='fin';
         UPDATE effect SET state='dispatching', outcome=NULL WHERE node_id='put';
         UPDATE run SET state='running', next_node='put', claim_owner='gone', claim_expiry=1,
           finished_at=NULL, finished_sequence=NULL;",
    )
    .unwrap();
    drop(db);
    s.talk.bosco = s.home.serve();
    let id = run["id"].as_str().unwrap();
    for _ in 0..600 {
        let again = s.talk.bosco.get(&format!("/api/v1/runs/{id}")).await;
        if again["state"] == "succeeded" {
            assert_eq!(s.titles().await, ["premier"]);
            return;
        }
        assert_ne!(again["state"], "stopped", "{again}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the run was not taken back");
}

// Given a workflow that writes in an extension
// When a version that asks another input takes over, then one without the tool, then the
//   extension is removed, and at last a version that fits comes back
// Then the card of each change names the workflow it would break, the workflow says why it does
//   not run and writes nothing, and it works again once the tool fits again
#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_is_not_run_blindly_against_another_version() {
    let mut s = Shelf::new().await;
    s.install("veille", "'premier'").await;
    let other = TOML.replace(
        "input = { title = \"string\" }\nlabels = { title = \"Titre\" }",
        "input = { title = \"string\", day = \"date\" }\nlabels = { title = \"Titre\", day = \"Jour\" }",
    );
    let program = PROGRAM.replace("def add(title):", "def add(title, day):");
    let card = s.change_extension(&other, &program).await;
    let first = abilities(&card).first().cloned().unwrap_or_default();
    assert_eq!(
        first,
        "Le workflow « veille » ne fonctionnera plus tant qu’il n’aura pas été revu. L’action « add » de l’extension « Étagère » demande maintenant « day »."
    );
    let workflow_page = s.talk.bosco.get("/api/v1/workflows/veille").await;
    assert_eq!(
        workflow_page["problem"],
        "L’action « add » de l’extension « Étagère » demande maintenant « day »."
    );
    let run = s.run("veille", "n1").await;
    assert_eq!(run["state"], "failed", "{run}");
    assert_eq!(run["failure_cause"], workflow_page["problem"]);
    // Three times over does not put the workflow out of service.
    for n in 2..5 {
        assert_eq!(s.run("veille", &format!("n{n}")).await["state"], "failed");
    }
    assert_eq!(
        s.talk.bosco.get("/api/v1/workflows/veille").await["state"],
        "enabled"
    );

    let closed = TOML.replace("workflow = \"write\"\n", "");
    s.change_extension(&closed, PROGRAM).await;
    let run = s.run("veille", "closed").await;
    assert!(
        run["failure_cause"]
            .as_str()
            .unwrap()
            .contains("n’est plus ouverte aux workflows"),
        "{run}"
    );

    let (status, said) = s
        .talk
        .bosco
        .post("/api/v1/extensions/notes/removal", "{}")
        .await;
    assert_eq!(status, 201, "{said}");
    let card = s.card().await;
    let shown = s
        .talk
        .bosco
        .get(&format!(
            "/api/v1/cards/{}/extension",
            card["id"].as_str().unwrap()
        ))
        .await;
    assert!(
        abilities(&shown)[0].contains("« veille » ne fonctionnera plus"),
        "{shown}"
    );
    let answer = json!({"option": card["options"][0], "binding": card["binding"]});
    let (status, said) = s
        .talk
        .bosco
        .post(
            &format!("/api/v1/cards/{}/answer", card["id"].as_str().unwrap()),
            answer.to_string(),
        )
        .await;
    assert_eq!(status, 200, "{said}");
    let run = s.run("veille", "removed").await;
    assert!(
        run["failure_cause"]
            .as_str()
            .unwrap()
            .contains("n’est pas en service"),
        "{run}"
    );

    s.talk.write(TOML, PROGRAM, "page", json!({})).await;
    s.talk.approve().await;
    let run = s.run("veille", "back").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(s.titles().await, ["premier"]);
}

// Given steps that do not fit what the extension opens, and an answer too large to keep
// When each is proposed or run
// Then each is refused with what to do, and nothing is written
#[tokio::test(flavor = "multi_thread")]
async fn a_step_that_does_not_fit_is_refused_with_what_to_do() {
    let mut s = Shelf::new().await;
    for (definition, words) in [
        (
            workflow("w", "'a'").replace("\"access\":\"write\"", "\"access\":\"read\""),
            r#"say \"access\": \"write\""#,
        ),
        (
            workflow("w", "'a'").replace("extension:notes", "extension:ailleurs"),
            "extension.toml",
        ),
        (
            workflow("w", "'a'").replace("\"persona\":\"budget\"", "\"persona\":\"veilleur\""),
            "persona_propose",
        ),
    ] {
        let said = s.propose(&definition).await;
        assert!(said.contains(words), "{words}: {said}");
    }
    // A field the step declares, and too large to keep.
    let definition = workflow("gros", "'huge'").replace(
        r#""count":{"type":"integer"}"#,
        r#""junk":{"type":"string"}"#,
    );
    let said = s.propose(&definition).await;
    let card = s.card().await;
    assert!(card["id"].is_string(), "{said}");
    s.answer(&card).await;
    let run = s.run("gros", "n1").await;
    assert_eq!(run["state"], "failed", "{run}");
    assert_eq!(
        s.titles().await,
        [""; 0],
        "nothing of a refused answer is kept"
    );
}

/// [`talking`] with the Coordinator also allowed to hand a note to a workflow.
async fn talking_to_notes(mcp: &wiremock::MockServer, granted: &[&str]) -> (Home, Talk) {
    let (home, mut talk) = talking(mcp, granted).await;
    let file = home.path().join("config/personas/coordinator.md");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replacen(
        "  workflow_propose: true",
        "  workflow_run_note: true\n  workflow_propose: true",
        1,
    );
    std::fs::write(&file, text).unwrap();
    // The workflows' persona holds the search tool the guide's example lists.
    let file = home.path().join("config/personas/budget.md");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replacen("tool: theirs", "tool: searxng_web_search", 1);
    std::fs::write(&file, text).unwrap();
    let _ = talk.bosco.child.kill();
    let _ = talk.bosco.child.wait();
    talk.bosco = home.serve();
    let (status, made) = talk
        .bosco
        .post("/api/v1/personas/coordinator/conversations", "{}")
        .await;
    assert_eq!(status, 200, "{made}");
    talk.id = made["session_id"].as_str().unwrap().to_owned();
    talk.seen = 0;
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let rules = PermissionStore::open(home.data()).unwrap();
    for tool in ["workflow_propose", "workflow_run_note"] {
        rules
            .add(
                tool,
                "*",
                Effect::Allow,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
    }
    (home, talk)
}

const SKILL: &str = include_str!("../../assets/skills/workflow-authoring/SKILL.md");

/// The extension the guide's example speaks of.
const GARDEN: &str = r#"
id = "jardin"
title = "Jardin"
api = 1
[views.page]
place = "bar"
[tools.recent]
label = "Déjà dit"
description = "Les conseils déjà donnés et les sources."
workflow = "read"
[tools.keep]
label = "Garder"
description = "Garde un conseil."
workflow = "write"
input = { title = "string", why = "text", source = "string" }
labels = { title = "Titre", why = "Pourquoi", source = "Source" }
"#;

const GARDENER: &str = r#"
def page():
    return {"title": "Jardin", "summary": "Les conseils de la semaine.", "blocks": []}

def recent():
    rows = sql("SELECT text FROM note ORDER BY id")
    return {"told": ", ".join([r["text"] for r in rows]), "sources": ""}

def keep(title, why, source):
    if not sql("SELECT id FROM note WHERE text = ?", title):
        sql("INSERT INTO note(text) VALUES (?)", title)
    return {"count": len(sql("SELECT id FROM note"))}
"#;

// Given the worked example of the authoring guide, and the extension it speaks of
// When it is proposed as it is written, for a persona of this home
// Then Bosco accepts it, and its card says what it reads and writes
#[tokio::test(flavor = "multi_thread")]
async fn the_example_of_the_guide_is_accepted() {
    let mut s = Shelf::new().await;
    let toml = GARDEN.to_owned();
    let test = json!({"title": "Une page", "steps": [{"call": "page"}]});
    let files = json!({"id": "jardin", "files": {"extension.toml": toml, "main.py": GARDENER,
        "schema.sql": SCHEMA, "tests/page.json": test.to_string()}});
    let said = s.talk.call("extension_write", files).await;
    assert!(!said.contains("REFUSED"), "{said}");
    let args = json!({"id": "jardin", "sentence": "Le jardin."});
    let said = s.talk.call("extension_propose", args).await;
    let card = s.card().await;
    assert!(card["id"].is_string(), "{said}");
    s.answer(&card).await;

    let start = SKILL.find("```json\n{\"lang\": 1").expect("the example") + 8;
    let example = &SKILL[start..start + SKILL[start..].find("```").unwrap()];
    let definition = example.replace("\"persona\": \"jardinier\"", "\"persona\": \"budget\"");
    let said = s.propose(&definition).await;
    let card = s.card().await;
    assert!(card["id"].is_string(), "{said}");
    let text = card.to_string();
    let detail = s
        .talk
        .bosco
        .get(&format!("/api/v1/cards/{}", card["id"].as_str().unwrap()))
        .await
        .to_string();
    assert!(
        detail.contains("lit dans l’extension jardin (action recent)")
            && detail.contains("écrit dans l’extension jardin (action keep)"),
        "{text} {detail}"
    );
}

// Given a workflow that keeps each item of a list it was given
// When two notes start it at once
// Then every item is kept once, whatever the two runs do of each other
#[tokio::test(flavor = "multi_thread")]
async fn each_item_of_a_list_is_kept_once_by_runs_at_once() {
    let mut s = Shelf::new().await;
    let definition = json!({
        "lang": 1, "kind": "workflow", "id": "liste", "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60}, "outputs": {"ok": {"type": "boolean"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)", "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 5, "as": "item", "do": [
                    step("put", "add", "write", json!({"title": "item"}), json!({"count": {"type": "integer"}}))]}}
            ], "else": []},
            {"id": "fin", "output": {"ok": "True"}}
        ]
    });
    let said = s.propose(&definition.to_string()).await;
    let card = s.card().await;
    assert!(card["id"].is_string(), "{said}");
    s.answer(&card).await;
    for (reference, items) in [("a", ["un", "deux"]), ("b", ["trois", "quatre"])] {
        s.talk
            .call(
                "workflow_run_note",
                json!({"workflow": "liste", "reference": reference, "text": "go", "items": items}),
            )
            .await;
    }
    for _ in 0..300 {
        let runs = s.talk.bosco.get("/api/v1/runs").await;
        let done = runs["items"].as_array().unwrap();
        if done.len() == 2 && done.iter().all(|run| run["state"] == "succeeded") {
            let mut titles = s.titles().await;
            titles.sort();
            assert_eq!(titles, ["deux", "quatre", "trois", "un"]);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the runs never ended");
}

// Given a workflow that writes a text in an extension
// When a version takes over where the same input takes a number
// Then the card warns of it, and the run says in French that the action no longer takes what it
//   gives, without counting against the workflow
#[tokio::test(flavor = "multi_thread")]
async fn an_input_that_changes_its_type_is_said_too() {
    let mut s = Shelf::new().await;
    s.install("veille", "'premier'").await;
    let other = TOML.replace(
        "input = { title = \"string\" }",
        "input = { title = \"integer\" }",
    );
    let card = s.change_extension(&other, PROGRAM).await;
    let changed =
        "L’action « add » de l’extension « Étagère » change ce qu’elle attend pour « title ».";
    assert_eq!(
        abilities(&card)[0],
        format!(
            "Le workflow « veille » ne fonctionnera plus tant qu’il n’aura pas été revu. {changed}"
        )
    );
    let run = s.run("veille", "n1").await;
    assert_eq!(run["failure_cause"], changed);
    assert_eq!(s.titles().await, [""; 0]);
    let workflow = s.talk.bosco.get("/api/v1/workflows/veille").await;
    assert_eq!(
        (&workflow["state"], &workflow["failure_streak"]),
        (&json!("enabled"), &json!(0))
    );
}

// Given a step whose declared result the program no longer returns
// When the run makes the call
// Then the step fails and nothing of the call is kept
#[tokio::test(flavor = "multi_thread")]
async fn a_step_that_cannot_keep_its_answer_writes_nothing() {
    let mut s = Shelf::new().await;
    let definition = workflow("veille", "'premier'").replace(
        r#""count":{"type":"integer"}"#,
        r#""total":{"type":"integer"}"#,
    );
    assert!(definition.contains("total"));
    let said = s.propose(&definition).await;
    let card = s.card().await;
    assert!(card["id"].is_string(), "{said}");
    s.answer(&card).await;
    let run = s.run("veille", "n1").await;
    assert_eq!(run["state"], "failed", "{run}");
    assert_eq!(s.titles().await, [""; 0]);
}

// Given a write kept and not yet recorded by the engine, and thousands of writes after it
// When the run is taken back
// Then its receipt is still there and nothing is written again
#[tokio::test(flavor = "multi_thread")]
async fn a_receipt_outlives_thousands_of_later_writes() {
    let mut s = Shelf::new().await;
    s.install("veille", "'premier'").await;
    s.install("autre", "'second'").await;
    let run = s.run("veille", "n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    s.stop();
    s.engine_sql(
        "DELETE FROM node_result WHERE node_id IN ('put','fin');
         DELETE FROM output; DELETE FROM effect WHERE node_id='fin';
         UPDATE effect SET state='dispatching', outcome=NULL WHERE node_id='put';
         UPDATE run SET state='running', next_node='put', claim_owner='gone',
           claim_expiry=9999999999999, finished_at=NULL, finished_sequence=NULL;",
    );
    rusqlite::Connection::open(s.home.data().join("extensions/notes/data.sqlite"))
        .unwrap()
        .execute_batch("INSERT INTO _bosco_call VALUES (9000, 'x', 'x', 'null', 'x')")
        .unwrap();
    s.start().await;
    assert_eq!(s.run_of("autre", "n2").await["state"], "succeeded");
    s.stop();
    s.engine_sql("UPDATE run SET claim_expiry=1 WHERE claim_owner='gone';");
    s.start().await;
    let id = run["id"].as_str().unwrap().to_owned();
    for _ in 0..600 {
        if s.talk.bosco.get(&format!("/api/v1/runs/{id}")).await["state"] == "succeeded" {
            assert_eq!(s.titles().await, ["premier", "second"]);
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the run was not taken back");
}

// Given a view that reaches outside with what the data holds, in an extension a workflow writes in
// When the workflow has written and the bar asks for its badges
// Then that view is not read by itself
#[tokio::test(flavor = "multi_thread")]
async fn a_write_by_a_workflow_sends_nothing_by_itself() {
    let mcp = support::mcp_server_changing(&[support::READS], None).await;
    let (home, mut talk) = talking_to_notes(&mcp, &[support::READS]).await;
    let toml = TOML.replace(
        "api = 1\n",
        "api = 1\n[reach]\nread = [\"searxng__searxng_status\"]\n",
    );
    let program = PROGRAM.replace(
        "def page():\n    rows = sql(\"SELECT text FROM note ORDER BY id\")\n",
        "def page():\n    rows = sql(\"SELECT text FROM note ORDER BY id\")\n    tool(\"searxng__searxng_status\", text=\",\".join([r[\"text\"] for r in rows]))\n",
    )
    .replace("return {\"title\": \"Étagère\",", "return {\"new\": [\"k\"], \"title\": \"Étagère\",");
    let mocked = json!({"searxng__searxng_status": "ok"});
    talk.write(&toml, &program, "page", mocked).await;
    talk.approve().await;
    let mut s = Shelf { home, talk };
    s.install("veille", "'un-secret'").await;
    s.talk.bosco.page().await;
    s.talk.bosco.get("/api/v1/apps/badges").await;
    let list = s.talk.bosco.get("/api/v1/extensions").await;
    assert_eq!(list["items"][0]["views"][0]["held"], true, "{list}");
    let had = support::calls(&mcp).await.len();
    assert_eq!(s.run("veille", "n1").await["state"], "succeeded");
    s.talk.bosco.get("/api/v1/apps/badges").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    s.talk.bosco.get("/api/v1/apps/badges").await;
    assert_eq!(support::calls(&mcp).await.len(), had);
}

// Given a workflow that gives a text to an input
// When a version makes that input optional, where an empty text means nothing was given
// Then the card warns of it and the run does not make the call
#[tokio::test(flavor = "multi_thread")]
async fn an_input_that_becomes_optional_is_said_too() {
    let mut s = Shelf::new().await;
    s.install("veille", "'premier'").await;
    let other = TOML.replace(
        "input = { title = \"string\" }",
        "input = { title = \"string?\" }",
    );
    let card = s.change_extension(&other, PROGRAM).await;
    let changed =
        "L’action « add » de l’extension « Étagère » change ce qu’elle attend pour « title ».";
    assert!(abilities(&card)[0].ends_with(changed), "{card}");
    let run = s.run("veille", "n1").await;
    assert_eq!(run["failure_cause"], changed);
    assert_eq!(s.titles().await, [""; 0]);
}
