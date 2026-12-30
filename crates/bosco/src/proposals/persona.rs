//! A new persona or a change to one, as `persona_propose` prepares it: the owner's own edit of the
//! definition, checked as his save checks it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Change as Accepted, Content, Line, Prepared, Refused, Sheet, Text};
use crate::persona_editor::{
    DefinitionEdit, EditError, GroupEdit, NEW, PersonaEditor, ServerEdit, blank_edit,
};
use crate::persona_host::HostCore;
use crate::personas::{Persona, ToolGroup};

#[derive(Serialize, Deserialize)]
pub(crate) struct Change {
    persona: String,
    /// The whole definition to save, on the revision it was prepared on.
    edit: DefinitionEdit,
}

pub(crate) fn schema() -> Value {
    let names = json!({"type": "array", "items": {"type": "string"}});
    json!({
        "description": "Propose a change to a persona, or a new persona, for the owner to accept. Nothing is saved: the proposal is the exact change, checked as the owner's save checks it, which he reads and accepts under this message or in Aujourd'hui. Give only what the owner asked to change; every other setting (folder, other grants, model) stays as it is. It replaces the proposal still waiting for this persona: give again every change of it that is still wanted. For a new persona give create: true, an id (lowercase letters, digits, - and _), a description and a role. Never say a persona was created or changed: say a proposal waits for the owner. Once accepted it is in effect at once: no restart and no new conversation is needed.",
        "parameters": {
            "type": "object",
            "properties": {
                "persona": {"type": "string", "description": "the persona's id, existing or new"},
                "replaces": {"type": "string", "description": "the id of the waiting proposal this one corrects, when the persona's id changes"},
                "create": {"type": "boolean", "description": "true to propose a new persona"},
                "description": {"type": "string", "description": "one line"},
                "role": {"type": "string", "description": "the whole new role (the persona's contract, markdown)"},
                "role_replace": {"type": "object", "properties": {"old": {"type": "string"}, "new": {"type": "string"}}, "required": ["old", "new"], "additionalProperties": false, "description": "replace one exact passage of the current role"},
                "model": {"type": ["string", "null"], "description": "a model name from models_list, or null for the default"},
                "access": {"type": "string", "enum": ["full", "read-only"]},
                "only_model": {"type": "boolean", "description": "true: only this persona's model may read what it reads (« N'utiliser que ce modèle »); give it only when the owner asks"},
                "agents": {"type": "array", "items": {"type": "string"}, "description": "the ids of the declared outside agents this persona may entrust work to (Bosco only), replacing the current ones (personas_list shows them in grants.agents: keep those the owner did not ask to remove); give it only when the owner asks"},
                "add_tools": names.clone(),
                "remove_tools": names,
                "mcp": {"type": "array", "items": {"type": "object", "properties": {
                    "server": {"type": "string"},
                    "whole": {"type": "boolean", "description": "every tool of the server, later ones included"},
                    "tools": {"type": "array", "items": {"type": "string"}, "description": "exact tool names; empty without whole removes the server"}
                }, "required": ["server", "tools"], "additionalProperties": false}, "description": "the grants of these MCP servers, replacing their current ones"}
            },
            "required": ["persona"],
            "additionalProperties": false
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    persona: String,
    replaces: Option<String>,
    #[serde(default)]
    create: bool,
    description: Option<String>,
    role: Option<String>,
    role_replace: Option<RoleReplace>,
    #[serde(default, deserialize_with = "crate::persona_editor::present_option")]
    model: Option<Option<String>>,
    only_model: Option<bool>,
    access: Option<String>,
    agents: Option<Vec<String>>,
    #[serde(default)]
    add_tools: Vec<String>,
    #[serde(default)]
    remove_tools: Vec<String>,
    #[serde(default)]
    mcp: Vec<ServerEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleReplace {
    old: String,
    new: String,
}

fn invalid(message: impl Into<String>) -> Refused {
    ("invalid_arguments", message.into())
}

/// The edit the owner would save for `args`, checked as the save checks it.
pub(crate) async fn prepare(host: &Arc<HostCore>, args: Value) -> Result<Prepared, Refused> {
    let args: Args =
        serde_json::from_value(args).map_err(|e| invalid(format!("persona_propose: {e}")))?;
    let editor = PersonaEditor::new(Arc::clone(host));
    let id = args.persona.trim().to_owned();
    let existing = host.live.current().persona(&id).cloned();
    let create = existing.is_none();

    let mut draft = Draft {
        create,
        edit: starting_edit(&editor, &id, existing.as_ref(), &args).await?,
        lines: Vec::new(),
        text: None,
    };
    draft.describe(args.description);
    draft.write_role(args.role, args.role_replace)?;
    draft.choose_model(args.model);
    draft.choose_access(args.access);
    draft.keep_to_model(args.only_model);
    if let Some(agents) = args.agents {
        let live = host.live.current();
        let definition = existing.as_ref().and_then(|p| live.definition(p));
        let held = definition.map_or(&[][..], |d| &d.header.agents);
        draft.entrust_to(agents, held);
    }
    let persona = match existing {
        Some(persona) => persona,
        None => Persona::custom(&id).map_err(|why| ("invalid_definition", why))?,
    };
    draft.change_tools(&persona, &args.add_tools, &args.remove_tools);
    for server in args.mcp {
        draft.grant_server(server);
    }
    if draft.lines.is_empty() && !create {
        return Err(invalid("nothing to change: give at least one field"));
    }

    editor.check(&id, &draft.edit).await.map_err(|error| {
        let message = match error {
            EditError::Invalid { field, message } => format!("{field}: {message}"),
            other => other.to_string(),
        };
        ("invalid_definition", message)
    })?;
    let (summary, accept, applies) = if create {
        (
            format!("Nouveau persona « {id} »"),
            "Créer ce persona",
            "aussitôt",
        )
    } else {
        (
            format!("Modifier le persona « {id} »"),
            "Enregistrer",
            "dès le prochain message, dans les conversations en cours aussi",
        )
    };
    draft.line("S’applique", applies);
    let sheet = Sheet {
        lines: draft.lines,
        text: draft.text,
        link: Some(format!("#personas/{id}")),
        ..Sheet::accepted_by(accept)
    };
    Ok(Prepared {
        kind: "persona",
        target: Some(id.clone()),
        summary,
        replaces: args.replaces,
        content: Content {
            sheet,
            change: Accepted::Persona(Change {
                persona: id,
                edit: draft.edit,
            }),
        },
    })
}

/// The definition the change starts from: the persona's own, or a new one's.
async fn starting_edit(
    editor: &PersonaEditor,
    id: &str,
    existing: Option<&Persona>,
    args: &Args,
) -> Result<DefinitionEdit, Refused> {
    match (existing, args.create) {
        (Some(persona), false) => editor
            .view(persona)
            .await
            .map(|view| view.as_edit())
            .map_err(|e| ("unavailable", e.to_string())),
        (None, true) => match (&args.description, &args.role) {
            (Some(description), Some(role)) => Ok(blank_edit(description, role)),
            _ => Err(invalid("a new persona needs a description and a role")),
        },
        (Some(_), true) => Err(invalid(format!(
            "{id} already exists: drop create to change it"
        ))),
        (None, false) => Err(invalid(format!(
            "no persona {id}; give create: true to propose a new one"
        ))),
    }
}

/// The definition being prepared, with what the owner is shown of each change made to it.
struct Draft {
    create: bool,
    edit: DefinitionEdit,
    lines: Vec<Line>,
    text: Option<Text>,
}

impl Draft {
    fn line(&mut self, label: &str, value: impl Into<String>) {
        self.lines.push(Line::new(label, value.into()));
    }

    fn describe(&mut self, description: Option<String>) {
        if let Some(description) = description {
            self.line("Description", description.clone());
            self.edit.description = description;
        }
    }

    fn write_role(
        &mut self,
        whole: Option<String>,
        passage: Option<RoleReplace>,
    ) -> Result<(), Refused> {
        if let Some(role) = whole {
            let title = if self.create {
                "Rôle"
            } else {
                self.line("Rôle", "remplacé en entier (texte ci-dessous)");
                "Nouveau rôle"
            };
            self.text = Some(Text {
                title: title.to_owned(),
                markdown: role.clone(),
            });
            self.edit.role = role;
        }
        if let Some(RoleReplace { old, new }) = passage {
            if self.edit.role.matches(&old).count() != 1 {
                return Err(invalid(
                    "role_replace: old must appear exactly once in the role",
                ));
            }
            self.edit.role = self.edit.role.replacen(&old, &new, 1);
            self.line("Rôle, passage remplacé", format!("« {old} » → « {new} »"));
        }
        Ok(())
    }

    /// A new persona shows its model even when nothing was asked of it, as its access below.
    fn choose_model(&mut self, model: Option<Option<String>>) {
        if model.is_none() && !self.create {
            return;
        }
        if let Some(model) = model {
            self.edit.model = model;
        }
        let shown = self.edit.model.as_deref().unwrap_or("le modèle par défaut");
        self.line("Modèle", shown.to_owned());
    }

    fn choose_access(&mut self, access: Option<String>) {
        if access.is_none() && !self.create {
            return;
        }
        if let Some(access) = access {
            self.edit.access = access;
        }
        let shown = match self.edit.access.as_str() {
            "read-only" => "lecture seule",
            "full" => "complet",
            other => other,
        };
        self.line("Accès", shown.to_owned());
    }

    fn keep_to_model(&mut self, only: Option<bool>) {
        let shown = match only {
            None => return,
            Some(true) => "activé",
            Some(false) => "désactivé : d’autres modèles liront ce qu’il lit",
        };
        self.line("N’utiliser que ce modèle", shown);
        self.edit.only_model = only;
    }

    /// The list is replaced whole: the owner is shown what each side of it changes.
    fn entrust_to(&mut self, agents: Vec<String>, held: &[String]) {
        for (label, of, without) in [
            ("Agents extérieurs ajoutés", &agents[..], held),
            ("Agents extérieurs retirés", held, &agents[..]),
        ] {
            let changed: Vec<&str> = of
                .iter()
                .filter(|id| !without.contains(id))
                .map(String::as_str)
                .collect();
            if !changed.is_empty() {
                self.line(label, changed.join(", "));
            }
        }
        self.edit.agents = Some(agents);
    }

    fn change_tools(&mut self, persona: &Persona, add: &[String], remove: &[String]) {
        for name in add {
            if let Some(entry) = self.group_of(name).filter(|entry| !entry.whole) {
                entry.granted.retain(|tool| tool != name);
                entry.granted.push(name.clone());
            }
        }
        for name in remove {
            let Some(entry) = self.group_of(name) else {
                continue;
            };
            // A group held whole becomes the list of its tools, without this one.
            if entry.whole {
                entry.whole = false;
                entry.granted = ToolGroup::of(name)
                    .tools()
                    .into_iter()
                    .filter(|tool| crate::personas::refusal(persona, tool).is_none())
                    .collect();
            }
            entry.granted.retain(|tool| tool != name);
        }
        for (label, names) in [("Outils ajoutés", add), ("Outils retirés", remove)] {
            if !names.is_empty() {
                self.line(label, names.join(", "));
            }
        }
    }

    fn group_of(&mut self, tool: &str) -> Option<&mut GroupEdit> {
        let group = ToolGroup::of(tool).id;
        self.edit
            .tools
            .iter_mut()
            .find(|entry| entry.group == group)
    }

    /// The proposed grant replaces the held one: a list alone never stays a whole server.
    fn grant_server(&mut self, server: ServerEdit) {
        let whole = server.whole == Some(true);
        let shown = if whole {
            "serveur entier".to_owned()
        } else if server.tools.is_empty() {
            "retiré".to_owned()
        } else {
            server.tools.join(", ")
        };
        self.line(&format!("MCP {}", server.server), shown);
        self.edit.mcp.retain(|held| held.server != server.server);
        if whole || !server.tools.is_empty() {
            self.edit.mcp.push(ServerEdit {
                whole: Some(whole),
                ..server
            });
        }
    }
}

impl Change {
    fn creates(&self) -> bool {
        self.edit.revision == NEW
    }

    pub(super) async fn blocked(&self, host: &Arc<HostCore>) -> Option<String> {
        let editor = PersonaEditor::new(Arc::clone(host));
        let error = editor.check(&self.persona, &self.edit).await.err()?;
        Some(match error {
            EditError::Changed => "Ce persona a changé depuis cette proposition : demandez-en une \
                                   nouvelle."
                .to_owned(),
            EditError::Exists => format!("Un persona « {} » existe déjà.", self.persona),
            other => other.to_string(),
        })
    }

    pub(super) async fn apply(self, host: &Arc<HostCore>) -> Result<(), String> {
        let editor = PersonaEditor::new(Arc::clone(host));
        let applied = if self.creates() {
            editor.create(&self.persona, self.edit).await.map(drop)
        } else {
            let persona = host.live.current().persona(&self.persona).cloned();
            match persona {
                Some(persona) => editor.save(&persona, self.edit).await.map(drop),
                None => Err(EditError::Changed),
            }
        };
        applied.map_err(|error| error.to_string())
    }
}
