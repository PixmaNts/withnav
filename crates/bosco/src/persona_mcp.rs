//! The MCP servers of a persona's service: the servers its definition's grants
//! ([`crate::personas::McpGrant`]) name, reached as the owner declares them in
//! `config/persona-mcp.json`, admitting only the granted tools by their exact original names.
//!
//! The file connects, it never authorizes. A plain declaration,
//! `{"<server id>": {"type": "http", "url": ...}}`, is HTTP only and holds no credential: one
//! that would run a program (`command`, `"type": "stdio"`) or carry a credential (`headers`, a
//! URL with a user) refuses the start of every persona before any server is contacted.
//!
//! The owner opts a server into WithNav's own transports by wrapping its declaration:
//! `{"<server id>": {"withnav": {...}}}`, where `{...}` is a WithNav MCP declaration
//! (`"type": "stdio"` with `command` and `env`, or `"type": "http"` with `url` and `headers`),
//! checked by the harness as nav checks it, and more strictly here: the type is explicit, a
//! command starts with an absolute path, and every header and environment value takes its
//! value from Bosco's environment (`{env:NAME}`) or from its named secret store
//! (`{secret:NAME}`), never written in the file. A stdio server's process gets the harness's base
//! environment (path, home, temporary folder, locale) and the variables declared for it, never
//! the rest of Bosco's environment.
//!
//! A server nobody is granted is never contacted by a persona's service (the owner's catalogue
//! lists every declared one); a granted server the file does not declare is granted but
//! unavailable. `config.json`'s `mcp` is never read here.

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

/// The owner's MCP connection declarations, in Bosco's configuration directory.
pub const FILE: &str = "persona-mcp.json";

/// The fields a wrapped declaration (`{"withnav": {...}}`) may hold.
const WRAPPED_FIELDS: [&str; 8] = [
    "type",
    "command",
    "env",
    "url",
    "headers",
    "enabled",
    "startup_timeout_ms",
    "call_timeout_ms",
];

/// The key that opts a declaration into WithNav's transports.
const WRAPPER: &str = "withnav";

/// The only fields a plain declaration may hold: how to reach an HTTP server and how long to
/// wait.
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
    let mut declarations = match std::fs::read_to_string(&path) {
        Ok(text) => declarations(&text).map_err(invalid)?,
        Err(error) if error.kind() == ErrorKind::NotFound => serde_json::Map::new(),
        Err(error) => return Err(invalid(error.to_string())),
    };
    drop_unresolved(&mut declarations, config_dir);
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
    let scope = if text.is_empty() {
        ToolScope::default()
    } else {
        validated_catalogue(config_dir, &text).map_err(invalid)?
    };
    Ok((scope, text))
}

pub(crate) fn validated_catalogue(config_dir: &Path, text: &str) -> Result<ToolScope, String> {
    let mut declarations = declarations(text)?;
    drop_unresolved(&mut declarations, config_dir);
    let mut scope = ToolScope::default();
    scope.add_configured(&Value::Object(declarations))?;
    Ok(scope)
}

/// The servers of `persona-mcp.json` that name the secret `name`.
///
/// # Errors
/// A file that cannot be read: what it names is not known.
pub(crate) fn naming_secret(config_dir: &Path, name: &str) -> Result<Vec<String>, String> {
    let reference = format!("{{secret:{name}}}");
    let text = match std::fs::read_to_string(config_dir.join(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    Ok(declarations(&text)?
        .into_iter()
        .filter(|(_, declaration)| declaration.to_string().contains(&reference))
        .map(|(id, _)| id)
        .collect())
}

/// Checks that `text` is well formed, its `{secret:…}` references included, and returns why each
/// server whose references cannot be resolved now is refused, by server id. A start
/// ([`scope`]) leaves those servers out; the owner's screen says why.
///
/// # Errors
/// A malformed file, refused as [`scope`] refuses it.
pub(crate) fn well_formed(
    config_dir: &Path,
    text: &str,
) -> Result<BTreeMap<String, String>, String> {
    let declarations = declarations(text)?;
    for (id, declaration) in &declarations {
        for field in ["headers", "env"] {
            let values = declaration.get(field).and_then(Value::as_object);
            for value in values.into_iter().flat_map(serde_json::Map::values) {
                let mut rest = value.as_str().unwrap_or_default();
                while let Some((_, _, after)) = next_secret(id, field, rest)? {
                    rest = after;
                }
            }
        }
    }
    Ok(declarations
        .into_iter()
        .filter_map(|(id, declaration)| {
            let mut alone = serde_json::Map::from_iter([(id.clone(), declaration)]);
            resolve_secrets(&mut alone, config_dir)
                .and_then(|()| {
                    ToolScope::default()
                        .add_configured(&Value::Object(alone))
                        .map(drop)
                })
                .err()
                .map(|why| (id, why))
        })
        .collect())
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

/// The file's declarations by server id, as the harness reads them: a plain one checked to be
/// HTTP-only and credential-free, a wrapped one unwrapped and checked by [`wrapped`].
fn declarations(text: &str) -> Result<serde_json::Map<String, Value>, String> {
    let Ok(Value::Object(mut servers)) = serde_json::from_str::<Value>(text) else {
        return Err("expected one JSON object of server declarations".into());
    };
    for (id, declaration) in &mut servers {
        let Value::Object(fields) = declaration else {
            return Err(format!("{id}: a declaration is an object"));
        };
        if fields.contains_key(WRAPPER) {
            let inner = wrapped(id, fields)?;
            *declaration = inner;
            continue;
        }
        if fields.contains_key("command") || fields.contains_key("env") {
            return Err(format!(
                "{id}: a plain declaration is HTTP only; a program is started only from a \
                 declaration wrapped in \"withnav\""
            ));
        }
        if fields.contains_key("headers") {
            return Err(format!(
                "{id}: headers are refused in a plain declaration; wrap it in \"withnav\" and \
                 take each value from the environment"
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

/// The WithNav declaration `fields` wraps (`{"withnav": {...}}`, nothing beside it), checked
/// for this file: an explicit type, a command starting with an absolute path, and every header
/// and environment value naming the variable it takes its secret from. The harness checks the
/// rest (mixed stdio and HTTP fields, a URL without credentials, header names, timeouts).
/// Errors name the server and the rule, never a value.
fn wrapped(id: &str, fields: &serde_json::Map<String, Value>) -> Result<Value, String> {
    if fields.len() != 1 {
        return Err(format!(
            "{id}: a \"withnav\" declaration holds nothing beside it (field names omitted)"
        ));
    }
    let Some(Value::Object(inner)) = fields.get(WRAPPER) else {
        return Err(format!("{id}: \"withnav\" is an object"));
    };
    if inner.keys().any(|f| !WRAPPED_FIELDS.contains(&f.as_str())) {
        return Err(format!(
            "{id}: a \"withnav\" declaration holds only {} (field names omitted)",
            WRAPPED_FIELDS.join(", ")
        ));
    }
    match inner.get("type").and_then(Value::as_str) {
        Some("stdio") => {
            let absolute = inner
                .get("command")
                .and_then(Value::as_array)
                .and_then(|argv| argv.first())
                .and_then(Value::as_str)
                .is_some_and(|program| Path::new(program).is_absolute());
            if !absolute {
                return Err(format!(
                    "{id}: \"command\" is an argv array whose program is an absolute path"
                ));
            }
        }
        Some("http") => {}
        _ => return Err(format!("{id}: \"type\" must be \"stdio\" or \"http\"")),
    }
    for field in ["headers", "env"] {
        let Some(values) = inner.get(field) else {
            continue;
        };
        let Value::Object(values) = values else {
            return Err(format!("{id}: \"{field}\" is an object"));
        };
        if values.values().any(|value| {
            value
                .as_str()
                .is_none_or(|text| !text.contains("{env:") && !text.contains("{secret:"))
        }) {
            return Err(format!(
                "{id}: every \"{field}\" value is read from the environment ({{env:NAME}}) \
                 or a named secret ({{secret:NAME}}); no value is written in this file \
                 (values omitted)"
            ));
        }
    }
    Ok(Value::Object(inner.clone()))
}

/// Replaces every `{secret:NAME}` reference in the declarations' header and environment values
/// with the stored value. The vault is only opened when a declaration actually references a
/// secret, so a locked vault does not stop a persona whose MCP server names none. A reference
/// to a secret that is not stored refuses, naming the server, the field and the secret, never
/// a value; a locked vault's refusal says it is locked.
/// Takes out each declaration naming a secret that cannot be read: that server alone is out of
/// service, the owner's screen saying why ([`well_formed`]); the others and the start go on.
fn drop_unresolved(declarations: &mut serde_json::Map<String, Value>, config_dir: &Path) {
    declarations.retain(|id, declaration| {
        let mut alone = serde_json::Map::from_iter([(id.clone(), declaration.take())]);
        let resolved = resolve_secrets(&mut alone, config_dir);
        if let Err(why) = &resolved {
            tracing::warn!(%why, "MCP server out of service");
        }
        *declaration = alone.remove(id).unwrap_or_default();
        resolved.is_ok()
    });
}

fn resolve_secrets(
    declarations: &mut serde_json::Map<String, Value>,
    config_dir: &Path,
) -> Result<(), String> {
    let mut stored = None;
    for (id, declaration) in declarations.iter_mut() {
        let Some(fields) = declaration.as_object_mut() else {
            continue;
        };
        for field in ["headers", "env"] {
            let Some(Value::Object(entries)) = fields.get_mut(field) else {
                continue;
            };
            for value in entries.values_mut() {
                let Some(text) = value.as_str() else {
                    continue;
                };
                if text.contains("{secret:") {
                    *value = Value::String(substitute_secrets(
                        id,
                        field,
                        text,
                        config_dir,
                        &mut stored,
                    )?);
                }
            }
        }
    }
    Ok(())
}

/// The first `{secret:NAME}` of `text`: what precedes it, its name and what follows.
fn next_secret<'t>(
    id: &str,
    field: &str,
    text: &'t str,
) -> Result<Option<(&'t str, &'t str, &'t str)>, String> {
    let Some((before, rest)) = text.split_once("{secret:") else {
        return Ok(None);
    };
    let (name, after) = rest
        .split_once('}')
        .ok_or_else(|| format!("{id}: \"{field}\" has an unterminated secret reference"))?;
    if !crate::secrets::valid_name(name) {
        return Err(format!(
            "{id}: \"{field}\" has an invalid secret reference name"
        ));
    }
    if let Some(why) = crate::secrets::reserved(name) {
        return Err(format!(
            "{id}: \"{field}\" has a refused secret reference: {why}"
        ));
    }
    Ok(Some((before, name, after)))
}

fn substitute_secrets(
    id: &str,
    field: &str,
    text: &str,
    config_dir: &Path,
    stored: &mut Option<BTreeMap<String, String>>,
) -> Result<String, String> {
    let mut resolved = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, name, after)) = next_secret(id, field, rest)? {
        resolved.push_str(before);
        if stored.is_none() {
            match crate::secrets::values(config_dir) {
                Ok(values) => *stored = Some(values),
                Err(error) => {
                    return Err(format!(
                        "{id}: \"{field}\" names the secret {name}, which cannot be read: {error}"
                    ));
                }
            }
        }
        let value = stored
            .as_ref()
            .and_then(|values| values.get(name))
            .ok_or_else(|| {
                format!("{id}: \"{field}\" names the secret {name}, which is not set")
            })?;
        resolved.push_str(value);
        rest = after;
    }
    resolved.push_str(rest);
    Ok(resolved)
}

/// The persona a service runs for: its definition in `roster`, and where its gate reads its
/// grants.
pub struct PersonaService<'r> {
    pub roster: &'r Roster,
    pub persona: Persona,
    pub grants: Arc<dyn PersonaGrants>,
    pub served: crate::grants::Served,
}

/// Starts the service with a fixed persona roster and the tools that persona may use.
/// The caller supplies the persona's own history database in `config`, and in `hooks` the
/// native tools its sessions receive (still bounded by the ceiling). `None` is the tool-less
/// Bosco service (mail extraction and CLI).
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
            served,
        }) => {
            let (grants_of, whole) =
                roster
                    .definition(&persona)
                    .map_or((&[][..], &[][..]), |definition| {
                        (
                            definition.header.mcp.as_slice(),
                            definition.header.mcp_servers.as_slice(),
                        )
                    });
            (
                crate::persona_host::service_composition(roster, &persona, grants, Some(served)),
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

    // Given plain declarations that run a program, carry a credential or are not HTTP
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

    // Given declarations wrapped in "withnav": a stdio server started by absolute path, an
    //   authenticated HTTP server, and a plain one beside them
    // When a persona's scope and the catalogue are built from them
    // Then all are accepted, the wrapped ones unwrapped for the harness; the plain entry is
    //   read as before
    #[test]
    fn wrapped_declarations_reach_withnavs_transports() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{"tbird":{"withnav":{"type":"stdio","command":["/usr/bin/node","/opt/bridge.cjs"],"env":{"TB_TOKEN":"{env:TB_TOKEN}"}}},
                "camofox":{"withnav":{"type":"http","url":"https://camofox.example/mcp","headers":{"Authorization":"Bearer {env:CAMOFOX_MCP_TOKEN}"},"call_timeout_ms":5000}},
                "searxng":{"type":"http","url":"http://127.0.0.1:9/mcp"}}"#,
        )
        .unwrap();
        assert_eq!(
            declared_servers(dir.path()).unwrap(),
            ["camofox", "searxng", "tbird"]
        );
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        let servers = declarations(&text).unwrap();
        assert_eq!(servers["tbird"]["type"], "stdio");
        assert_eq!(
            servers["camofox"]["headers"]["Authorization"],
            "Bearer {env:CAMOFOX_MCP_TOKEN}"
        );
        assert_eq!(
            servers["searxng"],
            serde_json::json!({"type":"http","url":"http://127.0.0.1:9/mcp"})
        );
        assert!(
            scope(
                dir.path(),
                &[grant("camofox", "browse")],
                &["tbird".to_owned()]
            )
            .is_ok()
        );
        assert!(catalog_scope(dir.path()).is_ok());
    }

    // Given wrapped declarations holding a written credential, a relative or missing command,
    //   mixed stdio and HTTP fields, an unknown field, something beside "withnav", or a URL
    //   with a user
    // When a persona's scope is built from them
    // Then each is refused, naming the server but never a declared value
    #[test]
    fn a_wrapped_declaration_holds_no_written_credential_nor_mixed_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        for bad in [
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","headers":{"Authorization":"Bearer secret"}}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","headers":{"X":7}}}}"#,
            r#"{"tb":{"withnav":{"type":"stdio","command":["/bin/secret"],"env":{"K":"secret"}}}}"#,
            r#"{"tb":{"withnav":{"type":"stdio","command":["secret-program"]}}}"#,
            r#"{"tb":{"withnav":{"command":["/bin/secret"]}}}"#,
            r#"{"tb":{"withnav":{"type":"stdio"}}}"#,
            r#"{"tb":{"withnav":{"type":"stdio","command":["/bin/secret"],"url":"https://h/mcp"}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","command":["/bin/secret"]}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","env":{"K":"{env:K}"}}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://user:secret@h/mcp"}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp?k={env:SECRET}"}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","tools":{"secret":false}}}}"#,
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp"},"url":"https://secret/"}}"#,
            r#"{"cf":{"withnav":"secret"}}"#,
        ] {
            let sentinel = bad.replace("secret", "LEAK");
            std::fs::write(&path, &sentinel).unwrap();
            let Err(error) = scope(dir.path(), &[], &[]) else {
                panic!("{sentinel} was accepted");
            };
            let error = error.to_string();
            assert!(!error.contains("LEAK"), "{error}");
            assert!(error.contains("cf:") || error.contains("tb:"), "{error}");
            assert!(catalog_scope(dir.path()).is_err(), "{sentinel}");
        }
    }

    fn store_secret(config_dir: &Path, name: &str, value: &str) {
        crate::secrets::set(config_dir, name, value).unwrap();
    }

    /// The servers `persona` holding `cf/browse` is given, and why each other one is left out.
    fn admitted(dir: &Path) -> (Vec<String>, BTreeMap<String, String>) {
        let scope = scope(dir, &[grant("cf", "browse")], &[]).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        (
            scope.ids().into_iter().map(str::to_owned).collect(),
            well_formed(dir, &text).unwrap(),
        )
    }

    // Given a declaration whose header names a stored secret
    // When a persona's scope is built before and after that secret is stored
    // Then the server is left out, naming the missing secret, and given once it is stored
    #[test]
    fn a_secret_reference_is_resolved_and_a_missing_one_leaves_its_server_out() {
        let dir = tempfile::tempdir().unwrap();
        let _key = crate::vault::install_test_key(dir.path());
        std::fs::write(
            dir.path().join(FILE),
            r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","headers":{"Authorization":"Bearer {secret:cf_token}"}}}}"#,
        )
        .unwrap();
        let (given, why) = admitted(dir.path());
        assert!(given.is_empty(), "{given:?}");
        assert!(why["cf"].contains("cf_token"), "{why:?}");
        store_secret(dir.path(), "cf_token", "cf_token_value");
        assert_eq!(
            admitted(dir.path()),
            (vec!["cf".to_owned()], BTreeMap::new())
        );
        assert!(catalog_scope(dir.path()).is_ok());
    }

    // Given the client's secret of the identity provider in the vault
    // When a declaration names it beside another reference
    // Then its server is given to nobody, and the file's refusal says where that secret belongs,
    //   never the value
    #[test]
    fn the_identity_providers_secret_is_no_reference() {
        let dir = tempfile::tempdir().unwrap();
        let _key = crate::vault::install_test_key(dir.path());
        store_secret(dir.path(), "oidc_client_secret", "marker_value");
        store_secret(dir.path(), "cf_token", "cf_token_value");
        let text = r#"{"cf":{"withnav":{"type":"http","url":"https://h/mcp","headers":{"X":"{secret:cf_token}{secret:oidc_client_secret}"}}}}"#;
        std::fs::write(dir.path().join(FILE), text).unwrap();
        let given = scope(dir.path(), &[grant("cf", "browse")], &[]).unwrap();
        assert!(given.ids().is_empty(), "the secret was given");
        let error = well_formed(dir.path(), text).unwrap_err();
        assert!(error.contains("Connexion"), "{error}");
        assert!(!error.contains("marker_value"), "{error}");
    }
}
