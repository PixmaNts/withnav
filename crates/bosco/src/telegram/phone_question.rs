//! What a permission request says on Telegram, for a persona's call and for an outside agent's:
//! the whole call, stored secrets hidden, and the buttons. A call that cannot be read whole on the
//! question can only be refused from here.

use std::path::{Path, PathBuf};

use bosco_core::api::web::{AgentAsk, AgentAskPart};
use bosco_core::{confinement, display};
use serde_json::Value;
use withnav_harness::permission::decisions;
use withnav_harness::permission::floor::{self, FloorContext};
use withnav_harness::secrets::SecretAccess;
use withnav_harness::session::SessionId;

use super::CHUNK;
use super::question::{Question, Written, call_question, units};
use crate::agent_asks::{Untold, part};
use crate::host::PermissionAsk;
use crate::persona_host::PersonaHost;
use crate::personas::Persona;

/// The agent's own words on one line, credentials hidden and hidden characters written out.
pub(crate) fn shown_line(text: &str) -> String {
    let mut written = Written::default();
    written.push(
        &decisions::redact_text(text).replace(['\n', '\t'], " "),
        true,
    );
    written.text
}

/// An agent's call as the owner reads it, on the page and on his phone.
pub(crate) struct Shown {
    pub parts: Vec<AgentAskPart>,
    /// Something that reads as a credential is hidden.
    pub masked: bool,
    /// Hidden or misleading characters are written out.
    pub misleading: bool,
}

impl Shown {
    /// Adds one field, credentials hidden and hidden characters written out.
    fn add(&mut self, label: &str, text: &str, strict: bool) {
        let clean = decisions::redact_text(text);
        self.masked |= clean != text;
        let mut written = Written::default();
        written.push(&clean, strict);
        self.misleading |= written.misleading;
        self.parts.push(part(label, written.text));
    }

    /// Adds the call's raw input: a command on its own line, the rest as a block.
    fn input(&mut self, mut input: Value) {
        let command = input.as_object_mut().and_then(|object| {
            let command = object.get("command")?.as_str()?.to_owned();
            object.remove("command");
            Some(command)
        });
        if let Some(command) = command {
            self.add("Commande", &command, true);
        }
        match input {
            Value::String(text) => self.add("Entrée", &text, true),
            Value::Object(rest) if rest.is_empty() => {}
            rest => self.add("Entrée", &pretty(&rest), true),
        }
    }

    /// Adds each content item: a plain text as it is, or the rest as a block.
    fn content(&mut self, items: Vec<Value>) {
        for mut item in items {
            let text = (item["type"] == "content" && item["content"]["type"] == "text")
                .then(|| item["content"]["text"].as_str().map(str::to_owned))
                .flatten()
                .filter(|_| {
                    item.as_object().is_some_and(|o| o.len() == 2)
                        && item["content"].as_object().is_some_and(|o| o.len() == 2)
                });
            if let Some(text) = text {
                self.add("Contenu", &text, false);
                continue;
            }
            if item["type"] == "diff"
                && let Some(object) = item.as_object_mut()
            {
                for (key, label) in [
                    ("path", "Fichier"),
                    ("oldText", "Texte remplacé"),
                    ("newText", "Nouveau texte"),
                ] {
                    if let Some(Value::String(text)) = object.get(key) {
                        if key == "path" {
                            self.add(label, &one_line(text), true);
                        } else {
                            self.add(label, text, false);
                        }
                        object.remove(key);
                    }
                }
                object.remove("type");
            }
            if !item.as_object().is_some_and(serde_json::Map::is_empty) {
                self.add("Contenu", &pretty(&item), false);
            }
        }
    }

    /// Adds the file places of a call, one per line when they are plain.
    fn locations(&mut self, places: Value) {
        let plain = |place: &Value| {
            place
                .as_object()
                .is_some_and(|o| o.keys().all(|key| key == "path" || key == "line"))
        };
        let line = |place: &Value| -> Option<String> {
            let path = one_line(place["path"].as_str().filter(|_| plain(place))?);
            Some(match place["line"].as_u64() {
                Some(line) => format!("{path}:{line}"),
                None => path,
            })
        };
        let lines: Option<Vec<String>> = places
            .as_array()
            .and_then(|places| places.iter().map(line).collect());
        match lines {
            Some(lines) if lines.is_empty() => {}
            Some(lines) => self.add("Emplacements", &lines.join("\n"), true),
            None => self.add("Emplacements", &pretty(&places), true),
        }
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn one_line(path: &str) -> String {
    path.replace('\n', "⟨U+000A⟩")
}

/// The Agent Client Protocol's kinds of call. An unknown one is the agent's own word.
fn kind_in_words(kind: &str) -> &str {
    match kind {
        "read" => "lecture",
        "edit" => "modification",
        "delete" => "suppression",
        "move" => "déplacement",
        "search" => "recherche",
        "execute" => "commande",
        "think" => "réflexion",
        "fetch" => "lecture sur Internet",
        "switch_mode" => "changement de mode",
        "other" => "autre",
        kind => kind,
    }
}

/// Every field of `call` in parts: nothing is left out, credentials are hidden and hidden
/// characters written out.
pub(crate) fn shown_call(call: &Value) -> Shown {
    let mut shown = Shown {
        parts: Vec::new(),
        masked: false,
        misleading: false,
    };
    let mut fields = call.as_object().cloned().unwrap_or_default();
    for unshown in ["toolCallId", "status", "sessionUpdate"] {
        fields.remove(unshown);
    }
    for (key, label) in [("title", "Titre"), ("kind", "Nature")] {
        if let Some(Value::String(text)) = fields.remove(key) {
            let words = if key == "kind" {
                kind_in_words(&text)
            } else {
                text.as_str()
            };
            shown.add(label, words, false);
        }
    }
    if let Some(input) = fields.remove("rawInput").filter(|input| !input.is_null()) {
        shown.input(input);
    }
    match fields.remove("content") {
        Some(Value::Array(items)) => shown.content(items),
        Some(other) if !other.is_null() => shown.add("Contenu", &pretty(&other), false),
        _ => {}
    }
    if let Some(places) = fields
        .remove("locations")
        .filter(|places| !places.is_null())
    {
        shown.locations(places);
    }
    if !fields.is_empty() {
        shown.add("Autres détails", &pretty(&Value::Object(fields)), false);
    }
    shown
}

/// Why a written call cannot be approved on the phone, when it cannot.
fn cannot_approve(
    written: &Written,
    too_long: bool,
    missing: Option<&'static str>,
    hidden: Option<&'static str>,
) -> Option<&'static str> {
    if too_long || units(&written.text) > CHUNK {
        Some("L’appel ne tient pas en entier dans un message")
    } else if let Some(missing) = missing {
        Some(missing)
    } else if let Some(hidden) = hidden {
        Some(hidden)
    } else if written.misleading {
        Some("L’appel contient des caractères cachés ou trompeurs, écrits ici entre ⟨ ⟩")
    } else {
        None
    }
}

/// The question of an agent's question, approving under the rules of a persona's: whole, unmasked
/// and shown as it is.
pub(super) fn agent_question(untold: &Untold, deadline: &str) -> Question {
    let ask: &AgentAsk = &untold.ask;
    let one_line = |text: &str| text.replace(['\n', '\t'], " ");
    let mut question = Written::default();
    question.push(
        &format!(
            "L’agent « {} » demande votre accord pour la tâche « {} ».",
            one_line(&ask.agent),
            one_line(&ask.task_title)
        ),
        false,
    );
    question.misleading = untold.misleading;
    let head = units(&question.text);
    for part in &ask.parts {
        // Already written out by `shown_call`.
        question.block(&part.label, &part.text, false);
    }
    if let Some(name) = &ask.allow_name {
        question.line(
            &format!("« Autoriser » choisit l’option que l’agent appelle « {name} »."),
            false,
        );
    }
    question.line(
        &format!("Sans réponse avant {deadline} : rien n’est accordé."),
        false,
    );
    let masked = untold
        .ask
        .masked
        .then_some("L’appel contient un secret, masqué ici");
    let why = cannot_approve(&question, false, None, masked);
    let refusal = match &ask.why_not {
        Some(why) => Some(format!("{why} : vous pouvez seulement refuser.")),
        None => why.map(page_only),
    };
    call_question(
        &ask.id,
        super::question::PREFIX,
        question,
        head,
        refusal,
        false,
    )
}

fn page_only(why: &str) -> String {
    format!(
        "{why} : pour l’autoriser, ouvrez la page de Bosco. D’ici, vous pouvez seulement refuser."
    )
}

/// A tool in words.
fn tool_words(tool: &str) -> String {
    crate::persona_update::act_words(tool)
        .unwrap_or_else(|| format!("utiliser {}", display::tool_name(tool)))
}

/// The harness's reason as the page's question says it (`permissionReasonFr` in `chat-words.ts`).
fn reason_words(reason: &str) -> String {
    if reason == "no permission rule covers this call" {
        return "Aucune règle ne dit si cet appel est permis : à vous de décider.".to_owned();
    }
    if reason.starts_with("the file was changed after this was asked") {
        return "Le fichier a été modifié depuis la demande : autoriser maintenant remplacera son \
                contenu."
            .to_owned();
    }
    let again = reason
        .strip_suffix(" times in a row with the same arguments")
        .and_then(|rest| rest.split_once(" was called "));
    match again {
        Some((tool, times)) => format!(
            "« {tool} » est appelé pour la {times}e fois de suite avec les mêmes paramètres : la \
             réponse tourne peut-être en rond. « Une fois » laisse passer cet appel. « Refuser » \
             l’arrête, avec ceux prévus juste après lui."
        ),
        None => reason.to_owned(),
    }
}

/// What « Toujours » would allow, in one short sentence, from the harness's label: `None` when
/// that does not say it whole, and then it is not offered here.
fn reach(label: &str, tool: &str, persona: &str, folder: &str) -> Option<String> {
    let (scope, rule) = label.strip_prefix("Always (")?.split_once("): ")?;
    if let Some(categories) = rule.strip_prefix("danger ") {
        let categories = categories.replace("; danger ", ", ");
        let said = format!(
            "« Toujours » autorisera sans redemander tout ce qui est à risque « {categories} », \
             pour tous les personas."
        );
        return (units(&said) <= 400).then_some(said);
    }
    let resource = rule.strip_prefix(tool)?.strip_prefix(' ')?;
    let calls = match resource {
        "*" => "tous les appels à cet outil".to_owned(),
        // One file, by its whole path: a pattern or a second rule would say more than it reads.
        file if matches!(tool, "write" | "edit") && !file.contains(['*', '?', ';', '\n']) => {
            format!("cet outil sur le seul fichier {file}")
        }
        _ => return None,
    };
    let whom = match scope {
        "global" => "pour tous les personas, dans tous les dossiers".to_owned(),
        "project" => format!("pour tous les personas qui travaillent dans le dossier {folder}"),
        "agent" => format!("pour le persona {persona}, dans tous les dossiers"),
        "this agent in this workspace" => {
            format!("pour le persona {persona} seulement, dans le dossier {folder}")
        }
        _ => return None,
    };
    let said = format!("« Toujours » autorisera sans redemander {calls}, {whom}.");
    (units(&said) <= 400).then_some(said)
}

/// The file or folder a file call reaches, links followed, as the harness binds it.
fn reached(path: &str, folder: &Path) -> Option<PathBuf> {
    let cx = FloorContext {
        workspace: folder.to_path_buf(),
        home: std::env::var_os("HOME").map(PathBuf::from),
        ..FloorContext::default()
    };
    floor::resolve_path(path, &cx)
}

/// Writes the call's arguments into `question`, returning whether they were cut short and
/// whether the file the call reaches could not be established.
fn write_call_arguments(
    question: &mut Written,
    ask: &PermissionAsk,
    folder: &Path,
    secrets: Option<&SecretAccess>,
    masked: &std::cell::Cell<bool>,
    hide: &dyn Fn(&str) -> String,
) -> (bool, bool) {
    // Shortened by the harness, the arguments are no JSON any more, and half a stored secret
    // would pass the redaction: nothing of such a call is written.
    let parsed = serde_json::from_str::<Value>(&ask.arguments).ok();
    let cut = parsed.is_none();
    let command = ask.tool == "bash";
    let mut unresolved = false;
    if let Some(mut arguments) = parsed {
        let target = arguments["path"]
            .as_str()
            .filter(|_| {
                matches!(
                    ask.tool.as_str(),
                    "read" | "write" | "edit" | "grep" | "glob"
                )
            })
            .map(|path| (path.to_owned(), reached(path, folder)));
        if let Some(secrets) = secrets {
            let asked = arguments.clone();
            secrets.redact_json(&mut arguments);
            masked.set(masked.get() || arguments != asked);
        }
        // The texts of a call, each in its own block; all else as typed JSON.
        let texts: &[(&str, &str)] = match ask.tool.as_str() {
            "bash" => &[("command", "Commande")],
            "write" => &[("content", "Contenu")],
            "edit" => &[
                ("old_string", "Texte remplacé"),
                ("new_string", "Nouveau texte"),
            ],
            _ => &[],
        };
        if let Some(object) = arguments.as_object_mut() {
            if matches!(ask.tool.as_str(), "write" | "edit")
                && let Some(Value::String(path)) = object.get("path")
            {
                question.path("Chemin", path);
                object.remove("path");
            }
            for (field, label) in texts {
                if let Some(Value::String(text)) = object.get(*field) {
                    question.block(label, text, command);
                    object.remove(*field);
                }
            }
        }
        if !arguments.as_object().is_some_and(serde_json::Map::is_empty) {
            let json = serde_json::to_string_pretty(&arguments).unwrap_or_default();
            question.block("Arguments", &json, true);
        }
        match target {
            Some((asked, Some(target))) => {
                let root = folder
                    .canonicalize()
                    .unwrap_or_else(|_| folder.to_path_buf());
                if target != root.join(&asked) {
                    question.path("Fichier visé", &hide(&target.to_string_lossy()));
                }
                if !confinement::within(&target, &root) {
                    question.text.push_str("\n⚠️ Hors du dossier du persona.");
                }
            }
            Some((_, None)) => unresolved = true,
            None => {}
        }
        if command {
            question.path("Dossier", &hide(&folder.to_string_lossy()));
        }
    }
    (cut, unresolved)
}

/// The question of `ask`, stored secrets hidden. It approves only a call it holds whole and shows as
/// it is, and offers Always only when it can say all that Always would allow.
pub(super) fn permission_question(
    host: &PersonaHost,
    persona: &Persona,
    session: SessionId,
    ask: &PermissionAsk,
    prefix: &str,
) -> Question {
    let folder = host.workspace(persona);
    let secrets = host
        .service(persona)
        .map(|service| service.secret_access(session, &folder));
    // What is masked here still runs as it was asked: such a call is his to see on the page.
    let masked = std::cell::Cell::new(false);
    let hide = |text: &str| {
        let mut shown = text.to_owned();
        if let Some(secrets) = &secrets {
            secrets.redact_in_place(&mut shown);
        }
        masked.set(masked.get() || shown != text);
        shown
    };
    let name = host.roster().shown_name(persona.id());
    let mut question = Written::default();
    question.push(
        &format!("Le persona {name} demande à {}.", tool_words(&ask.tool)),
        false,
    );
    let head = units(&question.text);
    let (cut, unresolved) = write_call_arguments(
        &mut question,
        ask,
        &folder,
        secrets.as_ref(),
        &masked,
        &hide,
    );
    if !ask.reason.is_empty() {
        question.line(&hide(&reason_words(&ask.reason)), false);
    }
    let mut always = false;
    if let Some(label) = &ask.always_label
        && let Some(said) = reach(
            &hide(label),
            &ask.tool,
            &name,
            &hide(&folder.to_string_lossy()),
        )
    {
        question.line(&said, true);
        always = true;
    }
    let why = cannot_approve(
        &question,
        cut,
        unresolved.then_some("Le fichier que vise cet appel ne peut pas être établi"),
        masked
            .get()
            .then_some("L’appel contient un secret enregistré, masqué ici"),
    );
    call_question(
        &ask.request_id,
        prefix,
        question,
        head,
        why.map(page_only),
        always,
    )
}
