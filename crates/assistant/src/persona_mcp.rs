//! The MCP servers of a persona's service: the servers its definition's grants
//! ([`crate::personas::McpGrant`]) name, reached as the owner declares them in
//! `config/persona-mcp.json`, admitting only the granted tools by their exact original names.
//!
//! The file connects, it never authorizes: `{"<server id>": {"type": "http", "url": ...}}`,
//! HTTP only. A declaration that would run a program (`command`, `"type": "stdio"`) or carry a
//! credential (`headers`, a URL with a user) refuses the start of every persona before any
//! server is contacted, so no process is ever started from it. A server nobody is granted is
//! never contacted; a granted server the file does not declare is granted but unavailable.
//! `config.json`'s `mcp` is never read here.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use withnav_harness::mcp::config::ToolScope;
use withnav_harness::provider::openai::ClientCache;
use withnav_harness::session::{Service, SessionConfig, SessionHooks};

use crate::grants::PersonaGrants;
use crate::personas::{McpGrant, Persona, Roster};
use crate::{HostError, profile};

/// The owner's MCP connection declarations, in the assistant's configuration directory.
pub const FILE: &str = "persona-mcp.json";

/// The only fields a declaration may hold: how to reach an HTTP server and how long to wait.
const FIELDS: [&str; 5] = [
    "type",
    "url",
    "enabled",
    "startup_timeout_ms",
    "call_timeout_ms",
];

#[derive(Debug, thiserror::Error)]
#[error("invalid persona MCP configuration at {path}: {reason}")]
pub struct ConfigError {
    path: PathBuf,
    reason: String,
}

/// The MCP scope of a service whose persona holds `grants` and the servers `whole`: every
/// declaration of the file is checked first, then the granted servers it declares are admitted,
/// a server granted by name with those tools alone, a server granted whole with every tool it
/// offers, later ones included. The error names a server id or a rule, never a declared value.
///
/// # Errors
/// An unreadable or malformed file, a declaration other than HTTP or holding a credential, or
/// two grants the model would call by the same name.
pub fn scope(
    config_dir: &Path,
    grants: &[McpGrant],
    whole: &[String],
) -> Result<ToolScope, ConfigError> {
    let path = config_dir.join(FILE);
    let invalid = |reason: String| ConfigError {
        path: path.clone(),
        reason,
    };
    let mut by_wire: BTreeMap<String, &McpGrant> = BTreeMap::new();
    // The roster already refuses two grants sharing a wire name; checked again here, before
    // the file is read, since this scope is the one the harness enforces.
    for grant in grants {
        if let Some(other) = by_wire.insert(grant.wire(), grant) {
            return Err(invalid(format!(
                "the grants {}/{} and {}/{} share the tool name {}",
                other.server,
                other.tool,
                grant.server,
                grant.tool,
                grant.wire()
            )));
        }
    }
    let declarations = match std::fs::read_to_string(&path) {
        Ok(text) => declarations(&text).map_err(invalid)?,
        Err(error) if error.kind() == ErrorKind::NotFound => serde_json::Map::new(),
        Err(error) => return Err(invalid(error.to_string())),
    };
    let mut servers = serde_json::Map::new();
    let mut allowed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for grant in grants {
        if let Some(declaration) = declarations.get(&grant.server) {
            servers.insert(grant.server.clone(), declaration.clone());
            allowed
                .entry(grant.server.as_str())
                .or_default()
                .push(grant.tool.as_str());
        }
    }
    let allowed: Vec<(&str, &[&str])> = allowed
        .iter()
        .map(|(server, tools)| (*server, tools.as_slice()))
        .collect();
    let mut scope = ToolScope::parse(&Value::Object(servers), &allowed).map_err(invalid)?;
    let mut offered = serde_json::Map::new();
    for server in whole {
        if grants.iter().any(|grant| &grant.server == server) {
            return Err(invalid(format!(
                "{server} is granted whole and by name; keep one of the two"
            )));
        }
        if let Some(declaration) = declarations.get(server) {
            offered.insert(server.clone(), declaration.clone());
        }
    }
    scope
        .add_configured(&Value::Object(offered))
        .map_err(invalid)?;
    Ok(scope)
}

/// The scope of the owner's catalogue: every server the file declares, each admitting every
/// tool it offers, for listing them to the owner; never given to a session.
///
/// # Errors
/// An unreadable or malformed file, refused as [`scope`] refuses it.
pub fn catalog_scope(config_dir: &Path) -> Result<(ToolScope, String), ConfigError> {
    let path = config_dir.join(FILE);
    let invalid = |reason: String| ConfigError {
        path: path.clone(),
        reason,
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(invalid(error.to_string())),
    };
    let declarations = if text.is_empty() {
        serde_json::Map::new()
    } else {
        declarations(&text).map_err(invalid)?
    };
    let mut scope = ToolScope::default();
    scope
        .add_configured(&Value::Object(declarations))
        .map_err(invalid)?;
    Ok((scope, text))
}

/// The server ids `config/persona-mcp.json` declares, in id order; none when it is absent.
/// Only ids: a declaration's URL is never shown.
///
/// # Errors
/// An unreadable or malformed file, refused as [`scope`] refuses it.
pub fn declared_servers(config_dir: &Path) -> Result<Vec<String>, ConfigError> {
    let path = config_dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => declarations(&text)
            .map(|servers| servers.keys().cloned().collect())
            .map_err(|reason| ConfigError { path, reason }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(ConfigError {
            path,
            reason: error.to_string(),
        }),
    }
}

/// The file's declarations by server id, each checked to be HTTP-only and credential-free.
fn declarations(text: &str) -> Result<serde_json::Map<String, Value>, String> {
    let Ok(Value::Object(servers)) = serde_json::from_str::<Value>(text) else {
        return Err("expected one JSON object of server declarations".into());
    };
    for (id, declaration) in &servers {
        let Value::Object(fields) = declaration else {
            return Err(format!("{id}: a declaration is an object"));
        };
        if fields.contains_key("command") || fields.contains_key("env") {
            return Err(format!(
                "{id}: only HTTP servers are allowed; no program is ever started from this file"
            ));
        }
        if fields.contains_key("headers") {
            return Err(format!(
                "{id}: headers are refused; this file holds no credential"
            ));
        }
        if fields.keys().any(|f| !FIELDS.contains(&f.as_str())) {
            return Err(format!(
                "{id}: a declaration holds only {} (field names omitted)",
                FIELDS.join(", ")
            ));
        }
        if fields.get("type").and_then(Value::as_str) != Some("http") {
            return Err(format!("{id}: \"type\" must be \"http\""));
        }
    }
    // The harness's own checks (server id, URL without credentials, timeouts) on every
    // declaration, granted or not, so a bad entry is refused whichever persona starts.
    let allowed: Vec<(&str, &[&str])> =
        servers.keys().map(|id| (id.as_str(), &["-"][..])).collect();
    ToolScope::parse(&Value::Object(servers.clone()), &allowed)?;
    Ok(servers)
}

/// The persona a service runs for: its definition in `roster`, and where its gate reads its
/// grants.
pub struct PersonaService<'r> {
    pub roster: &'r Roster,
    pub persona: Persona,
    pub grants: Arc<dyn PersonaGrants>,
    /// Where the persona's file tools may act.
    pub files: Arc<crate::grants::Confinement>,
}

/// Starts the service with a fixed persona roster and the tools that persona may use.
/// The caller supplies the persona's own history database in `config`, and in `hooks` the
/// native tools its sessions receive (still bounded by the ceiling). `None` is the tool-less
/// Assistant service (mail extraction and CLI).
///
/// # Errors
/// Refuses an invalid `persona-mcp.json` or a service that cannot open its history.
pub fn start_service(
    config: SessionConfig,
    persona: Option<PersonaService<'_>>,
    cache: Arc<ClientCache>,
    hooks: Arc<dyn SessionHooks>,
) -> Result<Service, HostError> {
    // A persona's roster also names the default agent of the shared config.json, which every
    // service checks before starting a session; see `persona_host::service_composition`.
    let (host, scope) = match persona {
        Some(PersonaService {
            roster,
            persona,
            grants,
            files,
        }) => {
            let (grants_of, whole) = roster
                .definition(&persona)
                .map_or((&[][..], &[][..]), |definition| {
                    (definition.mcp.as_slice(), definition.mcp_servers.as_slice())
                });
            (
                crate::persona_host::service_composition(roster, &persona, grants, Some(files)),
                scope(&config.config_dir, grants_of, whole)?,
            )
        }
        None => (profile::composition(), ToolScope::default()),
    };
    Ok(Service::with_composition_and_mcp(
        config, hooks, host, cache, scope,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(server: &str, tool: &str) -> McpGrant {
        McpGrant {
            server: server.into(),
            tool: tool.into(),
        }
    }

    // Given declarations that run a program, carry a credential or are not HTTP
    // When a persona's scope is built from them
    // Then each is refused, naming the server but never a declared value
    #[test]
    fn only_credential_free_http_declarations_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(
            scope(dir.path(), &[grant("searxng", "searxng_web_search")], &[]).is_ok(),
            "no file: nothing declared"
        );
        for bad in [
            r#"{"searxng":{"command":["secret-program"]}}"#,
            r#"{"other":{"type":"stdio","command":["secret-program"],"env":{"K":"secret"}}}"#,
            r#"{"searxng":{"type":"http","url":"http://127.0.0.1:9/mcp","headers":{"authorization":"Bearer secret"}}}"#,
            r#"{"searxng":{"type":"http","url":"https://user:secret@host/mcp"}}"#,
            r#"{"searxng":{"type":"secret"}}"#,
            r#"{"searxng":{"type":"http","url":"http://127.0.0.1:9/mcp","secret":1}}"#,
            r#"{"searxng":"secret"}"#,
            r#"["secret"]"#,
            "secret",
        ] {
            std::fs::write(&path, bad).unwrap();
            let Err(error) = scope(dir.path(), &[grant("searxng", "searxng_web_search")], &[])
            else {
                panic!("{bad} was accepted");
            };
            assert!(!error.to_string().contains("secret"), "{error}");
            // A persona granted nothing is refused too: the file is checked whole.
            assert!(scope(dir.path(), &[], &[]).is_err(), "{bad}");
        }
        std::fs::write(
            &path,
            r#"{"searxng":{"type":"http","url":"http://127.0.0.1:9/mcp"},"other":{"type":"http","url":"http://127.0.0.1:9/x"}}"#,
        )
        .unwrap();
        assert!(scope(dir.path(), &[grant("searxng", "searxng_web_search")], &[]).is_ok());
        assert!(scope(dir.path(), &[], &[]).is_ok());
    }

    // Given two grants whose wire names are the same model-facing name
    // When a scope is built for them
    // Then it is refused before the file is even read
    #[test]
    fn grants_sharing_a_wire_name_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let grants = [grant("a", "_b"), grant("a_", "b")];
        let error = scope(dir.path(), &grants, &[]).err().unwrap().to_string();
        assert!(error.contains("mcp__a___b"), "{error}");
    }
}
