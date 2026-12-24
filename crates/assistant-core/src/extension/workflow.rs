//! A tool of an extension that a workflow's step may call: opened by the manifest
//! (`workflow = "read"` or `"write"`), granted by the owner's approval of the workflow. Such a call
//! reads or writes the extension's own data and nothing else: a tool whose code can reach outside
//! is refused when the manifest is read, and the run gives it no outside at all.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::input::{Input, Kind};
use super::manifest::{Manifest, Tool};

/// What starts the server of a `tool` step that calls an extension: `extension:<id>`. A declared
/// MCP server's id holds no `:`, so neither can be read as the other.
pub const SERVER: &str = "extension:";

/// The functions that leave Bosco.
const OUTSIDE: [&str; 3] = ["fetch", "tool", "send"];

/// What a workflow does with a tool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Read,
    Write,
}

impl Access {
    pub fn word(self) -> &'static str {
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

/// Whether what was approved as `had` still means the same as `now`: the same type, and every
/// choice there was. Whether it may be left out does not change what a given value means.
fn same_meaning(had: &Value, now: &Value) -> bool {
    match (had.as_array(), now.as_array()) {
        (Some(had), Some(now)) => had.iter().all(|choice| now.contains(choice)),
        (None, None) => {
            let bare = |value: &Value| {
                value
                    .as_str()
                    .map(|word| word.trim_end_matches('?').to_owned())
            };
            bare(had) == bare(now)
        }
        _ => false,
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

/// Whether the `tool` object of a step still fits the extension `id`, `manifest` being the version
/// in service or the one proposed (`None` when there is none); else why, in the owner's words.
pub fn fit(manifest: Option<&Manifest>, id: &str, step: &Value) -> Result<(), String> {
    let name = step["name"].as_str().unwrap_or_default();
    let Some(manifest) = manifest else {
        return Err(format!("L’extension « {id} » n’est pas en service."));
    };
    let of = format!("de l’extension « {} »", manifest.title);
    let Some(tool) = manifest.tool(name) else {
        return Err(format!(
            "L’extension « {} » n’a plus d’action « {name} ».",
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
