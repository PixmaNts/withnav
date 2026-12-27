//! A tool of an app that a workflow's step may call: opened by the manifest
//! (`workflow = "read"` or `"write"`), granted by the owner's approval of the workflow. Such a call
//! reads or writes the app's own data and nothing else: a tool whose code can reach outside
//! is refused when the manifest is read, and the run gives it no outside at all.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::input::{Input, Kind};
use super::manifest::{Manifest, Tool};

/// What starts the server of a `tool` step that calls an app: `app:<id>`. A declared
/// MCP server's id holds no `:`, so neither can be read as the other.
pub const SERVER: &str = "app:";

/// The functions that leave Bosco.
const OUTSIDE: [&str; 3] = ["fetch", "tool", "send"];

/// What a workflow does with a tool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Read,
    Write,
}

impl Access {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }

    pub fn read(word: &str) -> Option<Self> {
        [Self::Read, Self::Write]
            .into_iter()
            .find(|access| access.word() == word)
    }
}

/// The type of `input` as a manifest writes it, which the step that gives it records: what the
/// owner approved it to mean.
fn taken(input: &Input) -> Value {
    match &input.kind {
        Kind::Choice(choices) => json!(choices),
        _ => {
            let word = input.field().kind;
            json!(if input.optional {
                format!("{word}?")
            } else {
                word
            })
        }
    }
}

/// Whether what was approved as `had` still means the same as `now`: the same type, optional or
/// not (an empty text given to an optional input means nothing was given), and every choice there
/// was.
fn same_meaning(had: &Value, now: &Value) -> bool {
    match (had.as_array(), now.as_array()) {
        (Some(had), Some(now)) => had.iter().all(|choice| now.contains(choice)),
        _ => had == now,
    }
}

/// The input schema a workflow's arguments are checked against, with the tool's access under
/// `workflow`.
pub fn schema(tool: &Tool) -> Option<Value> {
    let access = tool.workflow?;
    let kind = |input: &Input| match input.kind {
        Kind::Number => "number",
        Kind::Integer | Kind::Money => "integer",
        Kind::Boolean => "boolean",
        _ => "string",
    };
    let properties: Map<String, Value> = tool
        .input
        .iter()
        .map(|input| (input.name.clone(), json!({"type": kind(input)})))
        .collect();
    let required: Vec<&str> = tool
        .input
        .iter()
        .filter(|input| !input.optional)
        .map(|input| input.name.as_str())
        .collect();
    let takes: Map<String, Value> = tool
        .input
        .iter()
        .map(|input| (input.name.clone(), taken(input)))
        .collect();
    Some(json!({
        "type": "object", "additionalProperties": false, "properties": properties,
        "required": required, "workflow": access.word(), "takes": takes,
    }))
}

/// Whether the `tool` object of a step still fits the app `id`, `manifest` being the version
/// in service or the one proposed (`None` when there is none); else why, in the owner's words.
pub fn fit(manifest: Option<&Manifest>, id: &str, step: &Value) -> Result<(), String> {
    let name = step["name"].as_str().unwrap_or_default();
    let Some(manifest) = manifest else {
        return Err(format!("L’app « {id} » n’est pas en service."));
    };
    let of = format!("de l’app « {} »", manifest.title);
    let Some(tool) = manifest.tool(name) else {
        return Err(format!(
            "L’app « {} » n’a plus d’action « {name} ».",
            manifest.title
        ));
    };
    let Some(access) = tool.workflow else {
        return Err(format!(
            "L’action « {name} » {of} n’est plus ouverte aux workflows."
        ));
    };
    if step["access"].as_str() != Some(access.word()) {
        return Err(match access {
            Access::Read => format!("L’action « {name} » {of} ne fait plus que lire."),
            Access::Write => format!("L’action « {name} » {of} écrit maintenant dans ses données."),
        });
    }
    let given: BTreeSet<&str> = step["arguments"]
        .as_object()
        .into_iter()
        .flat_map(Map::keys)
        .map(String::as_str)
        .collect();
    if let Some(unknown) = given
        .iter()
        .find(|name| !tool.input.iter().any(|input| input.name == **name))
    {
        return Err(format!(
            "L’action « {name} » {of} n’a plus d’entrée « {unknown} »."
        ));
    }
    if let Some(missing) = tool
        .input
        .iter()
        .find(|input| !input.optional && !given.contains(input.name.as_str()))
    {
        return Err(format!(
            "L’action « {name} » {of} demande maintenant « {} ».",
            missing.name
        ));
    }
    if let Some(changed) = tool.input.iter().find(|input| {
        step["takes"]
            .get(&input.name)
            .is_some_and(|had| !same_meaning(had, &taken(input)))
    }) {
        return Err(format!(
            "L’action « {name} » {of} change ce qu’elle attend pour « {} ».",
            changed.name
        ));
    }
    Ok(())
}

/// The function of [`OUTSIDE`] that `function` of `source` can reach, if any. Read from the text
/// alone, and too wide on purpose: the function, everything outside a function, and every function
/// either of them names, by any use of its name. An alias has to name what it stands for somewhere
/// in that code.
pub fn reaches_outside(source: &str, function: &str) -> Option<&'static str> {
    let code = code_only(source);
    // The words of each top-level `def`, and of what is outside all of them.
    let mut blocks: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut inside: &str = "";
    for line in code.lines() {
        let top = !line.starts_with([' ', '\t', ')', ']', '}']) && !line.trim().is_empty();
        if top {
            inside = line
                .strip_prefix("async def ")
                .or_else(|| line.strip_prefix("def "))
                .and_then(|rest| words(rest).next())
                .unwrap_or("");
        }
        let found = blocks.entry(inside).or_default();
        // A `def` line names itself, which reaches nothing.
        found.extend(words(line).filter(|word| *word != inside));
    }
    let mut reached = BTreeSet::from(["", function]);
    let mut open = vec!["", function];
    while let Some(block) = open.pop() {
        for word in blocks.get(block).into_iter().flatten() {
            if blocks.contains_key(word) && reached.insert(word) {
                open.push(word);
            }
        }
    }
    OUTSIDE.into_iter().find(|outside| {
        reached
            .iter()
            .any(|block| blocks.get(block).is_some_and(|all| all.contains(outside)))
    })
}

/// The names in `line`; an attribute (`x.send`) is another object's, not Bosco's function.
fn words(line: &str) -> impl Iterator<Item = &str> {
    let name = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(name)
        .filter(move |(at, _)| !line[..*at].chars().next_back().is_some_and(name))
        .filter_map(move |(at, _)| {
            let attribute = line[..at].trim_end().ends_with('.');
            let end = line[at..]
                .find(|c| !name(c))
                .map_or(line.len(), |end| at + end);
            (!attribute).then(|| &line[at..end])
        })
}

/// `source` without its comments and the contents of its texts; an f-string is kept, its braces
/// hold code.
fn code_only(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        if c == '#' {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        }
        if c != '"' && c != '\'' {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let triple = if c == '"' { "\"\"\"" } else { "'''" };
        let quote = if rest.starts_with(triple) {
            triple
        } else {
            &rest[..1]
        };
        let formatted = out
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric())
            .any(|c| c == 'f' || c == 'F');
        let mut end = quote.len();
        while end < rest.len() && !rest[end..].starts_with(quote) {
            let step = if rest[end..].starts_with('\\') { 2 } else { 1 };
            end += rest[end..]
                .chars()
                .take(step)
                .map(char::len_utf8)
                .sum::<usize>();
        }
        let closed = (end + quote.len()).min(rest.len());
        if formatted {
            // Its own quotes and lines become spaces: only the words matter.
            out.extend(
                rest[..closed]
                    .chars()
                    .map(|c| if c == '\n' || c == '#' { ' ' } else { c }),
            );
        } else {
            out.push(' ');
        }
        rest = &rest[closed..];
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::app::workflow::{Access, fit};
    use crate::app::{Files, Manifest};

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
            ("app.toml".to_owned(), toml.to_owned()),
            ("main.py".to_owned(), program.to_owned()),
        ]);
        crate::app::read("shelf", &files).map_err(|faults| faults.join("\n"))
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
        let step = |name: &str, access: &str, arguments: serde_json::Value| json!({"server": "app:shelf", "name": name, "access": access, "arguments": arguments});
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
        assert!(
            said(step("button", "write", json!({}))).contains("n’est plus ouverte aux workflows")
        );
        assert!(said(step("kept", "write", json!({}))).contains("ne fait plus que lire"));
        assert!(said(step("add", "read", json!({}))).contains("écrit maintenant"));
        assert!(said(step("add", "write", json!({"title": "'a'"}))).contains("« pages »"));
        let extra = json!({"title": "'a'", "pages": "1", "isbn": "'x'"});
        assert!(said(step("add", "write", extra)).contains("« isbn »"));
        let gone = fit(None, "shelf", &step("add", "write", json!({}))).unwrap_err();
        assert!(gone.contains("n’est pas en service"), "{gone}");
    }
}
