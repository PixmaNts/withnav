//! An HTTP MCP server to connect, as `mcp_propose` prepares it: the owner types its token in the
//! proposal, tries it, chooses who gets which tools and accepts. Refused or replaced, the
//! proposal erases the secret it stored. Accepting withdraws the rights on a former server of
//! the id, declares, then grants: cut part way, the proposal stays open and accepting it again
//! finishes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use assistant_api::web::{ProposalItem, WorkflowRightKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Change as Accepted, Choice, Content, Line, Prepared, Refused, Sheet, name_of};
use crate::administration::{Administration, NotWritten, write_servers};
use crate::connections::{self, Unreached, looks_like_token, named_secret, reference};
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

/// No refusal repeats what was sent.
pub(crate) fn prepare(host: &HostCore, args: &Value) -> Result<Prepared, Refused> {
    let invalid = |message: &str| ("invalid_arguments", message.to_owned());
    let token = || ("token_in_arguments", TYPE_IT.to_owned());
    let Some(args) = args.as_object() else {
        return Err(invalid("mcp_propose takes one object"));
    };
    let known = ["id", "url", "token_header", "headers", "tools", "persona"];
    if ["command", "args", "env"]
        .iter()
        .any(|k| args.contains_key(*k))
    {
        return Err(("local_command", LOCAL.to_owned()));
    }
    if args.keys().any(|key| !known.contains(&key.as_str())) {
        return Err(token());
    }
    let text = |key: &str| match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if looks_like_token(s) => Err(token()),
        Some(Value::String(s)) => Ok(Some(s.trim().to_owned())),
        Some(_) => Err(invalid("id, url, token_header and persona are texts")),
    };
    let id = match args.get("id") {
        Some(Value::String(s)) if looks_like_token(s) => return Err(token()),
        Some(Value::String(s))
            if (1..=24).contains(&s.len())
                && !s.contains("__")
                && s.bytes().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-".contains(&c)
                }) =>
        {
            s.clone()
        }
        _ => return Err(invalid("id matches [a-z0-9_-]{1,24} and contains no __")),
    };
    let Some(Value::String(url)) = args.get("url") else {
        return Err(invalid("url is the server's http(s) address"));
    };
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return Err(invalid("url is the server's http(s) address"));
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(("local_command", LOCAL.to_owned()));
    }
    let secret_name = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["key", "token", "secret", "auth", "password", "sig"]
            .iter()
            .any(|word| name.contains(word))
    };
    if !parsed.username().is_empty()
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
    {
        return Err(token());
    }
    let header_name = |name: &str| {
        reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok() && !looks_like_token(name)
    };
    let token_header = text("token_header")?.filter(|s| !s.is_empty());
    if token_header
        .as_deref()
        .is_some_and(|name| !header_name(name))
    {
        return Err(token());
    }
    let mut headers = BTreeMap::new();
    match args.get("headers") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (name, value) in map {
                let Some(value) = value.as_str() else {
                    return Err(token());
                };
                if !header_name(name) || named_secret(value).is_none_or(looks_like_token) {
                    return Err(token());
                }
                if token_header
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(name))
                {
                    return Err(invalid("one header is either the token's or a reference"));
                }
                headers.insert(name.clone(), value.to_owned());
            }
        }
        Some(_) => return Err(invalid("headers is an object of references")),
    }
    let tools: Vec<String> = match args.get("tools") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item.as_str() {
                Some(name) if !looks_like_token(name) && name.len() <= 128 => Ok(name.to_owned()),
                _ => Err(token()),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(invalid("tools is a list of tool names")),
    };
    let persona = text("persona")?.unwrap_or_else(|| "coordinator".to_owned());
    if host.live.current().persona(&persona).is_none() {
        return Err(invalid("no such persona; personas_list names them"));
    }
    let change = Change {
        id: id.clone(),
        url: url.clone(),
        headers,
        token_header,
        secret: None,
        tools,
        persona,
    };
    Ok(Prepared {
        target: Some(id.clone()),
        summary: format!("Serveur MCP « {id} »"),
        replaces: None,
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
                definition.mcp_servers.iter().any(|server| server == id)
                    || definition.mcp.iter().any(|grant| grant.server == id)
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
        lines.push(Line::new("Pour", name_of(host, &self.persona)));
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
            let names: Vec<String> = holders.iter().map(|p| name_of(host, p.id())).collect();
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
        crate::secrets::set(dir, &name, value).map_err(|error| match error {
            crate::secrets::SecretError::Locked(_) => "vault_locked".to_owned(),
            other => other.to_string(),
        })?;
        self.secret = Some(name);
        Ok(self.sheet(host))
    }

    /// Takes over the token of the waiting proposal this one corrects when it would go to the
    /// same address in the same header, and erases it otherwise.
    pub(super) fn succeed(&mut self, host: &HostCore, open: &[ProposalItem]) -> Option<Sheet> {
        let former = open
            .iter()
            .find(|item| item.kind == "mcp_server" && item.target.as_ref() == Some(&self.id))?;
        let Content {
            change: Accepted::McpServer(former),
            ..
        } = serde_json::from_str(&former.content).ok()?
        else {
            return None;
        };
        if former.url == self.url && former.token_header == self.token_header {
            self.secret = former.secret;
        } else {
            former.discard(host);
        }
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
        let offered = connections::connect(dir, &self.url, &headers)
            .await
            .map_err(|unreached| match unreached {
                // The page words the code.
                Unreached::Server(problem) => problem.to_owned(),
                Unreached::Missing(secret) => {
                    format!("Le secret « {secret} » n’est pas enregistré.")
                }
                Unreached::VaultLocked => "vault_locked".to_owned(),
            })?;
        if let Some(unknown) = self
            .tools
            .iter()
            .find(|tool| !offered.iter().any(|offered| &offered.name == *tool))
        {
            return Err(format!("Le serveur ne propose pas l’outil « {unknown} »."));
        }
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
