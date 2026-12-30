//! An HTTP MCP server to connect, as `mcp_propose` prepares it: the owner types its token in the
//! proposal, tries it, chooses who gets which tools and accepts. Refused or replaced, the
//! proposal erases the secret it stored. Accepting withdraws the rights on a former server of
//! the id, declares, then grants: cut part way, the proposal stays open and accepting it again
//! finishes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bosco_core::api::web::WorkflowRightKind;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Change as Accepted, Choice, Content, Line, Prepared, Refused, Sheet};
use crate::administration::{Administration, NotWritten, write_servers};
use crate::connections::{self, looks_like_token, named_secret, reference};
use crate::persona_editor::{DefinitionEdit, PersonaEditor, ServerEdit};
use crate::persona_host::HostCore;
use crate::personas::Persona;

const TYPE_IT: &str = "Refusé : un jeton ne passe jamais par la conversation. Le propriétaire le \
    saisit lui-même dans la proposition : proposez le serveur sans lui, avec `token_header`, et \
    dites-lui de renouveler ce jeton s’il l’a collé dans la conversation.";
const LOCAL: &str = "Seul un serveur HTTP se propose ici. Un programme lancé sur la machine qui \
    héberge Bosco se déclare dans Administration › Serveurs MCP, par le propriétaire.";

#[derive(Serialize, Deserialize)]
pub(crate) struct Change {
    id: String,
    url: String,
    /// References to secrets already stored, by header name.
    headers: BTreeMap<String, String>,
    /// The header of the token the owner types.
    token_header: Option<String>,
    /// The secret this proposal stored for it.
    secret: Option<String>,
    tools: Vec<String>,
    persona: String,
}

/// What the owner chose before he accepted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Picked {
    persona: String,
    tools: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    id: String,
    url: String,
    token_header: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    tools: Vec<String>,
    persona: Option<String>,
    replaces: Option<String>,
}

/// Whether the address holds what could be a credential.
fn credential_in(url: &str, parsed: &reqwest::Url) -> bool {
    let secret_name = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["key", "token", "secret", "auth", "password", "sig"]
            .iter()
            .any(|word| name.contains(word))
    };
    !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || url.contains("{env:")
        || parsed
            .path_segments()
            .into_iter()
            .flatten()
            .any(looks_like_token)
        || parsed
            .query_pairs()
            .any(|(name, value)| secret_name(&name) || looks_like_token(&value))
}

/// No refusal repeats what was sent.
pub(crate) fn prepare(host: &HostCore, args: Value) -> Result<Prepared, Refused> {
    let invalid = |message: &str| ("invalid_arguments", message.to_owned());
    let token = || ("token_in_arguments", TYPE_IT.to_owned());
    let local = || ("local_command", LOCAL.to_owned());
    if ["command", "args", "env"]
        .iter()
        .any(|key| args.get(key).is_some())
    {
        return Err(local());
    }
    // The parser's words could repeat a token, so they are dropped.
    let args: Args = serde_json::from_value(args).map_err(|_| invalid("mcp_propose takes id and url, and optionally token_header, headers (an object of {secret:name} references), tools (a list of names), persona and replaces. A token is never an argument: the owner types it in the proposal."))?;
    let header = |name: &str| reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok();
    let token_header = args.token_header.filter(|name| !name.is_empty());
    let persona = args.persona.unwrap_or_else(|| "bosco".to_owned());
    let words = [&args.id, &persona]
        .into_iter()
        .chain(&token_header)
        .chain(args.headers.keys())
        .chain(&args.tools);
    if words.into_iter().any(|word| looks_like_token(word))
        || token_header.as_deref().is_some_and(|name| !header(name))
        || args
            .headers
            .iter()
            .any(|(name, value)| !header(name) || named_secret(value).is_none_or(looks_like_token))
    {
        return Err(token());
    }
    if !crate::acp_agents::valid_id(&args.id) || args.id.contains("__") {
        return Err(invalid("id matches [a-z0-9_-]{1,24} and contains no __"));
    }
    if args.headers.keys().any(|name| {
        token_header
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case(name))
    }) {
        return Err(invalid("one header is either the token's or a reference"));
    }
    let Ok(parsed) = reqwest::Url::parse(&args.url) else {
        return Err(invalid("url is the server's http(s) address"));
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(local());
    }
    if credential_in(&args.url, &parsed) {
        return Err(token());
    }
    if host.live.current().persona(&persona).is_none() {
        return Err(invalid("no such persona; personas_list names them"));
    }
    let summary = format!("Serveur MCP « {} »", args.id);
    let change = Change {
        id: args.id,
        url: args.url,
        headers: args.headers,
        token_header,
        secret: None,
        tools: args.tools,
        persona,
    };
    Ok(Prepared {
        kind: "mcp_server",
        target: Some(change.id.clone()),
        summary,
        replaces: args.replaces,
        content: Content {
            sheet: change.sheet(host),
            change: Accepted::McpServer(change),
        },
    })
}

fn origin(url: &str) -> String {
    reqwest::Url::parse(url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_default()
}

/// The personas granted something of server `id`: what connecting a server of that id withdraws.
fn holders(host: &HostCore, id: &str) -> Vec<Persona> {
    let roster = host.live.current();
    roster
        .personas()
        .filter(|persona| {
            roster.definition(*persona).is_some_and(|definition| {
                definition
                    .header
                    .mcp_servers
                    .iter()
                    .any(|server| server == id)
                    || definition.header.mcp.iter().any(|grant| grant.server == id)
            })
        })
        .cloned()
        .collect()
}

/// The tool rights approved workflows still hold on server `id`, as `(workflow, target)`.
fn workflow_rights(host: &HostCore, id: &str) -> Result<Vec<(String, String)>, String> {
    let prefix = format!("{id}/");
    let rights = host.engine.workflow_rights().map_err(|e| e.to_string())?;
    Ok(rights
        .into_iter()
        .filter(|right| {
            right.kind == WorkflowRightKind::Tool
                && right.withdrawn_at.is_none()
                && right.target.starts_with(&prefix)
        })
        .map(|right| (right.workflow, right.target))
        .collect())
}

/// The declarations on file, and the text they were read from.
fn declared(host: &HostCore) -> Result<(Option<String>, Map<String, Value>), String> {
    let file = host.dirs.config_dir.join(crate::persona_mcp::FILE);
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((None, Map::new()));
        }
        Err(error) => return Err(format!("persona-mcp.json ne peut pas être lu : {error}")),
    };
    let entries = serde_json::from_str(&text)
        .map_err(|_| "persona-mcp.json ne peut pas être lu : ce n’est pas un objet JSON.")?;
    Ok((Some(text), entries))
}

/// Writes `persona`'s definition with `change`, as the Personas page saves it.
async fn regrant(
    editor: &PersonaEditor,
    persona: &Persona,
    change: impl FnOnce(&mut DefinitionEdit),
) -> Result<(), String> {
    let refused = |error: crate::persona_editor::EditError| {
        format!("Les droits de « {} » : {error}", persona.id())
    };
    let mut edit = editor.view(persona).await.map_err(refused)?.as_edit();
    change(&mut edit);
    editor.save(persona, edit).await.map(drop).map_err(refused)
}

impl Change {
    /// The headers as they are declared, the token's by its secret's name.
    fn declared_headers(&self) -> BTreeMap<String, String> {
        let mut headers = self.headers.clone();
        if let (Some(header), Some(secret)) = (&self.token_header, &self.secret) {
            headers.insert(header.clone(), reference(header, secret));
        }
        headers
    }

    /// What the owner reads of it that does not depend on the present state.
    fn sheet(&self, host: &HostCore) -> Sheet {
        let headers = self.declared_headers();
        let mut lines = vec![
            Line::new("Nom", self.id.clone()),
            Line::new("Adresse", self.url.clone()),
        ];
        lines.extend(
            headers
                .iter()
                .map(|(name, value)| Line::new(name, value.clone())),
        );
        let tools = match self.tools.is_empty() {
            true => "à choisir après l’essai".to_owned(),
            false => self.tools.join(", "),
        };
        lines.push(Line::new("Outils demandés", tools));
        lines.push(Line::new(
            "Pour",
            host.live.current().shown_name(&self.persona),
        ));
        Sheet {
            lines,
            link: Some("#administration/mcp".to_owned()),
            edit: Some(json!({
                "url": self.url,
                "headers": headers,
                "token_header": self.token_header,
                "persona": self.persona,
                "tools": self.tools,
            })),
            ..Sheet::default()
        }
    }

    /// What depends on how things are now: where the token goes, what it replaces and who loses
    /// rights.
    pub(super) fn complete(&self, host: &HostCore, sheet: &mut Sheet) {
        let origin = origin(&self.url);
        let mut warnings = Vec::new();
        if self.token_header.is_some() {
            warnings.push(format!("Le jeton sera envoyé à {origin}."));
        }
        for secret in self
            .headers
            .values()
            .filter_map(|value| named_secret(value))
        {
            warnings.push(format!("Le secret « {secret} » sera envoyé à {origin}."));
        }
        if origin.contains("xn--") {
            warnings.push("Attention : cette adresse contient des caractères non latins ou accentués, qui peuvent en imiter une autre. Vérifiez l’adresse réelle avant de saisir le jeton.".to_owned());
        }
        let replaced = declared(host)
            .ok()
            .and_then(|(_, mut entries)| entries.remove(&self.id));
        let choice = match &replaced {
            Some(entry) => {
                let url = entry.get("withnav").unwrap_or(entry)["url"].as_str();
                let former = url.map(|url| format!(" ({})", self::origin(url)));
                warnings.push(format!(
                    "Un serveur « {} » est déjà déclaré{} : il sera remplacé.",
                    self.id,
                    former.unwrap_or_default()
                ));
                Choice::new("replace", "Remplacer le serveur déclaré")
            }
            None => Choice::new("accept", "Enregistrer"),
        };
        let holders = holders(host, &self.id);
        if !holders.is_empty() {
            let live = host.live.current();
            let names: Vec<String> = holders.iter().map(|p| live.shown_name(p.id())).collect();
            warnings.push(format!(
                "Des droits existent déjà sur un serveur de ce nom ({}) : ils sont retirés, sauf les outils cochés.",
                names.join(", ")
            ));
        }
        let workflows: BTreeSet<String> = workflow_rights(host, &self.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(workflow, _)| workflow)
            .collect();
        if !workflows.is_empty() {
            warnings.push(format!(
                "Les workflows approuvés sur ce serveur ({}) n’appelleront plus ses outils : leurs exécutions seront refusées à cette étape jusqu’à ce que vous approuviez une nouvelle version.",
                workflows.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        sheet.warnings = warnings;
        sheet.choices = vec![choice];
    }

    /// Stores the token the owner typed, under a secret of this proposal.
    pub(super) fn keep_token(&mut self, host: &HostCore, value: &str) -> Result<Sheet, String> {
        if self.token_header.is_none() {
            return Err("Ce serveur ne demande pas de jeton.".to_owned());
        }
        let value = connections::clean_token(value)
            .ok_or("Le jeton tient sur une ligne, sans accent ni référence.")?;
        let dir = &host.dirs.config_dir;
        let name = match &self.secret {
            Some(name) => name.clone(),
            None => connections::free_secret_name(dir, &self.id, |name| {
                crate::web::secret_users(&host.engine, dir, name)
            })?,
        };
        crate::secrets::keep(dir, &name, value)?;
        self.secret = Some(name);
        Ok(self.sheet(host))
    }

    /// Takes over the token of `former`, which this one corrects, when it would go to the same
    /// server in the same header, and erases it otherwise.
    pub(super) fn succeed(&mut self, host: &HostCore, former: Change) -> Option<Sheet> {
        let kept = self.secret.is_none()
            && origin(&former.url) == origin(&self.url)
            && former.token_header == self.token_header;
        if !kept {
            former.discard(host);
            return None;
        }
        self.secret = former.secret;
        self.secret.is_some().then(|| self.sheet(host))
    }

    /// Erases the secret this proposal stored: it will never be accepted.
    pub(super) fn discard(&self, host: &HostCore) {
        let dir = &host.dirs.config_dir;
        // An acceptance cut part way may have declared it already.
        if let Some(name) = &self.secret
            && crate::web::secret_users(&host.engine, dir, name).is_empty()
            && let Err(error) = crate::secrets::remove(dir, name)
        {
            tracing::warn!(%error, name, "the secret of a discarded proposal stays");
        }
    }

    pub(super) async fn apply(
        mut self,
        host: &Arc<HostCore>,
        admin: &Administration,
        edited: Option<Value>,
    ) -> Result<(), String> {
        if let Some(edited) = edited {
            let picked: Picked = serde_json::from_value(edited).map_err(|e| e.to_string())?;
            (self.persona, self.tools) = (picked.persona, picked.tools);
        }
        if self.token_header.is_some() && self.secret.is_none() {
            return Err("Saisissez d’abord le jeton.".to_owned());
        }
        let dir = &host.dirs.config_dir;
        let headers = self.declared_headers();
        let Some(persona) = host.live.current().persona(&self.persona).cloned() else {
            return Err("Ce persona n’existe pas.".to_owned());
        };
        let editor = PersonaEditor::new(Arc::clone(host));
        editor.view(&persona).await.map_err(|e| e.to_string())?;
        let (before, mut entries) = declared(host)?;
        let entry = match headers.is_empty() {
            true => json!({"type": "http", "url": self.url}),
            false => json!({"withnav": {"type": "http", "url": self.url, "headers": headers}}),
        };
        entries.insert(self.id.clone(), entry);
        let after = serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())?;
        crate::persona_mcp::well_formed(dir, &after)?;
        // Held until the last grant: the form cannot change the declarations in between.
        let _declarations = admin.lock.lock().await;
        // What was granted of a former server of this id goes first, so that nothing ever holds
        // a tool of the new one the owner did not tick.
        for (workflow, target) in workflow_rights(host, &self.id)? {
            host.engine
                .withdraw_workflow_right(&workflow, WorkflowRightKind::Tool, &target)
                .await
                .map_err(|error| error.to_string())?;
        }
        let id = &self.id;
        for holder in holders(host, id) {
            let withdraw = |edit: &mut DefinitionEdit| edit.mcp.retain(|s| &s.server != id);
            regrant(&editor, &holder, withdraw).await?;
        }
        write_servers(dir, before.as_deref(), &after).map_err(|not| match not {
            NotWritten::Linked => {
                "persona-mcp.json est un lien symbolique : modifiez le fichier qu’il désigne."
                    .to_owned()
            }
            NotWritten::Changed => "Les serveurs MCP ont changé : réessayez.".to_owned(),
            NotWritten::Failed(error) => error.to_string(),
        })?;
        if !self.tools.is_empty() {
            let grant = |edit: &mut DefinitionEdit| {
                edit.mcp.retain(|server| &server.server != id);
                edit.mcp.push(ServerEdit {
                    server: id.clone(),
                    whole: Some(false),
                    tools: self.tools.clone(),
                });
            };
            regrant(&editor, &persona, grant).await?;
        }
        // A grant written before the server was declared may be another persona's too.
        let saved = host.edits.lock().await;
        for refused in host.put_all_in_service(saved).await {
            tracing::warn!(?refused, "not in service with the new server");
        }
        Ok(())
    }
}
