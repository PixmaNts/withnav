//! A new persona or a change to one, as `persona_propose` prepares it: the owner's own edit of the
//! definition, checked as his save checks it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Change as Accepted, Content, Line, Prepared, Refused, Sheet, Text};
use crate::persona_editor::{
    DefinitionEdit, EditError, NEW, PersonaEditor, ServerEdit, blank_edit,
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

/// The edit the owner would save for `args`, checked as the save checks it.
pub(crate) async fn prepare(host: &Arc<HostCore>, args: Value) -> Result<Prepared, Refused> {
    let invalid = |message: String| ("invalid_arguments", message);
    let args: Args =
        serde_json::from_value(args).map_err(|e| invalid(format!("persona_propose: {e}")))?;
    let editor = PersonaEditor::new(Arc::clone(host));
    let id = args.persona.trim().to_owned();
    let existing = host.live.current().persona(&id).cloned();
    let mut edit = match (&existing, args.create) {
        (Some(persona), false) => editor
            .view(persona)
            .await
            .map_err(|e| ("unavailable", e.to_string()))?
            .as_edit(),
        (Some(_), true) => {
            return Err(invalid(format!(
                "{id} already exists: drop create to change it"
            )));
        }
        (None, true) => {
            let (Some(description), Some(role)) = (&args.description, &args.role) else {
                return Err(invalid(
                    "a new persona needs a description and a role".into(),
                ));
            };
            blank_edit(description, role)
        }
        (None, false) => {
            return Err(invalid(format!(
                "no persona {id}; give create: true to propose a new one"
            )));
        }
    };
    let create = existing.is_none();
    let mut lines = Vec::new();
    let mut line = |label: &str, value: String| {
        lines.push(Line::new(label, value));
    };
    let mut text = None;
    if let Some(description) = args.description {
        line("Description", description.clone());
        edit.description = description;
    }
    if let Some(role) = args.role {
        if !create {
            line("Rôle", "remplacé en entier (texte ci-dessous)".to_owned());
        }
        text = Some(Text {
            title: if create { "Rôle" } else { "Nouveau rôle" }.to_owned(),
            markdown: role.clone(),
        });
        edit.role = role;
    }
    if let Some(RoleReplace { old, new }) = args.role_replace {
        if edit.role.matches(&old).count() != 1 {
            return Err(invalid(
                "role_replace: old must appear exactly once in the role".into(),
            ));
        }
        edit.role = edit.role.replacen(&old, &new, 1);
        line("Rôle, passage remplacé", format!("« {old} » → « {new} »"));
    }
    // A new persona shows its model and access even when nothing was asked of them.
    if create || args.model.is_some() {
        edit.model = args.model.unwrap_or(edit.model);
        let model = edit.model.as_deref().unwrap_or("le modèle par défaut");
        line("Modèle", model.to_owned());
    }
    if create || args.access.is_some() {
        edit.access = args.access.unwrap_or(edit.access);
        let access = match edit.access.as_str() {
            "read-only" => "lecture seule",
            "full" => "complet",
            other => other,
        };
        line("Accès", access.to_owned());
    }
    if let Some(only) = args.only_model {
        let value = if only {
            "activé"
        } else {
            "désactivé : d’autres modèles liront ce qu’il lit"
        };
        line("N’utiliser que ce modèle", value.to_owned());
        edit.only_model = Some(only);
    }
    if let Some(agents) = args.agents {
        // The list is replaced whole: the owner is shown what each side of it changes.
        let held = existing
            .as_ref()
            .and_then(|persona| {
                let live = host.live.current();
                live.definition(persona).map(|d| d.header.agents.clone())
            })
            .unwrap_or_default();
        for (label, of, without) in [
            ("Agents extérieurs ajoutés", &agents, &held),
            ("Agents extérieurs retirés", &held, &agents),
        ] {
            let changed: Vec<&str> = of
                .iter()
                .filter(|id| !without.contains(id))
                .map(String::as_str)
                .collect();
            if !changed.is_empty() {
                line(label, changed.join(", "));
            }
        }
        edit.agents = Some(agents);
    }
    let persona = match &existing {
        Some(persona) => persona.clone(),
        None => Persona::custom(&id).map_err(|why| ("invalid_definition", why))?,
    };
    for (name, add) in args
        .add_tools
        .iter()
        .map(|n| (n, true))
        .chain(args.remove_tools.iter().map(|n| (n, false)))
    {
        let group = ToolGroup::of(name);
        for entry in edit.tools.iter_mut().filter(|g| g.group == group.id) {
            if entry.whole {
                if add {
                    continue;
                }
                entry.whole = false;
                entry.granted = group
                    .tools()
                    .into_iter()
                    .filter(|t| crate::personas::refusal(&persona, t).is_none())
                    .collect();
            }
            entry.granted.retain(|t| t != name);
            if add {
                entry.granted.push(name.clone());
            }
        }
    }
    if !args.add_tools.is_empty() {
        line("Outils ajoutés", args.add_tools.join(", "));
    }
    if !args.remove_tools.is_empty() {
        line("Outils retirés", args.remove_tools.join(", "));
    }
    for server in args.mcp {
        // The proposed grant replaces the held one: a list alone never stays a whole server.
        let whole = server.whole == Some(true);
        let value = if whole {
            "serveur entier".to_owned()
        } else if server.tools.is_empty() {
            "retiré".to_owned()
        } else {
            server.tools.join(", ")
        };
        line(&format!("MCP {}", server.server), value);
        edit.mcp.retain(|s| s.server != server.server);
        if whole || !server.tools.is_empty() {
            edit.mcp.push(ServerEdit {
                whole: Some(whole),
                ..server
            });
        }
    }
    if lines.is_empty() && !create {
        return Err(invalid("nothing to change: give at least one field".into()));
    }
    let applies = if create {
        "aussitôt"
    } else {
        "dès le prochain message, dans les conversations en cours aussi"
    };
    lines.push(Line::new("S’applique", applies.to_owned()));
    editor.check(&id, &edit).await.map_err(|error| {
        let message = match error {
            EditError::Invalid { field, message } => format!("{field}: {message}"),
            other => other.to_string(),
        };
        ("invalid_definition", message)
    })?;
    let (summary, accept) = if create {
        (format!("Nouveau persona « {id} »"), "Créer ce persona")
    } else {
        (format!("Modifier le persona « {id} »"), "Enregistrer")
    };
    let sheet = Sheet {
        lines,
        text,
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
            change: Accepted::Persona(Change { persona: id, edit }),
        },
    })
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
